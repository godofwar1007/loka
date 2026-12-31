use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use loka_shared::runners::{
    ClosedTask, DiskNotice, LeaseBeat, LeaseContext, LeaseSteers, RunnerCompletion, RunnerEvent,
    RunnerJob, RunnerPoll, RunnerPolled, RunnerPrCheckResult, RunnerStore,
};
use loka_shared::shell::{ShellFinish, ShellJob};
use loka_shared::world::{NewEvent, WorldStore};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Notify;
use tracing::{info, warn};
use uuid::Uuid;

use crate::db::Database;
use crate::remote_runner::outbox::{Batch, Deliver, Sent};
use crate::remote_runner::{capabilities, ensure_success, gzip, send_json, send_json_through_restart, StreamPaused, STREAM_SILENCE};
use loka_agent::runner_server::RunnerCoordinator;
use crate::world::Bus;

#[derive(Deserialize)]
pub(crate) struct RunnerStatus {
    pub(crate) status: String,
}

#[derive(Deserialize)]
struct ClosedTasks {
    #[serde(default)]
    closed: Vec<Uuid>,
    #[serde(default)]
    entries: Vec<ClosedTask>,
    #[serde(default)]
    closed_sessions: Vec<Uuid>,
    #[serde(default)]
    quests: Vec<PrefixMatch>,
}

#[derive(Deserialize)]
struct PrefixMatch {
    prefix: String,
    id: Uuid,
}

pub(crate) struct Claims {
    pub(crate) poll: bool,
    pub(crate) shell: bool,
    pub(crate) terminal: bool,
}

pub(crate) enum CompletionState {
    Accepted,
    Stale,
    Blocked(StatusCode),
}

pub(crate) enum McpReply {
    NoContent,
    Body(Vec<u8>),
    Offline(anyhow::Error),
    Rejected(StatusCode),
}

pub(crate) struct FetchedUpload {
    pub(crate) name: String,
    pub(crate) mime: String,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) trait RunnerTransport: Send + Sync + 'static {
    fn http_api(&self) -> Option<&HttpRunnerTransport> {
        None
    }

    fn poll<'a>(&'a self, poll: &'a RunnerPoll) -> BoxFuture<'a, Result<Option<RunnerPolled>>>;

    fn poll_separately<'a>(
        &'a self,
        poll: &'a RunnerPoll,
        claims: &'a mut Claims,
    ) -> BoxFuture<'a, Result<RunnerPolled>>;

    fn heartbeat_runner<'a>(&'a self, leases: &'a [Uuid]) -> BoxFuture<'a, Result<RunnerStatus>>;

    fn listen_for_wakes<'a>(
        &'a self,
        wake: &'a Notify,
        nudge: &'a Notify,
    ) -> BoxFuture<'a, Result<()>>;

    fn heartbeat_lease<'a>(
        &'a self,
        lease_id: Uuid,
        beat: Option<&'a LeaseBeat>,
    ) -> BoxFuture<'a, Result<Option<LeaseSteers>>>;

    fn events<'a>(
        &'a self,
        lease_id: Uuid,
        events: &'a [RunnerEvent],
    ) -> BoxFuture<'a, Result<StatusCode>>;

    fn send_live<'a>(
        &'a self,
        lease_id: Uuid,
        frames: &'a [loka_shared::live_stream::LiveFrame],
    ) -> BoxFuture<'a, Result<StatusCode>>;

    fn complete<'a>(
        &'a self,
        lease_id: Uuid,
        completion: &'a RunnerCompletion,
    ) -> BoxFuture<'a, Result<CompletionState>>;

    fn claim_host_grant<'a>(
        &'a self,
        lease_id: Uuid,
        grant: Uuid,
    ) -> BoxFuture<'a, Result<bool>>;

    fn mcp<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        request: &'a Value,
    ) -> BoxFuture<'a, Result<McpReply>>;

    fn upload_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        name: &'a str,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<Uuid, String>>;

    fn rollback_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, bool>;

    fn fetch_upload<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        upload_id: Uuid,
    ) -> BoxFuture<'a, Result<FetchedUpload, String>>;

    fn closed_tasks<'a>(
        &'a self,
        tasks: &'a [Uuid],
        pressure: bool,
    ) -> BoxFuture<'a, Result<Vec<ClosedTask>>>;

    fn quests_by_prefix<'a>(
        &'a self,
        prefixes: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<(String, Uuid)>>>;

    fn closed_sessions<'a>(
        &'a self,
        sessions: &'a [Uuid],
    ) -> BoxFuture<'a, Result<Vec<Uuid>>>;

    fn disk_low<'a>(&'a self, notice: &'a DiskNotice) -> BoxFuture<'a, Result<()>>;

    fn finish_pr_check<'a>(&'a self, result: &'a RunnerPrCheckResult) -> BoxFuture<'a, Result<()>>;

    fn shell_output<'a>(
        &'a self,
        run_id: Uuid,
        chunk: &'a str,
    ) -> BoxFuture<'a, Result<Option<bool>>>;

    fn shell_finish<'a>(
        &'a self,
        run_id: Uuid,
        finish: &'a ShellFinish,
    ) -> BoxFuture<'a, Result<()>>;
}

impl Deliver for Arc<dyn RunnerTransport> {
    fn deliver<'a>(&'a self, lease_id: Uuid, batch: &'a Batch) -> BoxFuture<'a, Sent> {
        Box::pin(async move {
            match batch {
                Batch::Events(events) => match self.events(lease_id, events).await {
                    Ok(status) if status.is_success() => Sent::Delivered,
                    Ok(StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND) => {
                        Sent::Stale
                    }
                    Ok(status) if status.is_client_error() => {
                        Sent::Refused(format!("runner events returned {status}"))
                    }
                    Ok(status) => Sent::Retry(anyhow!("runner events returned {status}")),
                    Err(error) => Sent::Retry(error),
                },
                Batch::Completion(completion) => match self.complete(lease_id, completion).await {
                    Ok(CompletionState::Accepted) => Sent::Delivered,
                    Ok(CompletionState::Stale) => Sent::Stale,
                    Ok(CompletionState::Blocked(status)) => {
                        Sent::Refused(format!("runner completion returned {status}"))
                    }
                    Err(error) => Sent::Retry(error),
                },
            }
        })
    }
}

#[derive(Clone)]
pub(crate) struct HttpRunnerTransport {
    pub(crate) client: Client,
    pub(crate) stream_client: Client,
    pub(crate) base_url: String,
    pub(crate) runner_id: Uuid,
    pub(crate) token: String,
}

pub(crate) type RunnerApi = HttpRunnerTransport;

impl HttpRunnerTransport {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    pub(crate) fn runner_url(&self, suffix: &str) -> String {
        self.url(&format!("/api/runner/{}{suffix}", self.runner_id))
    }

    pub(crate) fn lease_url(&self, lease_id: Uuid, suffix: &str) -> String {
        self.url(&format!("/api/runner/leases/{lease_id}{suffix}"))
    }

    pub(crate) fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request.header("Authorization", format!("Runner {}", self.token))
    }

    pub(crate) fn terminal_socket_url(&self, session: Uuid) -> String {
        self.runner_url(&format!("/terminal/{session}/socket"))
            .replacen("http", "ws", 1)
    }

    pub(crate) fn rpc_socket_url(&self) -> String {
        self.runner_url("/rpc").replacen("http", "ws", 1)
    }

    pub(crate) fn runner_token(&self) -> &str {
        &self.token
    }

    async fn claim(&self, kinds: &[&str]) -> Result<Option<RunnerJob>> {
        let response = send_json(
            || self.authorized(self.client.post(self.runner_url("/claim"))),
            &json!({ "kinds": kinds }),
        )
        .await
        .context("runner claim failed")?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        ensure_success(response.status(), "runner claim")?;
        let job: RunnerJob = response.json().await.context("invalid runner job")?;
        if job.runner_id != self.runner_id {
            bail!("claimed job belongs to another runner");
        }
        Ok(Some(job))
    }

    async fn shell_claim(&self) -> Result<Option<ShellJob>> {
        let response = self
            .authorized(self.client.post(self.runner_url("/shell/claim")))
            .send()
            .await
            .context("shell claim failed")?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        if response.status() == StatusCode::NOT_FOUND {
            bail!("shell claims unsupported by this API");
        }
        ensure_success(response.status(), "shell claim")?;
        Ok(Some(response.json().await.context("invalid shell job")?))
    }

    async fn terminal_claim(&self) -> Result<Option<loka_shared::terminal::TerminalJob>> {
        let response = self
            .authorized(self.client.post(self.runner_url("/terminal/claim")))
            .send()
            .await
            .context("terminal claim failed")?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        if response.status() == StatusCode::NOT_FOUND {
            bail!("terminal claims unsupported by this API");
        }
        ensure_success(response.status(), "terminal claim")?;
        Ok(Some(
            response.json().await.context("invalid terminal session")?,
        ))
    }
}

impl RunnerTransport for HttpRunnerTransport {
    fn http_api(&self) -> Option<&HttpRunnerTransport> {
        Some(self)
    }

    fn poll<'a>(&'a self, poll: &'a RunnerPoll) -> BoxFuture<'a, Result<Option<RunnerPolled>>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/poll"))),
                poll,
            )
            .await
            .context("runner poll failed")?;
            if matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ) {
                return Ok(None);
            }
            ensure_success(response.status(), "runner poll")?;
            let polled: RunnerPolled = response.json().await.context("invalid runner poll")?;
            if polled
                .job
                .as_ref()
                .is_some_and(|job| job.runner_id != self.runner_id)
            {
                bail!("claimed job belongs to another runner");
            }
            Ok(Some(polled))
        })
    }

    fn poll_separately<'a>(
        &'a self,
        poll: &'a RunnerPoll,
        claims: &'a mut Claims,
    ) -> BoxFuture<'a, Result<RunnerPolled>> {
        Box::pin(async move {
            let status = match &poll.heartbeat {
                Some(heartbeat) => self.heartbeat_runner(&heartbeat.leases).await?.status,
                None => "online".to_string(),
            };
            let mut polled = RunnerPolled {
                status,
                ..RunnerPolled::default()
            };
            if polled.status == "paused" {
                return Ok(polled);
            }
            let kinds: Vec<&str> = poll.kinds.iter().map(String::as_str).collect();
            let (shell, terminal, job) = tokio::join!(
                async {
                    if poll.shell {
                        Some(self.shell_claim().await)
                    } else {
                        None
                    }
                },
                async {
                    if poll.terminal {
                        Some(self.terminal_claim().await)
                    } else {
                        None
                    }
                },
                async {
                    if kinds.is_empty() {
                        None
                    } else {
                        Some(self.claim(&kinds).await)
                    }
                },
            );
            match shell {
                Some(Ok(shell)) => polled.shell = shell,
                Some(Err(error)) if format!("{error:#}").contains("unsupported by this API") => {
                    info!("Loka API does not support shell commands yet, shell claiming disabled until restart");
                    claims.shell = false;
                }
                Some(Err(error)) => warn!(error = %format!("{error:#}"), "Shell claim failed"),
                None => {}
            }
            match terminal {
                Some(Ok(terminal)) => polled.terminal = terminal,
                Some(Err(error)) if format!("{error:#}").contains("unsupported by this API") => {
                    info!("Loka API does not support terminals yet, terminal claiming disabled until restart");
                    claims.terminal = false;
                }
                Some(Err(error)) => warn!(error = %format!("{error:#}"), "Terminal claim failed"),
                None => {}
            }
            match job {
                Some(Ok(job)) => polled.job = job,
                Some(Err(error)) => {
                    warn!(error = %format!("{error:#}"), "Runner claim failed");
                    polled.retry = true;
                }
                None => {}
            }
            Ok(polled)
        })
    }

    fn heartbeat_runner<'a>(&'a self, leases: &'a [Uuid]) -> BoxFuture<'a, Result<RunnerStatus>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/heartbeat"))),
                &json!({ "capabilities": capabilities(), "leases": leases }),
            )
            .await
            .context("runner heartbeat failed")?;
            ensure_success(response.status(), "runner heartbeat")?;
            Ok(response.json().await?)
        })
    }

    fn listen_for_wakes<'a>(
        &'a self,
        wake: &'a Notify,
        nudge: &'a Notify,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let response = self
                .authorized(self.stream_client.get(self.runner_url("/stream")))
                .send()
                .await
                .context("runner stream failed")?;
            if response.status() == StatusCode::CONFLICT {
                return Err(anyhow!(StreamPaused));
            }
            ensure_success(response.status(), "runner stream")?;
            let mut stream = response.bytes_stream();
            let mut buffered = String::new();
            loop {
                let chunk = match tokio::time::timeout(STREAM_SILENCE, stream.next()).await {
                    Err(_) => bail!("runner stream went silent"),
                    Ok(None) => return Ok(()),
                    Ok(Some(chunk)) => chunk?,
                };
                buffered.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(index) = buffered.find('\n') {
                    let line = buffered[..index].trim_end_matches('\r').to_string();
                    buffered.drain(..=index);
                    if line == "event: wake" {
                        wake.notify_one();
                        nudge.notify_waiters();
                    }
                }
            }
        })
    }

    fn heartbeat_lease<'a>(
        &'a self,
        lease_id: Uuid,
        beat: Option<&'a LeaseBeat>,
    ) -> BoxFuture<'a, Result<Option<LeaseSteers>>> {
        Box::pin(async move {
            let make = || self.authorized(self.client.post(self.lease_url(lease_id, "/heartbeat")));
            let response = match beat {
                Some(beat) => send_json(make, beat).await?,
                None => make().send().await?,
            };
            match response.status() {
                StatusCode::OK if beat.is_some() => {
                    Ok(Some(response.json::<LeaseSteers>().await.unwrap_or_default()))
                }
                StatusCode::NO_CONTENT | StatusCode::OK => Ok(Some(LeaseSteers::default())),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(None),
                status => Err(anyhow!("lease heartbeat returned {status}")),
            }
        })
    }

    fn events<'a>(
        &'a self,
        lease_id: Uuid,
        events: &'a [RunnerEvent],
    ) -> BoxFuture<'a, Result<StatusCode>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.lease_url(lease_id, "/events"))),
                &json!({ "events": events }),
            )
            .await?;
            Ok(response.status())
        })
    }

    fn send_live<'a>(
        &'a self,
        lease_id: Uuid,
        frames: &'a [loka_shared::live_stream::LiveFrame],
    ) -> BoxFuture<'a, Result<StatusCode>> {
        Box::pin(async move {
            let response = tokio::time::timeout(
                Duration::from_secs(4),
                send_json(
                    || self.authorized(self.client.post(self.lease_url(lease_id, "/live"))),
                    &loka_shared::live_stream::RunnerLiveFrames {
                        frames: frames.to_vec(),
                    },
                ),
            )
            .await
            .context("runner live frame timed out")??;
            Ok(response.status())
        })
    }

    fn complete<'a>(
        &'a self,
        lease_id: Uuid,
        completion: &'a RunnerCompletion,
    ) -> BoxFuture<'a, Result<CompletionState>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.lease_url(lease_id, "/complete"))),
                completion,
            )
            .await?;
            match response.status() {
                status if status.is_success() => Ok(CompletionState::Accepted),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => {
                    Ok(CompletionState::Stale)
                }
                StatusCode::FORBIDDEN | StatusCode::BAD_REQUEST => {
                    Ok(CompletionState::Blocked(response.status()))
                }
                status => Err(anyhow!("runner completion returned {status}")),
            }
        })
    }

    fn claim_host_grant<'a>(&'a self, lease_id: Uuid, grant: Uuid) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let response = self
                .authorized(
                    self.client
                        .post(self.lease_url(lease_id, &format!("/host-grants/{grant}/claim"))),
                )
                .send()
                .await?;
            match response.status() {
                StatusCode::OK => Ok(response
                    .json::<Value>()
                    .await?
                    .get("claimed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)),
                StatusCode::CONFLICT | StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED => {
                    Ok(false)
                }
                status => Err(anyhow!("host grant claim returned {status}")),
            }
        })
    }

    fn mcp<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        request: &'a Value,
    ) -> BoxFuture<'a, Result<McpReply>> {
        Box::pin(async move {
            let response = send_json_through_restart(
                || {
                    self.client
                        .post(self.lease_url(lease_id, "/mcp"))
                        .header("Authorization", format!("RunnerMcp {token}"))
                },
                request,
            )
            .await;
            let response = match response {
                Ok(response) if response.status().is_server_error() => {
                    Err(anyhow!("runner MCP returned {}", response.status()))
                }
                other => other,
            };
            let response = match response {
                Ok(response) => response,
                Err(error) => return Ok(McpReply::Offline(error)),
            };
            if response.status() == StatusCode::NO_CONTENT {
                return Ok(McpReply::NoContent);
            }
            if !response.status().is_success() {
                return Ok(McpReply::Rejected(response.status()));
            }
            let body = response.bytes().await?.to_vec();
            Ok(McpReply::Body(body))
        })
    }

    fn upload_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        name: &'a str,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<Uuid, String>> {
        Box::pin(async move {
            let compressed = gzip(bytes).map_err(|e| format!("{name}: {e}"))?;
            let response = self
                .client
                .post(self.lease_url(lease_id, "/media"))
                .query(&[("name", name)])
                .header("Authorization", format!("RunnerMcp {token}"))
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .header(reqwest::header::CONTENT_ENCODING, "gzip")
                .body(compressed)
                .send()
                .await
                .map_err(|_| format!("{name}: could not reach Loka to upload"))?;
            let status = response.status();
            let answer: Value = response.json().await.unwrap_or_default();
            if !status.is_success() {
                let why = answer
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the upload was refused");
                return Err(format!("{name}: {why}"));
            }
            let raw_id = answer
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{name}: the upload gave no id"))?;
            raw_id
                .parse()
                .map_err(|_| format!("{name}: the upload gave an unreadable id"))
        })
    }

    fn rollback_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            self.client
                .post(self.lease_url(lease_id, "/media/rollback"))
                .header("Authorization", format!("RunnerMcp {token}"))
                .json(&json!({ "ids": ids }))
                .send()
                .await
                .is_ok_and(|resp| resp.status().is_success())
        })
    }

    fn fetch_upload<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        upload_id: Uuid,
    ) -> BoxFuture<'a, Result<FetchedUpload, String>> {
        Box::pin(async move {
            let response = self
                .client
                .get(self.lease_url(lease_id, &format!("/uploads/{upload_id}")))
                .header("Authorization", format!("RunnerMcp {token}"))
                .send()
                .await
                .map_err(|_| "could not reach Loka to download that upload".to_string())?;
            let status = response.status();
            let answer: Value = response.json().await.unwrap_or_default();
            if !status.is_success() {
                let why = answer
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the upload could not be read");
                return Err(why.to_string());
            }
            let encoded = answer
                .get("data_base64")
                .and_then(Value::as_str)
                .ok_or_else(|| "the upload had no data".to_string())?;
            let bytes = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                encoded,
            )
            .map_err(|_| "the upload data was unreadable".to_string())?;
            let mime = answer
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = answer
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Ok(FetchedUpload { name, mime, bytes })
        })
    }

    fn closed_tasks<'a>(
        &'a self,
        tasks: &'a [Uuid],
        pressure: bool,
    ) -> BoxFuture<'a, Result<Vec<ClosedTask>>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/workspaces"))),
                &json!({ "tasks": tasks, "pressure": pressure }),
            )
            .await
            .context("runner workspaces request failed")?;
            ensure_success(response.status(), "runner workspaces")?;
            let body = response.json::<ClosedTasks>().await?;
            if !body.entries.is_empty() {
                return Ok(body.entries);
            }
            Ok(body
                .closed
                .into_iter()
                .map(|id| ClosedTask {
                    id,
                    status: "closed".into(),
                    idle_since: None,
                })
                .collect())
        })
    }

    fn quests_by_prefix<'a>(
        &'a self,
        prefixes: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<(String, Uuid)>>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/workspaces"))),
                &json!({ "prefixes": prefixes }),
            )
            .await
            .context("runner quest prefix request failed")?;
            ensure_success(response.status(), "runner quest prefixes")?;
            Ok(response
                .json::<ClosedTasks>()
                .await?
                .quests
                .into_iter()
                .map(|found| (found.prefix, found.id))
                .collect())
        })
    }

    fn closed_sessions<'a>(&'a self, sessions: &'a [Uuid]) -> BoxFuture<'a, Result<Vec<Uuid>>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/workspaces"))),
                &json!({ "sessions": sessions }),
            )
            .await
            .context("runner closed sessions request failed")?;
            ensure_success(response.status(), "runner closed sessions")?;
            Ok(response.json::<ClosedTasks>().await?.closed_sessions)
        })
    }

    fn disk_low<'a>(&'a self, notice: &'a DiskNotice) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/disk"))),
                notice,
            )
            .await
            .context("runner disk notice failed")?;
            ensure_success(response.status(), "runner disk notice")
        })
    }

    fn finish_pr_check<'a>(&'a self, result: &'a RunnerPrCheckResult) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let response = send_json(
                || self.authorized(self.client.post(self.runner_url("/pr-checks"))),
                result,
            )
            .await
            .context("runner PR check failed")?;
            ensure_success(response.status(), "runner PR check")
        })
    }

    fn shell_output<'a>(
        &'a self,
        run_id: Uuid,
        chunk: &'a str,
    ) -> BoxFuture<'a, Result<Option<bool>>> {
        Box::pin(async move {
            let response = send_json(
                || {
                    self.authorized(
                        self.client
                            .post(self.runner_url(&format!("/shell/{run_id}/output"))),
                    )
                },
                &json!({ "chunk": chunk }),
            )
            .await
            .context("shell output failed")?;
            match response.status() {
                status if status.is_success() => Ok(Some(
                    response
                        .json::<Value>()
                        .await?
                        .get("cancel")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )),
                StatusCode::CONFLICT => Ok(None),
                status => Err(anyhow!("shell output returned {status}")),
            }
        })
    }

    fn shell_finish<'a>(
        &'a self,
        run_id: Uuid,
        finish: &'a ShellFinish,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let response = send_json(
                || {
                    self.authorized(
                        self.client
                            .post(self.runner_url(&format!("/shell/{run_id}/finish"))),
                    )
                },
                finish,
            )
            .await
            .context("shell finish failed")?;
            match response.status() {
                status if status.is_success() || status == StatusCode::CONFLICT => Ok(()),
                status => Err(anyhow!("shell finish returned {status}")),
            }
        })
    }
}

pub(crate) struct HttpBridgeApi {
    http: HttpRunnerTransport,
}

impl HttpBridgeApi {
    pub(crate) fn new(http: HttpRunnerTransport) -> Self {
        Self { http }
    }
}

impl loka_agent::t3::bridge::BridgeApi for HttpBridgeApi {
    fn list_bridged_devices(
        &self,
    ) -> BoxFuture<'_, Result<Vec<loka_shared::runners::T3BridgedDevice>>> {
        Box::pin(async move {
            let response = self
                .http
                .authorized(self.http.client.get(self.http.runner_url("/t3/devices")))
                .send()
                .await
                .context("list bridged T3 devices failed")?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(Vec::new());
            }
            ensure_success(response.status(), "list bridged T3 devices")?;
            response.json().await.context("invalid bridged T3 device list")
        })
    }

    fn heartbeat_virtual_device(
        &self,
        device_id: Uuid,
        beat: loka_shared::runners::T3VirtualHeartbeat,
    ) -> BoxFuture<'_, Result<loka_shared::runners::RunnerView>> {
        Box::pin(async move {
            let url = self.http.runner_url(&format!("/t3/{device_id}/heartbeat"));
            let response = send_json(
                || self.http.authorized(self.http.client.post(&url)),
                &beat,
            )
            .await
            .context("T3 virtual heartbeat failed")?;
            ensure_success(response.status(), "T3 virtual heartbeat")?;
            response.json().await.context("invalid T3 virtual heartbeat response")
        })
    }

    fn poll_virtual_device(
        &self,
        device_id: Uuid,
        kinds: Vec<String>,
    ) -> BoxFuture<'_, Result<RunnerPolled>> {
        Box::pin(async move {
            let url = self.http.runner_url(&format!("/t3/{device_id}/poll"));
            let body = loka_shared::runners::T3VirtualPoll { kinds };
            let response = send_json(
                || self.http.authorized(self.http.client.post(&url)),
                &body,
            )
            .await
            .context("T3 virtual poll failed")?;
            ensure_success(response.status(), "T3 virtual poll")?;
            let polled: RunnerPolled = response.json().await.context("invalid T3 virtual poll response")?;
            if polled
                .job
                .as_ref()
                .is_some_and(|job| job.runner_id != device_id)
            {
                bail!("claimed T3 job belongs to another device");
            }
            Ok(polled)
        })
    }

    fn heartbeat_lease(
        &self,
        lease_id: Uuid,
        beat: Option<LeaseBeat>,
    ) -> BoxFuture<'_, Result<Option<LeaseSteers>>> {
        Box::pin(async move {
            RunnerTransport::heartbeat_lease(&self.http, lease_id, beat.as_ref()).await
        })
    }

    fn send_events(&self, lease_id: Uuid, events: Vec<RunnerEvent>) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let status = RunnerTransport::events(&self.http, lease_id, &events).await?;
            match status {
                s if s.is_success() => Ok(true),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(false),
                s => Err(anyhow!("T3 runner events returned {s}")),
            }
        })
    }

    fn send_live(
        &self,
        lease_id: Uuid,
        frames: Vec<loka_shared::live_stream::LiveFrame>,
    ) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let status = RunnerTransport::send_live(&self.http, lease_id, &frames).await?;
            match status {
                s if s.is_success() => Ok(true),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(false),
                s => Err(anyhow!("T3 runner live frames returned {s}")),
            }
        })
    }

    fn complete(
        &self,
        lease_id: Uuid,
        completion: RunnerCompletion,
    ) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            match RunnerTransport::complete(&self.http, lease_id, &completion).await? {
                CompletionState::Accepted => Ok(true),
                CompletionState::Stale | CompletionState::Blocked(_) => Ok(false),
            }
        })
    }

    fn report_runtime_request(
        &self,
        lease_id: Uuid,
        report: loka_shared::runners::T3RuntimeRequestReport,
    ) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let url = self
                .http
                .runner_url(&format!("/leases/{lease_id}/runtime-request"));
            let response = send_json(
                || self.http.authorized(self.http.client.post(&url)),
                &report,
            )
            .await
            .context("T3 runtime request report failed")?;
            match response.status() {
                s if s.is_success() => Ok(true),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(false),
                s => Err(anyhow!("T3 runtime request report returned {s}")),
            }
        })
    }

    fn clear_runtime_requests(
        &self,
        lease_id: Uuid,
        clear: loka_shared::runners::T3RuntimeRequestClear,
    ) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move {
            let url = self
                .http
                .runner_url(&format!("/leases/{lease_id}/runtime-request/clear"));
            let response = send_json(
                || self.http.authorized(self.http.client.post(&url)),
                &clear,
            )
            .await
            .context("T3 runtime request clear failed")?;
            match response.status() {
                s if s.is_success() => Ok(true),
                StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(false),
                s => Err(anyhow!("T3 runtime request clear returned {s}")),
            }
        })
    }
}

pub(crate) struct DirectRunnerTransport {
    store: WorldStore,
    runners: RunnerStore,
    coordinator: RunnerCoordinator,
    bus: Arc<Bus>,
    worker: String,
    mcp_tokens: Mutex<HashMap<Uuid, String>>,
}

impl DirectRunnerTransport {
    pub(crate) fn new(db: Database, store: WorldStore, bus: Arc<Bus>, worker: String) -> Self {
        let runners = RunnerStore::new(store.pool().clone());
        let coordinator = RunnerCoordinator::new(db.clone(), store.clone());
        Self {
            store,
            runners,
            coordinator,
            bus,
            worker,
            mcp_tokens: Mutex::new(HashMap::new()),
        }
    }

    fn check_mcp_token(&self, lease_id: Uuid, token: &str) -> bool {
        self.mcp_tokens
            .lock()
            .unwrap()
            .get(&lease_id)
            .is_some_and(|expected| expected == token)
    }

    async fn active_mcp_lease(&self, lease_id: Uuid, token: &str) -> Result<Option<LeaseContext>> {
        if !self.check_mcp_token(lease_id, token) {
            return Ok(None);
        }
        self.runners.cloud_lease_active(lease_id).await
    }

    async fn mark_steered(&self, agent_id: Uuid, run_id: Uuid, delivered: &[Uuid]) -> Result<()> {
        let mut delivered: Vec<Uuid> = delivered.iter().take(50).copied().collect();
        let mut seen = HashSet::new();
        delivered.retain(|id| seen.insert(*id));
        let marked = self.store.mark_steered_many(&delivered, run_id).await?;
        for followup in delivered.iter().filter(|id| marked.contains(id)) {
            let _ = self
                .store
                .emit(
                    NewEvent::new("run.steered")
                        .agent(agent_id)
                        .payload(json!({ "run_id": run_id, "followup_id": followup })),
                    None,
                )
                .await;
        }
        Ok(())
    }

    async fn claim_one(&self, kinds: &[String]) -> Result<Option<RunnerJob>> {
        if kinds.is_empty() || kinds.iter().any(|kind| kind == "turn") {
            let _ = self.coordinator.prepare_cloud_turn(&self.worker).await?;
        }
        let Some(claimed) = self.runners.claim_cloud_kinds(&self.worker, kinds).await? else {
            return Ok(None);
        };
        let lease_id = claimed.lease_id;
        let run_id = claimed.run_id;
        let mcp_token = loka_shared::runners::random_token()?;
        self.mcp_tokens
            .lock()
            .unwrap()
            .insert(lease_id, mcp_token.clone());
        let built_at = Instant::now();
        match self.coordinator.build_job(claimed, mcp_token).await {
            Ok(job) => {
                let elapsed = built_at.elapsed().as_secs_f64();
                loka_shared::telemetry::observe(
                    "runner_build_job_seconds",
                    &[("kind", job.kind.as_str()), ("cli", job.cli.as_str())],
                    elapsed,
                );
                let _ = self
                    .store
                    .emit(
                        NewEvent::new("run.started")
                            .agent(job.agent_id)
                            .session(job.session_id)
                            .run(job.run_id)
                            .payload(json!({
                                "kind": job.kind,
                                "cli": job.cli,
                                "model": job.model,
                                "task_id": job.task_id,
                            })),
                        None,
                    )
                    .await;
                Ok(Some(job))
            }
            Err(error) => {
                self.mcp_tokens.lock().unwrap().remove(&lease_id);
                let message = loka_shared::cli_errors::chain(&error);
                if let Err(fail_err) = self.runners.fail_cloud_claim(lease_id, &message).await {
                    warn!(%fail_err, %run_id, "Could not fail cloud run after build_job error");
                }
                if let Err(handle_err) = self.coordinator.handle_expired(&[run_id]).await {
                    warn!(%handle_err, %run_id, "Could not settle failed cloud claim");
                }
                Err(error)
            }
        }
    }
}

impl RunnerTransport for DirectRunnerTransport {
    fn poll<'a>(&'a self, poll: &'a RunnerPoll) -> BoxFuture<'a, Result<Option<RunnerPolled>>> {
        Box::pin(async move {
            if let Some(heartbeat) = &poll.heartbeat {
                if !heartbeat.leases.is_empty() {
                    let _ = self
                        .runners
                        .heartbeat_cloud_leases(&heartbeat.leases)
                        .await?;
                }
            }
            let mut polled = RunnerPolled {
                status: "online".to_string(),
                ..RunnerPolled::default()
            };
            if !poll.kinds.is_empty() {
                match self.claim_one(&poll.kinds).await {
                    Ok(job) => polled.job = job,
                    Err(error) => {
                        warn!(error = %format!("{error:#}"), "Cloud runner claim failed");
                        polled.retry = true;
                    }
                }
            }
            Ok(Some(polled))
        })
    }

    fn poll_separately<'a>(
        &'a self,
        poll: &'a RunnerPoll,
        _claims: &'a mut Claims,
    ) -> BoxFuture<'a, Result<RunnerPolled>> {
        Box::pin(async move {
            Ok(self.poll(poll).await?.unwrap_or_else(|| RunnerPolled {
                status: "online".to_string(),
                ..RunnerPolled::default()
            }))
        })
    }

    fn heartbeat_runner<'a>(&'a self, leases: &'a [Uuid]) -> BoxFuture<'a, Result<RunnerStatus>> {
        Box::pin(async move {
            if !leases.is_empty() {
                let _ = self.runners.heartbeat_cloud_leases(leases).await?;
            }
            Ok(RunnerStatus {
                status: "online".to_string(),
            })
        })
    }

    fn listen_for_wakes<'a>(
        &'a self,
        wake: &'a Notify,
        nudge: &'a Notify,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            loop {
                let inbox = self.bus.inbox.notified();
                let runs = self.bus.runs.notified();
                tokio::pin!(inbox);
                tokio::pin!(runs);
                inbox.as_mut().enable();
                runs.as_mut().enable();
                let settle = match self.store.inbox_settle_secs(None, true).await {
                    Ok(Some(secs)) => Some(Duration::from_secs_f64((secs + 0.25).max(0.1))),
                    _ => None,
                };
                match settle {
                    Some(wait) => {
                        tokio::select! {
                            _ = &mut inbox => {}
                            _ = &mut runs => {}
                            _ = tokio::time::sleep(wait) => {}
                        }
                    }
                    None => {
                        tokio::select! {
                            _ = &mut inbox => {}
                            _ = &mut runs => {}
                        }
                    }
                }
                wake.notify_one();
                nudge.notify_waiters();
            }
        })
    }

    fn heartbeat_lease<'a>(
        &'a self,
        lease_id: Uuid,
        beat: Option<&'a LeaseBeat>,
    ) -> BoxFuture<'a, Result<Option<LeaseSteers>>> {
        Box::pin(async move {
            let encoded_checkpoint = match beat.and_then(|beat| beat.checkpoint.as_ref()) {
                Some(cp) => {
                    if !cp.valid() {
                        bail!("runner heartbeat checkpoint is invalid");
                    }
                    let cp = if cp.partial_output.is_some() {
                        let Some(active) = self.runners.cloud_lease_active(lease_id).await? else {
                            return Ok(None);
                        };
                        let environment = self.store.secrets_for_agent(active.agent_id).await?;
                        let redactor = loka_shared::redaction::Redactor::new(environment.values());
                        cp.redacted(&redactor)
                    } else {
                        cp.clone()
                    };
                    Some(cp.encode()?)
                }
                None => None,
            };
            let Some(renewed) = self
                .runners
                .heartbeat_cloud_lease_with_checkpoint(lease_id, encoded_checkpoint.as_deref())
                .await?
            else {
                return Ok(None);
            };
            let Some(beat) = beat else {
                return Ok(Some(LeaseSteers::default()));
            };
            let lease = &renewed.lease;
            let timeout_secs = matches!(lease.kind.as_str(), "task" | "followup" | "review")
                .then(|| renewed.timeout_secs.max(1) as u64);
            let steerable = match lease.kind.as_str() {
                "task" | "followup" => renewed.session_role.as_deref() == Some("task"),
                "direct" => renewed.session_role.as_deref() == Some("direct"),
                _ => false,
            };
            let steering = async {
                if !beat.steer {
                    return Ok::<_, anyhow::Error>(Vec::new());
                }
                self.mark_steered(lease.agent_id, lease.run_id, &beat.delivered)
                    .await?;
                if steerable {
                    self.store.pending_steers(lease.session_id).await
                } else {
                    Ok(Vec::new())
                }
            };
            let keys = self.store.key_version(lease.agent_id);
            let apps = async {
                if matches!(lease.kind.as_str(), "task" | "followup") {
                    self.store.apps_allowed_for_run(lease.run_id).await.map(Some)
                } else {
                    Ok(None)
                }
            };
            let work_run = matches!(
                lease.kind.as_str(),
                "task" | "followup" | "direct" | "quick" | "review"
            );
            let grants = async {
                if !work_run {
                    return Ok::<_, anyhow::Error>(None);
                }
                Ok(match self.store.host_grants_for_run(lease.run_id).await {
                    Ok(grants) => grants.map(|grants| grants.commands),
                    Err(error) => {
                        warn!(%error, "Could not load host grants for a cloud lease heartbeat");
                        None
                    }
                })
            };
            let repo = async {
                if !matches!(lease.kind.as_str(), "task" | "followup" | "review") {
                    return Ok::<_, anyhow::Error>((None, None));
                }
                Ok(match self.store.task_repo_for_run(lease.run_id).await {
                    Ok(Some((repo, base_branch))) => (Some(repo), base_branch),
                    Ok(None) => (None, None),
                    Err(error) => {
                        warn!(%error, "Could not load task repository for a cloud lease heartbeat");
                        (None, None)
                    }
                })
            };
            let command_rules = async {
                if !work_run {
                    return Ok::<_, anyhow::Error>(None);
                }
                Ok(match self.store.command_policy_for_agent(lease.agent_id).await {
                    Ok(policy) => Some(policy),
                    Err(error) => {
                        warn!(%error, "Could not load command rules for a cloud lease heartbeat");
                        None
                    }
                })
            };
            let persistent_deadline_at = async {
                if !matches!(lease.kind.as_str(), "task" | "followup") {
                    return Ok::<_, anyhow::Error>(None);
                }
                Ok(match self.store.task_persistent_deadline_for_run(lease.run_id).await {
                    Ok(deadline) => deadline,
                    Err(error) => {
                        warn!(%error, "Could not load persistent deadline for a cloud lease heartbeat");
                        None
                    }
                })
            };
            let (steers, keys, apps, host_grants, (repo, base_branch), command_rules, persistent_deadline_at) =
                tokio::try_join!(steering, keys, apps, grants, repo, command_rules, persistent_deadline_at)?;
            Ok(Some(LeaseSteers {
                steers,
                timeout_secs,
                keys: Some(keys),
                apps,
                host_grants,
                repo,
                base_branch,
                command_rules,
                persistent_deadline_at,
            }))
        })
    }

    fn events<'a>(
        &'a self,
        lease_id: Uuid,
        events: &'a [RunnerEvent],
    ) -> BoxFuture<'a, Result<StatusCode>> {
        Box::pin(async move {
            if events.len() > 100 {
                return Ok(StatusCode::BAD_REQUEST);
            }
            let Some(lease) = self.runners.cloud_lease_active(lease_id).await? else {
                return Ok(StatusCode::CONFLICT);
            };
            self.coordinator
                .ingest_events(&lease, events.to_vec())
                .await?;
            Ok(StatusCode::NO_CONTENT)
        })
    }

    fn send_live<'a>(
        &'a self,
        lease_id: Uuid,
        frames: &'a [loka_shared::live_stream::LiveFrame],
    ) -> BoxFuture<'a, Result<StatusCode>> {
        Box::pin(async move {
            if frames.len() > loka_shared::live_stream::MAX_BATCH_FRAMES
                || frames
                    .iter()
                    .any(|frame| frame.delta.len() > loka_shared::live_stream::MAX_FRAME_BYTES)
            {
                return Ok(StatusCode::BAD_REQUEST);
            }
            let Some(lease) = self.runners.cloud_lease_active(lease_id).await? else {
                return Ok(StatusCode::CONFLICT);
            };
            self.coordinator
                .broadcast_live(&lease, frames.to_vec())
                .await?;
            Ok(StatusCode::NO_CONTENT)
        })
    }

    fn complete<'a>(
        &'a self,
        lease_id: Uuid,
        completion: &'a RunnerCompletion,
    ) -> BoxFuture<'a, Result<CompletionState>> {
        Box::pin(async move {
            if !loka_shared::runners::plausible_cost(completion.cost_usd)
                || !completion.usage.plausible()
                || completion
                    .pr_url
                    .as_deref()
                    .is_some_and(|url| !loka_shared::runners::plausible_pr_url(url))
                || completion
                    .session_id
                    .as_deref()
                    .is_some_and(|session_id| session_id.len() > 512)
                || completion
                    .transcript_span
                    .as_ref()
                    .is_some_and(|span| !span.valid())
            {
                return Ok(CompletionState::Blocked(StatusCode::BAD_REQUEST));
            }
            let Some(lease) = self.runners.cloud_lease_active(lease_id).await? else {
                self.mcp_tokens.lock().unwrap().remove(&lease_id);
                if let Err(error) = self
                    .coordinator
                    .keep_late_spend_cloud(lease_id, completion)
                    .await
                {
                    warn!(error = %format!("{error:#}"), %lease_id, "Could not keep the spend of a cloud completion that arrived after its run was closed");
                    return Err(error);
                }
                return Ok(CompletionState::Stale);
            };
            self.mark_steered(lease.agent_id, lease.run_id, &completion.steered)
                .await?;
            let redacted = self
                .coordinator
                .redact_completion(&lease, completion)
                .await?;
            let hold = if matches!(lease.kind.as_str(), "task" | "followup" | "review") {
                match self.store.get_session(lease.session_id).await {
                    Ok(Some(session)) => match self.store.hold_folder(&session).await {
                        Ok(hold) => hold,
                        Err(error) => {
                            warn!(run = %lease.run_id, %error, "Could not hold quest folder during cloud completion");
                            None
                        }
                    },
                    Ok(None) => None,
                    Err(error) => {
                        warn!(run = %lease.run_id, %error, "Could not load session for folder hold during cloud completion");
                        None
                    }
                }
            } else {
                None
            };
            let settled = self.coordinator.complete(&lease, &redacted).await;
            if let Some(hold) = hold {
                if let Err(error) = hold.release().await {
                    warn!(run = %lease.run_id, %error, "Could not release quest folder after cloud completion");
                }
            }
            settled?;
            self.mcp_tokens.lock().unwrap().remove(&lease_id);
            if let Err(error) = self.runners.apply_pending_move(lease.agent_id).await {
                warn!(%error, agent_id = %lease.agent_id, "Failed to apply pending device move after cloud completion");
            }
            self.bus.runs.notify_waiters();
            self.bus.inbox.notify_waiters();
            Ok(CompletionState::Accepted)
        })
    }

    fn claim_host_grant<'a>(&'a self, lease_id: Uuid, grant: Uuid) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let Some(renewed) = self
                .runners
                .heartbeat_cloud_lease_with_checkpoint(lease_id, None)
                .await?
            else {
                return Ok(false);
            };
            self.store
                .claim_host_grant(renewed.lease.run_id, grant)
                .await
        })
    }

    fn mcp<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        request: &'a Value,
    ) -> BoxFuture<'a, Result<McpReply>> {
        Box::pin(async move {
            let Some(lease) = self.active_mcp_lease(lease_id, token).await? else {
                return Ok(McpReply::Rejected(StatusCode::UNAUTHORIZED));
            };
            match self.coordinator.mcp(&lease, request).await {
                Ok(Some(response)) => Ok(McpReply::Body(serde_json::to_vec(&response)?)),
                Ok(None) => Ok(McpReply::NoContent),
                Err(error) => Ok(McpReply::Offline(error)),
            }
        })
    }

    fn upload_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        name: &'a str,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<Uuid, String>> {
        Box::pin(async move {
            let lease = self
                .active_mcp_lease(lease_id, token)
                .await
                .map_err(|e| format!("{name}: {e}"))?
                .filter(|lease| matches!(lease.kind.as_str(), "task" | "followup" | "turn" | "direct" | "quick"))
                .ok_or_else(|| format!("{name}: MCP lease is invalid"))?;
            let agent = self
                .store
                .get_agent(lease.agent_id)
                .await
                .map_err(|e| format!("{name}: {e}"))?
                .filter(|agent| agent.owner_user_id == lease.owner_user_id)
                .ok_or_else(|| format!("{name}: The agent is gone"))?;
            self.store
                .store_agent_media(&agent, name, bytes)
                .await
                .map(|up| up.id)
                .map_err(|e| format!("{name}: {e}"))
        })
    }

    fn rollback_media<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let Ok(Some(lease)) = self.active_mcp_lease(lease_id, token).await else {
                return false;
            };
            if !matches!(lease.kind.as_str(), "task" | "followup" | "turn" | "direct" | "quick") {
                return false;
            }
            let Ok(Some(agent)) = self.store.get_agent(lease.agent_id).await else {
                return false;
            };
            if agent.owner_user_id != lease.owner_user_id {
                return false;
            }
            self.store
                .rollback_agent_media(&agent, ids)
                .await
                .is_ok()
        })
    }

    fn fetch_upload<'a>(
        &'a self,
        lease_id: Uuid,
        token: &'a str,
        upload_id: Uuid,
    ) -> BoxFuture<'a, Result<FetchedUpload, String>> {
        Box::pin(async move {
            let lease = self
                .active_mcp_lease(lease_id, token)
                .await
                .map_err(|e| e.to_string())?
                .filter(|lease| matches!(lease.kind.as_str(), "task" | "followup"))
                .ok_or_else(|| "MCP lease is invalid".to_string())?;
            let agent = self
                .store
                .get_agent(lease.agent_id)
                .await
                .map_err(|e| e.to_string())?
                .filter(|agent| agent.owner_user_id == lease.owner_user_id)
                .ok_or_else(|| "The agent is gone".to_string())?;
            let owner = lease
                .owner_user_id
                .ok_or_else(|| "No owner is set for this agent".to_string())?;
            let viewer = loka_shared::access::Viewer {
                user: owner,
                org: agent.org_id,
                role: loka_shared::access::Role::Write,
                org_role: None,
                instance_admin: false,
            };
            let (mime, bytes) = self
                .store
                .upload_for_viewer(upload_id, &viewer)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "No upload with that id is visible to your owner".to_string())?;
            if bytes.len() > loka_shared::media::MAX_VIDEO {
                return Err("The upload is larger than 25 MB".to_string());
            }
            let name = self
                .store
                .upload_name(upload_id)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            Ok(FetchedUpload { name, mime, bytes })
        })
    }

    fn closed_tasks<'a>(
        &'a self,
        tasks: &'a [Uuid],
        pressure: bool,
    ) -> BoxFuture<'a, Result<Vec<ClosedTask>>> {
        Box::pin(async move { self.runners.cloud_closed_tasks(tasks, pressure).await })
    }

    fn quests_by_prefix<'a>(
        &'a self,
        prefixes: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<(String, Uuid)>>> {
        Box::pin(async move { self.runners.cloud_quests_by_prefix(prefixes).await })
    }

    fn closed_sessions<'a>(&'a self, sessions: &'a [Uuid]) -> BoxFuture<'a, Result<Vec<Uuid>>> {
        Box::pin(async move { self.runners.cloud_closed_sessions(sessions).await })
    }

    fn disk_low<'a>(&'a self, notice: &'a DiskNotice) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let _ = self.runners.set_cloud_disk_wait(notice.still_low).await?;
            Ok(())
        })
    }

    fn finish_pr_check<'a>(&'a self, result: &'a RunnerPrCheckResult) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if matches!(result.state.as_str(), "merged" | "closed") {
                let merged = result.state == "merged";
                let observed = result.observed_at.unwrap_or_else(chrono::Utc::now);
                let _ = self
                    .store
                    .settle_pr_observed(result.task_id, &result.pr_url, merged, observed)
                    .await?;
            }
            Ok(())
        })
    }

    fn shell_output<'a>(
        &'a self,
        _run_id: Uuid,
        _chunk: &'a str,
    ) -> BoxFuture<'a, Result<Option<bool>>> {
        Box::pin(async { Ok(None) })
    }

    fn shell_finish<'a>(
        &'a self,
        _run_id: Uuid,
        _finish: &'a ShellFinish,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}
