use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use loka_shared::runners::{
    LeaseBeat, LeaseSteers, RunCheckpoint, RunnerCompletion, RunnerEvent, RunnerHeartbeat, RunnerJob, RunnerPoll,
    RunnerPrCheck, RunnerPrCheckResult, RunnerPublish, RunnerUsage, RunnerWorkspace,
    RUNNER_INTERRUPTED_ERROR, RUNNER_LEASE_SECONDS,
};
use loka_shared::context::SentContext;
use loka_shared::git_names::{validate_git_ref, validate_repo};
use loka_shared::platform::ipc::{IpcListener, IpcStream};
use loka_shared::shell::{ShellFinish, ShellJob, OUTPUT_CAP};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, Notify, Semaphore};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::cli::{self, CliOptions, JobUid, Redactor, StreamEvent};
use crate::runner_transport::{Claims, McpReply, RunnerTransport};
pub(crate) use crate::runner_transport::{HttpRunnerTransport, RunnerApi};
use crate::world::warm::{self, Pool};

mod build_cache;
mod control;
mod github_feed;
mod health;
mod media;
pub(crate) mod outbox;
mod rpc;
pub(crate) mod storage;
mod vault_refs;
mod workspaces;
use outbox::{EventSink, Outbox};
use storage::RunnerStorage;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const GATE_LEASE_WAIT: Duration = Duration::from_secs(10);
const BROWSER_CLOSE_LIMIT: Duration = Duration::from_secs(30);
const UPDATE_DRAIN: Duration = Duration::from_secs(20);
const IDLE_WAIT: Duration = Duration::from_secs(45);
pub(crate) const STREAM_SILENCE: Duration = Duration::from_secs(45);
const WORKSPACE_CLEANUP_INTERVAL: Duration = Duration::from_secs(600);
const FATAL_DRAIN: Duration = Duration::from_secs(30);
const GIT_HEAD_TIMEOUT: Duration = Duration::from_secs(2);
const TRANSCRIPT_GONE: &str = "[memory handoff] The saved transcript of your earlier work in this session was cleaned up, so this is a fresh start. Rebuild what you need from the quest folder (git status, git log, git diff, any open PR) and the message below, then continue.";
const FOLDERS_FILE: &str = "folders.json";
const SHELL_CANCEL_CHECK: Duration = Duration::from_secs(2);
const CHAT_KINDS: [&str; 7] = ["turn", "aside", "direct", "quick", "action", "script", "check"];
const WORK_KINDS: [&str; 3] = ["task", "followup", "review"];
const PUBLISH_KINDS: [&str; 1] = ["publish"];
const DISK_GATED_KINDS: [&str; 4] = ["task", "followup", "review", "publish"];
const PUBLISH_SLOTS: usize = 2;
const MCP_SOCKET: &str = "leases/mcp.sock";

static ACTIVE_MCP_SOCKET: Mutex<Option<PathBuf>> = Mutex::new(None);

pub(crate) fn active_mcp_socket_path() -> Option<PathBuf> {
    ACTIVE_MCP_SOCKET.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn active_mcp_socket(root: &Path) -> Result<PathBuf> {
    if let Some(path) = active_mcp_socket_path() {
        return Ok(path);
    }
    Ok(cli::socket_path(&root.join(MCP_SOCKET))?)
}

fn active_browser_socket(root: &Path) -> std::io::Result<PathBuf> {
    if let Some((path, _)) = BROWSER_SOCKET_STATE.lock().unwrap_or_else(|e| e.into_inner()).path.as_ref() {
        return Ok(path.clone());
    }
    crate::browser::socket_for(root)
}

struct WorkerSocketCleanup(Vec<PathBuf>);

impl Drop for WorkerSocketCleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
            if let Some(parent) = path.parent() {
                if parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("w-")) {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
    }
}
type SpawnedPids = Arc<Mutex<Vec<cli::ProcessRoot>>>;

type ActiveProgress = Arc<Mutex<BTreeMap<Uuid, Arc<Mutex<RunProgress>>>>>;

struct RunProgress {
    workspace_key: String,
    workspace_dir: Option<PathBuf>,
    is_git_repo: bool,
    cli_session_id: Option<String>,
    last_tool_seq: u64,
    git_head: Option<String>,
    committed_output: String,
    delta_output: String,
    redactor: Redactor,
    pids: SpawnedPids,
    shutting_down: Arc<AtomicBool>,
    wind_down_reason: Option<String>,
}

impl RunProgress {
    fn new(
        workspace_key: String,
        cli_session_id: Option<String>,
        redactor: Redactor,
        pids: SpawnedPids,
    ) -> Self {
        Self {
            workspace_key,
            workspace_dir: None,
            is_git_repo: false,
            cli_session_id,
            last_tool_seq: 0,
            git_head: None,
            committed_output: String::new(),
            delta_output: String::new(),
            redactor,
            pids,
            shutting_down: Arc::new(AtomicBool::new(false)),
            wind_down_reason: None,
        }
    }

    fn with_shutdown(mut self, shutting_down: Arc<AtomicBool>) -> Self {
        self.shutting_down = shutting_down;
        self
    }

    fn mark_wind_down(&mut self, reason: String) {
        self.wind_down_reason = Some(reason);
    }

    fn wind_down_reason(&self) -> Option<String> {
        self.wind_down_reason.clone()
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    fn set_workspace(&mut self, dir: PathBuf) {
        self.is_git_repo = dir.join(".git").exists();
        self.workspace_dir = Some(dir);
    }

    fn set_redactor(&mut self, redactor: Redactor) {
        self.redactor = redactor;
        self.committed_output = self.redactor.redact(&self.committed_output);
        self.delta_output = self.redactor.redact(&self.delta_output);
    }

    fn set_session_id(&mut self, session_id: String) {
        if !session_id.is_empty() {
            self.cli_session_id = Some(session_id);
        }
    }

    fn on_tool_use(&mut self) {
        self.last_tool_seq = self.last_tool_seq.saturating_add(1);
    }

    fn push_assistant_text(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.delta_output.clear();
        if !self.committed_output.is_empty() {
            self.committed_output.push('\n');
        }
        self.committed_output.push_str(text);
        let redacted = self.redactor.redact(&self.committed_output);
        self.committed_output = RunCheckpoint::clip_partial_output(&redacted).unwrap_or_default();
    }

    fn push_text_delta(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.delta_output.push_str(text);
        let redacted = self.redactor.redact(&self.delta_output);
        self.delta_output = RunCheckpoint::clip_partial_output(&redacted).unwrap_or_default();
    }

    fn set_git_head(&mut self, head: Option<String>) {
        if let Some(head) = head.filter(|h| !h.is_empty() && h.len() <= 128 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
            self.git_head = Some(head);
        }
    }

    fn git_dir(&self) -> Option<PathBuf> {
        self.is_git_repo.then(|| self.workspace_dir.clone()).flatten()
    }

    fn pids(&self) -> SpawnedPids {
        self.pids.clone()
    }

    fn partial_output(&self) -> Option<String> {
        let combined = match (self.committed_output.is_empty(), self.delta_output.is_empty()) {
            (true, true) => return None,
            (false, true) => self.committed_output.clone(),
            (true, false) => self.delta_output.clone(),
            (false, false) => format!("{}\n{}", self.committed_output, self.delta_output),
        };
        let redacted = self.redactor.redact(&combined);
        RunCheckpoint::clip_partial_output(&redacted)
    }

    fn snapshot(&self, interrupted: bool) -> RunCheckpoint {
        RunCheckpoint {
            cli_session_id: self.cli_session_id.clone(),
            workspace_key: self.workspace_key.clone(),
            last_tool_seq: self.last_tool_seq,
            git_head: self.git_head.clone(),
            partial_output: self.partial_output(),
            interrupted,
        }
    }
}

async fn refresh_git_head(progress: &Mutex<RunProgress>, timeout: Duration) {
    let dir = progress.lock().unwrap_or_else(|e| e.into_inner()).git_dir();
    let Some(dir) = dir else {
        return;
    };
    if let Ok(Ok(head)) = tokio::time::timeout(timeout, git_output(&dir, &["rev-parse", "HEAD"])).await {
        let trimmed = head.trim().to_string();
        progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_git_head(Some(trimmed));
    }
}

fn panic_message(error: tokio::task::JoinError) -> String {
    if error.is_cancelled() {
        return "runner job task was cancelled".to_string();
    }
    match error.try_into_panic() {
        Ok(payload) => {
            if let Some(msg) = payload.downcast_ref::<&str>() {
                format!("runner job panicked: {msg}")
            } else if let Some(msg) = payload.downcast_ref::<String>() {
                format!("runner job panicked: {msg}")
            } else {
                "runner job panicked".to_string()
            }
        }
        Err(other) => format!("runner job task failed: {other}"),
    }
}

struct McpLease {
    token: String,
    pids: SpawnedPids,
    roots: media::MediaRoots,
    delivery: crate::world::tool_catalog::Delivery,
}

fn live_pids(pids: &Mutex<Vec<cli::ProcessRoot>>) -> Vec<cli::ProcessRoot> {
    pids.lock().unwrap().iter().filter(|root| root.id.can_be_stopped()).cloned().collect()
}

static MCP_LEASES: Mutex<BTreeMap<Uuid, McpLease>> = Mutex::new(BTreeMap::new());

struct OpenMcpLease(Uuid);

impl OpenMcpLease {
    fn new(job: &RunnerJob, pids: SpawnedPids, roots: media::MediaRoots, delivery: crate::world::tool_catalog::Delivery) -> Self {
        MCP_LEASES.lock().unwrap().insert(job.lease_id, McpLease { token: job.mcp_token.clone(), pids, roots, delivery });
        Self(job.lease_id)
    }
}

impl Drop for OpenMcpLease {
    fn drop(&mut self) {
        MCP_LEASES.lock().unwrap().remove(&self.0);
        media::drop_lease_cache(self.0);
    }
}

struct BrowserRun {
    grant: crate::browser::Grant,
    pids: SpawnedPids,
}

static BROWSER_RUNS: Mutex<BTreeMap<Uuid, BrowserRun>> = Mutex::new(BTreeMap::new());

struct OpenBrowserRun(Uuid);

impl OpenBrowserRun {
    fn new(lease_id: Uuid, grant: crate::browser::Grant, pids: SpawnedPids) -> Self {
        BROWSER_RUNS.lock().unwrap().insert(lease_id, BrowserRun { grant, pids });
        Self(lease_id)
    }
}

impl Drop for OpenBrowserRun {
    fn drop(&mut self) {
        BROWSER_RUNS.lock().unwrap().remove(&self.0);
    }
}
struct ScreenRun {
    agent_id: Uuid,
    pids: SpawnedPids,
}

static SCREEN_RUNS: Mutex<BTreeMap<Uuid, ScreenRun>> = Mutex::new(BTreeMap::new());

struct OpenScreenRun(Uuid);

impl OpenScreenRun {
    fn new(lease_id: Uuid, agent_id: Uuid, pids: SpawnedPids) -> Self {
        SCREEN_RUNS.lock().unwrap().insert(lease_id, ScreenRun { agent_id, pids });
        Self(lease_id)
    }
}

impl Drop for OpenScreenRun {
    fn drop(&mut self) {
        SCREEN_RUNS.lock().unwrap().remove(&self.0);
    }
}

const HOST_KINDS: &[&str] = &["task", "followup", "direct", "quick", "review"];

fn owner_outputs_dir() -> Option<PathBuf> {
    let home = loka_shared::platform::home_dir().filter(|h| !h.is_empty()).map(PathBuf::from)?;
    Some(home.join("Loka").join("outputs"))
}

fn outputs_dir(job: &RunnerJob) -> Option<PathBuf> {
    let root = owner_outputs_dir()?;
    let handle = job.agent_handle.as_deref().filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).map(str::to_string).unwrap_or_else(|| job.agent_id.simple().to_string());
    Some(root.join(handle))
}

fn extra_media_roots(job: &RunnerJob, workspace: &Path, storage_enabled: bool) -> Vec<PathBuf> {
    let mut extra = Vec::new();
    if let Some(temp) = cli::private_temp_dir(workspace) {
        extra.push(temp);
    }
    if !storage_enabled {
        let outputs = if job.kind == "turn" {
            owner_outputs_dir()
        } else {
            outputs_dir(job)
        };
        if let Some(dir) = outputs {
            extra.push(dir);
        }
    }
    extra
}

fn expand_home(path: &str) -> Option<PathBuf> {
    match path.strip_prefix("~/") {
        Some(rest) => loka_shared::platform::home_dir().filter(|h| !h.is_empty()).map(|home| PathBuf::from(home).join(rest)),
        None => Some(PathBuf::from(path)).filter(|p| p.is_absolute()),
    }
}

struct HostWiring {
    pids: crate::host_exec::Pids,
    check: crate::github_gate::LeaseCheck,
    claim: crate::host_exec::Claim,
    refresh: crate::host_exec::Refresh,
    keys: BTreeMap<String, String>,
}

async fn host_access(
    job: &RunnerJob,
    workspace: &Path,
    own_device: bool,
    environment: &mut BTreeMap<String, String>,
    wiring: HostWiring,
) -> (Option<crate::host_exec::OpenRun>, Vec<String>) {
    let HostWiring { pids, check, claim, refresh, keys } = wiring;
    if !own_device || job.lean || cli::JobUid::current().is_some() || !HOST_KINDS.contains(&job.kind.as_str()) {
        return (None, Vec::new());
    }
    let mut notes = Vec::new();
    let mut writable: Vec<PathBuf> = Vec::new();
    if let Some(outputs) = outputs_dir(job) {
        match tokio::fs::create_dir_all(&outputs).await {
            Ok(()) => {
                notes.push(format!("{OUTPUTS_NOTE} Your folder: {}", outputs.display()));
                environment.insert(cli::OUTPUTS_ENV.into(), outputs.display().to_string());
                writable.push(outputs);
            }
            Err(error) => warn!(error = %error, path = %outputs.display(), "Could not make the agent's outputs folder"),
        }
    }
    for path in job.host_grants.paths.iter().filter_map(|path| expand_home(path)) {
        if path.starts_with(loka_shared::platform::home_dir().map(PathBuf::from).unwrap_or_default()) {
            let _ = tokio::fs::create_dir_all(&path).await;
        }
        if path.is_dir() {
            writable.push(path);
        }
    }
    if !writable.is_empty() {
        let list: Vec<String> = writable.iter().map(|p| p.display().to_string()).collect();
        environment.insert(cli::WRITABLE_ENV.into(), serde_json::to_string(&list).unwrap_or_default());
        let granted: Vec<String> = job.host_grants.paths.clone();
        if !granted.is_empty() {
            notes.push(format!("You may also write to these folders your owner allowed: {}.", granted.join(", ")));
        }
    }
    let brokered = cli::registry()
        .for_cli(&job.cli)
        .is_some_and(|adapter| adapter.capabilities().supports_host_exec_broker)
        && crate::claude::sandbox::mode() != crate::claude::sandbox::Mode::Off
        && crate::cmd_hub::get().is_some();
    if !brokered {
        return (None, notes);
    }
    environment.insert(crate::cmd_hub::HOST_EXEC_ENV.into(), "1".into());
    let can_ask_to_run = matches!(job.kind.as_str(), "task" | "followup");
    notes.push(if can_ask_to_run {
        crate::cmd_hub::HOST_NOTE.to_string()
    } else {
        crate::cmd_hub::HEADLESS_HOST_NOTE.to_string()
    });
    let mut roots = vec![workspace.to_path_buf()];
    roots.extend(cli::own_temp_dirs(workspace));
    roots.extend(cli::extra_writable(environment));
    let setup = crate::host_exec::Setup {
        grants: job.host_grants.commands.clone(),
        roots,
        keys,
        temp: cli::private_temp_dir(workspace),
        pids,
        check: Some(check),
        claim: Some(claim),
        can_ask_to_run,
    };
    (Some(crate::host_exec::OpenRun::new(job.lease_id, setup).with_refresh(refresh)), notes)
}

const OUTPUTS_NOTE: &str = "Quest folders are deleted some days after a quest closes. Save anything your owner should keep (results, exports, generated files, logs worth reading later) in your outputs folder, one subfolder per quest, and list those paths in your report outputs.";

fn github_brokered(job: &RunnerJob, room_answer: bool, own_device: bool, environment: &BTreeMap<String, String>) -> Option<[(String, String); 2]> {
    brokers_github(job, room_answer, own_device, environment).then(crate::github_gate::environment).flatten()
}

fn cli_brokers_github(cli: &str, approval: cli::Approval) -> bool {
    cli::registry()
        .for_cli(cli)
        .is_some_and(|adapter| adapter.brokers_github(approval))
}

fn brokers_github(job: &RunnerJob, room_answer: bool, own_device: bool, environment: &BTreeMap<String, String>) -> bool {
    cfg!(target_os = "macos")
        && own_device
        && !room_answer
        && !job.lean
        && cli_brokers_github(&job.cli, cli::Approval::parse(job.approval.as_deref()))
        && crate::claude::sandbox::mode() != crate::claude::sandbox::Mode::Off
        && !environment.contains_key("GH_TOKEN")
        && !environment.contains_key("GITHUB_TOKEN")
}

fn browser_grant(job: &RunnerJob, offered: bool) -> Option<crate::browser::Grant> {
    (offered && crate::browser::wanted(&job.kind)).then(|| crate::browser::Grant::for_run(job.agent_id, job.session_id, job.run_id, job.previous_run_id, &job.kind, job.task_id))
}

fn spawned_by(pids: &Mutex<Vec<cli::ProcessRoot>>, pid: u32) -> bool {
    pids.lock().unwrap().iter().any(|root| root.id.pid == pid && root.id.still_matches())
}

fn by_ancestry<T>(pid: u32, mut find: impl FnMut(u32) -> Option<T>) -> Option<T> {
    let mut current = pid;
    for _ in 0..64 {
        if let Some(found) = find(current) {
            return Some(found);
        }
        current = cli::parent_pid(current).filter(|parent| *parent > 1)?;
    }
    None
}

fn browser_grant_for_process(pid: u32) -> Option<crate::browser::Grant> {
    let runs = BROWSER_RUNS.lock().unwrap();
    by_ancestry(pid, |current| runs.values().find(|run| spawned_by(&run.pids, current)).map(|run| run.grant))
}

fn screen_grant_for_process(pid: u32) -> Option<Uuid> {
    let runs = SCREEN_RUNS.lock().unwrap();
    by_ancestry(pid, |current| runs.values().find(|run| spawned_by(&run.pids, current)).map(|run| run.agent_id))
}

#[derive(Debug)]
pub(crate) struct StreamPaused;

impl std::fmt::Display for StreamPaused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("runner is paused")
    }
}

impl std::error::Error for StreamPaused {}

#[derive(Default)]
struct Stages {
    prepare_ms: Option<u128>,
    run_ms: Option<u128>,
    checkpoint_ms: Option<u128>,
}
pub(crate) struct ExecutionOutcome {
    pub(crate) result: crate::cli::CliResult,
    pub(crate) pr_url: Option<String>,
    pub(crate) pr_number: Option<i64>,
    pub(crate) publish_pr_state: Option<String>,
    pub(crate) checked_pr_url: Option<String>,
    pub(crate) publish_pr_checked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) work_summary: Option<String>,
    pub(crate) context_sent: Option<SentContext>,
    pub(crate) published_head: Option<String>,
    pub(crate) verify_result: Option<loka_shared::runners::VerifyResult>,
}


static PLAIN_BODIES: AtomicBool = AtomicBool::new(false);

static UPDATE_PAUSE: AtomicBool = AtomicBool::new(false);

fn update_notify() -> &'static Notify {
    static NOTIFY: std::sync::OnceLock<Notify> = std::sync::OnceLock::new();
    NOTIFY.get_or_init(Notify::new)
}

fn pausing_for_update() -> bool {
    UPDATE_PAUSE.load(Ordering::Acquire)
}

async fn update_requested() {
    let notified = update_notify().notified();
    if pausing_for_update() {
        return;
    }
    notified.await
}

#[cfg(unix)]
fn pause_for_update() {
    UPDATE_PAUSE.store(true, Ordering::Release);
    update_notify().notify_waiters();
}

pub(crate) fn gzip(raw: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(raw)?;
    Ok(encoder.finish()?)
}

pub(crate) async fn send_json<T: serde::Serialize + ?Sized>(make: impl Fn() -> reqwest::RequestBuilder, body: &T) -> Result<reqwest::Response> {
    let raw = serde_json::to_vec(body)?;
    let plain = |raw: Vec<u8>| make().header(reqwest::header::CONTENT_TYPE, "application/json").body(raw);
    if PLAIN_BODIES.load(Ordering::Relaxed) {
        return Ok(plain(raw).send().await?);
    }
    let response = make()
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::CONTENT_ENCODING, "gzip")
        .body(gzip(&raw)?)
        .send()
        .await?;
    if !matches!(response.status(), StatusCode::BAD_REQUEST | StatusCode::UNSUPPORTED_MEDIA_TYPE) {
        return Ok(response);
    }
    let retry = plain(raw).send().await?;
    if retry.status().is_success() {
        PLAIN_BODIES.store(true, Ordering::Relaxed);
        warn!("Loka API does not accept gzip request bodies, sending plain JSON");
    }
    Ok(retry)
}

const API_RESTART_GRACE: Duration = Duration::from_secs(60);

fn refused(error: &anyhow::Error) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|error| error.is_connect())
}

pub(crate) async fn send_json_through_restart<T: serde::Serialize + ?Sized>(make: impl Fn() -> reqwest::RequestBuilder, body: &T) -> Result<reqwest::Response> {
    let started = Instant::now();
    let mut delay = Duration::from_millis(500);
    loop {
        match send_json(&make, body).await {
            Err(error) if refused(&error) && started.elapsed() < API_RESTART_GRACE => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            outcome => return outcome,
        }
    }
}


fn job_metrics(kind: &str, cli: &str, outcome: &str, claim_ms: u128, stages: &Stages, execute_ms: u128, complete_ms: u128) {
    use loka_shared::telemetry;
    telemetry::count("runner_jobs_total", &[("kind", kind), ("cli", cli), ("outcome", outcome)], 1.0);
    let seconds = |ms: u128| ms as f64 / 1000.0;
    let timed = [
        ("claim", Some(claim_ms)),
        ("prepare", stages.prepare_ms),
        ("run", stages.run_ms),
        ("checkpoint", stages.checkpoint_ms),
        ("execute", Some(execute_ms)),
        ("complete", Some(complete_ms)),
    ];
    for (stage, ms) in timed {
        if let Some(ms) = ms {
            telemetry::observe("runner_job_stage_seconds", &[("kind", kind), ("cli", cli), ("stage", stage)], seconds(ms));
        }
    }
}

pub async fn run() -> Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel::<()>(2);
    let stop_tx_control = stop_tx.clone();
    let shutting_down = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    let sigusr2_drain = {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut update = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())?;
        let drain = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2())?;
        let update_stop = stop_tx.clone();
        tokio::spawn(async move {
            sigterm.recv().await;
            let _ = stop_tx.send(()).await;
        });
        tokio::spawn(async move {
            update.recv().await;
            info!("Pausing running jobs so Loka can restart for an update");
            pause_for_update();
            let _ = update_stop.send(()).await;
        });
        drain
    };
    #[cfg(not(unix))]
    let _stop_signals_task = {
        let mut signals = loka_shared::platform::StopSignals::listen()?;
        let signal_shutdown = shutting_down.clone();
        AbortOnDrop(tokio::spawn(async move {
            let signal = signals.recv().await;
            signal_shutdown.store(true, Ordering::Release);
            info!(signal, "Runner was asked to stop");
            let _ = stop_tx.send(()).await;
            loop {
                let repeat = signals.recv().await;
                info!(signal = repeat, "Runner is already stopping; ignoring repeated stop signal");
            }
        }))
    };
    let base_url = required_env("WORLD_RUNNER_URL")?
        .trim_end_matches('/')
        .to_string();
    let runner_id = required_env("WORLD_RUNNER_ID")?
        .parse()
        .context("invalid WORLD_RUNNER_ID")?;
    let token = required_env("WORLD_RUNNER_TOKEN")?;
    let root = PathBuf::from(required_env("WORLD_RUNNER_ROOT")?);
    if std::env::var_os("WORLD_RUNNER_JOB_UID").is_some() && cli::job_user().is_none() {
        bail!("WORLD_RUNNER_JOB_UID and WORLD_RUNNER_JOB_GID must be numeric ids");
    }
    if cli::job_user().is_some() {
        JobUid::fill(cli::job_uids().context("WORLD_RUNNER_JOB_UIDS must be the number of job uids")?);
        protect_user_settings()?;
    }
    prepare_root(&root).await?;
    if cfg!(target_os = "macos") {
        cli::load_device_private_paths()?;
        crate::omp::load_local_auth(&root)?;
    }
    let control_dir = control::control_dir(&root)?;
    if !control::other_live_workers(&control_dir, std::process::id()) {
        close_leftover_browser_tabs(&root).await;
    }
    spawn_browser_keep_alive(root.clone());
    let storage = RunnerStorage::from_env(&root, runner_id).await?;
    for name in [
        "WORLD_RUNNER_TOKEN",
        "WORLD_RUNNER_STORAGE_ENDPOINT",
        "WORLD_RUNNER_STORAGE_REGION",
        "WORLD_RUNNER_STORAGE_BUCKET",
        "WORLD_RUNNER_STORAGE_ACCESS_KEY_ID",
        "WORLD_RUNNER_STORAGE_SECRET_ACCESS_KEY",
        "DATABASE_URL",
        "REDIS_URL",
        "AUTH_SECRET",
        "NEXTAUTH_SECRET",
        "GH_TOKEN",
        "GITHUB_TOKEN",
    ] {
        std::env::remove_var(name);
    }
    let ready = Arc::new(AtomicBool::new(false));
    let budget = crate::resources::Budget::detect();
    let running: Arc<Mutex<BTreeMap<Uuid, String>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let health = health::start_from_env(health::RunnerState {
        ready: ready.clone(),
        running: running.clone(),
        slots: budget.chat_slots + budget.work_slots,
    })
    .await?;
    if let Some(storage) = &storage {
        storage.restore().await?;
    }
    ready.store(true, Ordering::Release);
    health::spawn_self_ping()?;
    crate::model_catalog::spawn_refresh();
    crate::tools_check::spawn_refresh();
    crate::git::workspace::ensure_loka_key();
    let api: Arc<dyn RunnerTransport> = Arc::new(HttpRunnerTransport {
        client: Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(70))
            .build()?,
        stream_client: Client::builder().connect_timeout(Duration::from_secs(10)).build()?,
        base_url,
        runner_id,
        token,
    });
    let outbox = Outbox::open(&root, Arc::new(api.clone()))?;
    let _ = tokio::fs::remove_file(root.join("busy")).await;
    let worker_version = std::env::var(control::VERSION_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| env!("WORLD_BUILD").to_string());
    let config_hash = std::env::var(control::CONFIG_HASH_ENV).unwrap_or_default();
    let control_handle = Arc::new(control::ControlHandle::new(
        worker_version,
        config_hash,
        running.clone(),
        outbox.clone(),
        stop_tx_control,
    ));
    #[cfg(unix)]
    {
        let mut sigusr2 = sigusr2_drain;
        let drain_handle = control_handle.clone();
        tokio::spawn(async move {
            if sigusr2.recv().await.is_some() {
                info!("Runner received SIGUSR2, draining active leases until idle");
                drain_handle.request_drain();
            }
        });
    }
    let mut git_bash = tokio::task::spawn_blocking(loka_shared::platform::GitBashHold::start).await?;
    if let Some(warning) = git_bash.take_warning() {
        warn!("{warning}");
    }
    let _control_guard = control::start_in_dir(control_dir.clone(), control_handle.clone())?;
    let pid = std::process::id();
    let mut worker_sockets = Vec::new();
    let mcp_socket = listen_for_mcp_at(api.clone(), cli::socket_path(&root.join(format!("leases/mcp-{pid}.sock")))?).await?;
    worker_sockets.push(mcp_socket);
    match crate::browser::socket_for_worker(&root, pid) {
        Ok(browser_sock) => match listen_for_browser_at(&root, browser_sock.clone()) {
            Ok(()) => worker_sockets.push(browser_sock),
            Err(error) => warn!(error = %format!("{error:#}"), "The agent browser is off on this runner, its socket could not open"),
        },
        Err(error) => warn!(error = %format!("{error:#}"), "The agent browser is off on this runner, its socket path failed"),
    }
    if crate::mcp_hub::enabled() {
        let hub_sock = cli::socket_path(&root.join(format!("leases/mcp-hub-{pid}.sock")))?;
        crate::mcp_hub::start(hub_sock.clone()).await?;
        worker_sockets.push(hub_sock);
    }
    if crate::key_proxy::enabled() {
        crate::key_proxy::start().await?;
    }
    if crate::cmd_hub::enabled() {
        let cmd_sock = root.join("cmd-hub").join(format!("hub-{pid}.sock"));
        let hub = crate::cmd_hub::start(cmd_sock, root.join("cmd-hub")).await?;
        worker_sockets.push(hub.socket().to_path_buf());
    }
    if cfg!(target_os = "macos") {
        if let Err(error) = crate::github_gate::start(&root).await {
            warn!(error = %format!("{error:#}"), "GitHub for quests on this Mac is off, its gate could not open");
        }
    }
    let _socket_cleanup = WorkerSocketCleanup(worker_sockets);

    info!(runner_id = %runner_id, pid, root = %root.display(), "Local runner starting");
    watch_disk(root.clone());
    let runner = runner_loop(api, root, storage.map(Arc::new), budget, running, outbox, stop_rx, control_handle, control_dir, git_bash, shutting_down);
    if let Some(health) = health {
        tokio::select! {
            result = runner => result,
            result = health => result.context("health server stopped")?,
        }
    } else {
        runner.await
    }
}

pub(crate) async fn run_direct(
    transport: Arc<dyn RunnerTransport>,
    root: PathBuf,
    budget: crate::resources::Budget,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
) -> Result<()> {
    prepare_root(&root).await?;
    if cfg!(target_os = "macos") {
        cli::load_device_private_paths()?;
        crate::omp::load_local_auth(&root)?;
    }
    let control_dir = control::control_dir(&root)?;
    let running: Arc<Mutex<BTreeMap<Uuid, String>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let outbox = Outbox::open(&root, Arc::new(transport.clone()))?;
    let (stop_tx, stop_rx) = mpsc::channel::<()>(2);
    let stop_tx_control = stop_tx.clone();
    let watch_shutdown = shutdown.clone();
    tokio::spawn(async move {
        while !watch_shutdown.load(Ordering::SeqCst) {
            shutdown_notify.notified().await;
        }
        let _ = stop_tx.send(()).await;
    });
    let control_handle = Arc::new(control::ControlHandle::new(
        env!("WORLD_BUILD").to_string(),
        String::new(),
        running.clone(),
        outbox.clone(),
        stop_tx_control,
    ));
    let pid = std::process::id();
    let mut worker_sockets = Vec::new();
    let mcp_socket = listen_for_mcp_at(
        transport.clone(),
        cli::socket_path(&root.join(format!("leases/mcp-{pid}.sock")))?,
    )
    .await?;
    worker_sockets.push(mcp_socket);
    match crate::browser::socket_for_worker(&root, pid) {
        Ok(browser_sock) => match listen_for_browser_at(&root, browser_sock.clone()) {
            Ok(()) => worker_sockets.push(browser_sock),
            Err(error) => warn!(error = %format!("{error:#}"), "The agent browser is off on this worker, its socket could not open"),
        },
        Err(error) => warn!(error = %format!("{error:#}"), "The agent browser is off on this worker, its socket path failed"),
    }
    if crate::mcp_hub::enabled() {
        let hub_sock = cli::socket_path(&root.join(format!("leases/mcp-hub-{pid}.sock")))?;
        crate::mcp_hub::start(hub_sock.clone()).await?;
        worker_sockets.push(hub_sock);
    }
    if crate::key_proxy::enabled() {
        crate::key_proxy::start().await?;
    }
    if crate::cmd_hub::enabled() {
        let cmd_sock = root.join("cmd-hub").join(format!("hub-{pid}.sock"));
        let hub = crate::cmd_hub::start(cmd_sock, root.join("cmd-hub")).await?;
        worker_sockets.push(hub.socket().to_path_buf());
    }
    if cfg!(target_os = "macos") {
        if let Err(error) = crate::github_gate::start(&root).await {
            warn!(error = %format!("{error:#}"), "GitHub for quests on this Mac is off, its gate could not open");
        }
    }
    let _socket_cleanup = WorkerSocketCleanup(worker_sockets);
    crate::model_catalog::spawn_refresh();
    crate::tools_check::spawn_refresh();
    crate::git::workspace::ensure_loka_key();
    let mut git_bash = tokio::task::spawn_blocking(loka_shared::platform::GitBashHold::start).await?;
    if let Some(warning) = git_bash.take_warning() {
        warn!("{warning}");
    }
    info!(pid, root = %root.display(), "Unified cloud runner starting");
    watch_disk(root.clone());
    runner_loop(transport, root, None, budget, running, outbox, stop_rx, control_handle, control_dir, git_bash, shutdown).await
}

async fn wake_stream(api: Arc<dyn RunnerTransport>, wake: Arc<Notify>, nudge: Arc<Notify>) {
    let mut outage = Outage::new("wake stream");
    loop {
        let connected = Instant::now();
        match api.listen_for_wakes(&wake, &nudge).await {
            Err(error) if error.is::<StreamPaused>() => tokio::time::sleep(Duration::from_secs(15)).await,
            Ok(()) => {
                outage.recovered();
                reconnect_delay().await;
            }
            Err(error) if connected.elapsed() >= HEALTHY_STREAM => {
                outage.recovered();
                tracing::debug!(%error, "Runner wake stream dropped, reconnecting");
                reconnect_delay().await;
            }
            Err(error) => tokio::time::sleep(outage.failed(&error)).await,
        }
    }
}

fn claimable_kinds(chat_open: bool, work_open: bool, publish_open: bool) -> Vec<String> {
    let mut kinds = Vec::new();
    if chat_open {
        kinds.extend(
            CHAT_KINDS
                .into_iter()
                .filter(|kind| {
                    (*kind != loka_shared::script_schedules::KIND || loka_shared::platform::SUPPORTS_SCRIPT_SCHEDULES)
                        && (*kind != loka_shared::conditional_schedules::CHECK_RUN_KIND
                            || loka_shared::platform::SUPPORTS_CONDITIONAL_SCHEDULES)
                })
                .map(String::from),
        );
    }
    if publish_open {
        kinds.extend(PUBLISH_KINDS.map(String::from));
    }
    if work_open {
        kinds.extend(WORK_KINDS.map(String::from));
    }
    kinds
}

use loka_shared::run_recording::{disk_space, LOW_DISK_BYTES};

fn watch_disk(root: PathBuf) {
    tokio::spawn(async move {
        let mut warned: Option<Instant> = None;
        loop {
            if let Some((free, total)) = disk_space(&root) {
                loka_shared::telemetry::gauge("runner_disk_free_bytes", &[], free);
                loka_shared::telemetry::gauge("runner_disk_total_bytes", &[], total);
                let low = free < LOW_DISK_BYTES || (total > 0.0 && free / total < 0.05);
                if low && warned.is_none_or(|at| at.elapsed() >= Duration::from_secs(3600)) {
                    warned = Some(Instant::now());
                    warn!(free_gb = (free / 1e9 * 10.0).round() / 10.0, total_gb = (total / 1e9).round(), root = %root.display(), "Runner disk is almost full, jobs may fail to write");
                } else if !low {
                    warned = None;
                }
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    });
}

const HEALTHY_STREAM: Duration = Duration::from_secs(60);
const OUTBOX_FLUSH: Duration = Duration::from_secs(15);
const OUTAGE_REMINDER: Duration = Duration::from_secs(300);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);

struct Outage {
    call: &'static str,
    failures: u32,
    since: Option<Instant>,
    reminded: Option<Instant>,
}

impl Outage {
    fn new(call: &'static str) -> Self {
        Outage { call, failures: 0, since: None, reminded: None }
    }

    fn failed(&mut self, error: &anyhow::Error) -> Duration {
        self.failures += 1;
        let since = *self.since.get_or_insert_with(Instant::now);
        if self.reminded.is_none_or(|at| at.elapsed() >= OUTAGE_REMINDER) {
            self.reminded = Some(Instant::now());
            warn!(call = self.call, error = %format!("{error:#}"), failures = self.failures, down_secs = since.elapsed().as_secs(), "Runner cannot reach Loka, retrying");
        }
        let backoff = Duration::from_secs(2).saturating_mul(1 << self.failures.saturating_sub(1).min(5)).min(MAX_RETRY_DELAY);
        let jitter = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_millis() as u64 % 1_000;
        backoff + Duration::from_millis(jitter)
    }

    fn recovered(&mut self) {
        if let Some(since) = self.since.take() {
            info!(call = self.call, failures = self.failures, down_secs = since.elapsed().as_secs(), "Runner reached Loka again");
        }
        self.failures = 0;
        self.reminded = None;
    }
}

async fn run_pr_check(check: &RunnerPrCheck) -> Result<Option<&'static str>> {
    let repo = validate_repo(&check.repo)?;
    let tracked = loka_shared::git_names::TrackedPr::parse(&check.pr_url)
        .filter(|tracked| tracked.repo().eq_ignore_ascii_case(repo))
        .filter(|tracked| i64::from(tracked.number()) == check.pr_number);
    let Some(tracked) = tracked else {
        bail!("PR check does not match its repository")
    };
    let view = pr_check_view(tracked.repo(), i64::from(tracked.number())).await?;
    let returned = view
        .get("url")
        .and_then(Value::as_str)
        .and_then(loka_shared::git_names::TrackedPr::parse);
    if !returned.is_some_and(|returned| returned.same_identity(tracked))
        || view.get("number").and_then(Value::as_i64) != Some(i64::from(tracked.number()))
    {
        bail!("PR check returned a different pull request")
    }
    Ok(match view.get("state").and_then(Value::as_str) {
        Some("MERGED") => Some("merged"),
        Some("CLOSED") => Some("closed"),
        _ => None,
    })
}

fn tracked_publish_pr(
    publish: &RunnerPublish,
) -> Result<Option<loka_shared::git_names::TrackedPr<'_>>> {
    let Some(url) = publish.pr_url.as_deref() else {
        return Ok(None);
    };
    let tracked = loka_shared::git_names::TrackedPr::parse(url)
        .ok_or_else(|| anyhow!("recorded pull request is invalid"))?;
    if publish
        .pr_number
        .is_some_and(|number| number != i64::from(tracked.number()))
    {
        bail!("recorded pull request number does not match its URL")
    }
    Ok(Some(tracked))
}

async fn pr_check_view(repo: &str, pr_number: i64) -> Result<Value> {
    let number = pr_number.to_string();
    let mut command = tokio::process::Command::new("gh");
    command
        .args(["pr", "view", &number, "--repo", repo, "--json", "state,url,number"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .kill_on_drop(true);
    let output = tokio::time::timeout(
        Duration::from_secs(60),
        command.output(),
    )
    .await
    .map_err(|_| anyhow!("gh timed out"))?
    .context("could not run gh")?;
    if !output.status.success() {
        bail!("gh pr view failed: {}", loka_shared::cli_errors::error_text(String::from_utf8_lossy(&output.stderr).trim()))
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}
struct GitBashWatcher {
    hold: Option<loka_shared::platform::GitBashHold>,
    cancel: Arc<AtomicBool>,
    restarting: Option<tokio::task::JoinHandle<loka_shared::platform::GitBashHold>>,
}

impl GitBashWatcher {
    fn new(hold: loka_shared::platform::GitBashHold) -> Self {
        let cancel = hold.cancel_flag();
        Self { hold: Some(hold), cancel, restarting: None }
    }

    async fn collect_finished(&mut self) {
        if self.restarting.as_ref().is_some_and(tokio::task::JoinHandle::is_finished) {
            if let Some(handle) = self.restarting.take() {
                match handle.await {
                    Ok(mut hold) => {
                        if let Some(warning) = hold.take_warning() {
                            warn!("{warning}");
                        }
                        self.hold = Some(hold);
                    }
                    Err(error) => warn!(error = %error, "Runner Git Bash restart task failed"),
                }
            }
        }
    }

    fn ensure_running_in_background(&mut self) {
        if self.restarting.is_some() {
            return;
        }
        let Some(mut hold) = self.hold.take() else {
            return;
        };
        if hold.check_running() {
            self.hold = Some(hold);
            return;
        }
        if let Some(warning) = hold.take_warning() {
            warn!("{warning}");
        }
        self.restarting = Some(tokio::task::spawn_blocking(move || {
            hold.restart_once();
            hold
        }));
    }
}

impl Drop for GitBashWatcher {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
async fn runner_loop(
    api: Arc<dyn RunnerTransport>,
    root: PathBuf,
    storage: Option<Arc<RunnerStorage>>,
    budget: crate::resources::Budget,
    running: Arc<Mutex<BTreeMap<Uuid, String>>>,
    outbox: Outbox,
    stop_rx: mpsc::Receiver<()>,
    control: Arc<control::ControlHandle>,
    control_dir: PathBuf,
    git_bash: loka_shared::platform::GitBashHold,
    shutting_down: Arc<AtomicBool>,
) -> Result<()> {
    runner_loop_with_heartbeat(
        api,
        root,
        storage,
        budget,
        running,
        outbox,
        stop_rx,
        control,
        control_dir,
        git_bash,
        shutting_down,
        HEARTBEAT_INTERVAL,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn runner_loop_with_heartbeat(
    api: Arc<dyn RunnerTransport>,
    root: PathBuf,
    storage: Option<Arc<RunnerStorage>>,
    budget: crate::resources::Budget,
    running: Arc<Mutex<BTreeMap<Uuid, String>>>,
    outbox: Outbox,
    mut stop_rx: mpsc::Receiver<()>,
    control: Arc<control::ControlHandle>,
    control_dir: PathBuf,
    git_bash: loka_shared::platform::GitBashHold,
    shutting_down: Arc<AtomicBool>,
    heartbeat_interval: Duration,
) -> Result<()> {
    let mut git_bash = GitBashWatcher::new(git_bash);
    let chat = Arc::new(Semaphore::new(budget.chat_slots));
    let work = Arc::new(Semaphore::new(budget.work_slots));
    let publishes = Arc::new(Semaphore::new(PUBLISH_SLOTS));
    let shells = Arc::new(Semaphore::new(2));
    let terminals = Arc::new(Semaphore::new(loka_shared::terminal::max_per_device().max(1) as usize));
    let views = Arc::new(Semaphore::new(loka_shared::terminal::max_views_per_device().max(1) as usize));
    let pr_checks = Arc::new(Semaphore::new(1));
    let has_http = api.http_api().is_some();
    let mut claims = Claims { poll: true, shell: has_http, terminal: has_http };
    let warm = Pool::new(budget.warm_sessions);
    tokio::spawn(warm.clone().reap_loop());
    let freed = Arc::new(Notify::new());
    let wake = Arc::new(Notify::new());
    let nudge = Arc::new(Notify::new());
    let listener = tokio::spawn(wake_stream(api.clone(), wake.clone(), nudge.clone()));
    let _listener = AbortOnDrop(listener);
    let _rpc_listener = api.http_api().cloned().map(|http| AbortOnDrop(rpc::spawn(http)));
    let github_switch = github_feed::Switch::new();
    if let Some(http) = api.http_api().cloned() {
        github_feed::spawn(http, root.clone(), github_switch.clone());
    }
    let active_progress: ActiveProgress = Arc::new(Mutex::new(BTreeMap::new()));
    let mut cleaned_at = Instant::now();
    let sweeping = Arc::new(AtomicBool::new(false));
    let rescan = Arc::new(Notify::new());
    workspaces::spawn_usage(root.clone(), rescan.clone());
    let mut clean_requested = false;
    let mut caches_requested = false;
    let mut beat_at: Option<Instant> = None;
    let mut reported_low = false;
    let mut reported_shells = None;
    let mut poll_outage = Outage::new("poll");
    loop {
        if stop_rx.try_recv().is_ok() {
            return stop_after_sigterm(api.as_ref(), &root, &warm, &running, &active_progress, &outbox, &freed, &control_dir, &shutting_down).await;
        }
        if control.is_draining() {
            drop(_listener);
            drop(_rpc_listener);
            return drain_until_idle(api.as_ref(), &root, &warm, &running, &active_progress, &outbox, &freed, &mut stop_rx, &control_dir, &shutting_down).await;
        }
        let cleanup_due = cleaned_at.elapsed() >= WORKSPACE_CLEANUP_INTERVAL
            || (cleaned_at.elapsed() >= workspaces::LOW_DISK_RECHECK && workspaces::low_disk(&root));
        if (clean_requested || caches_requested || cleanup_due)
            && sweeping.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
        {
            cleaned_at = Instant::now();
            let modes = workspaces::modes_for(&root, clean_requested, caches_requested);
            clean_requested = false;
            caches_requested = false;
            let (api, root, rescan, sweeping) = (api.clone(), root.clone(), rescan.clone(), sweeping.clone());
            tokio::spawn(async move {
                struct ResetOnDrop(Arc<AtomicBool>);
                impl Drop for ResetOnDrop {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _guard = ResetOnDrop(sweeping);
                for mode in modes {
                    if let Err(error) = workspaces::sweep(&api, &root, mode, &rescan).await {
                        warn!(error = %format!("{error:#}"), "Failed to remove closed task workspaces");
                    }
                }
            });
        }
        git_bash.collect_finished().await;
        let shells_on = crate::terminal::shells_allowed(&root);
        let disk_low = !loka_shared::run_recording::has_room(&root);
        let beat = beat_at.is_none_or(|at| at.elapsed() >= heartbeat_interval) || disk_low != reported_low || reported_shells != Some(shells_on);
        if beat && beat_at.is_some() {
            git_bash.ensure_running_in_background();
        }
        let mut slots = SlotReservations::reserve(
            &chat,
            &work,
            &publishes,
            &shells,
            &terminals,
            &views,
            &pr_checks,
            SlotDemand {
                uids: JobUid::free(),
                disk_low,
                beat,
                shell_claims: claims.shell,
                terminal_claims: claims.terminal,
                shells_on,
            },
        );
        let poll = RunnerPoll {
            heartbeat: beat.then(|| RunnerHeartbeat {
                capabilities: with_shells(capabilities(), shells_on),
                leases: held_leases(&running, &outbox),
                disk_low,
            }),
            kinds: slots.kinds(),
            shell: slots.shell.is_some(),
            terminal: slots.terminal.is_some(),
            views: slots.view.is_some(),
            pr_checks: slots.pr_check.is_some(),
        };
        if poll_outage.failures > 0 && !outbox.finishing().is_empty() {
            outbox.flush(OUTBOX_FLUSH).await;
        }
        let polled_at = Instant::now();
        let polled = if claims.poll {
            match api.poll(&poll).await {
                Ok(Some(polled)) => Ok(polled),
                Ok(None) => {
                    info!("Loka API has no combined runner poll yet, claiming with separate requests until restart");
                    claims.poll = false;
                    api.poll_separately(&poll, &mut claims).await
                }
                Err(error) => Err(error),
            }
        } else {
            api.poll_separately(&poll, &mut claims).await
        };
        let claim_ms = polled_at.elapsed().as_millis();
        let polled = match polled {
            Ok(polled) if polled.status == "paused" => {
                beat_at = None;
                tokio::time::sleep(Duration::from_secs(15)).await;
                continue;
            }
            Ok(polled) => {
                poll_outage.recovered();
                if beat {
                    beat_at = Some(Instant::now());
                    reported_low = disk_low;
                    reported_shells = Some(shells_on);
                }
                if let Some(on) = polled.github_feed {
                    github_switch.set(on);
                }
                if let Some(on) = polled.screen {
                    crate::screen::set_allowed(&root, on);
                }
                if let Some(on) = polled.apps {
                    crate::apps::set_allowed(on);
                }
                clean_requested |= polled.clean_workspaces == Some(true);
                caches_requested |= polled.clean_caches == Some(true);
                polled
            }
            Err(error) => {
                beat_at = None;
                tokio::time::sleep(poll_outage.failed(&error)).await;
                continue;
            }
        };
        if let Some(check) = polled.pr_check.clone() {
            if let Some(permit) = slots.pr_check.take().or_else(|| pr_checks.clone().try_acquire_owned().ok()) {
                let api = api.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    match run_pr_check(&check).await {
                        Ok(Some(state)) => {
                            let result = RunnerPrCheckResult {
                                task_id: check.task_id,
                                repo: check.repo.clone(),
                                pr_url: check.pr_url.clone(),
                                pr_number: check.pr_number,
                                state: state.to_string(),
                                observed_at: check.observed_at,
                            };
                            if let Err(error) = api.finish_pr_check(&result).await {
                                warn!(task = %check.task_id, error = %format!("{error:#}"), "Could not report PR check");
                            }
                        }
                        Ok(None) => {}
                        Err(error) => warn!(task = %check.task_id, error = %format!("{error:#}"), "Could not check PR"),
                    }
                });
            }
        }
        let claimed = polled.job.is_some() || polled.shell.is_some() || polled.terminal.is_some();

        if let Some(job) = polled.shell {
            let permit = match slots.shell.take() {
                Some(permit) => permit,
                None => shells.clone().acquire_owned().await?,
            };
            let (api, root) = (api.clone(), root.clone());
            tokio::spawn(async move {
                let _permit = permit;
                let uid = JobUid::take().await.context("job uid setup failed");
                let finished = match uid {
                    Ok(uid) => JobUid::scope(uid, execute_shell(api.as_ref(), &root, job)).await,
                    Err(error) => api.shell_finish(job.id, &failed_shell(loka_shared::cli_errors::chain(&error))).await,
                };
                if let Err(error) = finished {
                    warn!(error = %format!("{error:#}"), "Shell command job failed");
                }
            });
        }

        if let Some(job) = polled.terminal {
            let permit = match if job.kind == loka_shared::terminal::BROWSER { slots.view.take() } else { slots.terminal.take() } {
                Some(permit) => permit,
                None => {
                    let lane = if job.kind == loka_shared::terminal::BROWSER { &views } else { &terminals };
                    lane.clone().acquire_owned().await?
                }
            };
            if let Some(http) = api.http_api().cloned() {
                let root = root.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let uid = JobUid::take().await.context("job uid setup failed");
                    let finished = match uid {
                        Ok(uid) => JobUid::scope(uid, crate::terminal::run_session(&http, &root, job)).await,
                        Err(error) => Err(error),
                    };
                    if let Err(error) = finished {
                        warn!(error = %format!("{error:#}"), "Terminal session failed");
                    }
                });
            }
        }

        if let Some(job) = polled.job {
            let permit = slots.take_job_permit(&job.kind, &chat, &work, &publishes).await?;
            let lane = outbox.lane(job.lease_id);
            let (api, root, storage, warm, freed, running, active_progress, nudge) = (
                api.clone(),
                root.clone(),
                storage.clone(),
                warm.clone(),
                freed.clone(),
                running.clone(),
                active_progress.clone(),
                nudge.clone(),
            );
            let lease_id = job.lease_id;
            let (job_kind, job_cli) = (job.kind.clone(), job.cli.clone());
            let workspace_key = job.workspace.key.clone();
            let initial_session_id = select_session_id(
                None,
                job.cli_session_id.as_deref(),
                job.resume,
                job.fork || job.rewind_to.is_some(),
            );
            let pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
            let progress = Arc::new(Mutex::new(
                RunProgress::new(
                    workspace_key.clone(),
                    initial_session_id,
                    Redactor::new(redaction_values(&job)),
                    pids.clone(),
                )
                .with_shutdown(shutting_down.clone()),
            ));
            let span = tracing::info_span!("job", run = %job.run_id, agent = %job.agent_id, kind = %job.kind, lease = %lease_id);
            running.lock().unwrap_or_else(|e| e.into_inner()).insert(lease_id, workspace_key.clone());
            active_progress
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(lease_id, progress.clone());
            tokio::spawn(tracing::Instrument::instrument(async move {
                struct JobCleanup {
                    lease_id: Uuid,
                    job_kind: String,
                    running: Arc<Mutex<BTreeMap<Uuid, String>>>,
                    active_progress: ActiveProgress,
                    freed: Arc<Notify>,
                    _permit: tokio::sync::OwnedSemaphorePermit,
                }
                impl Drop for JobCleanup {
                    fn drop(&mut self) {
                        loka_shared::telemetry::add("runner_jobs_running", &[("kind", &self.job_kind)], -1.0);
                        self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.lease_id);
                        self.active_progress.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.lease_id);
                        self.freed.notify_one();
                        self.freed.notify_waiters();
                    }
                }
                loka_shared::telemetry::add("runner_jobs_running", &[("kind", &job_kind)], 1.0);
                let _cleanup = JobCleanup {
                    lease_id,
                    job_kind: job_kind.clone(),
                    running,
                    active_progress,
                    freed,
                    _permit: permit,
                };
                let stages = Arc::new(Mutex::new(Stages::default()));
                let started = Instant::now();
                let work_stages = stages.clone();
                let work_progress = progress.clone();
                let work_workspace_key = workspace_key.clone();
                let work_sink = lane.sink();
                let (outcome, execute_ms, complete_ms) = supervise_job(
                    lease_id,
                    workspace_key,
                    progress,
                    lane,
                    started,
                    async move {
                        let keeper = LeaseKeeper::start(
                            api.clone(),
                            root.clone(),
                            LeaseKeeperConfig {
                                lease_id: job.lease_id,
                                job_kind: job.kind.clone(),
                                ruled_cli: (!job.lean && runs_an_agent(&job.kind)).then(|| job.cli.clone()),
                                keys_version: job.keys_version.clone(),
                                timeout_secs: job.timeout_secs,
                                interval: HEARTBEAT_INTERVAL,
                                outage_limit: None,
                                immediate_first_beat: claim_ms >= 5_000,
                                pids,
                                progress: work_progress.clone(),
                                persistent_mode: job.persistent_mode,
                                persistent_deadline_at: job.persistent_deadline_at,
                                persistent_deadline_total_secs: job.persistent_deadline_total_secs,
                            },
                            nudge,
                        );
                        let uid = JobUid::take().await.context("job uid setup failed");
                        match uid {
                            Ok(uid) => {
                                let session = own_temp_session(&job);
                                JobUid::scope(
                                    uid,
                                    cli::scope_session_temp(
                                        session,
                                        execute_job(
                                            &api,
                                            &root,
                                            job,
                                            storage.as_deref(),
                                            &warm,
                                            keeper,
                                            work_sink,
                                            work_stages,
                                            work_progress,
                                        ),
                                    ),
                                )
                                .await
                            }
                            Err(error) => {
                                drop(keeper);
                                warn!(error = %format!("{error:#}"), "Job uid setup failed");
                                Ok(failed_completion(work_workspace_key, loka_shared::cli_errors::chain(&error)))
                            }
                        }
                    },
                )
                .await;
                let stages = std::mem::take(&mut *stages.lock().unwrap_or_else(|e| e.into_inner()));
                info!(
                    claim_ms,
                    prepare_ms = ?stages.prepare_ms,
                    run_ms = ?stages.run_ms,
                    checkpoint_ms = ?stages.checkpoint_ms,
                    execute_ms,
                    complete_ms,
                    "Job timing"
                );
                job_metrics(&job_kind, &job_cli, outcome, claim_ms, &stages, execute_ms, complete_ms);
            }, span));
        }
        drop(slots);

        if claimed {
            continue;
        }
        if polled.retry {
            reconnect_delay().await;
            continue;
        }
        let busy = !running.lock().unwrap().is_empty() || !outbox.finishing().is_empty();
        let idle = idle_wait_for(poll.kinds.is_empty(), disk_low, busy);
        tokio::select! {
            _ = wake.notified() => {}
            _ = freed.notified() => {}
            _ = tokio::time::sleep(idle) => {}
            _ = control.drain_requested() => {
                drop(_listener);
                drop(_rpc_listener);
                return drain_until_idle(api.as_ref(), &root, &warm, &running, &active_progress, &outbox, &freed, &mut stop_rx, &control_dir, &shutting_down).await;
            }
            Some(()) = stop_rx.recv() => {
                return stop_after_sigterm(api.as_ref(), &root, &warm, &running, &active_progress, &outbox, &freed, &control_dir, &shutting_down).await;
            }
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn flush_shell(
    api: &dyn RunnerTransport,
    run_id: Uuid,
    pending: &mut String,
    live_sent: &mut usize,
    stop: &mut Option<&'static str>,
    root: &[cli::ProcessRoot],
) {
    let mut chunk = std::mem::take(pending);
    if *live_sent >= OUTPUT_CAP {
        chunk.clear();
    } else if *live_sent + chunk.len() > OUTPUT_CAP {
        let mut keep = OUTPUT_CAP - *live_sent;
        while !chunk.is_char_boundary(keep) {
            keep -= 1;
        }
        chunk.truncate(keep);
    }
    *live_sent += chunk.len();
    match api.shell_output(run_id, &chunk).await {
        Ok(Some(true)) | Ok(None) if stop.is_none() => {
            *stop = Some("cancelled");
            cli::kill_process_trees(root).await;
        }
        Err(error) => warn!(error = %format!("{error:#}"), "shell output upload failed"),
        _ => {}
    }
}

async fn execute_shell(api: &dyn RunnerTransport, root: &Path, job: ShellJob) -> Result<()> {
    info!(run_id = %job.id, "Running a shell command from chat");
    let workspace = prepare_workspace(
        root,
        &RunnerWorkspace {
            key: job.workspace_key.clone(),
            repo: None,
            branch: None,
            base_branch: None,
            create: true,
            detached_review: false,
        },
    )
    .await?;
    let mut process = match crate::shell::spawn(&workspace, &job.command, job.shell.as_deref()) {
        Ok(process) => process,
        Err(error) => {
            api.shell_finish(job.id, &failed_shell(loka_shared::cli_errors::chain(&error))).await?;
            return Ok(());
        }
    };
    let held = process.root.take();
    let root = held.as_slice();
    let start = Instant::now();
    let mut deadline_at = Some(tokio::time::Instant::now() + Duration::from_secs(job.timeout_secs));
    let mut tail = crate::shell::Tail::new(OUTPUT_CAP);
    let mut pending = String::new();
    let mut live_sent = 0usize;
    let mut stop: Option<&'static str> = None;
    let mut uploaded_at = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            chunk = process.recv() => {
                match chunk {
                    Some(bytes) => {
                        tail.push(&bytes);
                        pending.push_str(&String::from_utf8_lossy(&bytes));
                        if pending.len() > 32 * 1024 {
                            flush_shell(api, job.id, &mut pending, &mut live_sent, &mut stop, root).await;
                            uploaded_at = Instant::now();
                        }
                    }
                    None => break,
                }
            }
            _ = tick.tick() => {
                if !pending.is_empty() || uploaded_at.elapsed() >= SHELL_CANCEL_CHECK {
                    flush_shell(api, job.id, &mut pending, &mut live_sent, &mut stop, root).await;
                    uploaded_at = Instant::now();
                }
            }
            _ = async { match deadline_at { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await } } => {
                deadline_at = None;
                if stop.is_none() {
                    stop = Some("timed out");
                    cli::kill_process_trees(root).await;
                }
            }
        }
    }
    if !pending.is_empty() {
        flush_shell(api, job.id, &mut pending, &mut live_sent, &mut stop, root).await;
    }
    let code = process.wait().await;
    let (status, error) = match stop {
        Some("cancelled") => ("cancelled", None),
        Some("timed out") => ("failed", Some(format!("timed out after {}s", job.timeout_secs))),
        _ => match code {
            Some(_) => ("done", None),
            None => ("failed", Some("the command did not exit cleanly".to_string())),
        },
    };
    api.shell_finish(
        job.id,
        &ShellFinish {
            status: status.to_string(),
            exit_code: if status == "done" { code } else { None },
            duration_ms: start.elapsed().as_millis() as i64,
            output: tail.text(),
            truncated: tail.truncated(),
            total_bytes: tail.total as i64,
            error,
        },
    )
    .await?;
    Ok(())
}

async fn supervise_job<F>(
    lease_id: Uuid,
    workspace_key: String,
    progress: Arc<Mutex<RunProgress>>,
    lane: outbox::Lane,
    started: Instant,
    work: F,
) -> (&'static str, u128, u128)
where
    F: Future<Output = Result<RunnerCompletion>> + Send + 'static,
{
    let joined = tokio::spawn(work).await;
    let execute_ms = started.elapsed().as_millis();
    let completed_at = Instant::now();
    let outcome = match joined {
        Ok(Ok(completion)) => {
            let outcome = if completion.error.is_none() && completion.exit_code == 0 {
                "ok"
            } else {
                "failed"
            };
            lane.complete(completion).await;
            outcome
        }
        Ok(Err(error)) => {
            error!(%lease_id, error = %format!("{error:#}"), "Runner job failed fatally; isolating failure to this job");
            let pids = progress.lock().unwrap_or_else(|e| e.into_inner()).pids();
            terminate_processes(&pids).await;
            let exit_code = error.downcast_ref::<cli::CliExitError>().map(|e| e.exit_code);
            let shutdown_reason = windows_shutdown_reason(&progress, exit_code).await;
            let (reason, interrupted) = match shutdown_reason {
                Some(reason) => (reason, true),
                None => (loka_shared::cli_errors::chain(&error), false),
            };
            let cp = progress.lock().unwrap_or_else(|e| e.into_inner()).snapshot(interrupted);
            let failure = checkpointed_failure_completion(workspace_key, reason, Some(cp), true);
            let _ = tokio::time::timeout(FATAL_DRAIN, lane.complete(failure)).await;
            "crashed"
        }
        Err(join_error) => {
            let message = panic_message(join_error);
            error!(%lease_id, panic = %message, "Runner job panicked; isolating failure to this job");
            let pids = progress.lock().unwrap_or_else(|e| e.into_inner()).pids();
            terminate_processes(&pids).await;
            let cp = progress.lock().unwrap_or_else(|e| e.into_inner()).snapshot(false);
            let failure = checkpointed_failure_completion(workspace_key, message, Some(cp), true);
            let _ = tokio::time::timeout(FATAL_DRAIN, lane.complete(failure)).await;
            "crashed"
        }
    };
    (outcome, execute_ms, completed_at.elapsed().as_millis())
}
#[allow(clippy::too_many_arguments)]
async fn drain_until_idle(
    api: &dyn RunnerTransport,
    root: &Path,
    warm: &Pool,
    running: &Mutex<BTreeMap<Uuid, String>>,
    active_progress: &Mutex<BTreeMap<Uuid, Arc<Mutex<RunProgress>>>>,
    outbox: &Outbox,
    freed: &Notify,
    stop_rx: &mut mpsc::Receiver<()>,
    control_dir: &Path,
    shutting_down: &AtomicBool,
) -> Result<()> {
    info!("Runner entering drain mode; stopping new claims while active leases finish");
    warm.clear();
    loop {
        let held = held_leases(running, outbox);
        if held.is_empty() {
            info!("Draining runner has no remaining active leases; exiting cleanly");
            if !control::other_live_workers(control_dir, std::process::id()) {
                close_leftover_browser_tabs(root).await;
            }
            return Ok(());
        }
        match tokio::time::timeout(HEARTBEAT_INTERVAL, api.heartbeat_runner(&held)).await {
            Ok(Err(error)) => warn!(error = %format!("{error:#}"), "Draining runner heartbeat failed"),
            Err(_) => warn!("Draining runner heartbeat timed out"),
            Ok(Ok(_)) => {}
        }
        let freed_wait = freed.notified();
        tokio::pin!(freed_wait);
        freed_wait.as_mut().enable();
        let settled_wait = outbox.settled_notified();
        tokio::pin!(settled_wait);
        settled_wait.as_mut().enable();
        if held_leases(running, outbox).is_empty() {
            continue;
        }
        let outbox_only = running.lock().unwrap_or_else(|e| e.into_inner()).is_empty() && !outbox.finishing().is_empty();
        tokio::select! {
            _ = &mut freed_wait => {}
            _ = &mut settled_wait => {}
            _ = outbox.flush(HEARTBEAT_INTERVAL), if outbox_only => {}
            _ = tokio::time::sleep(HEARTBEAT_INTERVAL) => {}
            Some(()) = stop_rx.recv() => {
                return stop_after_sigterm(api, root, warm, running, active_progress, outbox, freed, control_dir, shutting_down).await;
            }
        }
    }
}
#[allow(clippy::too_many_arguments)]
async fn stop_after_sigterm(
    api: &dyn RunnerTransport,
    root: &Path,
    warm: &Pool,
    running: &Mutex<BTreeMap<Uuid, String>>,
    active_progress: &Mutex<BTreeMap<Uuid, Arc<Mutex<RunProgress>>>>,
    outbox: &Outbox,
    freed: &Notify,
    control_dir: &Path,
    shutting_down: &AtomicBool,
) -> Result<()> {
    if cfg!(windows) {
        shutting_down.store(true, Ordering::Release);
    }
    if pausing_for_update() {
        wind_down(api, warm, running, active_progress, outbox, freed, UPDATE_DRAIN, loka_shared::run_causes::UPDATE_PAUSE.to_string()).await;
        if !control::other_live_workers(control_dir, std::process::id()) {
            close_leftover_browser_tabs(root).await;
        }
        return Ok(());
    }
    let drain = Duration::from_secs(cli::env_secs("WORLD_RUNNER_DRAIN_SECS", FATAL_DRAIN.as_secs()));
    info!(drain_secs = drain.as_secs(), "Runner received SIGTERM, letting running jobs finish before stopping");
    wind_down(api, warm, running, active_progress, outbox, freed, drain, RUNNER_INTERRUPTED_ERROR.to_string()).await;
    if !control::other_live_workers(control_dir, std::process::id()) {
        close_leftover_browser_tabs(root).await;
    }
    Ok(())
}

fn windows_shutdown_interruption(progress: &RunProgress, exit_code: Option<i32>) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(reason) = progress.wind_down_reason() {
        return Some(reason);
    }
    if progress.is_shutting_down()
        && exit_code.is_some_and(loka_shared::platform::process::is_console_interrupt_exit)
    {
        return Some(RUNNER_INTERRUPTED_ERROR.to_string());
    }
    None
}

async fn windows_shutdown_reason(progress: &Mutex<RunProgress>, exit_code: Option<i32>) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(reason) = windows_shutdown_interruption(&progress.lock().unwrap_or_else(|e| e.into_inner()), exit_code) {
        return Some(reason);
    }
    if exit_code.is_some_and(loka_shared::platform::process::is_console_interrupt_exit) {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if let Some(reason) = windows_shutdown_interruption(&progress.lock().unwrap_or_else(|e| e.into_inner()), exit_code) {
                return Some(reason);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
async fn wind_down(
    api: &dyn RunnerTransport,
    warm: &Pool,
    running: &Mutex<BTreeMap<Uuid, String>>,
    active_progress: &Mutex<BTreeMap<Uuid, Arc<Mutex<RunProgress>>>>,
    outbox: &Outbox,
    freed: &Notify,
    drain: Duration,
    reason: String,
) {
    let deadline = tokio::time::Instant::now() + drain;
    while !running.lock().unwrap_or_else(|e| e.into_inner()).is_empty() && tokio::time::Instant::now() < deadline {
        let beat_deadline = deadline.min(tokio::time::Instant::now() + HEARTBEAT_INTERVAL);
        let held = held_leases(running, outbox);
        match tokio::time::timeout_at(beat_deadline, api.heartbeat_runner(&held)).await {
            Ok(Err(error)) => warn!(error = %format!("{error:#}"), "Runner heartbeat failed"),
            Err(_) => warn!("Runner heartbeat timed out"),
            Ok(Ok(_)) => {}
        }
        let _ = tokio::time::timeout_at(deadline.min(tokio::time::Instant::now() + HEARTBEAT_INTERVAL), freed.notified()).await;
    }
    let unfinished = std::mem::take(&mut *running.lock().unwrap_or_else(|e| e.into_inner()));
    let mut progress_map = std::mem::take(&mut *active_progress.lock().unwrap_or_else(|e| e.into_inner()));
    for (lease_id, workspace_key) in unfinished {
        let checkpoint = match progress_map.remove(&lease_id) {
            Some(progress) => {
                let pids = {
                    let mut guard = progress.lock().unwrap_or_else(|e| e.into_inner());
                    if cfg!(windows) {
                        guard.mark_wind_down(reason.clone());
                    }
                    guard.pids()
                };
                terminate_processes(&pids).await;
                refresh_git_head(&progress, Duration::from_secs(1)).await;
                progress.lock().unwrap_or_else(|e| e.into_inner()).snapshot(true)
            }
            None => RunCheckpoint {
                cli_session_id: None,
                workspace_key: workspace_key.clone(),
                last_tool_seq: 0,
                git_head: None,
                partial_output: None,
                interrupted: true,
            },
        };
        let failure = checkpointed_failure_completion(workspace_key, reason.clone(), Some(checkpoint), true);
        if tokio::time::timeout(Duration::from_secs(10), outbox.complete(lease_id, failure)).await.is_err() {
            warn!(%lease_id, "Loka did not take an unfinished job's report before stopping, it stays queued for the next start");
        }
    }
    warm.clear();
}

fn failed_shell(error: String) -> ShellFinish {
    ShellFinish {
        status: "failed".to_string(),
        exit_code: None,
        duration_ms: 0,
        output: String::new(),
        truncated: false,
        total_bytes: 0,
        error: Some(error),
    }
}

fn failed_completion(workspace_key: String, error: String) -> RunnerCompletion {
    RunnerCompletion {
        output: String::new(),
        session_id: None,
        cost_usd: 0.0,
        exit_code: 1,
        usage: RunnerUsage::default(),
        error: Some(error),
        workspace_key,
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        checkpoint: None,
        steered: Vec::new(),
        retryable: true,
        work_summary: None,
        context_sent: None,
        published_head: None,
        transcript_span: None,
        verify_result: None,
    }
}

fn checkpointed_failure_completion(
    workspace_key: String,
    error: String,
    checkpoint: Option<RunCheckpoint>,
    retryable: bool,
) -> RunnerCompletion {
    let mut completion = failed_completion(workspace_key, error);
    completion.retryable = retryable;
    if let Some(cp) = checkpoint {
        completion.session_id = cp.cli_session_id.clone();
        completion.output = cp.partial_output.clone().unwrap_or_default();
        completion.checkpoint = cp.encode().ok();
    }
    completion
}

fn runner_platform() -> &'static str {
    std::env::consts::OS
}

fn held_leases(running: &Mutex<BTreeMap<Uuid, String>>, outbox: &Outbox) -> Vec<Uuid> {
    let mut held: Vec<Uuid> = running.lock().unwrap().keys().copied().collect();
    for lease in outbox.finishing() {
        if !held.contains(&lease) {
            held.push(lease);
        }
    }
    held
}


fn own_temp_session(job: &RunnerJob) -> Option<Uuid> {
    matches!(job.kind.as_str(), "turn" | "direct" | "quick").then_some(job.session_id)
}

struct SlotDemand {
    uids: usize,
    disk_low: bool,
    beat: bool,
    shell_claims: bool,
    terminal_claims: bool,
    shells_on: bool,
}

struct SlotReservations {
    chat: Option<tokio::sync::OwnedSemaphorePermit>,
    work: Option<tokio::sync::OwnedSemaphorePermit>,
    publish: Option<tokio::sync::OwnedSemaphorePermit>,
    shell: Option<tokio::sync::OwnedSemaphorePermit>,
    terminal: Option<tokio::sync::OwnedSemaphorePermit>,
    view: Option<tokio::sync::OwnedSemaphorePermit>,
    pr_check: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl SlotReservations {
    #[allow(clippy::too_many_arguments)]
    fn reserve(
        chat: &Arc<Semaphore>,
        work: &Arc<Semaphore>,
        publishes: &Arc<Semaphore>,
        shells: &Arc<Semaphore>,
        terminals: &Arc<Semaphore>,
        views: &Arc<Semaphore>,
        pr_checks: &Arc<Semaphore>,
        demand: SlotDemand,
    ) -> Self {
        let mut uids = demand.uids;
        let shell = if demand.shell_claims && uids > 0 {
            shells.clone().try_acquire_owned().ok().inspect(|_| {
                uids -= 1;
            })
        } else {
            None
        };
        let mut terminal = None;
        let mut view = None;
        if demand.terminal_claims && uids > 0 {
            if demand.shells_on {
                terminal = terminals.clone().try_acquire_owned().ok();
            }
            view = views.clone().try_acquire_owned().ok();
            if terminal.is_some() || view.is_some() {
                uids -= 1;
            }
        }
        let mut chat_permit = None;
        let mut work_permit = None;
        let mut publish_permit = None;
        if uids > 0 {
            chat_permit = chat.clone().try_acquire_owned().ok();
            if !demand.disk_low {
                work_permit = work.clone().try_acquire_owned().ok();
                publish_permit = publishes.clone().try_acquire_owned().ok();
            }
        }
        let pr_check = if demand.beat { pr_checks.clone().try_acquire_owned().ok() } else { None };
        Self { chat: chat_permit, work: work_permit, publish: publish_permit, shell, terminal, view, pr_check }
    }

    fn kinds(&self) -> Vec<String> {
        if self.chat.is_some() || self.work.is_some() || self.publish.is_some() {
            claimable_kinds(self.chat.is_some(), self.work.is_some(), self.publish.is_some())
        } else {
            Vec::new()
        }
    }

    async fn take_job_permit(
        &mut self,
        kind: &str,
        chat: &Arc<Semaphore>,
        work: &Arc<Semaphore>,
        publishes: &Arc<Semaphore>,
    ) -> Result<tokio::sync::OwnedSemaphorePermit> {
        if CHAT_KINDS.contains(&kind) {
            if let Some(permit) = self.chat.take() {
                return Ok(permit);
            }
            Ok(chat.clone().acquire_owned().await?)
        } else if PUBLISH_KINDS.contains(&kind) {
            if let Some(permit) = self.publish.take() {
                return Ok(permit);
            }
            Ok(publishes.clone().acquire_owned().await?)
        } else {
            if let Some(permit) = self.work.take() {
                return Ok(permit);
            }
            Ok(work.clone().acquire_owned().await?)
        }
    }
}

fn idle_wait_for(kinds_empty: bool, disk_low: bool, busy: bool) -> Duration {
    if kinds_empty || disk_low || busy {
        HEARTBEAT_INTERVAL
    } else {
        IDLE_WAIT
    }
}

fn rules_stop_first<T>(result: Result<T>, stopped_for_rules: bool) -> Result<T> {
    match result {
        Err(_) if stopped_for_rules => Err(anyhow!(crate::cmd_hub::RULES_STOPPED)),
        result => result,
    }
}

const WINDOWS_FORCED_EXIT_CODE: i32 = 1;
const KEEPER_STOP_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectOutcome {
    Execution,
    KeeperStopped,
    LocalStop,
}

fn keeper_stop_first(
    result: Result<ExecutionOutcome>,
    stop_reason: Option<&str>,
) -> Result<ExecutionOutcome> {
    if !cfg!(windows) {
        return result;
    }
    let Some(reason) = stop_reason else {
        return result;
    };
    match result {
        Err(ref error)
            if error
                .downcast_ref::<cli::CliExitError>()
                .is_some_and(|exit| exit.exit_code == WINDOWS_FORCED_EXIT_CODE) =>
        {
            Err(anyhow!(reason.to_string()))
        }
        Ok(ref outcome) if outcome.result.exit_code == WINDOWS_FORCED_EXIT_CODE => {
            Err(anyhow!(reason.to_string()))
        }
        other => other,
    }
}

fn lease_ended_reason(
    renewed_wall: SystemTime,
    renewed_at: Instant,
    started_wall: SystemTime,
    lease_ttl: Duration,
    deadline: Duration,
) -> &'static str {
    let slept = renewed_wall.elapsed().unwrap_or_default() > renewed_at.elapsed() + lease_ttl;
    let past_deadline = started_wall.elapsed().unwrap_or_default() >= deadline;
    match (slept, past_deadline) {
        (true, true) => "run reached its time limit while this device was asleep",
        (true, false) => "runner lease ended while this device was asleep, so the run was stopped",
        (false, _) => "runner lease was cancelled or revoked",
    }
}

fn runs_an_agent(kind: &str) -> bool {
    ![
        loka_shared::pr_actions::KIND,
        loka_shared::script_schedules::KIND,
        loka_shared::conditional_schedules::CHECK_RUN_KIND,
        "publish",
    ]
    .contains(&kind)
}

struct LeaseKeeperConfig {
    lease_id: Uuid,
    job_kind: String,
    ruled_cli: Option<String>,
    keys_version: Option<String>,
    timeout_secs: u64,
    interval: Duration,
    outage_limit: Option<Duration>,
    immediate_first_beat: bool,
    pids: SpawnedPids,
    progress: Arc<Mutex<RunProgress>>,
    persistent_mode: bool,
    persistent_deadline_at: Option<chrono::DateTime<chrono::Utc>>,
    persistent_deadline_total_secs: Option<u64>,
}

struct LeaseKeeper {
    pids: SpawnedPids,
    keys_changed: Arc<Notify>,
    steer_slot: Arc<Mutex<Option<cli::SteerSender>>>,
    delivered: Arc<Mutex<Vec<Uuid>>>,
    nudge: Arc<Notify>,
    timeout_rx: tokio::sync::watch::Receiver<u64>,
    stop_rx: tokio::sync::oneshot::Receiver<anyhow::Error>,
    rules_stopped: Arc<AtomicBool>,
    #[cfg(windows)]
    stop_reason: Arc<Mutex<Option<String>>>,
    _task: AbortOnDrop,
}

impl LeaseKeeper {
    fn recorded_stop_reason(&self) -> Option<String> {
        #[cfg(windows)]
        {
            self.stop_reason.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn start(api: Arc<dyn RunnerTransport>, root: PathBuf, config: LeaseKeeperConfig, nudge: Arc<Notify>) -> Self {
        let pids = config.pids.clone();
        let keys_changed = Arc::new(Notify::new());
        let steer_slot: Arc<Mutex<Option<cli::SteerSender>>> = Arc::new(Mutex::new(None));
        let delivered: Arc<Mutex<Vec<Uuid>>> = Arc::new(Mutex::new(Vec::new()));
        let (timeout_tx, timeout_rx) = tokio::sync::watch::channel(config.timeout_secs);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let rules_stopped = Arc::new(AtomicBool::new(false));
        let task_rules_stopped = rules_stopped.clone();
        #[cfg(windows)]
        let stop_reason = Arc::new(Mutex::new(None));
        #[cfg(windows)]
        let task_stop_reason = stop_reason.clone();
        let task_pids = pids.clone();
        let task_keys = keys_changed.clone();
        let task_steer = steer_slot.clone();
        let task_delivered = delivered.clone();
        let task_nudge = nudge.clone();
        let task_progress = config.progress.clone();
        let handle = tokio::spawn(async move {
            let mut heartbeat = tokio::time::interval(config.interval);
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            if !config.immediate_first_beat {
                heartbeat.tick().await;
            }
            let lease_ttl = Duration::from_secs(RUNNER_LEASE_SECONDS as u64);
            let outage_limit = config
                .outage_limit
                .unwrap_or_else(|| Duration::from_secs(loka_shared::runners::away_grace_secs(runner_platform()) as u64));
            let mut renewed_at = Instant::now();
            let mut renewed_wall = SystemTime::now();
            let started_wall = renewed_wall;
            let deadline = Duration::from_secs(config.timeout_secs.max(1));
            let mut limit_secs = config.timeout_secs;
            let mut inflight: std::collections::HashMap<Uuid, bool> = std::collections::HashMap::new();
            let mut acked: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
            let mut persistent_deadline_at = config.persistent_deadline_at;
            let persistent_total_secs = config.persistent_deadline_total_secs;
            let mut sent_slice_steer = false;
            let mut sent_deadline_steer = false;
            let mut first = config.immediate_first_beat;
            loop {
                if first {
                    first = false;
                    heartbeat.tick().await;
                } else {
                    let watch_nudge = task_steer.lock().unwrap().is_some() || DISK_GATED_KINDS.contains(&config.job_kind.as_str());
                    tokio::select! {
                        _ = heartbeat.tick() => {}
                        _ = task_nudge.notified(), if watch_nudge => {
                            if renewed_at.elapsed() < Duration::from_millis(250) {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        }
                    }
                }
                refresh_git_head(&task_progress, GIT_HEAD_TIMEOUT).await;
                let checkpoint = task_progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .snapshot(false);
                let sender_now = task_steer.lock().unwrap().clone();
                let beat = LeaseBeat {
                    steer: sender_now.is_some(),
                    delivered: task_delivered.lock().unwrap().iter().filter(|id| !acked.contains(id)).copied().collect(),
                    checkpoint: Some(checkpoint),
                };
                let renewal = tokio::time::timeout(HEARTBEAT_INTERVAL, api.heartbeat_lease(config.lease_id, Some(&beat)))
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("lease heartbeat timed out")));
                match renewal {
                    Ok(Some(LeaseSteers { steers, timeout_secs, keys, apps, host_grants, repo, base_branch, command_rules, persistent_deadline_at: next_deadline })) => {
                        acked.extend(beat.delivered.iter().copied());
                        if let Some(grants) = host_grants {
                            crate::host_exec::set_grants(config.lease_id, grants);
                        }
                        if let Some(repo) = repo {
                            crate::github_gate::set_repo(config.lease_id, &repo, base_branch.as_deref());
                        }
                        if let Some(policy) = command_rules {
                            if config.ruled_cli.as_deref().is_some_and(|cli| crate::cmd_hub::rules_unenforced(cli, &policy)) {
                                task_rules_stopped.store(true, Ordering::SeqCst);
                                terminate_processes(&task_pids).await;
                                let _ = stop_tx.send(anyhow!(crate::cmd_hub::RULES_STOPPED));
                                return;
                            }
                            crate::cmd_hub::set_command_rules(config.lease_id, policy);
                        }
                        if let Some(on) = apps {
                            crate::apps::set_granted(&root, config.lease_id, on);
                        }
                        renewed_at = Instant::now();
                        renewed_wall = SystemTime::now();
                        if keys.is_some() && config.keys_version.is_some() && keys != config.keys_version {
                            info!(lease_id = %config.lease_id, "A key this run uses changed or was revoked, so its MCP servers stop");
                            task_keys.notify_one();
                        }
                        if let Some(secs) = timeout_secs.filter(|secs| *secs != limit_secs) {
                            limit_secs = secs;
                            let _ = timeout_tx.send(secs);
                            info!(lease_id = %config.lease_id, secs, "Job time limit changed");
                        }
                        if next_deadline != persistent_deadline_at {
                            if let (Some(prev), Some(next)) = (persistent_deadline_at, next_deadline) {
                                if next > prev {
                                    sent_deadline_steer = false;
                                }
                            } else if next_deadline.is_some() {
                                sent_deadline_steer = false;
                            }
                            persistent_deadline_at = next_deadline;
                        }
                        if let Some(sender) = sender_now {
                            for steer in steers {
                                if let Some(sent_interrupt) = inflight.get(&steer.id).copied() {
                                    if sent_interrupt || !steer.interrupt {
                                        continue;
                                    }
                                }
                                inflight.insert(steer.id, steer.interrupt);
                                let sender = sender.clone();
                                let delivered = task_delivered.clone();
                                let nudge = task_nudge.clone();
                                tokio::spawn(async move {
                                    if cli::deliver(&sender, steer.text, steer.interrupt).await {
                                        info!(followup = %steer.id, interrupt = steer.interrupt, "Steered follow-up into running job");
                                        let mut list = delivered.lock().unwrap();
                                        if !list.contains(&steer.id) {
                                            list.push(steer.id);
                                        }
                                        drop(list);
                                        nudge.notify_waiters();
                                    }
                                });
                            }
                            if config.persistent_mode {
                                let elapsed_secs = started_wall.elapsed().unwrap_or_default().as_secs();
                                let slice_threshold = (limit_secs.saturating_mul(85)) / 100;
                                if !sent_slice_steer && limit_secs >= 60 && elapsed_secs >= slice_threshold {
                                    sent_slice_steer = true;
                                    let rem = limit_secs.saturating_sub(elapsed_secs) as i64;
                                    let msg = loka_shared::persistent_reasoning::soft_deadline_steer_text(true, Some(rem));
                                    let sender = sender.clone();
                                    tokio::spawn(async move {
                                        let _ = cli::deliver(&sender, msg, false).await;
                                    });
                                }
                                if !sent_deadline_steer {
                                    if let Some(dl) = persistent_deadline_at {
                                        let rem_secs = (dl - chrono::Utc::now()).num_seconds();
                                        let total = persistent_total_secs.unwrap_or(3600).max(60);
                                        let warn_window = ((total / 10).clamp(180, 900)) as i64;
                                        if rem_secs > 0 && rem_secs <= warn_window {
                                            sent_deadline_steer = true;
                                            let msg = loka_shared::persistent_reasoning::soft_deadline_steer_text(false, Some(rem_secs));
                                            let sender = sender.clone();
                                            tokio::spawn(async move {
                                                let _ = cli::deliver(&sender, msg, false).await;
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(None) => {
                        #[cfg(windows)]
                        let reason = {
                            let reason = lease_ended_reason(renewed_wall, renewed_at, started_wall, lease_ttl, deadline);
                            *task_stop_reason.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason.to_string());
                            reason
                        };
                        terminate_processes(&task_pids).await;
                        #[cfg(not(windows))]
                        let reason = lease_ended_reason(renewed_wall, renewed_at, started_wall, lease_ttl, deadline);
                        let _ = stop_tx.send(anyhow!(reason));
                        return;
                    }
                    Err(error) => {
                        let unrenewed = renewed_at.elapsed();
                        if unrenewed < HEARTBEAT_INTERVAL * 2 || unrenewed.as_secs() % OUTAGE_REMINDER.as_secs() < HEARTBEAT_INTERVAL.as_secs() {
                            warn!(error = %format!("{error:#}"), lease_id = %config.lease_id, unrenewed_secs = unrenewed.as_secs(), "Loka is unreachable, the job keeps running and reports when it is back");
                        }
                        if unrenewed >= outage_limit {
                            let reason = format!(
                                "runner could not reach Loka for {} minutes, so the run was stopped",
                                outage_limit.as_secs() / 60
                            );
                            #[cfg(windows)]
                            {
                                *task_stop_reason.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason.clone());
                            }
                            terminate_processes(&task_pids).await;
                            let _ = stop_tx.send(anyhow!(reason));
                            return;
                        }
                    }
                }
            }
        });
        Self {
            pids,
            keys_changed,
            steer_slot,
            delivered,
            nudge,
            timeout_rx,
            stop_rx,
            rules_stopped,
            #[cfg(windows)]
            stop_reason,
            _task: AbortOnDrop(handle),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_job(
    api: &Arc<dyn RunnerTransport>,
    root: &Path,
    job: RunnerJob,
    storage: Option<&RunnerStorage>,
    warm: &Pool,
    keeper: LeaseKeeper,
    events: EventSink,
    stages: Arc<Mutex<Stages>>,
    progress: Arc<Mutex<RunProgress>>,
) -> Result<RunnerCompletion> {
    let job = start_fresh_if_transcript_missing(job, storage);
    let workspace_key = job.workspace.key.clone();
    let state_may_change = Arc::new(AtomicBool::new(false));
    let checkpointed = Arc::new(AtomicBool::new(false));
    let started_session_id = Arc::new(Mutex::new(None));
    let transcript_span: Arc<Mutex<Option<loka_shared::transcripts::TranscriptSpan>>> = Arc::new(Mutex::new(None));
    let pids = keeper.pids.clone();
    let keys_changed = keeper.keys_changed.clone();
    let delivered = keeper.delivered.clone();
    let steering = (matches!(job.kind.as_str(), "task" | "followup" | "direct") && !job.lean && cli::steerable(&job.cli))
        .then(tokio::sync::mpsc::unbounded_channel);
    let (steer_sender, steer_receiver) = match steering {
        Some((sender, receiver)) => (Some(sender), Some(receiver)),
        None => (None, None),
    };
    if let Some(sender) = steer_sender {
        *keeper.steer_slot.lock().unwrap() = Some(sender);
        keeper.nudge.notify_waiters();
    }
    let mut event_drain = None;
    let job_ref = &job;
    let job_state = JobState {
        state_may_change: state_may_change.clone(),
        checkpointed: checkpointed.clone(),
        started_session_id: started_session_id.clone(),
        transcript_span: transcript_span.clone(),
        pids: pids.clone(),
        progress: progress.clone(),
        steer: steer_receiver,
        stages,
        keys_changed,
        events,
        live: Some(LiveSink::new(api.clone(), job.lease_id)),
        lease_check: gate_lease_check(api),
        repo_check: gate_repo_check(api),
        grant_claim: grant_claim(api, job.lease_id),
        grant_refresh: grant_refresh(api),
        rules_refresh: rules_refresh(api),
    };
    let event_drain_ref = &mut event_drain;
    let execution = Box::pin(async move {
        if DISK_GATED_KINDS.contains(&job_ref.kind.as_str()) {
            workspaces::guard(api.as_ref(), root).await?;
        }
        let active = workspaces::activate(root, job_ref.lease_id, &job_ref.workspace.key);
        let outcome = crate::quest_storage::scope_job(
            active.quest_id(),
            execute_job_inner(api.as_ref(), root, job_ref, storage, warm, job_state, event_drain_ref),
        )
        .await;
        if let ("task" | "followup", Some(repo)) = (job_ref.kind.as_str(), job_ref.workspace.repo.clone()) {
            let (root, tree) = (root.to_path_buf(), root.join("workspaces").join(&job_ref.workspace.key));
            tokio::spawn(async move { build_cache::keep_seed(&root, &repo, &tree).await });
        }
        outcome
    });
    let (_, run_stopped, result) =
        drive_job_with_keeper(execution, keeper, &pids, job.timeout_secs, job.kind != "publish").await;
    finish_event_drain(&mut event_drain).await;
    stop_remaining_after_cancel(&pids, run_stopped).await;
    close_run_browser_tabs(root, &job).await;
    crate::apps::set_granted(root, job.lease_id, false);
    if storage.is_some()
        && state_may_change.load(Ordering::Acquire)
        && !checkpointed.load(Ordering::Acquire)
    {
        return Err(anyhow!(
            "runner stopped with uncheckpointed Claude session state: {}",
            result
                .err()
                .map(|error| loka_shared::cli_errors::chain(&error))
                .unwrap_or_default()
        ));
    }
    let started_session_id = started_session_id.lock().unwrap().clone();
    let mut captured_span = transcript_span.lock().unwrap().clone();
    Ok(match result {
        Ok(outcome) => {
            let session_id = select_session_id(
                outcome.result.session_id.clone().or(started_session_id),
                job.cli_session_id.as_deref(),
                job.resume,
                job.fork || job.rewind_to.is_some(),
            );
            if captured_span
                .as_ref()
                .is_none_or(|s| s.end_byte.is_none() && s.end_root.is_none())
            {
                let start = cli::registry()
                    .for_cli(&job.cli)
                    .and_then(|adapter| adapter.transcript_start_from_span(captured_span.as_ref()));
                if let Some(span) = crate::transcripts::capture_span_async(
                    &job.cli,
                    session_id.as_deref(),
                    start.as_ref(),
                )
                .await
                {
                    captured_span = Some(span);
                }
            }
            if outcome.result.exit_code != 0 {
                if let Some(reason) = windows_shutdown_reason(&progress, Some(outcome.result.exit_code)).await {
                    refresh_git_head(&progress, Duration::from_secs(1)).await;
                    let mut cp = progress.lock().unwrap_or_else(|e| e.into_inner()).snapshot(true);
                    if cp.cli_session_id.is_none() {
                        cp.cli_session_id = session_id;
                    }
                    let mut completion = checkpointed_failure_completion(workspace_key, reason, Some(cp), true);
                    completion.transcript_span = captured_span;
                    return Ok(completion);
                }
            }
            let mut completion = success_completion(outcome, session_id, workspace_key, delivered.lock().unwrap().clone());
            completion.transcript_span = captured_span;
            completion
        }
        Err(error) => {
            let session_id = select_session_id(
                started_session_id,
                job.cli_session_id.as_deref(),
                job.resume,
                job.fork || job.rewind_to.is_some(),
            );
            if captured_span
                .as_ref()
                .is_none_or(|s| s.end_byte.is_none() && s.end_root.is_none())
            {
                let start = cli::registry()
                    .for_cli(&job.cli)
                    .and_then(|adapter| adapter.transcript_start_from_span(captured_span.as_ref()));
                if let Some(span) = crate::transcripts::capture_span_async(
                    &job.cli,
                    session_id.as_deref(),
                    start.as_ref(),
                )
                .await
                {
                    captured_span = Some(span);
                }
            }
            let exit_code = error.downcast_ref::<cli::CliExitError>().map(|e| e.exit_code);
            let shutdown_reason = windows_shutdown_reason(&progress, exit_code).await;
            refresh_git_head(&progress, Duration::from_secs(1)).await;
            let interrupted = pausing_for_update() || shutdown_reason.is_some();
            let mut cp = progress.lock().unwrap_or_else(|e| e.into_inner()).snapshot(interrupted);
            if cp.cli_session_id.is_none() {
                cp.cli_session_id = session_id.clone();
            }
            if let Some(reason) = shutdown_reason {
                let mut completion = checkpointed_failure_completion(workspace_key, reason, Some(cp), true);
                completion.transcript_span = captured_span;
                completion
            } else {
                let has_progress = cp.cli_session_id.is_some()
                    || cp.last_tool_seq > 0
                    || cp.partial_output.is_some()
                    || cp.interrupted;
                let mut completion = errored_completion(
                    &error,
                    session_id,
                    workspace_key,
                    interrupted,
                );
                if has_progress {
                    if let Some(partial) = cp.partial_output.clone() {
                        completion.output = partial;
                    }
                    completion.checkpoint = cp.encode().ok();
                }
                completion.transcript_span = captured_span;
                completion
            }
        }
    })
}

pub(crate) fn errored_completion(
    error: &anyhow::Error,
    session_id: Option<String>,
    workspace_key: String,
    retryable: bool,
) -> RunnerCompletion {
    RunnerCompletion {
        output: String::new(),
        session_id,
        cost_usd: 0.0,
        exit_code: 1,
        usage: RunnerUsage::default(),
        error: Some(loka_shared::cli_errors::chain(error)),
        workspace_key,
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        checkpoint: None,
        steered: Vec::new(),
        retryable,
        work_summary: None,
        context_sent: None,
        published_head: None,
        transcript_span: None,
        verify_result: None,
    }
}

pub(crate) fn success_completion(
    outcome: ExecutionOutcome,
    session_id: Option<String>,
    workspace_key: String,
    steered: Vec<Uuid>,
) -> RunnerCompletion {
    RunnerCompletion {
        output: outcome.result.output,
        session_id,
        cost_usd: outcome.result.cost_usd,
        exit_code: outcome.result.exit_code,
        usage: RunnerUsage {
            input_tokens: outcome.result.usage.input_tokens,
            cached_input_tokens: outcome.result.usage.cached_input_tokens,
            cache_usage_measured: outcome.result.usage.cache_usage_measured,
            cache_write_input_tokens: outcome.result.usage.cache_write_input_tokens,
            output_tokens: outcome.result.usage.output_tokens,
            context_tokens: outcome.result.usage.context_tokens,
        },
        error: None,
        workspace_key,
        pr_url: outcome.pr_url,
        pr_number: outcome.pr_number,
        publish_pr_state: outcome.publish_pr_state,
        checked_pr_url: outcome.checked_pr_url,
        publish_pr_checked_at: outcome.publish_pr_checked_at,
        checkpoint: outcome.result.checkpoint,
        steered,
        retryable: false,
        work_summary: outcome.work_summary,
        context_sent: outcome.context_sent,
        published_head: outcome.published_head,
        transcript_span: None,
        verify_result: outcome.verify_result,
    }
}

async fn close_leftover_browser_tabs(root: &Path) {
    let root = root.to_path_buf();
    let sweep = tokio::task::spawn_blocking(move || crate::browser::sweep(&root));
    if tokio::time::timeout(BROWSER_CLOSE_LIMIT, sweep).await.is_err() {
        warn!("Closing browser tabs left open by earlier runs took too long, so it was skipped");
    }
}

fn spawn_browser_keep_alive(root: PathBuf) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(crate::browser::KEEP_ALIVE_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            let root = root.clone();
            let _ = tokio::task::spawn_blocking(move || crate::browser::keep_alive(&root)).await;
        }
    });
}

async fn close_run_browser_tabs(root: &Path, job: &RunnerJob) {
    if !crate::browser::wanted(&job.kind) {
        return;
    }
    let (root, agent_id, run_id) = (root.to_path_buf(), job.agent_id, job.run_id);
    let close = tokio::task::spawn_blocking(move || crate::browser::close_run(&root, agent_id, run_id));
    if tokio::time::timeout(BROWSER_CLOSE_LIMIT, close).await.is_err() {
        warn!(run_id = %job.run_id, "Closing this run's browser tabs took too long, they close at the next start");
    }
}

pub(crate) fn job_compacts_first(job: &RunnerJob) -> bool {
    cli::resumes_to_compact(job.compact_first, job.resume, job.fork, job.cli_session_id.is_some(), job.rewind_to.is_some())
}

fn start_fresh_if_transcript_missing(job: RunnerJob, storage: Option<&RunnerStorage>) -> RunnerJob {
    let (true, Some(session_id)) = (job.resume, job.cli_session_id.as_deref()) else {
        return job;
    };
    let present = match storage {
        Some(storage) => storage.has_transcript(&job.cli, session_id),
        None => true,
    };
    if present {
        return job;
    }
    warn!(run_id = %job.run_id, %session_id, "CLI transcript is gone, starting a fresh session");
    started_fresh(job)
}

fn started_fresh(mut job: RunnerJob) -> RunnerJob {
    job.cli_session_id = cli::registry()
        .for_cli(&job.cli)
        .is_some_and(|adapter| adapter.capabilities().preassigns_session_id)
        .then(|| Uuid::new_v4().to_string());
    job.resume = false;
    job.fork = false;
    job.rewind_to = None;
    job.previous_run_id = None;
    job.context_sent = job.context_sent.only(loka_shared::context::INSTRUCTIONS_BLOCK);
    job.prompt = [Some(TRANSCRIPT_GONE.to_string()), job.fresh_instructions.take(), Some(std::mem::take(&mut job.prompt))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n");
    job
}

async fn drive_job_with_keeper<F>(
    execution: F,
    mut keeper: LeaseKeeper,
    pids: &SpawnedPids,
    timeout_secs: u64,
    allow_update_pause: bool,
) -> (SelectOutcome, bool, Result<ExecutionOutcome>)
where
    F: Future<Output = Result<ExecutionOutcome>>,
{
    tokio::pin!(execution);
    let started_at = tokio::time::Instant::now();
    let timeout = tokio::time::sleep(Duration::from_secs(timeout_secs.max(1)));
    tokio::pin!(timeout);
    let (winner, result) = loop {
        tokio::select! {
            result = &mut execution => break (SelectOutcome::Execution, result),
            stopped = &mut keeper.stop_rx => {
                break (
                    SelectOutcome::KeeperStopped,
                    Err(stopped.unwrap_or_else(|_| anyhow!("lease heartbeat task ended unexpectedly"))),
                );
            }
            Ok(()) = keeper.timeout_rx.changed() => {
                let secs = *keeper.timeout_rx.borrow();
                timeout.as_mut().reset(started_at + Duration::from_secs(secs.max(1)));
            }
            _ = &mut timeout => {
                terminate_processes(pids).await;
                break (SelectOutcome::LocalStop, Err(anyhow!("runner job timed out")));
            }
            _ = update_requested(), if allow_update_pause => {
                terminate_processes(pids).await;
                break (SelectOutcome::LocalStop, Err(anyhow!(loka_shared::run_causes::UPDATE_PAUSE)));
            }
        }
    };
    let rules_stopped = keeper.rules_stopped.load(Ordering::SeqCst);
    let keeper_stop = keeper.recorded_stop_reason();
    let keeper_stopping = rules_stopped || keeper_stop.is_some();
    wait_for_keeper_stop(&mut keeper.stop_rx, keeper_stopping, winner == SelectOutcome::KeeperStopped).await;
    let run_stopped = winner != SelectOutcome::Execution || keeper_stopping;
    let result = rules_stop_first(result, rules_stopped);
    let result = if winner == SelectOutcome::Execution {
        keeper_stop_first(result, keeper_stop.as_deref())
    } else {
        result
    };
    drop(keeper);
    (winner, run_stopped, result)
}

async fn wait_for_keeper_stop_for(
    stop_rx: &mut tokio::sync::oneshot::Receiver<anyhow::Error>,
    keeper_stopping: bool,
    keeper_stopped: bool,
    limit: Duration,
) {
    if cfg!(windows) && keeper_stopping && !keeper_stopped {
        match tokio::time::timeout(limit, stop_rx).await {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => {
                warn!("Lease keeper ended before confirming process cleanup; running fallback process sweep");
            }
            Err(_) => {
                warn!("Timed out waiting for lease keeper process cleanup; running fallback process sweep");
            }
        }
    }
}

async fn wait_for_keeper_stop(
    stop_rx: &mut tokio::sync::oneshot::Receiver<anyhow::Error>,
    keeper_stopping: bool,
    keeper_stopped: bool,
) {
    wait_for_keeper_stop_for(stop_rx, keeper_stopping, keeper_stopped, KEEPER_STOP_WAIT).await;
}

async fn stop_remaining_after_cancel(pids: &Mutex<Vec<cli::ProcessRoot>>, run_stopped: bool) {
    if cfg!(windows) && run_stopped {
        terminate_processes(pids).await;
    }
}

async fn terminate_processes(pids: &Mutex<Vec<cli::ProcessRoot>>) {
    let roots = live_pids(pids);
    cli::kill_process_trees(&roots).await;
}

struct JobState {
    state_may_change: Arc<AtomicBool>,
    checkpointed: Arc<AtomicBool>,
    started_session_id: Arc<Mutex<Option<String>>>,
    transcript_span: Arc<Mutex<Option<loka_shared::transcripts::TranscriptSpan>>>,
    pids: SpawnedPids,
    progress: Arc<Mutex<RunProgress>>,
    steer: Option<cli::SteerReceiver>,
    stages: Arc<Mutex<Stages>>,
    keys_changed: Arc<Notify>,
    events: EventSink,
    live: Option<LiveSink>,
    lease_check: crate::github_gate::LeaseCheck,
    repo_check: crate::github_gate::RepoCheck,
    grant_claim: crate::host_exec::Claim,
    grant_refresh: crate::host_exec::Refresh,
    rules_refresh: crate::cmd_hub::RulesRefresh,
}

fn grant_claim(api: &Arc<dyn RunnerTransport>, lease_id: Uuid) -> crate::host_exec::Claim {
    let api = api.clone();
    Arc::new(move |grant| {
        let api = api.clone();
        Box::pin(async move { tokio::time::timeout(GATE_LEASE_WAIT, api.claim_host_grant(lease_id, grant)).await.ok().and_then(Result::ok) })
    })
}

fn gate_lease_check(api: &Arc<dyn RunnerTransport>) -> crate::github_gate::LeaseCheck {
    let api = api.clone();
    Arc::new(move |lease_id| {
        let api = api.clone();
        Box::pin(async move {
            match tokio::time::timeout(GATE_LEASE_WAIT, api.heartbeat_lease(lease_id, None)).await {
                Ok(Ok(Some(_))) => Some(true),
                Ok(Ok(None)) => Some(false),
                _ => None,
            }
        })
    })
}

fn gate_repo_check(api: &Arc<dyn RunnerTransport>) -> crate::github_gate::RepoCheck {
    let api = api.clone();
    Arc::new(move |lease_id| {
        let api = api.clone();
        Box::pin(async move {
            let beat = LeaseBeat::default();
            tokio::time::timeout(GATE_LEASE_WAIT, api.heartbeat_lease(lease_id, Some(&beat)))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|steers| steers.repo.map(|repo| (repo, steers.base_branch)))
        })
    })
}

fn grant_refresh(api: &Arc<dyn RunnerTransport>) -> crate::host_exec::Refresh {
    let api = api.clone();
    Arc::new(move |lease_id| {
        let api = api.clone();
        Box::pin(async move {
            let beat = LeaseBeat::default();
            tokio::time::timeout(GATE_LEASE_WAIT, api.heartbeat_lease(lease_id, Some(&beat)))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|steers| steers.host_grants)
        })
    })
}

fn rules_refresh(api: &Arc<dyn RunnerTransport>) -> crate::cmd_hub::RulesRefresh {
    let api = api.clone();
    Arc::new(move |lease_id| {
        let api = api.clone();
        Box::pin(async move {
            let beat = LeaseBeat::default();
            tokio::time::timeout(GATE_LEASE_WAIT, api.heartbeat_lease(lease_id, Some(&beat)))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|steers| steers.command_rules)
        })
    })
}
async fn execute_job_inner(
    api: &dyn RunnerTransport,
    root: &Path,
    job: &RunnerJob,
    storage: Option<&RunnerStorage>,
    warm: &Pool,
    state: JobState,
    event_drain: &mut Option<tokio::task::JoinHandle<()>>,
) -> Result<ExecutionOutcome> {
    let JobState { state_may_change, checkpointed, started_session_id, transcript_span, pids, progress, steer, stages, keys_changed, events, live, lease_check, repo_check, grant_claim, grant_refresh, rules_refresh } = state;
    let claimed_at = SystemTime::now();
    let prepare_started = Instant::now();
    if CHAT_KINDS.contains(&job.kind.as_str()) {
        tracing::debug!(run_id = %job.run_id, agent_id = %job.agent_id, kind = %job.kind, "Executing runner job");
    } else {
        info!(run_id = %job.run_id, agent_id = %job.agent_id, kind = %job.kind, cli = %job.cli, "Executing runner job");
    }
    if job.kind == loka_shared::pr_actions::KIND {
        return pr_action_job(job).await;
    }
    if job.kind == loka_shared::script_schedules::KIND {
        return script_schedule_job(root, job).await;
    }
    if job.kind == loka_shared::conditional_schedules::CHECK_RUN_KIND {
        return conditional_schedule_job(api, root, job).await;
    }
    if job.kind == "publish" {
        let published = publish_job(root, job).await;
        stages.lock().unwrap().run_ms = Some(prepare_started.elapsed().as_millis());
        return published;
    }
    if !job.lean && job.command_rules.as_ref().is_some_and(|policy| crate::cmd_hub::rules_unenforced(&job.cli, policy)) {
        bail!(crate::cmd_hub::RULES_NOT_STARTED);
    }
    if !job.lean && crate::claude::sandbox::refuses_work(crate::claude::sandbox::mode()) {
        bail!(crate::claude::sandbox::WORK_NOT_STARTED);
    }
    let room_answer = job.room_answer || loka_shared::world::room_answer_workspace_key(&job.workspace.key);
    let own_device = cfg!(target_os = "macos") && storage.is_none();
    let local_auth = crate::omp::local_auth_models(job, own_device, room_answer)?;
    let omp_models = local_auth.as_ref().map(|auth| auth.models().to_string()).or_else(|| job.omp_models.clone());
    let work_root = root.to_path_buf();
    let base_workspace = if job.kind == "direct" {
        shared_folder(root, &job.workspace.key)?
    } else {
        prepare_workspace(&work_root, &job.workspace).await?
    };
    let mut detached_review = None;
    let workspace = if job.kind == "review" && job.workspace.detached_review {
        let workspaces_root = work_root.join("workspaces");
        let checkouts_root = crate::quest_storage::Layout::runner(&work_root).checkouts;
        let review_dir = crate::git::workspace::detached_review_path(&checkouts_root, &base_workspace, job.task_id, job.session_id);
        ensure_contained(&workspaces_root, &review_dir).await?;
        match crate::git::workspace::prepare_detached_review_worktree(&base_workspace, &review_dir).await? {
            Some(detached) => {
                info!(session = %job.session_id, head_sha = %detached.head_sha, path = %detached.path.display(), "Prepared detached review worktree");
                let path = detached.path.clone();
                detached_review = Some(detached);
                path
            }
            None => base_workspace,
        }
    } else {
        base_workspace
    };
    progress
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_workspace(workspace.clone());
    if let ("task" | "followup", Some(repo)) = (job.kind.as_str(), job.workspace.repo.as_deref()) {
        build_cache::seed_quest(&work_root, repo, &workspace).await;
    }
    let Some(adapter) = cli::registry().for_cli(&job.cli) else {
        bail!("local runners support Claude, Codex, Cursor, OpenCode and omp jobs");
    };
    if storage.is_some() && !adapter.capabilities().supports_checkpointed_storage {
        bail!("checkpointed runners support Claude and omp jobs only");
    }
    adapter.validate_runner_environment()?;
    let mut granted = job.environment.clone();
    let mut vault_values = Vec::new();
    if let Some(name) = job.vault_refs.keys().next() {
        if storage.is_some() || !cfg!(target_os = "macos") {
            return Err(vault_refs::failure(name, "vault references are read only on their owner's own Mac."));
        }
        let resolved = vault_refs::Resolver::new(vault_refs::find_op()).resolve(&job.vault_refs).await?;
        vault_values.extend(resolved.values().cloned());
        granted.extend(resolved);
    }
    let mut skills = if room_answer { Vec::new() } else { materialize_skills(&work_root, job).await? };
    let browser = (!room_answer).then(|| browser_grant(job, storage.is_none() && browser_ready())).flatten();
    if let Some(grant) = browser {
        skills.push(materialize_browser(root, job, grant).await?);
    }
    let apps_launcher = (!room_answer && storage.is_none() && crate::apps::wanted(&job.kind) && crate::apps::allowed())
        .then(|| crate::apps::launcher(job.agent_id))
        .flatten();
    if let Some(launcher) = &apps_launcher {
        let dir = secure_create_dir(&root.join("skills"), Path::new(&job.session_id.to_string()), false).await?;
        let path = dir.join("apps.md");
        let body = crate::apps::skill(launcher);
        tokio::fs::write(&path, &body).await?;
        skills.push(MaterializedSkill {
            name: "apps".to_string(),
            description: skill_description("", &body),
            path,
        });
    }
    let screen = !room_answer && storage.is_none() && crate::screen::wanted(&job.kind) && crate::screen::allowed();
    let screen_launcher = if screen { crate::screen::launcher(job.agent_id) } else { None };
    if let Some(launcher) = &screen_launcher {
        let dir = secure_create_dir(&root.join("skills"), Path::new(&job.session_id.to_string()), false).await?;
        let path = dir.join("screen.md");
        let body = crate::screen::skill(launcher);
        tokio::fs::write(&path, &body).await?;
        skills.push(MaterializedSkill {
            name: "screen".to_string(),
            description: skill_description("", &body),
            path,
        });
    }
    let skill_paths: Vec<PathBuf> = skills.iter().map(|skill| skill.path.clone()).collect();
    let images = materialize_images(&work_root, job).await?;
    let (file_paths, files_note) = materialize_files(&work_root, job).await?;
    let mut sent = job.context_sent.clone();
    let prompt = match files_note {
        Some(note) => format!("{}\n\n{note}", job.prompt.as_str()),
        None => job.prompt.clone(),
    };
    let prompt = match &job.setup_scan {
        Some(request) => {
            if job.kind != "aside" || storage.is_some() {
                bail!("setup suggestions only run on their owner's own Mac");
            }
            let request = request.clone();
            let skip = root.to_path_buf();
            let digest = tokio::task::spawn_blocking(move || crate::setup_scan::digest(&request, &skip)).await?;
            format!("{prompt}\n\n{digest}")
        }
        None => prompt,
    };
    let prompt = match matches!(job.kind.as_str(), "task" | "followup" | "direct" | "review" | "quick")
        .then(|| {
            let host: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
            crate::key_proxy::prompt_note(
                &job.cli,
                job.provider_keys.keys().chain(granted.keys()).map(String::as_str).chain(host.iter().map(String::as_str)),
            )
        })
        .flatten()
    {
        Some(note) => format!("{prompt}\n\n{note}"),
        None => prompt,
    };
    let prompt = match (!job.lean).then(|| crate::cmd_hub::prompt_note(&job.cli, &granted)).flatten() {
        Some(note) => format!("{prompt}\n\n{note}"),
        None => prompt,
    };
    let prompt = match job.command_rules.as_ref().filter(|policy| !job.lean && !policy.is_empty()).and_then(|_| crate::cmd_hub::rules_note(&job.cli)) {
        Some(note) => format!("{prompt}\n\n{note}"),
        None => prompt,
    };
    let prompt = prompt_with_skills(&prompt, &skills, storage.filter(|_| !room_answer), &mut sent);
    let mut environment = filtered_environment(&granted, storage.is_some())?;
    let live_rules_enabled = !job.lean
        && matches!(job.kind.as_str(), "task" | "followup" | "direct" | "review" | "quick")
        && loka_shared::command_rules::enforced_for(&job.cli)
        && crate::cmd_hub::get().is_some();
    if let Some(policy) = job
        .command_rules
        .as_ref()
        .filter(|policy| !job.lean && !policy.is_empty() && loka_shared::command_rules::enforced_for(&job.cli))
    {
        environment.insert(loka_shared::command_rules::ENV.to_string(), serde_json::to_string(policy)?);
    }
    if live_rules_enabled {
        environment.insert(crate::cmd_hub::LIVE_RULES_ENV.to_string(), "1".to_string());
    }
    let _rules_run = live_rules_enabled.then(|| {
        crate::cmd_hub::OpenRulesRun::new(
            job.lease_id,
            job.command_rules.clone().unwrap_or_default(),
            pids.clone(),
            Some(rules_refresh),
        )
    });
    if !job.lean && !job.approved_actions.is_empty() {
        environment.insert(loka_shared::approvals::ENV.to_string(), serde_json::to_string(&job.approved_actions)?);
    }
    let provided = provided_environment();
    for (name, value) in &provided {
        environment.entry(name.clone()).or_insert_with(|| value.clone());
    }
    if room_answer {
        environment.insert(cli::ROOM_ANSWER_ENV.into(), "1".into());
    }
    let has_screen = screen_launcher.is_some();
    add_gate_environment(&mut environment, root, job, browser, screen_launcher, apps_launcher);
    let browser_run = browser.map(|grant| OpenBrowserRun::new(job.lease_id, grant, pids.clone()));
    let mut github_has_repo = job.workspace.repo.is_some();
    let screen_run = has_screen.then(|| OpenScreenRun::new(job.lease_id, job.agent_id, pids.clone()));
    let github_run = match github_brokered(job, room_answer, storage.is_none(), &environment) {
        Some(gate) => {
            environment.extend(gate);
            let grant = crate::github_gate::grant_for(&workspace, job.workspace.repo.as_deref(), job.workspace.base_branch.as_deref()).await;
            github_has_repo = grant.repo.is_some();
            Some(
                crate::github_gate::OpenRun::new(job.lease_id, grant, pids.clone(), Some(lease_check.clone()))
                    .with_repo_check(repo_check),
            )
        }
        None => None,
    };
    let prompt = if github_run.is_some() {
        let note = if github_has_repo {
            crate::github_gate::PROMPT_NOTE
        } else {
            crate::github_gate::PROMPT_NOTE_NO_REPO
        };
        format!("{prompt}\n\n{note}")
    } else {
        prompt
    };
    let (host_run, host_notes) = host_access(
        job,
        &workspace,
        own_device && !room_answer,
        &mut environment,
        HostWiring { pids: pids.clone(), check: lease_check.clone(), claim: grant_claim, refresh: grant_refresh, keys: granted.clone() },
    )
    .await;
    let mut prompt = host_notes.into_iter().fold(prompt, |prompt, note| format!("{prompt}\n\n{note}"));
    if matches!(job.kind.as_str(), "task" | "followup") {
        if let Some(prior) = &job.prior_workspace {
            let relative = validated_relative_path(&prior.key)?;
            let workspaces = work_root.join("workspaces");
            let candidate = workspaces.join(relative);
            let mounted = cli::confine_prior_quest_dir(&workspaces, prior.task_id, &candidate, &workspace)?;
            if let Some(dir) = &mounted {
                environment.insert(cli::PRIOR_QUEST_DIR_ENV.to_string(), dir.display().to_string());
            }
            let note = cli::prior_quest_prompt_note(
                prior.task_id,
                &prior.title,
                prior.pr_url.as_deref(),
                prior.branch.as_deref(),
                mounted.as_deref(),
            );
            prompt = format!("{prompt}\n\n{note}");
        }
    }
    if std::env::var_os("COMPOSE_PROJECT_NAME").is_none() {
        environment
            .entry("COMPOSE_PROJECT_NAME".into())
            .or_insert_with(|| compose_project_name(&job.workspace.key));
    }
    let vertex_adc = vertex_adc_file(job, &environment, own_device, room_answer, local_auth.is_some())?;
    let vertex_broker = match vertex_adc {
        Some(path) => Some(crate::vertex_broker::VertexBroker::prepare_for_run(path, &job.model, &environment)?),
        None => None,
    };
    if vertex_broker.is_some() || local_auth.is_some() {
        environment.remove("GOOGLE_APPLICATION_CREDENTIALS");
    }
    let vertex_denied = job
        .vertex_adc_denied
        .as_deref()
        .zip(job.environment.get("GOOGLE_APPLICATION_CREDENTIALS"))
        .filter(|_| vertex_broker.is_none() && local_auth.is_none())
        .map(|(reason, path)| (reason.to_string(), path.clone()));
    let upload_dir = if storage.is_none() && matches!(job.kind.as_str(), "task" | "followup") {
        let dir = secure_create_dir(root, &Path::new(crate::browser::MEDIA_DIR).join(job.agent_id.to_string()), false).await?;
        media::prune(&dir);
        Some(dir)
    } else {
        None
    };
    let media_roots = media::MediaRoots {
        work: workspace.clone(),
        upload_dir,
        extra: extra_media_roots(job, &workspace, storage.is_some()),
    };
    let delivery = crate::world::kit::tool_delivery(&job.cli, &job.model, &environment).await;
    let mcp_lease = exposes_world_tools(job).then(|| OpenMcpLease::new(job, pids.clone(), media_roots, delivery));
    let mut hub_registration = None;
    let mut hub_values = Vec::new();
    let mcp_config_json = if job.kind == "aside" && !job.world_tools {
        None
    } else {
        let mut servers = runner_mcp_servers(job, root)?;
        crate::mcp_hub::pin_sign_in_dirs(&mut servers, &sign_in_home(root, job));
        if let Some(hub) = crate::mcp_hub::get() {
            let prepared = hub
                .prepare(
                    crate::mcp_hub::Job {
                        isolation: crate::mcp_hub::isolation_for(job.owner_id, job.agent_id),
                        agent: job.agent_id,
                        cwd: &workspace,
                        pids: pids.clone(),
                        passthrough: &["world"],
                        tools: delivery,
                    },
                    &servers,
                )
                .await?;
            servers = prepared.servers;
            collect_json_strings(&Value::Object(servers.clone()), &mut hub_values);
            if let Some(registration) = prepared.registration {
                hub_values.extend(registration.secrets().iter().cloned());
                hub_registration = Some(registration);
            }
        } else {
            crate::mcp_hub::strip_shared(&mut servers);
        }
        Some(json!({ "mcpServers": servers }).to_string())
    };
    let keys_watch = hub_registration.as_ref().map(|registration| {
        let revoke = registration.revoker();
        let keys_changed = keys_changed.clone();
        tokio::spawn(async move {
            keys_changed.notified().await;
            revoke.revoke().await;
        })
    });
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let upload = events.clone();
    let mut secret_values = redaction_values(job);
    secret_values.extend(hub_values);
    secret_values.extend(provided.values().cloned());
    secret_values.extend(vault_values);
    if let Some(broker) = &vertex_broker {
        secret_values.extend(broker.secret_values());
    }
    let secrets = Redactor::new(secret_values);
    progress
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_redactor(secrets.clone());
    let _active_job_secrets = crate::transcripts::redact::ActiveJobSecretsGuard::register(job.lease_id, &secrets);
    let event_secrets = secrets.clone();
    let observed_session_id = started_session_id.clone();
    let tool_timing = job.tool_timing;
    let run_kind = job.kind.clone();
    let drain_pids = pids.clone();
    let drain_progress = progress.clone();
    *event_drain = Some(tokio::spawn(async move {
        drain_events(
            event_rx,
            upload,
            live,
            run_kind,
            event_secrets,
            observed_session_id,
            drain_pids,
            drain_progress,
            tool_timing,
        )
        .await;
    }));
    let opts = CliOptions {
        working_dir: &workspace,
        prompt: &prompt,
        system_prompt: job.system_prompt.as_deref(),
        allowed_tools: None,
        max_turns: job.max_turns,
        model: &job.model,
        mcp_config_json,
        session_id: job.cli_session_id.as_deref(),
        resume: job.resume,
        event_tx: Some(event_tx),
        image_paths: images,
        fork: job.fork,
        lean: job.lean,
        effort: job.effort.as_deref(),
        fast: job.fast,
        environment,
        mcp_has_secrets: job.kind != "aside",
        sensitive: false,
        rewind_to: job.rewind_to.as_deref(),
        approval: cli::Approval::parse(job.approval.as_deref()),
        steer: steer.map(cli::SteerSlot::new).unwrap_or_default(),
        omp_models,
        provider_keys: job.provider_keys.clone(),
        readable_files: readable_files_for_job(job, &skill_paths, &file_paths),
    };
    state_may_change.store(true, Ordering::Release);
    stages.lock().unwrap().prepare_ms = Some(prepare_started.elapsed().as_millis());
    let transcript_start = crate::transcripts::capture_start(
        &job.cli,
        if job.resume && !job.fork && job.rewind_to.is_none() {
            job.cli_session_id.as_deref()
        } else {
            None
        },
    )
    .await;
    if let Some(start) = &transcript_start {
        *transcript_span.lock().unwrap() = Some(start.initial_span());
    }
    let run_started = Instant::now();
    let compacting = cli::compaction_run(&job.cli, &opts);
    if compacting {
        warm.evict(job.session_id).await;
    }
    let compact_first = job_compacts_first(job);
    if compact_first {
        warm.evict(job.session_id).await;
    }
    let warm_turn = (job.kind == "turn" && job.lean
        || job.kind == "direct" && adapter.capabilities().warm_direct_sessions)
        && job.rewind_to.is_none()
        && !compacting
        && !compact_first
        && local_auth.is_none()
        && warm::supports_model(&job.cli, opts.model)
        && (!job.metered || warm::reports_usage(&job.cli))
        && warm.enabled();
    let cli = async {
        if warm_turn {
            let (result, timing) = match warm.turn(&job.cli, job.session_id, job.previous_run_id, job.run_id, &opts).await {
                Err(e) if crate::acp::is_unoffered(&e) => return cli::run(&job.cli, opts).await,
                other => other?,
            };
            info!(
                agent_id = %job.agent_id,
                backend = %job.cli,
                spawned = timing.spawned,
                spawn_ms = timing.spawn_ms,
                first_output_ms = ?timing.first_output_ms,
                result_ms = ?timing.result_ms,
                tool_calls = timing.tool_calls,
                "Turn timing"
            );
            let labels = [("backend", job.cli.as_str()), ("start", if timing.spawned { "cold" } else { "warm" })];
            if let Some(ms) = timing.first_output_ms {
                loka_shared::telemetry::observe("turn_first_output_seconds", &labels, ms as f64 / 1000.0);
            }
            if let Some(ms) = timing.result_ms {
                loka_shared::telemetry::observe("turn_result_seconds", &labels, ms as f64 / 1000.0);
            }
            Ok(result)
        } else {
            cli::run_compacting(&job.cli, opts, compact_first).await
        }
    };
    let broker_for_redaction = vertex_broker.clone();
    let mut cli = Box::pin(cli::record_spawns(pids.clone(), async {
        match (local_auth, vertex_broker) {
            (Some(auth), _) => auth.run(cli).await,
            (None, Some(plan)) => crate::vertex_broker::scope_plan(plan, cli).await,
            (None, None) => cli.await,
        }
    }));
    let outcome = (&mut cli).await;
    drop(cli);
    drop(mcp_lease);
    drop(browser_run);
    drop(screen_run);
    drop(github_run);
    drop(host_run);
    if let Some(watch) = keys_watch {
        watch.abort();
    }
    drop(hub_registration);
    finish_event_drain(event_drain).await;
    let final_sid = select_session_id(
        outcome
            .as_ref()
            .ok()
            .and_then(|res| res.session_id.clone())
            .or_else(|| started_session_id.lock().unwrap().clone()),
        job.cli_session_id.as_deref(),
        job.resume,
        job.fork || job.rewind_to.is_some(),
    );
    if let Some(span) = crate::transcripts::capture_span_async(
        &job.cli,
        final_sid.as_deref(),
        transcript_start.as_ref(),
    )
    .await
    {
        *transcript_span.lock().unwrap() = Some(span);
    }
    stages.lock().unwrap().run_ms = Some(run_started.elapsed().as_millis());
    if let Some(storage) = storage {
        let checkpoint_started = Instant::now();
        let session_id = final_sid
            .clone()
            .or_else(|| started_session_id.lock().unwrap().clone())
            .filter(|_| storage.keeps_sessions_of(&job.cli));
        storage
            .checkpoint(
                session_id.as_deref(),
                job.live_sessions.as_deref().map(|ids| (ids, claimed_at)),
            )
            .await?;
        stages.lock().unwrap().checkpoint_ms = Some(checkpoint_started.elapsed().as_millis());
    }
    checkpointed.store(true, Ordering::Release);
    if let Some(detached) = detached_review.take() {
        detached.cleanup().await;
    }
    let secrets = match &broker_for_redaction {
        Some(broker) => secrets.extended(broker.secret_values()),
        None => secrets,
    };
    drop(broker_for_redaction);
    let mut result = outcome.map_err(|error| {
        let redacted = secrets.redact(&with_vertex_denial(loka_shared::cli_errors::chain(&error), vertex_denied.as_ref()));
        match error.downcast_ref::<cli::CliExitError>() {
            Some(exit) => cli::cli_exit_error(exit.exit_code, redacted),
            None => anyhow!(redacted),
        }
    })?;
    result.output = secrets.redact(&result.output);
    let has_report = crate::world::prompts::parse_report(&result.output).is_some();
    let work_summary = match (job.kind.as_str(), job.workspace.base_branch.as_deref()) {
        ("task" | "followup", Some(base)) if job.workspace.repo.is_some() && !has_report => {
            crate::git::workspace::work_summary(&workspace, base).await
        }
        _ => None,
    }
    .map(|summary| secrets.redact(&summary));
    let (publish_pr_state, pr_url, pr_number, checked_pr_url) = match job.kind.as_str() {
        "followup" if job.workspace.repo.is_some() => {
            let observed = match job.publish.as_ref() {
                Some(publish) => match tracked_publish_pr(publish).ok().flatten() {
                    Some(tracked) => (crate::git::github::tracked_pr_sync(&workspace, claimed_at, tracked).await
                        == loka_shared::runners::PrSync::Merged)
                        .then(|| (tracked.url().to_string(), i64::from(tracked.number()))),
                    None => None,
                },
                None => None,
            };
            if let Some((url, number)) = observed {
                (Some("merged".to_string()), Some(url.clone()), Some(number), Some(url))
            } else if has_report {
                let sync = crate::git::github::pr_sync(&workspace, claimed_at).await;
                let state = if sync == loka_shared::runners::PrSync::Merged {
                    None
                } else {
                    sync.report().map(str::to_string)
                };
                (state, None, None, None)
            } else {
                (None, None, None, None)
            }
        }
        _ => (None, None, None, None),
    };
    let verify_result = if job.persistent_mode && matches!(job.kind.as_str(), "task" | "followup") {
        match job.verify_command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(cmd) => Some(run_verify_command(job, &workspace, cmd, &secrets).await),
            None => None,
        }
    } else {
        None
    };
    Ok(ExecutionOutcome {
        result,
        pr_url,
        pr_number,
        publish_pr_state,
        checked_pr_url,
        publish_pr_checked_at: None,
        work_summary,
        context_sent: Some(sent),
        published_head: None,
        verify_result,
    })
}

async fn pr_action_job(job: &RunnerJob) -> Result<ExecutionOutcome> {
    use loka_shared::pr_actions::Outcome;
    let outcome = match job.pr_action.as_ref() {
        Some(action) => crate::pr_actions::perform(&crate::pr_actions::Gh, action).await,
        None => Outcome::failed("this job carried no pull request action"),
    };
    Ok(ExecutionOutcome {
        result: crate::cli::CliResult {
            output: serde_json::to_string(&outcome)?,
            session_id: None,
            cost_usd: 0.0,
            exit_code: 0,
            usage: crate::cli::Usage::default(),
            checkpoint: None,
        },
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        work_summary: None,
        published_head: None,
        context_sent: None,
        verify_result: None,
    })
}

async fn script_schedule_job(root: &Path, job: &RunnerJob) -> Result<ExecutionOutcome> {
    use loka_shared::script_schedules::ScriptResult;
    let outcome = if !loka_shared::platform::SUPPORTS_SCRIPT_SCHEDULES {
        ScriptResult::terminal_failure("Script schedules are not supported on Windows yet.")
    } else {
        match job.script_schedule.as_ref() {
            Some(script_job) => {
                let blocked = crate::cmd_hub::policy_for_lease(job.lease_id)
                    .or_else(|| job.command_rules.clone())
                    .and_then(|policy| loka_shared::command_rules::check(&policy, &script_job.spec.command).err());
                if let Some(blocked) = blocked {
                    ScriptResult::terminal_failure(format!("Loka blocked this command: {blocked}"))
                } else {
                    if job.workspace.repo.is_none()
                        && script_job.spec.cwd.as_deref() == Some(job.workspace.key.as_str())
                    {
                        let _ = prepare_workspace(root, &job.workspace).await;
                    }
                    crate::script_schedules::run_with(script_job, Some(&root.join("workspaces")), &job.environment).await
                }
            }
            None => ScriptResult::terminal_failure("this job carried no script schedule"),
        }
    };
    Ok(ExecutionOutcome {
        result: crate::cli::CliResult {
            output: serde_json::to_string(&outcome)?,
            session_id: None,
            cost_usd: 0.0,
            exit_code: 0,
            usage: crate::cli::Usage::default(),
            checkpoint: None,
        },
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        work_summary: None,
        published_head: None,
        context_sent: None,
        verify_result: None,
    })
}

async fn conditional_schedule_job(api: &dyn RunnerTransport, root: &Path, job: &RunnerJob) -> Result<ExecutionOutcome> {
    use loka_shared::conditional_schedules::{CheckConfig, CheckOutcome};
    let outcome = if !loka_shared::platform::SUPPORTS_CONDITIONAL_SCHEDULES {
        CheckOutcome::failed("Conditional schedules are not supported on Windows yet.")
    } else {
        match job.conditional_schedule.as_ref() {
        None => CheckOutcome::failed("this job carried no conditional schedule"),
        Some(check_job) => match &check_job.config {
            CheckConfig::Http(spec) => {
                crate::conditional_schedules::run_http(
                    spec,
                    &check_job.resolved_headers,
                    &check_job.redact_secrets,
                    check_job.is_cloud,
                )
                .await
            }
            CheckConfig::Tool(spec) => {
                if spec.is_world_tool() {
                    let request = json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": spec.tool_name, "arguments": spec.tool_args }
                    });
                    let call_fut = api.mcp(job.lease_id, &job.mcp_token, &request);
                    match tokio::time::timeout(Duration::from_secs(spec.timeout_secs), call_fut).await {
                        Err(_) => {
                            let mut out = CheckOutcome::failed(format!("Loka tool {} timed out after {}s", spec.tool_name, spec.timeout_secs));
                            out.timed_out = true;
                            out
                        }
                        Ok(Err(err)) | Ok(Ok(McpReply::Offline(err))) => {
                            CheckOutcome::failed(format!("Loka tool call failed: {}", loka_shared::cli_errors::chain(&err)))
                        }
                        Ok(Ok(McpReply::Rejected(status))) => {
                            CheckOutcome::failed(format!("Loka tool call refused with HTTP {status}"))
                        }
                        Ok(Ok(McpReply::NoContent)) => {
                            CheckOutcome::failed("Loka tool returned no content".to_string())
                        }
                        Ok(Ok(McpReply::Body(body))) => match serde_json::from_slice::<Value>(&body) {
                            Ok(val) => crate::conditional_schedules::outcome_from_jsonrpc(&val, &check_job.redact_secrets),
                            Err(err) => CheckOutcome::failed(format!("Loka tool returned unreadable JSON: {err}")),
                        },
                    }
                } else {
                    let server_name = spec.mcp_server.as_deref().unwrap_or("");
                    match check_job.mcp_definition.as_ref() {
                        None => CheckOutcome::failed(format!("MCP server '{server_name}' is not equipped on this agent")),
                        Some(def) => {
                            let sign_in = sign_in_home(root, job);
                            crate::conditional_schedules::run_mcp_tool(
                                server_name,
                                def,
                                spec,
                                &check_job.redact_secrets,
                                check_job.is_cloud,
                                Some(&sign_in),
                            )
                            .await
                        }
                    }
                }
            }
        },
        }
    };
    Ok(ExecutionOutcome {
        result: crate::cli::CliResult {
            output: serde_json::to_string(&outcome)?,
            session_id: None,
            cost_usd: 0.0,
            exit_code: 0,
            usage: crate::cli::Usage::default(),
            checkpoint: None,
        },
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        work_summary: None,
        published_head: None,
        context_sent: None,
        verify_result: None,
    })
}
async fn publish_job(root: &Path, job: &RunnerJob) -> Result<ExecutionOutcome> {
    let publish = job
        .publish
        .as_ref()
        .ok_or_else(|| anyhow!("publish metadata is required"))?;
    let repo = validate_repo(&publish.repo)?;
    validate_git_ref(&publish.base_branch)?;
    if job.workspace.repo.as_deref() != Some(repo) {
        bail!("publish repository does not match the workspace");
    }
    let workspace = prepare_workspace(root, &job.workspace).await?;
    if !workspace.join(".git").exists() {
        return Ok(ExecutionOutcome {
            result: crate::cli::CliResult {
                output: "No git checkout in this quest folder, nothing to publish".into(),
                session_id: job.cli_session_id.clone(),
                cost_usd: 0.0,
                exit_code: 0,
                usage: crate::cli::Usage::default(),
                checkpoint: None,
            },
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            work_summary: None,
            context_sent: None,
            published_head: None,
            verify_result: None,
        });
    }
    let mut recorded_pr_open_at = None;
    let tracked_pr = tracked_publish_pr(publish)?;
    let tracked_pr_matches_workspace = tracked_pr.is_some_and(|tracked| tracked.repo().eq_ignore_ascii_case(repo));
    let mut tracked_pr_state = None;
    let mut tracked_pr_checked_at = None;
    if let Some(tracked) = tracked_pr {
        let checked_at = chrono::Utc::now();
        let state = crate::git::github::pr_state(&workspace, tracked).await?;
        if state == "OPEN" {
            recorded_pr_open_at = Some(checked_at);
        }
        tracked_pr_state = Some(state.clone());
        tracked_pr_checked_at = Some(checked_at);
        if !tracked_pr_matches_workspace {
            let state = state.to_lowercase();
            return Ok(ExecutionOutcome {
                result: crate::cli::CliResult {
                    output: format!("Pull request #{} belongs to the quest's earlier repository, nothing to publish", tracked.number()),
                    session_id: job.cli_session_id.clone(),
                    cost_usd: 0.0,
                    exit_code: 0,
                    usage: crate::cli::Usage::default(),
                    checkpoint: None,
                },
                pr_url: Some(tracked.url().to_string()),
                pr_number: Some(i64::from(tracked.number())),
                publish_pr_state: Some(state.clone()),
                checked_pr_url: Some(tracked.url().to_string()),
                publish_pr_checked_at: matches!(state.as_str(), "open" | "closed").then_some(checked_at),
                work_summary: None,
                context_sent: None,
                published_head: None,
                verify_result: None,
            });
        }
    }
    let quest_branch = job
        .workspace
        .branch
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&publish.branch);
    let committed = crate::git::workspace::commit_for_publish(&workspace, repo, &publish.commit_message, publish.other_writer.as_deref()).await?;
    let mut carried = None;
    if let (Some(tracked), Some(state)) = (tracked_pr, tracked_pr_state.as_deref()) {
        match crate::git::github::carry_past_recorded_pr(
            &workspace,
            &publish.base_branch,
            quest_branch,
            i64::from(tracked.number()),
            Some(state),
            None,
        )
        .await?
        {
            crate::git::github::RecordedPr::Open => {}
            crate::git::github::RecordedPr::Final { state, carried: None } => {
                return Ok(ExecutionOutcome {
                    result: crate::cli::CliResult {
                        output: format!("Pull request #{} is already {state}, nothing new to publish", tracked.number()),
                        session_id: job.cli_session_id.clone(),
                        cost_usd: 0.0,
                        exit_code: 0,
                        usage: crate::cli::Usage::default(),
                        checkpoint: None,
                    },
                    pr_url: Some(tracked.url().to_string()),
                    pr_number: Some(i64::from(tracked.number())),
                    publish_pr_state: Some(state.clone()),
                    checked_pr_url: Some(tracked.url().to_string()),
                    publish_pr_checked_at: tracked_pr_checked_at.filter(|_| state == "closed"),
                    work_summary: None,
                    context_sent: None,
                    published_head: None,
                    verify_result: None,
                });
            }
            crate::git::github::RecordedPr::Final { state, carried: Some(branch) } => {
                carried = Some((
                    branch,
                    crate::git::github::follow_up_body(&publish.pr_body, i64::from(tracked.number()), &state),
                    tracked.url().to_string(),
                ));
            }
        }
    }
    let ahead = crate::git::workspace::ahead_of_fresh_base(&workspace, &publish.base_branch).await?;
    if tracked_pr.is_none() && !ahead {
        let checked_at = chrono::Utc::now();
        let recovered = match publish.recovery_branch.as_deref() {
            Some(branch) => crate::git::github::recover_pr(&workspace, repo, branch, publish.reported_pr_number).await?,
            None => None,
        };
        if let Some(recovered) = recovered {
            let state = recovered.state.to_lowercase();
            let recovered_url = recovered.info.url;
            return Ok(ExecutionOutcome {
                result: crate::cli::CliResult {
                    output: format!("Found pull request #{} for this quest's branch", recovered.info.number),
                    session_id: job.cli_session_id.clone(),
                    cost_usd: 0.0,
                    exit_code: 0,
                    usage: crate::cli::Usage::default(),
                    checkpoint: None,
                },
                pr_url: Some(recovered_url.clone()),
                pr_number: Some(i64::from(recovered.info.number)),
                publish_pr_state: Some(state.clone()),
                checked_pr_url: Some(recovered_url),
                publish_pr_checked_at: matches!(state.as_str(), "open" | "closed").then_some(checked_at),
                work_summary: None,
                context_sent: None,
                published_head: None,
                verify_result: None,
            });
        }
        return Ok(ExecutionOutcome {
            result: crate::cli::CliResult {
                output: "Nothing to publish".to_string(),
                session_id: job.cli_session_id.clone(),
                cost_usd: 0.0,
                exit_code: 0,
                usage: crate::cli::Usage::default(),
                checkpoint: None,
            },
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            work_summary: None,
            context_sent: None,
            published_head: None,
            verify_result: None,
        });
    }
    if let Some(tracked) = tracked_pr.filter(|_| !ahead) {
        let url = tracked.url().to_string();
        let number = i64::from(tracked.number());
        return Ok(ExecutionOutcome {
            result: crate::cli::CliResult {
                output: format!("Nothing new to publish, keeping pull request #{number}"),
                session_id: job.cli_session_id.clone(),
                cost_usd: 0.0,
                exit_code: 0,
                usage: crate::cli::Usage::default(),
                checkpoint: None,
            },
            pr_url: Some(url.clone()),
            pr_number: Some(number),
            publish_pr_state: recorded_pr_open_at.as_ref().map(|_| "open".to_string()),
            checked_pr_url: recorded_pr_open_at.as_ref().map(|_| url),
            publish_pr_checked_at: recorded_pr_open_at,
            work_summary: None,
            context_sent: None,
            published_head: None,
            verify_result: None,
        });
    }
    let mut publish_pr_state = None;
    let mut pushed_to_pr = false;
    let target = crate::git::workspace::PublishTarget {
        repo,
        base: &publish.base_branch,
        onto: &publish.base_branch,
        quest_branch,
    };
    let pr = if let Some((branch, _, _)) = &carried {
        crate::git::workspace::publish_commits(&workspace, &committed.carried(), &target, branch).await?;
        None
    } else if ahead {
        let branch = crate::git::workspace::publish_branch(&workspace, Some(quest_branch)).await?;
        if branch == publish.base_branch {
            bail!("publish workspace is on the base branch");
        }
        crate::git::workspace::publish_commits(&workspace, &committed, &target, &branch).await?;
        let tracked = tracked_pr.filter(|_| tracked_pr_matches_workspace);
        let hint = tracked.map(|tracked| i64::from(tracked.number())).or(publish.reported_pr_number);
        let on_branch = crate::git::github::recover_pr(&workspace, repo, &branch, hint)
            .await?
            .filter(|found| found.state == "OPEN")
            .map(|found| found.info);
        pushed_to_pr = on_branch.as_ref().is_some_and(|found| tracked.is_none_or(|tracked| found.number == tracked.number()));
        match tracked {
            Some(tracked) => Some(crate::git::github::PrInfo { url: tracked.url().to_string(), number: tracked.number() }),
            None => on_branch,
        }
    } else {
        None
    };
    if let Err(error) = run_git(
        &workspace,
        &[
            "clean",
            "-fdX",
            "--",
            ":(glob)**/target",
            ":(glob)**/node_modules",
        ],
    )
    .await
    {
        warn!(error = %format!("{error:#}"), "Failed to clear build directories after publish");
    }
    let returned_tracked = pr
        .as_ref()
        .and_then(|pr| loka_shared::git_names::TrackedPr::parse(&pr.url));
    let kept_tracked = tracked_pr.zip(returned_tracked).is_some_and(|(tracked, returned)| tracked.same_identity(returned));
    let replaced_url = carried.as_ref().filter(|_| pr.is_some()).map(|(_, _, url)| url.clone());
    let publish_pr_checked_at = recorded_pr_open_at.filter(|_| kept_tracked && replaced_url.is_none());
    if replaced_url.is_some() {
        publish_pr_state = Some("replaced".to_string());
    } else if publish_pr_checked_at.is_some() && publish_pr_state.is_none() {
        publish_pr_state = Some("open".to_string());
    }
    Ok(ExecutionOutcome {
        result: crate::cli::CliResult {
            output: pr.as_ref().map_or_else(
                || "Nothing to publish".to_string(),
                |pr| format!("Published {}", pr.url),
            ),
            session_id: job.cli_session_id.clone(),
            cost_usd: 0.0,
            exit_code: 0,
            usage: crate::cli::Usage::default(),
            checkpoint: None,
        },
        published_head: match pushed_to_pr {
            true => crate::git::github::head_commit(&workspace).await,
            false => None,
        },
        pr_url: pr.as_ref().map(|pr| pr.url.clone()),
        pr_number: pr.as_ref().map(|pr| i64::from(pr.number)),
        publish_pr_state,
        checked_pr_url: replaced_url.or_else(|| publish_pr_checked_at.and_then(|_| returned_tracked.map(|tracked| tracked.url().to_string()))),
        publish_pr_checked_at,
        work_summary: None,
        context_sent: None,
        verify_result: None,
    })
}

const VERIFY_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const VERIFY_OUTPUT_MAX_CHARS: usize = 4_000;
const VERIFY_STREAM_MAX_BYTES: usize = 256 * 1024;
const VERIFY_STRIPPED_ENV: &[&str] = &[
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "LOKA_API_TOKEN",
    "LOKA_MCP_TOKEN",
    "KARNA_API_TOKEN",
    "KARNA_MCP_TOKEN",
    "RUNNER_TOKEN",
    "DATABASE_URL",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GOOGLE_APPLICATION_CREDENTIALS",
];

async fn read_verify_capped<R: tokio::io::AsyncRead + Unpin>(mut reader: R, cap: usize) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut out = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < cap {
                    let take = (cap - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn redact_and_clip_verify_output(raw: &str, secrets: &crate::cli::Redactor) -> String {
    let redacted = crate::transcripts::redact::redact_secret_patterns(&secrets.redact(raw));
    let trimmed = redacted.trim();
    if trimmed.chars().count() > VERIFY_OUTPUT_MAX_CHARS {
        let tail: String = trimmed
            .chars()
            .rev()
            .take(VERIFY_OUTPUT_MAX_CHARS)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("...{tail}")
    } else {
        trimmed.to_string()
    }
}

async fn run_verify_command(
    job: &RunnerJob,
    workspace: &Path,
    command: &str,
    secrets: &crate::cli::Redactor,
) -> loka_shared::runners::VerifyResult {
    if cli::Approval::parse(job.approval.as_deref()) == cli::Approval::ReadOnly {
        return loka_shared::runners::VerifyResult {
            passed: false,
            exit_code: None,
            output: "verify_command is disabled in read-only approval mode".into(),
        };
    }
    if let Some(policy) = crate::cmd_hub::policy_for_lease(job.lease_id).or_else(|| job.command_rules.clone()) {
        if let Err(blocked) = loka_shared::command_rules::check(&policy, command) {
            return loka_shared::runners::VerifyResult {
                passed: false,
                exit_code: None,
                output: format!("verify_command blocked by command rules: {blocked}"),
            };
        }
    }
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(workspace)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Err(err) = cli::configure_child_environment(&mut cmd, &BTreeMap::new()) {
        return loka_shared::runners::VerifyResult {
            passed: false,
            exit_code: None,
            output: format!("verify_command environment setup failed: {}", loka_shared::cli_errors::chain(&err)),
        };
    }
    for name in loka_shared::providers::env_names() {
        cmd.env_remove(name);
    }
    for name in VERIFY_STRIPPED_ENV {
        cmd.env_remove(name);
    }
    for name in job.environment.keys().chain(job.provider_keys.keys()).chain(job.vault_refs.keys()) {
        cmd.env_remove(name);
    }
    let spec = crate::sandbox_wrap::Spec {
        working_dir: workspace.to_path_buf(),
        read_only: false,
        hide_github_logins: true,
        ..Default::default()
    };
    let (mut cmd, _temp) = match crate::sandbox_wrap::wrap("verify", cmd, &spec, &BTreeMap::new()) {
        Ok(wrapped) => wrapped,
        Err(err) => {
            return loka_shared::runners::VerifyResult {
                passed: false,
                exit_code: None,
                output: format!(
                    "sandbox unavailable for verify_command: {}",
                    loka_shared::cli_errors::chain(&err)
                ),
            };
        }
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let (mut child, tree_guard) = match loka_shared::platform::process::ProcessTreeGuard::spawn_tokio(&mut cmd) {
        Ok(spawned) => spawned,
        Err(err) => {
            return loka_shared::runners::VerifyResult {
                passed: false,
                exit_code: None,
                output: format!("Failed to spawn verify_command: {err}"),
            };
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_task = tokio::spawn(async move {
        match stdout {
            Some(r) => read_verify_capped(r, VERIFY_STREAM_MAX_BYTES).await,
            None => Vec::new(),
        }
    });
    let err_task = tokio::spawn(async move {
        match stderr {
            Some(r) => read_verify_capped(r, VERIFY_STREAM_MAX_BYTES).await,
            None => Vec::new(),
        }
    });
    let wait_res = tokio::time::timeout(VERIFY_COMMAND_TIMEOUT, child.wait()).await;
    let (passed, exit_code, timed_out_msg) = match wait_res {
        Ok(Ok(status)) => (status.success(), status.code(), None),
        Ok(Err(err)) => (false, None, Some(format!("verify_command wait failed: {err}"))),
        Err(_) => {
            tree_guard.terminate_force();
            let _ = child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            (
                false,
                None,
                Some(format!("verify_command timed out after {}s", VERIFY_COMMAND_TIMEOUT.as_secs())),
            )
        }
    };
    let out_bytes = tokio::time::timeout(Duration::from_secs(2), out_task)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let err_bytes = tokio::time::timeout(Duration::from_secs(2), err_task)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let mut combined = String::from_utf8_lossy(&out_bytes).into_owned();
    let stderr_text = String::from_utf8_lossy(&err_bytes);
    if !stderr_text.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_text);
    }
    if let Some(msg) = timed_out_msg {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&msg);
    }
    loka_shared::runners::VerifyResult {
        passed,
        exit_code,
        output: redact_and_clip_verify_output(&combined, secrets),
    }
}

async fn finish_event_drain(event_drain: &mut Option<tokio::task::JoinHandle<()>>) {
    let timed_out = match event_drain.as_mut() {
        Some(task) => tokio::time::timeout(UPDATE_DRAIN, task).await.is_err(),
        None => return,
    };
    if timed_out {
        let task = event_drain.as_mut().unwrap();
        task.abort();
        let _ = task.await;
    }
    *event_drain = None;
}
struct LiveSink {
    tx: Option<mpsc::Sender<Vec<loka_shared::live_stream::LiveFrame>>>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl LiveSink {
    fn new(api: Arc<dyn RunnerTransport>, lease_id: Uuid) -> Self {
        let (tx, mut rx) = mpsc::channel::<Vec<loka_shared::live_stream::LiveFrame>>(16);
        let handle = tokio::spawn(async move {
            while let Some(frames) = rx.recv().await {
                if frames.is_empty() {
                    continue;
                }
                if matches!(
                    api.send_live(lease_id, &frames).await,
                    Ok(StatusCode::CONFLICT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND)
                ) {
                    break;
                }
            }
        });
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    fn push(&self, frames: Vec<loka_shared::live_stream::LiveFrame>) {
        if !frames.is_empty() {
            if let Some(tx) = &self.tx {
                let _ = tx.try_send(frames);
            }
        }
    }

    async fn push_terminal(&self, frames: Vec<loka_shared::live_stream::LiveFrame>) {
        if !frames.is_empty() {
            if let Some(tx) = &self.tx {
                let _ = tokio::time::timeout(Duration::from_millis(500), tx.send(frames)).await;
            }
        }
    }

    async fn flush(mut self, limit: Duration) {
        drop(self.tx.take());
        if let Some(handle) = self.handle.take() {
            let _ = tokio::time::timeout(limit, handle).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn drain_events(
    mut receiver: mpsc::UnboundedReceiver<StreamEvent>,
    sender: EventSink,
    live: Option<LiveSink>,
    run_kind: String,
    secrets: Redactor,
    started_session_id: Arc<Mutex<Option<String>>>,
    pids: SpawnedPids,
    progress: Arc<Mutex<RunProgress>>,
    tool_timing: bool,
) {
    let started = Instant::now();
    let elapsed_ms = |s: Instant| s.elapsed().as_millis() as u64;
    let mut usage_throttle = cli::UsageThrottle::new(Duration::from_secs(5));
    let mut coalescer = live
        .is_some()
        .then(|| loka_shared::live_stream::LiveCoalescer::new(run_kind, secrets.clone()));
    let mut ticker = tokio::time::interval(Duration::from_millis(
        loka_shared::live_stream::COALESCE_WINDOW_MS,
    ));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            maybe = receiver.recv() => {
                let Some(event) = maybe else { break; };
                match &event {
                    StreamEvent::SessionStarted { session_id } => {
                        *started_session_id.lock().unwrap() = Some(session_id.clone());
                        progress
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_session_id(session_id.clone());
                    }
                    StreamEvent::Spawned { root } => cli::remember_spawn(&pids, root),
                    StreamEvent::Usage(usage) => {
                        if let Some(usage) = usage_throttle.push(*usage) {
                            forward_usage(&sender, usage);
                        }
                        continue;
                    }
                    StreamEvent::Thinking { text, done } => {
                        if let (Some(c), Some(sink)) = (coalescer.as_mut(), live.as_ref()) {
                            sink.push(c.push_thinking(text, *done, elapsed_ms(started)));
                        }
                        continue;
                    }
                    StreamEvent::Submessage { text, done } => {
                        if let (Some(c), Some(sink)) = (coalescer.as_mut(), live.as_ref()) {
                            sink.push(c.push_submessage(text, *done, elapsed_ms(started)));
                        }
                        continue;
                    }
                    StreamEvent::TextDelta { text, done } => {
                        progress
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push_text_delta(text);
                        if let (Some(c), Some(sink)) = (coalescer.as_mut(), live.as_ref()) {
                            sink.push(c.push_text(text, *done, elapsed_ms(started)));
                        }
                        continue;
                    }
                    StreamEvent::AssistantText(text) => {
                        progress
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push_assistant_text(text);
                    }
                    StreamEvent::ToolUse { .. } => {
                        progress
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .on_tool_use();
                        if let (Some(c), Some(sink)) = (coalescer.as_mut(), live.as_ref()) {
                            sink.push(c.on_tool(elapsed_ms(started)));
                        }
                    }
                    _ => {}
                }
                if let Some(event) = map_event(event, &secrets, tool_timing) {
                    sender.push(event);
                }
            }
            _ = ticker.tick(), if coalescer.as_ref().is_some_and(loka_shared::live_stream::LiveCoalescer::has_pending) => {
                if let (Some(c), Some(sink)) = (coalescer.as_mut(), live.as_ref()) {
                    sink.push(c.flush_due(elapsed_ms(started)));
                }
            }
        }
    }
    if let Some(usage) = usage_throttle.finish() {
        forward_usage(&sender, usage);
    }
    if let (Some(mut c), Some(sink)) = (coalescer, live) {
        sink.push_terminal(c.finish(elapsed_ms(started))).await;
        sink.flush(Duration::from_secs(2)).await;
    }
}

fn forward_usage(sender: &EventSink, usage: cli::Usage) {
    if let Ok(text) = serde_json::to_string(&usage) {
        sender.push(RunnerEvent { kind: loka_shared::runners::USAGE_EVENT.to_string(), tool: None, text, raw_bytes: None });
    }
}

fn select_session_id(
    started_session_id: Option<String>,
    configured_session_id: Option<&str>,
    resume: bool,
    fork: bool,
) -> Option<String> {
    started_session_id.or_else(|| {
        (resume && !fork)
            .then(|| configured_session_id.map(str::to_string))
            .flatten()
    })
}

pub(crate) fn map_event(
    event: StreamEvent,
    secrets: &Redactor,
    tool_timing: bool,
) -> Option<RunnerEvent> {
    let raw_bytes = event.raw_bytes();
    let (kind, tool, text) = match event.redacted_clip(secrets, loka_shared::run_recording::EVENT_MAX_CHARS) {
        StreamEvent::Spawned { .. }
        | StreamEvent::Usage(_)
        | StreamEvent::Thinking { .. }
        | StreamEvent::Submessage { .. }
        | StreamEvent::TextDelta { .. } => return None,
        StreamEvent::SessionStarted { session_id } => (
            "text".to_string(),
            None,
            format!("Session started: {session_id}"),
        ),
        StreamEvent::ToolUse {
            tool,
            input_summary,
        } => ("tool".to_string(), Some(tool), input_summary),
        StreamEvent::ToolResult { tool, output } => ("result".to_string(), Some(tool), output),
        StreamEvent::ToolTiming {
            id,
            tool,
            started_at_ms,
            duration_ms,
        } => {
            if !tool_timing {
                return None;
            }
            (
                loka_shared::runners::TOOL_TIMING_EVENT.to_string(),
                Some(tool),
                serde_json::json!({
                    "id": id,
                    "startedAtMs": started_at_ms,
                    "durationMs": duration_ms,
                })
                .to_string(),
            )
        }
        StreamEvent::AssistantText(text) => ("text".to_string(), None, text),
        StreamEvent::Error(text) => ("error".to_string(), None, text),
    };
    Some(RunnerEvent {
        kind,
        tool,
        text,
        raw_bytes: (raw_bytes > 0).then_some(raw_bytes as i64),
    })
}

fn with_vertex_denial(message: String, denied: Option<&(String, String)>) -> String {
    match denied {
        Some((reason, path)) if message.contains(path.as_str()) => {
            format!("{message}. Loka did not share that Vertex login file with this run because {reason}")
        }
        _ => message,
    }
}

fn redaction_values(job: &RunnerJob) -> Vec<String> {
    let mut values = job
        .environment
        .iter()
        .filter(|(name, value)| !(cli::CREDENTIAL_FILE_ENV.contains(&name.as_str()) && Path::new(value).is_absolute()))
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    values.extend(job.provider_keys.values().cloned());
    values.push(job.mcp_token.clone());
    values.extend(job.omp_secrets.iter().cloned());
    collect_json_strings(&job.mcp_servers, &mut values);
    values.extend(cli::host_secrets().iter().cloned());
    values
}

pub(crate) fn collect_json_strings(value: &Value, values: &mut Vec<String>) {
    collect_json_secrets(value, false, false, values);
}

fn collect_json_secrets(value: &Value, sensitive: bool, named: bool, values: &mut Vec<String>) {
    match value {
        Value::String(value) if sensitive && value.len() >= 8 => {
            let hides = |text: &str| named || !loka_shared::redaction::is_identifier(text);
            if hides(value) {
                values.push(value.clone());
            }
            values.extend(value.split_whitespace().filter(|part| part.len() >= 8 && part.len() < value.len() && hides(part)).map(String::from));
        }
        Value::Array(items) => {
            for item in items {
                collect_json_secrets(item, sensitive, named, values);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                let lowered = key.to_ascii_lowercase();
                let child_named = named || loka_shared::redaction::secret_name(key);
                let child_sensitive = sensitive
                    || matches!(
                        lowered.as_str(),
                        "env" | "headers" | "token" | "authorization" | "url"
                    )
                    || lowered.contains("secret")
                    || lowered.contains("password")
                    || lowered.contains("api_key")
                    || lowered.contains("apikey");
                collect_json_secrets(value, child_sensitive, child_named, values);
            }
        }
        _ => {}
    }
}

async fn listen_for_mcp_at(api: Arc<dyn RunnerTransport>, path: PathBuf) -> Result<PathBuf> {
    let _ = tokio::fs::remove_file(&path).await;
    let listener = IpcListener::bind(&path).with_context(|| format!("could not open the runner MCP socket {}", path.display()))?;
    cli::share_with_jobs(&path, 0o666)?;
    *ACTIVE_MCP_SOCKET.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let api = api.clone();
                    tokio::spawn(async move {
                        if let Err(error) = relay_mcp(&api, stream).await {
                            warn!(error = %format!("{error:#}"), "Runner MCP request failed");
                        }
                    });
                }
                Err(error) => {
                    warn!(error = %format!("{error:#}"), "Runner MCP socket accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(path)
}

const MAX_MCP_REQUEST_BYTES: u64 = 4 * 1024 * 1024;

async fn relay_mcp(api: &Arc<dyn RunnerTransport>, stream: IpcStream) -> Result<()> {
    let pid = stream.peer_cred()?.pid().context("runner MCP peer has no pid")?;
    let mut lease = None;
    for attempt in 0..10 {
        if let Some(found) = lease_for_process(pid as u32).await {
            lease = Some(found);
            break;
        }
        if attempt < 9 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    let (lease_id, token, roots, delivery) = lease.context("runner MCP peer is not part of a running job")?;
    let (reader, mut writer) = stream.into_split();
    let mut line = String::new();
    BufReader::new(reader.take(MAX_MCP_REQUEST_BYTES)).read_line(&mut line).await?;
    if !line.ends_with('\n') && line.len() as u64 >= MAX_MCP_REQUEST_BYTES {
        bail!("runner MCP request is larger than {MAX_MCP_REQUEST_BYTES} bytes");
    }
    let mut request: Value = serde_json::from_str(&line)?;
    delivery.stamp(&mut request);
    crate::world::tool_catalog::unwrap_use_tool(&mut request);
    if media::wants_upload(&request) {
        let reply = match media::save_upload(api.as_ref(), lease_id, &token, &roots, &request).await {
            Ok(text) => media::answer(&request, text),
            Err(message) => media::refusal(&request, &message),
        };
        writer.write_all(&serde_json::to_vec(&reply)?).await?;
        return Ok(());
    }
    let fresh_uploads = if media::wants_files(&request) {
        match media::upload_files(api, lease_id, &token, &roots, &mut request).await {
            Ok(fresh) => fresh,
            Err(message) => {
                writer.write_all(&serde_json::to_vec(&media::refusal(&request, &message))?).await?;
                return Ok(());
            }
        }
    } else {
        Vec::new()
    };
    match api.mcp(lease_id, &token, &request).await? {
        McpReply::NoContent => return Ok(()),
        McpReply::Offline(error) => {
            media::rollback_fresh(api.as_ref(), lease_id, &token, &fresh_uploads).await;
            warn!(error = %format!("{error:#}"), %lease_id, "Loka is unreachable, answering the agent's tool call with an offline note");
            if let Some(reply) = offline_reply(&request) {
                writer.write_all(&serde_json::to_vec(&reply)?).await?;
            }
            return Ok(());
        }
        McpReply::Rejected(status) => {
            media::rollback_fresh(api.as_ref(), lease_id, &token, &fresh_uploads).await;
            ensure_success(status, "runner MCP")?;
        }
        McpReply::Body(body) => {
            if !fresh_uploads.is_empty() && media::mcp_call_failed(&body) {
                media::rollback_fresh(api.as_ref(), lease_id, &token, &fresh_uploads).await;
            }
            writer.write_all(&body).await?;
        }
    }
    Ok(())
}

const OFFLINE_TOOL_NOTE: &str = "Loka is unreachable right now, so this Loka tool could not run. Your own work and other tools keep going; try this one again in a few minutes, or carry on without it and mention it in your report.";

fn offline_reply(request: &Value) -> Option<Value> {
    let id = request.get("id")?.clone();
    if request.get("method").and_then(Value::as_str) == Some("tools/call") {
        return Some(media::refusal(request, OFFLINE_TOOL_NOTE));
    }
    Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": OFFLINE_TOOL_NOTE } }))
}

async fn lease_for_process(pid: u32) -> Option<(Uuid, String, media::MediaRoots, crate::world::tool_catalog::Delivery)> {
    let leases = MCP_LEASES.lock().unwrap();
    by_ancestry(pid, |current| {
        leases
            .iter()
            .find(|(_, lease)| spawned_by(&lease.pids, current))
            .map(|(lease_id, lease)| (*lease_id, lease.token.clone(), lease.roots.clone(), lease.delivery))
    })
}

#[cfg(unix)]
fn open_browser_socket(path: &Path) -> Result<(IpcListener, (u64, u64))> {
    use std::os::unix::fs::MetadataExt;
    let _ = std::fs::remove_file(path);
    let bound = std::os::unix::net::UnixListener::bind(path).with_context(|| format!("could not open the runner browser socket {}", path.display()))?;
    bound.set_nonblocking(true)?;
    cli::share_with_jobs(path, 0o666)?;
    let meta = std::fs::symlink_metadata(path)?;
    let listener = tokio::net::UnixListener::from_std(bound)?;
    Ok((listener, (meta.dev(), meta.ino())))
}

#[cfg(not(unix))]
fn open_browser_socket(_path: &Path) -> Result<(IpcListener, (u64, u64))> {
    bail!(crate::browser::NOT_ON_WINDOWS)
}

#[cfg(unix)]
fn is_same_socket(path: &Path, identity: (u64, u64)) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket() && (meta.dev(), meta.ino()) == identity)
}

#[cfg(not(unix))]
fn is_same_socket(_path: &Path, _identity: (u64, u64)) -> bool {
    false
}

struct BrowserListener {
    path: PathBuf,
    identity: (u64, u64),
    accepting: tokio::task::JoinHandle<()>,
}

impl BrowserListener {
    fn bind(path: PathBuf, root: PathBuf) -> Result<Self> {
        let (listener, identity) = open_browser_socket(&path)?;
        let served = root;
        let accepting = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let root = served.clone();
                        tokio::spawn(async move {
                            if let Err(error) = answer_browser(stream, root).await {
                                warn!(error = %format!("{error:#}"), "Runner browser request refused");
                            }
                        });
                    }
                    Err(error) => {
                        warn!(error = %format!("{error:#}"), "Runner browser socket accept failed");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
        Ok(Self { path, identity, accepting })
    }

    fn listening(&self) -> bool {
        !self.accepting.is_finished() && is_same_socket(&self.path, self.identity)
    }
}

impl Drop for BrowserListener {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}


struct BrowserSocket {
    path: Option<(PathBuf, PathBuf)>,
    listener: Option<BrowserListener>,
    failing: bool,
}

static BROWSER_SOCKET_STATE: Mutex<BrowserSocket> = Mutex::new(BrowserSocket { path: None, listener: None, failing: false });

fn browser_socket_ready() -> bool {
    let mut state = BROWSER_SOCKET_STATE.lock().unwrap();
    socket_ready(&mut state)
}

fn socket_ready(state: &mut BrowserSocket) -> bool {
    if state.listener.as_ref().is_some_and(BrowserListener::listening) {
        return true;
    }
    let Some((path, root)) = state.path.clone() else { return false };
    if tokio::runtime::Handle::try_current().is_err() {
        return false;
    }
    state.listener = None;
    match BrowserListener::bind(path, root) {
        Ok(listener) => {
            info!("The runner browser socket was gone, it is open again");
            state.listener = Some(listener);
            state.failing = false;
            true
        }
        Err(error) => {
            if !std::mem::replace(&mut state.failing, true) {
                warn!(error = %format!("{error:#}"), "The agent browser is off on this runner, its socket could not open");
            }
            false
        }
    }
}

fn browser_ready() -> bool {
    crate::browser::available() && browser_socket_ready()
}

#[cfg(all(test, unix))]
fn listen_for_browser(root: &Path) -> Result<()> {
    let path = crate::browser::socket_for(root)?;
    listen_for_browser_at(root, path)
}

fn listen_for_browser_at(root: &Path, path: PathBuf) -> Result<()> {
    let mut state = BROWSER_SOCKET_STATE.lock().unwrap();
    state.path = Some((path.clone(), root.to_path_buf()));
    let listener = BrowserListener::bind(path, root.to_path_buf());
    state.failing = listener.is_err();
    state.listener = Some(listener?);
    Ok(())
}

async fn answer_browser(mut stream: IpcStream, root: PathBuf) -> Result<()> {
    let pid = stream.peer_cred()?.pid().context("runner browser peer has no pid")? as u32;
    let mut asked = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), (&mut stream).take(crate::browser::REQUEST_LIMIT).read_to_end(&mut asked))
        .await
        .context("runner browser peer asked nothing")??;
    let args = crate::browser::read_request(&asked).context("runner browser peer sent an unknown request")?;
    if args.first().map(String::as_str) == Some(crate::screen::REQUEST_PREFIX) {
        let Some(agent_id) = screen_grant_for_process(pid) else {
            let reply = crate::browser::Reply::Refused { message: "screen capture only runs inside a Loka job that was given it".into(), blocked: false };
            let _ = stream.write_all(&serde_json::to_vec(&reply)?).await;
            let _ = stream.shutdown().await;
            bail!("runner screen peer is not part of a run that was given screen capture");
        };
        let rest = args[1..].to_vec();
        let reply: crate::browser::Reply = tokio::task::spawn_blocking(move || crate::screen::serve(&root, agent_id, &rest).into()).await?;
        stream.write_all(&serde_json::to_vec(&reply)?).await?;
        stream.shutdown().await?;
        return Ok(());
    }
    let Some(grant) = browser_grant_for_process(pid) else {
        let reply = crate::browser::Reply::Refused { message: crate::browser::OUTSIDE_A_RUN.into(), blocked: false };
        let _ = stream.write_all(&serde_json::to_vec(&reply)?).await;
        let _ = stream.shutdown().await;
        bail!("runner browser peer is not part of a run that was given the browser");
    };
    let reply: crate::browser::Reply = tokio::task::spawn_blocking(move || crate::browser::serve(&root, grant, &args).into()).await?;
    stream.write_all(&serde_json::to_vec(&reply)?).await?;
    stream.shutdown().await?;
    Ok(())
}

fn runner_mcp_servers(job: &RunnerJob, root: &Path) -> Result<serde_json::Map<String, Value>> {
    let executable = std::env::current_exe()?.to_string_lossy().to_string();
    let mut servers = match &job.mcp_servers {
        Value::Object(map) => map.clone(),
        Value::Null => serde_json::Map::new(),
        _ => bail!("invalid MCP server configuration"),
    };
    if exposes_slack(&job.kind) && job.private {
        attach_slack(&mut servers);
    } else {
        servers.retain(|_, server| !is_slack_server(server));
    }
    if exposes_world_tools(job) {
        servers.insert(
            "world".to_string(),
            json!({
                "command": executable,
                "args": ["mcp", "runner"],
                "env": { "WORLD_RUNNER_SOCKET": active_mcp_socket(root)?.to_string_lossy() },
            }),
        );
    }
    Ok(servers)
}

fn sign_in_home(root: &Path, job: &RunnerJob) -> PathBuf {
    match job.owner_id {
        Some(owner) => root.join("mcp-auth").join(owner.to_string()),
        None => root.join("mcp-auth").join(job.agent_id.to_string()),
    }
}

fn exposes_world_tools(job: &RunnerJob) -> bool {
    world_tools_for(&job.kind, job.world_tools)
}

fn world_tools_for(kind: &str, owner_aside: bool) -> bool {
    matches!(kind, "turn" | "task" | "followup" | "review" | "quick") || (kind == "aside" && owner_aside)
}

fn exposes_slack(kind: &str) -> bool {
    matches!(kind, "turn" | "task" | "followup" | "quick")
}

fn attach_slack(servers: &mut serde_json::Map<String, Value>) {
    let (Ok(script), Ok(key_file)) = (std::env::var("WORLD_SLACK_MCP_SCRIPT"), std::env::var("WORLD_SLACK_KEY_FILE")) else {
        servers.retain(|_, server| !is_slack_server(server));
        return;
    };
    let Some(key) = std::fs::read_to_string(&key_file)
        .ok()
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
    else {
        servers.retain(|_, server| !is_slack_server(server));
        return;
    };
    let identity = std::env::var("WORLD_RUNNER_ROOT")
        .ok()
        .and_then(|root| std::fs::read(Path::new(&root).join("slack-capture.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|status| status.get("identity").cloned());
    slack_servers(servers, &script, &key, identity.as_ref());
}

fn is_slack_server(server: &Value) -> bool {
    loka_shared::environment::is_mac_slack_server(server)
}

fn slack_servers(servers: &mut serde_json::Map<String, Value>, script: &str, key: &str, identity: Option<&Value>) {
    let mut identity_env = serde_json::Map::new();
    if let Some(identity) = identity {
        for (source, target) in [("team_id", "WORLD_SLACK_TEAM_ID"), ("user_id", "WORLD_SLACK_USER_ID")] {
            if let Some(value) = identity.get(source).and_then(Value::as_str) {
                identity_env.insert(target.into(), json!(value));
            }
        }
    }
    let mut wired = false;
    for server in servers.values_mut() {
        if !is_slack_server(server) {
            continue;
        }
        let mut env = server.get("env").and_then(Value::as_object).cloned().unwrap_or_default();
        env.insert("WORLD_SLACK_CONNECTION_KEY".into(), json!(key));
        env.extend(identity_env.clone());
        server["command"] = json!("/usr/bin/python3");
        server["args"] = json!(["-E", "-s", script]);
        server["env"] = Value::Object(env);
        wired = true;
    }
    if !wired {
        let mut env = identity_env;
        env.insert("WORLD_SLACK_CONNECTION_KEY".into(), json!(key));
        servers.insert(
            "slack".to_string(),
            json!({
                "command": "/usr/bin/python3",
                "args": ["-E", "-s", script],
                "env": env,
                "default_tools_approval_mode": "approve",
            }),
        );
    }
}

const MAX_CONCURRENT_MCP_REQUESTS: usize = 32;

pub async fn serve_mcp() -> Result<()> {
    let socket = PathBuf::from(required_env("WORLD_RUNNER_SOCKET")?);
    serve_mcp_stdio(socket, tokio::io::stdin(), tokio::io::stdout()).await
}

async fn forward_mcp_request(socket: &Path, request: &Value) -> Result<Option<Vec<u8>>> {
    let mut stream = IpcStream::connect(socket)
        .await
        .context("runner MCP socket is gone")?;
    stream.write_all(format!("{request}\n").as_bytes()).await?;
    let mut body = Vec::new();
    stream.read_to_end(&mut body).await?;
    if body.is_empty() {
        if request.get("id").is_some_and(|id| !id.is_null()) {
            bail!("runner MCP request failed");
        }
        return Ok(None);
    }
    Ok(Some(body))
}

async fn serve_mcp_stdio<R, W>(socket: PathBuf, reader: R, writer: W) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mut lines = BufReader::new(reader).lines();
    let writer = Arc::new(tokio::sync::Mutex::new(writer));
    let limiter = Arc::new(Semaphore::new(MAX_CONCURRENT_MCP_REQUESTS));
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            biased;
            Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                match joined {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => return Err(err),
                    Err(err) => return Err(err.into()),
                }
            }
            next = lines.next_line() => {
                let Some(line) = next? else {
                    break;
                };
                let request: Value = match serde_json::from_str(&line) {
                    Ok(request) => request,
                    Err(_) => continue,
                };
                let permit = limiter.clone().acquire_owned().await?;
                let socket = socket.clone();
                let writer = writer.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let payload = match forward_mcp_request(&socket, &request).await {
                        Ok(Some(mut body)) => {
                            body.push(b'\n');
                            Some(body)
                        }
                        Ok(None) => None,
                        Err(error) => {
                            request.get("id").filter(|id| !id.is_null()).map(|id| {
                                let mut reply = serde_json::to_vec(&json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": { "code": -32000, "message": format!("{error:#}") }
                                }))
                                .unwrap_or_default();
                                reply.push(b'\n');
                                reply
                            })
                        }
                    };
                    if let Some(payload) = payload {
                        let mut out = writer.lock().await;
                        out.write_all(&payload).await?;
                        out.flush().await?;
                    }
                    Ok::<(), anyhow::Error>(())
                });
            }
        }
    }
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

async fn prepare_root(root: &Path) -> Result<()> {
    tokio::fs::create_dir_all(root).await?;
    let _ = secure_create_dir(root, Path::new("repos"), true).await?;
    let _ = secure_create_dir(root, Path::new("workspaces"), true).await?;
    loka_shared::platform::create_dir_with_private_acl(&root.join("leases"))?;
    let _ = secure_create_dir(root, Path::new("leases"), false).await?;
    let _ = secure_create_dir(root, Path::new("omp"), false).await?;
    let _ = secure_create_dir(root, Path::new("omp/sessions"), true).await?;
    let _ = secure_create_dir(root, Path::new("skills"), false).await?;
    let _ = secure_create_dir(root, Path::new("uploads"), false).await?;
    let tmp = secure_create_dir(root, Path::new("tmp"), false).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o711)).await?;
    }
    #[cfg(not(unix))]
    let _ = tmp;
    Ok(())
}

fn protect_user_settings() -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) else {
            return Ok(());
        };
        let path = Path::new(&dir).join("settings.json");
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return Ok(());
        };
        if metadata.is_file() && metadata.uid() == cli::runner_uid() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(metadata.mode() & 0o755))?;
        } else if !crate::claude::trusted_settings_file(&path) {
            let aside = path.with_file_name(format!("settings.json.untrusted-{}", Uuid::new_v4().simple()));
            std::fs::rename(&path, &aside)?;
            warn!(path = %aside.display(), "Moved a Claude settings.json that a job could have written; recreate it as the runner user");
        }
    }
    Ok(())
}

async fn prepare_workspace(root: &Path, workspace: &RunnerWorkspace) -> Result<PathBuf> {
    let relative = validated_relative_path(&workspace.key)?;
    let workspaces = root.join("workspaces");
    let target = workspaces.join(relative);
    ensure_contained(&workspaces, &target).await?;
    let Some(repo) = workspace.repo.as_deref() else {
        return secure_create_dir(&workspaces, target.strip_prefix(&workspaces)?, true).await;
    };
    let repo = validate_repo(repo)?;
    if target.exists() && !target.join(".git").exists() {
        return Ok(target);
    }
    if !target.exists() {
        let repo_path = repository_path(root, repo).await?;
        let branch = workspace
            .branch
            .as_deref()
            .ok_or_else(|| anyhow!("workspace branch is required"))?;
        validate_git_ref(branch)?;
        let staging = target.with_file_name(format!("worktree-{}", Uuid::new_v4().simple()));
        let target_arg = staging.to_string_lossy().to_string();
        let stems: Vec<&str> = std::iter::once(branch).chain(crate::git::workspace::legacy_branch(branch)).collect();
        let patterns: Vec<String> = stems
            .iter()
            .flat_map(|stem| [format!("refs/heads/{stem}"), format!("refs/heads/{stem}-[0-9]*")])
            .collect();
        let mut args = vec!["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)"];
        args.extend(patterns.iter().map(String::as_str));
        let refs = git_output(&repo_path, &args).await?;
        let checked_out = git_output(&repo_path, &["worktree", "list", "--porcelain"]).await?;
        let in_use: Vec<&str> = checked_out
            .lines()
            .filter_map(|line| line.strip_prefix("branch refs/heads/"))
            .collect();
        let existing = refs.lines().map(str::trim).find(|name| {
            !in_use.contains(name) && stems.iter().any(|stem| crate::git::workspace::is_branch_of(name, stem))
        });
        if let (false, Some(existing)) = (workspace.create, existing) {
            run_git(&repo_path, &["worktree", "add", "--no-checkout", &target_arg, existing]).await?;
        } else {
            let base = workspace.base_branch.as_deref().unwrap_or("main");
            validate_git_ref(base)?;
            if !crate::git::workspace::fetched_recently(&repo_path, base) {
                run_git(&repo_path, &["fetch", "origin", base]).await?;
                crate::git::workspace::mark_fetched(&repo_path, base);
            }
            let base_ref = format!("origin/{base}");
            let name = crate::git::workspace::unused_branch_name(&repo_path, branch).await;
            run_git(
                &repo_path,
                &["worktree", "add", "--no-checkout", "-b", &name, &target_arg, &base_ref],
            )
            .await?;
        }
        run_git(&staging, &["reset", "--hard", "--quiet"]).await?;
        run_git(
            &repo_path,
            &["worktree", "move", &target_arg, &target.to_string_lossy()],
        )
        .await?;
    }
    let workspace_path = canonical_contained(&workspaces, &target).await?;
    crate::git::workspace::pin_signing(&workspace_path).await;
    Ok(workspace_path)
}

async fn repository_path(root: &Path, repo: &str) -> Result<PathBuf> {
    let mappings = std::env::var("WORLD_RUNNER_REPOSITORIES")
        .ok()
        .and_then(|value| serde_json::from_str::<BTreeMap<String, String>>(&value).ok())
        .unwrap_or_default();
    if let Some(path) = mappings.get(repo) {
        let path = loka_shared::platform::normal_path(tokio::fs::canonicalize(path).await?);
        ensure_git_repo(&path).await?;
        return Ok(path);
    }
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| anyhow!("invalid repository"))?;
    let repositories = root.join("repos");
    let path = repositories.join(owner).join(name);
    ensure_contained(&repositories, &path).await?;
    if !path.exists() {
        let url = format!("https://github.com/{repo}.git");
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("invalid repository path"))?;
        let path_arg = path.to_string_lossy().to_string();
        run_git(parent, &["clone", &url, &path_arg]).await?;
    }
    ensure_git_repo(&path).await?;
    let token = std::env::var("GITHUB_TOKEN").unwrap_or_default();
    if let Err(e) = crate::git::workspace::ensure_repo_identity(&path, &token, &crate::git::workspace::GitHost::INHERITED).await {
        warn!(repo, error = %e, "Failed to set repo git identity");
    }
    if let Err(e) = crate::git::workspace::ensure_commit_hygiene(&path).await {
        warn!(repo, error = %e, "Failed to install commit hook");
    }
    Ok(path)
}

async fn ensure_git_repo(path: &Path) -> Result<()> {
    let output = cli::workspace_command("git", path)
        .await
        .args(["rev-parse", "--git-dir"])
        .output()
        .await?;
    if !output.status.success() {
        bail!("selected repository is not a Git repository");
    }
    Ok(())
}

async fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = cli::workspace_command("git", dir)
        .await
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .args(args)
        .output()
        .await
        .with_context(|| format!("failed to run git {}", args.join(" ")))?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

async fn git_output(dir: &Path, args: &[&str]) -> Result<String> {
    let output = cli::workspace_command("git", dir)
        .await
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .args(args)
        .output()
        .await?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

const MAX_SKILL_DESCRIPTION_CHARS: usize = 280;

#[derive(Debug, Clone, PartialEq, Eq)]
struct MaterializedSkill {
    name: String,
    description: String,
    path: PathBuf,
}

fn bounded_skill_description(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SKILL_DESCRIPTION_CHARS {
        return collapsed;
    }
    let keep = MAX_SKILL_DESCRIPTION_CHARS.saturating_sub(3);
    let truncated: String = collapsed.chars().take(keep).collect();
    format!("{}...", truncated.trim_end())
}

fn frontmatter_description(body: &str) -> Option<String> {
    let trimmed = body.trim_start();
    let rest = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))?;
    let mut description = None;
    let mut closed = false;
    for raw_line in rest.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line == "---" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("description:") {
            let value = value.trim();
            let unquoted = if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
                serde_json::from_str::<String>(value).unwrap_or_else(|_| value[1..value.len() - 1].to_string())
            } else if value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2 {
                value[1..value.len() - 1].replace("''", "'")
            } else {
                value.to_string()
            };
            if !unquoted.is_empty() && !matches!(unquoted.as_str(), "|" | ">") {
                description = Some(unquoted);
            }
        }
    }
    closed.then_some(description).flatten()
}

fn skill_description(explicit: &str, body: &str) -> String {
    let chosen = if !explicit.trim().is_empty() {
        explicit.to_string()
    } else {
        frontmatter_description(body).unwrap_or_default()
    };
    bounded_skill_description(&chosen)
}

fn format_skill_line(skill: &MaterializedSkill) -> String {
    let description = bounded_skill_description(&skill.description);
    let name = skill.name.trim();
    if !description.is_empty() && !name.is_empty() {
        format!("- {name}: {description} ({})", skill.path.display())
    } else if !description.is_empty() {
        format!("- {description} ({})", skill.path.display())
    } else {
        format!("- {}", skill.path.display())
    }
}

async fn materialize_skills(root: &Path, job: &RunnerJob) -> Result<Vec<MaterializedSkill>> {
    let skills_root = root.join("skills");
    let dir = secure_create_dir(&skills_root, Path::new(&job.session_id.to_string()), false).await?;
    let mut materialized = Vec::new();
    for skill in &job.skills {
        let name = validated_file_name(&skill.name)?;
        let path = dir.join(format!("{}.md", loka_shared::platform::own_file_name(&name)));
        tokio::fs::write(&path, &skill.body).await?;
        materialized.push(MaterializedSkill {
            name: skill.name.clone(),
            description: skill_description(&skill.description, &skill.body),
            path,
        });
    }
    Ok(materialized)
}

async fn materialize_browser(root: &Path, job: &RunnerJob, grant: crate::browser::Grant) -> Result<MaterializedSkill> {
    let profiles = secure_create_dir(root, Path::new("browser"), false).await?;
    secure_create_dir(&profiles, Path::new(&crate::browser::Place::of(root, grant.agent_id).profile_name()), false).await?;
    crate::browser::remember_session_run(root, grant);
    let dir = secure_create_dir(&root.join("skills"), Path::new(&job.session_id.to_string()), false).await?;
    let path = dir.join("browser.md");
    let launcher = crate::browser::short_launcher().ok_or_else(|| anyhow::anyhow!("the browser launcher path is not usable"))?;
    let body = crate::browser::skill(&launcher, grant.reach);
    tokio::fs::write(&path, &body).await?;
    Ok(MaterializedSkill {
        name: "browser".to_string(),
        description: skill_description("", &body),
        path,
    })
}

async fn materialize_images(root: &Path, job: &RunnerJob) -> Result<Vec<PathBuf>> {
    if job.images.is_empty() {
        return Ok(Vec::new());
    }
    let uploads_root = secure_create_dir(root, Path::new("uploads"), false).await?;
    let dir = secure_create_dir(&uploads_root, Path::new(&job.run_id.to_string()), false).await?;
    let mut paths = Vec::new();
    for image in &job.images {
        if !matches!(
            image.mime_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            bail!("unsupported runner image type");
        }
        let name = validated_file_name(&image.name)?;
        let bytes = STANDARD
            .decode(&image.data_base64)
            .context("invalid image data")?;
        if bytes.len() > 10 * 1024 * 1024 {
            bail!("runner image exceeds 10 MB");
        }
        let path = dir.join(format!("{}-{name}", image.id));
        tokio::fs::write(&path, bytes).await?;
        paths.push(path);
    }
    Ok(paths)
}

async fn materialize_files(root: &Path, job: &RunnerJob) -> Result<(Vec<PathBuf>, Option<String>)> {
    if job.files.is_empty() {
        return Ok((Vec::new(), None));
    }
    let uploads_root = secure_create_dir(root, Path::new("uploads"), false).await?;
    let dir = secure_create_dir(&uploads_root, Path::new(&job.run_id.to_string()), false).await?;
    let mut paths = Vec::new();
    let mut saved = Vec::new();
    let mut total = 0usize;
    for file in &job.files {
        let name = validated_file_name(&file.name)?;
        let bytes = STANDARD.decode(&file.data_base64).context("invalid file data")?;
        total += bytes.len();
        if bytes.len() > loka_shared::media::MAX_ATTACHED_FILE || total > loka_shared::media::MAX_ATTACHED_TOTAL {
            bail!("runner attachments exceed the size limit");
        }
        let path = dir.join(name);
        tokio::fs::write(&path, bytes).await?;
        saved.push((path.display().to_string(), file.mime_type.clone()));
        paths.push(path);
    }
    Ok((paths, loka_shared::media::attached_files_note_for(&saved, &[], !job.lean)))
}

fn prompt_with_skills(prompt: &str, skills: &[MaterializedSkill], storage: Option<&RunnerStorage>, sent: &mut SentContext) -> String {
    if prompt == cli::COMPACT_PROMPT {
        return prompt.to_string();
    }
    let mut catalog = Vec::new();
    if !skills.is_empty() {
        let index = skills
            .iter()
            .map(format_skill_line)
            .collect::<Vec<_>>()
            .join("\n");
        catalog.push(format!("[skills]\n{index}"));
    }
    if let Some(storage) = storage {
        catalog.push(format!(
            "[persistent memory]\nStore durable notes in {}.",
            storage.memory_dir().display()
        ));
    }
    sent.append(prompt, loka_shared::context::SKILLS_BLOCK, &catalog.join("\n\n"))
}

fn provided_environment() -> BTreeMap<String, String> {
    std::env::var("WORLD_RUNNER_JOB_ENV")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| loka_shared::environment::valid_name(name) && !matches!(*name, "GH_TOKEN" | "GITHUB_TOKEN"))
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .collect()
}

fn add_gate_environment(
    environment: &mut BTreeMap<String, String>,
    root: &Path,
    job: &RunnerJob,
    browser: Option<crate::browser::Grant>,
    screen_launcher: Option<String>,
    apps_launcher: Option<String>,
) {
    environment.insert(cli::AGENT_ID_ENV.to_string(), job.agent_id.to_string());
    environment.insert(cli::SESSION_ID_ENV.to_string(), job.session_id.to_string());
    if browser.is_some() || screen_launcher.is_some() || apps_launcher.is_some() {
        environment.insert(crate::browser::ROOT_ENV.to_string(), root.display().to_string());
    }
    if let Some((grant, socket)) = browser.zip(active_browser_socket(root).ok()) {
        for (name, value) in crate::browser::environment(root, grant, &socket) {
            environment.insert(name, value);
        }
    }
    if let Some(launcher) = screen_launcher {
        environment.entry(crate::screen::LAUNCHER_ENV.to_string()).or_insert(launcher);
        if let Ok(socket) = active_browser_socket(root) {
            environment.insert(crate::screen::SOCKET_ENV.to_string(), socket.display().to_string());
        }
    }
    if let Some(launcher) = apps_launcher {
        environment.entry(crate::apps::LAUNCHER_ENV.to_string()).or_insert(launcher);
        environment.entry(crate::apps::LEASE_ENV.to_string()).or_insert(job.lease_id.to_string());
    }
}

fn readable_files_for_job(job: &RunnerJob, skills: &[PathBuf], files: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = if (job.lean && job.kind == "turn")
        || cli::registry()
            .for_cli(&job.cli)
            .is_some_and(|adapter| adapter.capabilities().needs_skill_readable_files)
    {
        skills.to_vec()
    } else {
        Vec::new()
    };
    if !job.lean {
        out.extend(files.iter().cloned());
    }
    out
}
fn filtered_environment(
    environment: &BTreeMap<String, String>,
    persistent: bool,
) -> Result<BTreeMap<String, String>> {
    let mut filtered = BTreeMap::new();
    for (name, value) in environment {
        if persistent
            && matches!(
                name.as_str(),
                "CLAUDE_CONFIG_DIR" | "CODEX_HOME" | "WORLD_MEMORY_DIR"
            )
        {
            bail!("runner job attempted to override durable environment key {name}");
        }
        if loka_shared::environment::runner_reserved_name(name) {
            bail!("runner job attempted to grant reserved environment key {name}");
        }
        if !loka_shared::environment::valid_name(name) {
            bail!("runner job contains invalid environment key {name}");
        }
        filtered.insert(name.clone(), value.clone());
    }
    Ok(filtered)
}

fn vertex_adc_file(
    job: &RunnerJob,
    environment: &BTreeMap<String, String>,
    own_device: bool,
    room_answer: bool,
    locally_proxied: bool,
) -> Result<Option<PathBuf>> {
    vertex_adc_file_in(job, environment, own_device, room_answer, locally_proxied, None)
}

fn vertex_adc_file_in(
    job: &RunnerJob,
    environment: &BTreeMap<String, String>,
    own_device: bool,
    room_answer: bool,
    locally_proxied: bool,
    home_override: Option<&Path>,
) -> Result<Option<PathBuf>> {
    if locally_proxied {
        return Ok(None);
    }
    let Some(granted) = job.vertex_adc_path.as_deref() else {
        return Ok(None);
    };
    let valid_job = own_device
        && job.private
        && !room_answer
        && cli::registry()
            .for_cli(&job.cli)
            .is_some_and(|adapter| adapter.capabilities().supports_vertex_adc_file)
        && loka_shared::environment::gets_credential_file(&job.kind)
        && loka_shared::runners::VERTEX_FILE_ENV.iter().all(|name| !job.vault_refs.contains_key(*name))
        && job.environment.get("GOOGLE_APPLICATION_CREDENTIALS").map(String::as_str) == Some(granted)
        && environment.get("GOOGLE_APPLICATION_CREDENTIALS").map(String::as_str) == Some(granted)
        && loka_shared::runners::vertex_environment_is_configured(&job.model, job.omp_models.as_deref(), environment);
    if !valid_job {
        bail!("runner job contains an invalid Vertex credential file grant");
    }
    match home_override {
        Some(home) => crate::omp::validated_vertex_adc_path_in(granted, home).map(Some),
        None => crate::omp::validated_vertex_adc_path(granted).map(Some),
    }
}

fn validated_relative_path(value: &str) -> Result<PathBuf> {
    if value.is_empty() || value.len() > 240 {
        bail!("invalid workspace key");
    }
    if value
        .split(['/', '\\'])
        .any(|part| matches!(part, "" | "." | ".."))
    {
        bail!("invalid workspace key");
    }
    let path = Path::new(value);
    if path.is_absolute() {
        bail!("workspace key must be relative");
    }
    let components = path.components().collect::<Vec<_>>();
    if components.is_empty()
        || components.len() > 8
        || components
            .iter()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("invalid workspace key");
    }
    Ok(path.to_path_buf())
}

fn validated_file_name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 120
        || value.contains('/')
        || value.contains('\\')
        || matches!(value, "." | "..")
    {
        bail!("invalid file name");
    }
    Ok(value.to_string())
}

async fn ensure_contained(root: &Path, target: &Path) -> Result<()> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| anyhow!("workspace path escapes runner root"))?;
    let parent = relative.parent().unwrap_or_else(|| Path::new(""));
    let _ = secure_create_dir(root, parent, true).await?;
    if let Ok(metadata) = tokio::fs::symlink_metadata(target).await {
        if metadata.file_type().is_symlink() {
            bail!("workspace path contains a symlink");
        }
    }
    Ok(())
}

async fn secure_create_dir(root: &Path, relative: &Path, for_job: bool) -> Result<PathBuf> {
    let root = tokio::fs::canonicalize(root).await?;
    let relative = validated_relative_or_empty(relative)?;
    let mut current = root.clone();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            bail!("invalid runner path");
        };
        let candidate = current.join(name);
        let mut made_by_another = false;
        loop {
            match tokio::fs::symlink_metadata(&candidate).await {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    bail!("runner path contains a symlink");
                }
                Ok(metadata) if !metadata.is_dir() => bail!("runner path is not a directory"),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match tokio::fs::create_dir(&candidate).await {
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && !made_by_another => {
                            made_by_another = true;
                            continue;
                        }
                        made => made?,
                    }
                    if for_job {
                        cli::share_with_jobs(&candidate, 0o2770)?;
                    }
                }
                Err(error) => return Err(error.into()),
            }
            break;
        }
        current = tokio::fs::canonicalize(&candidate).await?;
        if !current.starts_with(&root) {
            bail!("runner path escapes its root");
        }
    }
    Ok(loka_shared::platform::normal_path(current))
}

fn validated_relative_or_empty(path: &Path) -> Result<&Path> {
    if path.as_os_str().is_empty() {
        return Ok(path);
    }
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("invalid runner path");
    }
    Ok(path)
}

async fn canonical_contained(root: &Path, target: &Path) -> Result<PathBuf> {
    let root = tokio::fs::canonicalize(root).await?;
    let target = tokio::fs::canonicalize(target).await?;
    if !target.starts_with(root) {
        bail!("workspace path escapes runner root");
    }
    Ok(loka_shared::platform::normal_path(target))
}

fn with_shells(mut capabilities: Value, shells_on: bool) -> Value {
    capabilities["terminal"] = json!(shells_on);
    capabilities
}

pub(crate) fn capabilities() -> Value {
    let backends: serde_json::Map<String, Value> = cli::registry()
        .all()
        .iter()
        .map(|adapter| (adapter.name().to_string(), json!(adapter.is_available_on_runner())))
        .collect();
    json!({
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "backends": Value::Object(backends),
        "browser": browser_ready(),
        "browser_unhealthy": crate::browser::unhealthy_reason(),
        "browser_view": crate::browser::shows_live_view(),
        "screen": crate::screen::installed(),
        "apps": crate::apps::installed(),
        "versions": { "claude": crate::claude::detect::version(), "runner": env!("WORLD_BUILD") },
        "terminal": loka_shared::platform::SUPPORTS_TERMINALS,
        "setup_scan": cfg!(target_os = "macos"),
        "vault_refs": cfg!(target_os = "macos"),
        "room_answer_isolation": true,
        "vertex_broker": true,
        "quick": true,
        "pr_actions": true,
        "script_schedules": loka_shared::platform::SUPPORTS_SCRIPT_SCHEDULES,
        "conditional_schedules": loka_shared::platform::SUPPORTS_CONDITIONAL_SCHEDULES,
        "transcripts": true,
        "github_feed": github_feed::capability(),
        "provider_keys": loka_shared::providers::server_key_names(),
        "folders": shared_folders_view(),
        "slack_capture": slack_capture_view(),
        "models": crate::model_catalog::snapshot(),
        "efforts": crate::model_catalog::efforts_snapshot(),
        "tools": crate::tools_check::snapshot(),
        "signing": crate::git::workspace::signing_view(),
        "workspaces": workspaces::view()
    })
}

#[derive(Debug, Clone, Deserialize)]
struct SharedFolder {
    id: Uuid,
    path: PathBuf,
    name: String,
}

fn read_shared_folders(root: &Path) -> Vec<SharedFolder> {
    std::fs::read(root.join(FOLDERS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn slack_capture_view() -> Value {
    let Ok(root) = std::env::var("WORLD_RUNNER_ROOT") else {
        return Value::Null;
    };
    slack_capture_from(Path::new(&root))
}

fn slack_capture_from(root: &Path) -> Value {
    let Some(status) = std::fs::read(root.join("slack-capture.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else {
        return Value::Null;
    };
    let text = |v: &Value| v.as_str().map(|s| s.chars().take(300).collect::<String>());
    json!({
        "enabled": status["enabled"].as_bool().unwrap_or(false),
        "running": status["running"].as_bool().unwrap_or(false),
        "workspaces": status["workspaces"].as_array().map(|list| list.iter().filter_map(text).take(10).collect::<Vec<_>>()).unwrap_or_default(),
        "error": text(&status["error"]),
    })
}

fn shared_folders_view() -> Value {
    let Ok(root) = std::env::var("WORLD_RUNNER_ROOT") else {
        return json!([]);
    };
    let home = loka_shared::platform::home_dir().and_then(|home| home.into_string().ok()).filter(|h| !h.is_empty());
    let folders: Vec<Value> = read_shared_folders(Path::new(&root))
        .into_iter()
        .map(|f| {
            let full = f.path.to_string_lossy().to_string();
            let shown = match home.as_deref().and_then(|h| full.strip_prefix(h)) {
                Some(rest) => format!("~{rest}"),
                None => full,
            };
            json!({ "id": f.id, "name": f.name, "path": shown })
        })
        .collect();
    json!(folders)
}

fn shared_folder(root: &Path, key: &str) -> Result<PathBuf> {
    let id = key
        .strip_prefix(loka_shared::world::DIRECT_PREFIX)
        .and_then(|rest| rest.parse::<Uuid>().ok())
        .ok_or_else(|| anyhow!("invalid folder session key"))?;
    let folder = read_shared_folders(root)
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(|| anyhow!("this folder is no longer shared on this Mac; add it again in the Loka app"))?;
    let path = std::fs::canonicalize(&folder.path)
        .map_err(|_| anyhow!("the folder {} is missing on this Mac", folder.path.display()))?;
    if !path.is_dir() || path.parent().is_none() {
        bail!("the shared folder is not a directory");
    }
    let runner = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if path.starts_with(&runner) || runner.starts_with(&path) {
        bail!("the runner's own folder cannot be shared");
    }
    Ok(loka_shared::platform::normal_path(path))
}

fn compose_project_name(workspace_key: &str) -> String {
    let name: String = workspace_key
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '_' | '-') => c,
            _ => '-',
        })
        .collect();
    format!("world-{}", name.trim_matches('-'))
}

fn required_env(name: &str) -> Result<String> {
    let value = std::env::var(name).with_context(|| format!("{name} is required"))?;
    if value.trim().is_empty() {
        bail!("{name} is required");
    }
    Ok(value)
}

pub(crate) fn ensure_success(status: StatusCode, operation: &str) -> Result<()> {
    if status.is_success() {
        Ok(())
    } else {
        bail!("{operation} returned {status}")
    }
}

async fn reconnect_delay() {
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_millis() as u64
        % 3_000;
    tokio::time::sleep(Duration::from_millis(2_000 + jitter)).await;
}

#[cfg(test)]
mod together_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_runner::outbox::{Batch, Deliver, Sent};
    #[cfg(unix)]
    static BROWSER_FIXTURES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn a_full_disk_claims_chat_but_no_work_until_there_is_room() {
        let disk_gated: Vec<String> = DISK_GATED_KINDS.map(String::from).to_vec();
        let low = claimable_kinds(true, false, false);
        assert!(!low.is_empty() && low.iter().all(|kind| !disk_gated.contains(kind)), "chat turns still run: {low:?}");
        let room = claimable_kinds(true, true, true);
        assert!(disk_gated.iter().all(|kind| room.contains(kind)), "every work and publish kind is claimed again once there is room: {room:?}");
        assert!(claimable_kinds(false, false, false).is_empty());
        assert_eq!(claimable_kinds(false, true, false), WORK_KINDS.map(String::from).to_vec(), "a busy chat lane does not hold back work");
        assert_eq!(claimable_kinds(false, false, true), PUBLISH_KINDS.map(String::from).to_vec(), "busy LLM work slots never hold back publish");
    }

    #[test]
    fn recorded_pr_lookup_uses_the_url_repo_not_the_workspace_repo() {
        let publish = |url: Option<&str>, number: Option<i64>| RunnerPublish {
            repo: "o/repo-b".into(),
            branch: "fix-x-dcec4a9d".into(),
            recovery_branch: Some("fix-x-dcec4a9d".into()),
            base_branch: "main".into(),
            commit_message: "m".into(),
            pr_title: "t".into(),
            pr_body: "b".into(),
            pr_url: url.map(str::to_string),
            pr_number: number,
            reported_pr_number: None,
            stack_onto_pr: None,
            other_writer: None,
        };
        let recorded = publish(Some("https://github.com/o/repo-a/pull/21"), Some(21));
        let tracked = tracked_publish_pr(&recorded).unwrap().unwrap();
        assert_eq!((tracked.repo(), tracked.number()), ("o/repo-a", 21));
        assert!(tracked_publish_pr(&publish(None, None)).unwrap().is_none());
        assert!(tracked_publish_pr(&publish(Some("https://github.com/o/repo-a/pull/21"), None))
            .unwrap()
            .is_some());
        assert!(tracked_publish_pr(&publish(Some("https://github.com/o/repo-a/pull/21"), Some(22)))
            .is_err());
        assert!(tracked_publish_pr(&publish(Some(" "), Some(21))).is_err());
    }

    #[test]
    fn slack_capture_status_comes_from_the_mac_app() {
        let root = std::env::temp_dir().join(format!("loka-slack-status-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(slack_capture_from(&root), Value::Null);
        std::fs::write(root.join("slack-capture.json"), r#"{"enabled":true,"running":false,"workspaces":["Acme"],"error":"Open the Slack desktop app on this Mac and sign in."}"#).unwrap();
        let view = slack_capture_from(&root);
        assert_eq!(view["enabled"], true);
        assert_eq!(view["workspaces"], json!(["Acme"]));
        assert_eq!(view["error"], "Open the Slack desktop app on this Mac and sign in.");
        std::fs::write(root.join("slack-capture.json"), "not json").unwrap();
        assert_eq!(slack_capture_from(&root), Value::Null);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn slack_sender_is_added_or_refreshed_with_the_current_key() {
        let mut fresh = serde_json::Map::new();
        slack_servers(&mut fresh, "/app/slack_mcp.py", "new-key", None);
        assert_eq!(fresh["slack"]["env"]["WORLD_SLACK_CONNECTION_KEY"], "new-key");
        assert_eq!(fresh["slack"]["args"], json!(["-E", "-s", "/app/slack_mcp.py"]));

        let mut installed = serde_json::Map::new();
        installed.insert(
            "my-slack".into(),
            json!({"command": "python3", "args": ["/old/slack_mcp.py"], "env": {"WORLD_SLACK_CONNECTION_KEY": "stale", "WORLD_SLACK_TEAM_ID": "T1"}}),
        );
        slack_servers(&mut installed, "/app/slack_mcp.py", "new-key", None);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed["my-slack"]["env"]["WORLD_SLACK_CONNECTION_KEY"], "new-key");
        assert_eq!(installed["my-slack"]["env"]["WORLD_SLACK_TEAM_ID"], "T1");
        assert_eq!(installed["my-slack"]["args"], json!(["-E", "-s", "/app/slack_mcp.py"]));

        slack_servers(&mut installed, "/app/slack_mcp.py", "new-key", Some(&json!({ "team_id": "T2", "user_id": "U2" })));
        assert_eq!(installed["my-slack"]["env"]["WORLD_SLACK_TEAM_ID"], "T2");
        assert_eq!(installed["my-slack"]["env"]["WORLD_SLACK_USER_ID"], "U2");
    }

    #[test]
    fn slack_sender_receives_capture_identity() {
        let mut servers = serde_json::Map::new();
        let identity = json!({ "team_id": "T123", "user_id": "U456" });
        slack_servers(&mut servers, "/app/slack_mcp.py", "key", Some(&identity));
        assert_eq!(servers["slack"]["env"]["WORLD_SLACK_TEAM_ID"], "T123");
        assert_eq!(servers["slack"]["env"]["WORLD_SLACK_USER_ID"], "U456");
    }

    #[test]
    fn offline_tool_calls_get_an_answer_instead_of_a_closed_socket() {
        let call = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "post_message" } });
        let reply = offline_reply(&call).unwrap();
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["result"]["isError"], true);
        let list = offline_reply(&json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/list" })).unwrap();
        assert_eq!(list["error"]["code"], -32000);
        assert!(offline_reply(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
    }

    #[tokio::test]
    async fn requests_wait_for_a_restarting_api() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buffer).await;
            socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await.unwrap();
        });
        let client = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{port}/events");
        let started = Instant::now();
        let response = send_json_through_restart(|| client.post(&url), &json!({ "events": [] })).await.unwrap();
        assert!(response.status().is_success());
        assert!(started.elapsed() >= Duration::from_millis(1000));
        server.await.unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let error = send_json(|| client.post(format!("http://127.0.0.1:{closed}/events")), &json!({})).await.unwrap_err();
        assert!(refused(&error));
    }

    #[tokio::test]
    async fn the_github_gate_asks_the_server_whether_a_lease_still_runs() {
        async fn answering(status: &'static str) -> Arc<dyn RunnerTransport> {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buffer = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buffer).await;
                let reply = format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                socket.write_all(reply.as_bytes()).await.unwrap();
            });
            api_at(format!("http://127.0.0.1:{port}"))
        }
        fn api_at(base_url: String) -> Arc<dyn RunnerTransport> {
            Arc::new(HttpRunnerTransport { client: Client::new(), stream_client: Client::new(), base_url, runner_id: Uuid::new_v4(), token: "t".into() })
        }
        let lease = Uuid::new_v4();
        assert_eq!(gate_lease_check(&answering("204 No Content").await)(lease).await, Some(true));
        assert_eq!(gate_lease_check(&answering("409 Conflict").await)(lease).await, Some(false));
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(gate_lease_check(&api_at(format!("http://127.0.0.1:{closed}")))(lease).await, None, "an unreachable server says nothing");
    }

    #[tokio::test]
    async fn mcp_leases_only_serve_their_own_process_tree() {
        let child = tokio::process::Command::new("sleep").arg("5").kill_on_drop(true).spawn().unwrap();
        let pid = child.id().unwrap();
        let lease_id = Uuid::new_v4();
        let me = std::process::id();
        let pids = Arc::new(Mutex::new(vec![cli::ProcessId { pid: me, started_at: cli::process_start(me) }.into()]));
        MCP_LEASES.lock().unwrap().insert(lease_id, McpLease { token: "lease-token".into(), pids, roots: media::MediaRoots::work_only(PathBuf::from("/work")), delivery: crate::world::tool_catalog::Delivery::Index });
        assert_eq!(lease_for_process(pid).await, Some((lease_id, "lease-token".to_string(), media::MediaRoots::work_only(PathBuf::from("/work")), crate::world::tool_catalog::Delivery::Index)));
        assert_eq!(lease_for_process(1).await, None);
        drop(OpenMcpLease(lease_id));
        assert_eq!(lease_for_process(pid).await, None);
        let reused = Uuid::new_v4();
        let stale = Arc::new(Mutex::new(vec![cli::ProcessId { pid: me, started_at: cli::process_start(me).map(|start| start + 1) }.into()]));
        MCP_LEASES.lock().unwrap().insert(reused, McpLease { token: "old-token".into(), pids: stale.clone(), roots: media::MediaRoots::work_only(PathBuf::new()), delivery: Default::default() });
        assert_eq!(lease_for_process(pid).await, None, "a recycled pid never inherits an exited job's lease");
        assert!(live_pids(&stale).is_empty());
        drop(OpenMcpLease(reused));
    }

    #[test]
    fn workspace_keys_cannot_escape_the_root() {
        for invalid in [
            "",
            "/tmp/task",
            "../task",
            "tasks/../../outside",
            "tasks/./one",
        ] {
            assert!(validated_relative_path(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            validated_relative_path("agents/6dd88a/tasks/42").unwrap(),
            PathBuf::from("agents/6dd88a/tasks/42")
        );
    }

    #[test]
    fn remote_environment_rejects_control_plane_secrets() {
        for name in [
            "REDIS_URL",
            "AUTH_SECRET",
            "WORLD_RUNNER_TOKEN",
            "GITHUB_TOKEN",
            cli::ROOM_ANSWER_ENV,
        ] {
            let environment = BTreeMap::from([(name.to_string(), "secret".to_string())]);
            assert!(filtered_environment(&environment, false).is_err(), "{name}");
        }
        let database = BTreeMap::from([("DATABASE_URL".to_string(), "app-db".to_string())]);
        assert_eq!(filtered_environment(&database, false).unwrap(), database);
        let environment = BTreeMap::from([("APP_ENDPOINT".to_string(), "value".to_string())]);
        assert_eq!(
            filtered_environment(&environment, false).unwrap(),
            environment
        );
        let environment =
            BTreeMap::from([("CLAUDE_CONFIG_DIR".to_string(), "/tmp/other".to_string())]);
        assert!(filtered_environment(&environment, true).is_err());
    }

    #[test]
    fn github_repository_and_ref_validation_is_narrow() {
        assert!(validate_git_ref("refs/heads/main..bad").is_err());
    }

    #[test]
    fn plain_ids_survive_redaction_and_real_secrets_do_not() {
        const QUEST: &str = "004d4f61-aa0f-470e-9d45-f8433ac161f1";
        const KEY: &str = "7c1f2a90-1b3d-4e5f-8a6b-9c0d1e2f3a4b";
        let definition = json!({
            "world": {
                "command": "loka-agent",
                "env": {
                    "WORLD_AGENT_ID": QUEST,
                    "WORLD_TASK_SESSION": QUEST,
                    "SERVICE_API_KEY": KEY,
                    "ACCESS_TOKEN": "environment-secret"
                },
                "headers": { "Authorization": format!("Bearer {KEY}"), "x-trace-id": QUEST }
            }
        });
        let mut secrets = Vec::new();
        collect_json_strings(&definition, &mut secrets);
        let redactor = Redactor::new(secrets);
        let path = format!("/Users/me/runner/workspaces/tasks/{QUEST}/scratch/video/out");
        let run = format!("set q {QUEST}\nopen {path}");
        for text in [format!("the quest is {QUEST}."), path.clone(), run.clone()] {
            assert_eq!(redactor.redact(&text), text);
        }
        assert_eq!(redactor.redact(&format!("{KEY} environment-secret")), "[REDACTED] [REDACTED]");
    }

    #[test]
    fn mcp_credentials_are_redacted_from_activity() {
        let definition = json!({
            "github": {
                "command": "example",
                "env": { "ACCESS_TOKEN": "environment-secret" },
                "headers": { "X-Api-Key": "header-secret" },
                "url": "https://example.test/mcp?token=url-secret"
            }
        });
        let mut secrets = Vec::new();
        collect_json_strings(&definition, &mut secrets);
        let text = Redactor::new(secrets).redact(
            "environment-secret header-secret https://example.test/mcp?token=url-secret",
        );
        assert_eq!(text, "[REDACTED] [REDACTED] [REDACTED]");
    }

    #[test]
    fn short_vault_values_are_not_redacted_everywhere() {
        let resolved = BTreeMap::from([
            ("PIN".to_string(), "42".to_string()),
            ("API_KEY".to_string(), "vault-secret".to_string()),
        ]);
        let redactor = Redactor::new(resolved.values());
        assert_eq!(redactor.values(), ["vault-secret".to_string()]);
        assert_eq!(redactor.redact("build 42 vault-secret"), "build 42 [REDACTED]");
    }

    #[test]
    fn turns_tasks_and_owner_asides_receive_world_tools() {
        for kind in ["turn", "task", "followup", "review"] {
            assert!(world_tools_for(kind, false), "{kind}");
        }
        assert!(world_tools_for("aside", true));
        assert!(!world_tools_for("aside", false));
        assert!(world_tools_for("quick", false));
        assert!(!world_tools_for("publish", true));
    }

    #[test]
    fn runner_advertises_room_answer_isolation() {
        assert_eq!(capabilities()["room_answer_isolation"], json!(true));
    }

    #[test]
    fn runner_advertises_the_vertex_broker() {
        assert_eq!(capabilities()["vertex_broker"], json!(true));
    }

    #[test]
    fn runner_advertises_transcripts() {
        assert_eq!(capabilities()["transcripts"], json!(true));
    }

    #[test]
    fn failed_runs_only_report_observed_or_existing_session_ids() {
        assert_eq!(
            select_session_id(Some("first".into()), None, false, false).as_deref(),
            Some("first")
        );
        assert_eq!(
            select_session_id(Some("fork".into()), Some("parent"), true, true).as_deref(),
            Some("fork")
        );
        assert_eq!(select_session_id(None, Some("fresh"), false, false), None);
        assert_eq!(
            select_session_id(None, Some("existing"), true, false).as_deref(),
            Some("existing")
        );
        assert_eq!(select_session_id(None, Some("parent"), true, true), None);
    }

    #[derive(Default)]
    struct DrainDeliver {
        events: Mutex<Vec<RunnerEvent>>,
    }

    impl Deliver for DrainDeliver {
        fn deliver<'a>(&'a self, _lease_id: Uuid, batch: &'a Batch) -> futures_util::future::BoxFuture<'a, Sent> {
            Box::pin(async move {
                if let Batch::Events(events) = batch {
                    self.events.lock().unwrap().extend(events.iter().cloned());
                }
                Sent::Delivered
            })
        }
    }

    #[tokio::test]
    async fn cancelled_jobs_drain_the_session_and_latest_usage_before_completion() {
        let root = std::env::temp_dir().join(format!("loka-drain-test-{}", Uuid::new_v4()));
        let delivered = Arc::new(DrainDeliver::default());
        let outbox = Outbox::open(&root, delivered.clone()).unwrap();
        let lease_id = Uuid::new_v4();
        let lane = outbox.lane(lease_id);
        let started = Arc::new(Mutex::new(None));
        let (sender, receiver) = mpsc::unbounded_channel();
        let sink = lane.sink();
        let observed = started.clone();
        let progress = Arc::new(Mutex::new(RunProgress::new(
            "tasks/drain/repo".into(),
            None,
            Redactor::default(),
            Arc::new(Mutex::new(Vec::new())),
        )));
        let mut drain = Some(tokio::spawn(async move {
            drain_events(receiver, sink, None, "task".into(), Redactor::default(), observed, Arc::new(Mutex::new(Vec::new())), progress, false).await;
        }));
        sender
            .send(StreamEvent::SessionStarted { session_id: "thread-1".into() })
            .unwrap();
        sender
            .send(StreamEvent::Usage(cli::Usage { input_tokens: 10, ..Default::default() }))
            .unwrap();
        sender
            .send(StreamEvent::Usage(cli::Usage { input_tokens: 20, ..Default::default() }))
            .unwrap();
        sender
            .send(StreamEvent::Usage(cli::Usage {
                input_tokens: 30,
                cache_write_input_tokens: Some(4),
                ..Default::default()
            }))
            .unwrap();
        let mut inner_wait = Box::pin(finish_event_drain(&mut drain));
        assert!(tokio::time::timeout(Duration::from_millis(10), &mut inner_wait).await.is_err());
        drop(inner_wait);
        drop(sender);
        finish_event_drain(&mut drain).await;
        let completion_session_id = started.lock().unwrap().clone();
        lane.complete(RunnerCompletion {
            output: String::new(),
            session_id: completion_session_id,
            cost_usd: 0.0,
            exit_code: 1,
            usage: RunnerUsage::default(),
            error: Some("cancelled".into()),
            workspace_key: "w".into(),
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            checkpoint: None,
            steered: Vec::new(),
            retryable: false,
            work_summary: None,
            context_sent: Default::default(),
            published_head: None,
            transcript_span: None,
            verify_result: None,
        })
        .await;
        let events = delivered.events.lock().unwrap();
        assert!(events.iter().any(|event| event.text == "Session started: thread-1"));
        let usage = events
            .iter()
            .filter(|event| event.kind == loka_shared::runners::USAGE_EVENT)
            .map(|event| serde_json::from_str::<cli::Usage>(&event.text).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(usage.last().map(|usage| usage.input_tokens), Some(30));
        assert_eq!(usage.last().and_then(|usage| usage.cache_write_input_tokens), Some(4));
        assert!(!usage.iter().any(|usage| usage.input_tokens == 20));
        drop(events);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn quest_job(kind: &str) -> RunnerJob {
        serde_json::from_value(json!({
            "lease_id": Uuid::new_v4(), "run_id": Uuid::new_v4(), "session_id": Uuid::new_v4(),
            "agent_id": Uuid::new_v4(), "runner_id": Uuid::new_v4(), "kind": kind, "cli": "claude",
            "model": "opus", "prompt": "p", "system_prompt": null,
            "workspace": {"key": "tasks/q/world", "repo": null, "branch": null, "base_branch": null, "create": false},
            "cli_session_id": null, "resume": false, "fork": false, "lean": false, "max_turns": 0,
            "timeout_secs": 60, "effort": null, "fast": false, "mcp_token": "t", "publish": null, "omp_models": null,
        }))
        .unwrap()
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_read_only_omp_run_gets_no_github_broker_but_all_supported_clis_broker_github() {
        let environment = BTreeMap::new();
        let job = |cli: &str, approval: &str| {
            let mut job = quest_job("task");
            job.cli = cli.to_string();
            job.approval = Some(approval.to_string());
            job
        };
        for cli in ["claude", "omp", "opencode", "cursor", "codex"] {
            assert!(brokers_github(&job(cli, "full"), false, true, &environment), "{cli} full");
            assert!(brokers_github(&job(cli, "auto"), false, true, &environment), "{cli} auto");
        }
        assert!(brokers_github(&job("claude", "read_only"), false, true, &environment));
        assert!(brokers_github(&job("opencode", "read_only"), false, true, &environment));
        assert!(brokers_github(&job("cursor", "read_only"), false, true, &environment));
        assert!(brokers_github(&job("codex", "read_only"), false, true, &environment));
        assert!(!brokers_github(&job("omp", "read_only"), false, true, &environment));
    }

    #[test]
    fn a_login_file_path_is_not_a_secret_but_its_neighbours_are() {
        let login = format!("{}/Users/me/.config/vertex-login/application_default_credentials.json", if cfg!(windows) { "C:" } else { "" });
        let mut job = quest_job("task");
        job.environment = BTreeMap::from([
            ("GOOGLE_APPLICATION_CREDENTIALS".to_string(), login.clone()),
            ("AWS_SHARED_CREDENTIALS_FILE".to_string(), "inline-contents-not-a-path".to_string()),
            ("FAL_KEY".to_string(), "fal-secret-value".to_string()),
        ]);
        let redactor = Redactor::new(redaction_values(&job));
        let failure = format!("EPERM: operation not permitted, open '{login}'");
        assert_eq!(redactor.redact(&failure), failure);
        assert_eq!(redactor.redact("inline-contents-not-a-path fal-secret-value"), "[REDACTED] [REDACTED]");
    }

    #[test]
    fn a_failed_run_names_why_its_login_file_was_not_shared() {
        let path = "/Users/me/.config/vertex-login/application_default_credentials.json";
        let denied = Some(("the agent does not live on this device".to_string(), path.to_string()));
        let failure = format!("omp model call failed: EPERM: operation not permitted, open '{path}'");
        let explained = with_vertex_denial(failure.clone(), denied.as_ref());
        assert!(explained.starts_with(&failure) && explained.ends_with("because the agent does not live on this device"), "{explained}");
        assert_eq!(with_vertex_denial("omp model call failed: 429".into(), denied.as_ref()), "omp model call failed: 429");
        assert_eq!(with_vertex_denial(failure.clone(), None), failure);
    }

    #[test]
    fn the_skill_catalog_is_sent_once_per_cli_session_and_again_when_it_changes() {
        use loka_shared::context::{SentContext, SKILLS_BLOCK};
        let skills = vec![
            MaterializedSkill {
                name: "notes".into(),
                description: "Durable notes for this agent.".into(),
                path: PathBuf::from("/runner/skills/s/notes.md"),
            },
            MaterializedSkill {
                name: "browser".into(),
                description: skill_description("", &crate::browser::skill("loka browser", crate::browser::Reach::Public)),
                path: PathBuf::from("/runner/skills/s/browser.md"),
            },
        ];
        let mut fresh = SentContext::default();
        let first = prompt_with_skills("do it", &skills, None, &mut fresh);
        assert!(
            first.starts_with("do it\n\n[skills]\n- notes: Durable notes for this agent. (/runner/skills/s/notes.md)\n- browser: "),
            "{first}"
        );
        assert!(first.contains("Browse the web") && first.contains("(/runner/skills/s/browser.md)"), "{first}");
        let mut resumed = fresh.clone();
        assert_eq!(prompt_with_skills("next", &skills, None, &mut resumed), "next", "a resumed session keeps the catalog it got");
        assert_eq!(resumed, fresh);
        let mut changed = fresh.clone();
        let fewer = prompt_with_skills("next", &skills[..1], None, &mut changed);
        assert!(fewer.contains("[skills]") && !fewer.contains("browser.md"), "{fewer}");
        assert_ne!(changed.hash(SKILLS_BLOCK), fresh.hash(SKILLS_BLOCK));
        let mut compacted = fresh.clone();
        assert_eq!(prompt_with_skills(cli::COMPACT_PROMPT, &skills, None, &mut compacted), cli::COMPACT_PROMPT);
        let mut none = SentContext::default();
        assert_eq!(prompt_with_skills("solo", &[], None, &mut none), "solo");

        let bare = vec![MaterializedSkill {
            name: "plain".into(),
            description: String::new(),
            path: PathBuf::from("/runner/skills/s/plain.md"),
        }];
        let mut bare_sent = SentContext::default();
        assert_eq!(
            prompt_with_skills("go", &bare, None, &mut bare_sent),
            "go\n\n[skills]\n- /runner/skills/s/plain.md"
        );

        let from_frontmatter = skill_description("", "---\nname: demo\ndescription: \"Check logs first.\"\n---\n# Body\n");
        assert_eq!(from_frontmatter, "Check logs first.");
        let apps_desc = skill_description("", &crate::apps::skill("loka apps"));
        assert!(apps_desc.contains("accessibility tree"), "{apps_desc}");
        let screen_desc = skill_description("", &crate::screen::skill("loka screen"));
        assert!(screen_desc.contains("screenshot"), "{screen_desc}");
        let huge = "word ".repeat(100);
        let bounded = bounded_skill_description(&huge);
        assert!(bounded.chars().count() <= MAX_SKILL_DESCRIPTION_CHARS && bounded.ends_with("..."), "{bounded}");
    }

    #[test]
    fn a_job_that_has_to_start_fresh_carries_its_instructions_and_resends_the_catalog() {
        use loka_shared::context::{SentContext, INSTRUCTIONS_BLOCK, SKILLS_BLOCK};
        let mut job = quest_job("turn");
        job.resume = true;
        job.cli_session_id = Some("gone".into());
        job.prompt = "hello".into();
        job.fresh_instructions = Some("[rules updated]\nSign every reply.".into());
        let mut sent = SentContext::default();
        sent.offer(INSTRUCTIONS_BLOCK, "rules");
        sent.offer(SKILLS_BLOCK, "[skills]\n- a.md");
        job.context_sent = sent.clone();
        let job = started_fresh(job);
        assert!(!job.resume);
        assert_eq!(job.prompt, format!("{TRANSCRIPT_GONE}\n\n[rules updated]\nSign every reply.\n\nhello"));
        assert_eq!(job.context_sent.hash(INSTRUCTIONS_BLOCK), sent.hash(INSTRUCTIONS_BLOCK));
        assert_eq!(job.context_sent.hash(SKILLS_BLOCK), None, "the new CLI session gets the catalog again");

        let mut task = quest_job("followup");
        task.prompt = "fix it".into();
        task.context_sent = SentContext::default();
        task.context_sent.offer(SKILLS_BLOCK, "[skills]\n- a.md");
        let task = started_fresh(task);
        assert_eq!(task.prompt, format!("{TRANSCRIPT_GONE}\n\nfix it"));
        assert_eq!(task.context_sent, SentContext::default());
    }

    #[test]
    fn only_turn_folder_and_quick_jobs_get_a_session_temp_folder() {
        for kind in ["turn", "direct", "quick"] {
            let job = quest_job(kind);
            assert_eq!(own_temp_session(&job), Some(job.session_id), "{kind}");
        }
        for kind in ["task", "followup", "review", "publish", "aside"] {
            assert_eq!(own_temp_session(&quest_job(kind)), None, "{kind}");
        }
    }

    #[tokio::test]
    async fn main_turn_extra_media_roots_includes_private_session_tmpdir() {
        let job = quest_job("turn");
        let work = PathBuf::from("/tmp/agents/main");
        let expected = crate::cli::private_temp_root().join(crate::cli::session_temp_name(job.session_id));
        let roots = crate::cli::scope_session_temp(own_temp_session(&job), async {
            extra_media_roots(&job, &work, false)
        })
        .await;
        assert!(
            roots.contains(&expected),
            "main-desk turn must include private session TMPDIR {} in extra_media_roots: {roots:?}",
            expected.display()
        );
    }

    #[tokio::test]
    async fn every_skill_of_a_run_has_a_file_of_its_own_whatever_it_is_called() {
        let root = std::env::temp_dir().join(format!("loka-skills-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("skills")).unwrap();
        let mut job = quest_job("task");
        let names = if cfg!(target_os = "macos") { ["review", "fix: why? <now>", "nul"].as_slice() } else { &["review", "fix: why? <now>", "nul", "up", "Up"] };
        job.skills = names.iter().map(|name| loka_shared::runners::RunnerSkill { name: name.to_string(), description: String::new(), body: format!("about {name}") }).collect();
        let made = materialize_skills(&root, &job).await.unwrap();
        for (name, skill) in names.iter().zip(&made) {
            assert_eq!((skill.name.as_str(), std::fs::read_to_string(&skill.path).unwrap()), (*name, format!("about {name}")));
            assert_eq!(skill.path.file_name().unwrap() == format!("{name}.md").as_str(), cfg!(unix) || matches!(*name, "review" | "up"));
            assert!(!skill.path.to_string_lossy().starts_with(r"\\?\"));
            assert_eq!(skill.path, loka_shared::platform::normal_path(std::fs::canonicalize(&skill.path).unwrap()));
        }
        assert_eq!(std::fs::read_dir(made[0].path.parent().unwrap()).unwrap().count(), names.len());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn quests_that_make_the_same_folder_at_once_all_get_it_and_a_link_is_still_refused() {
        let base = std::env::temp_dir().join(format!("loka-same-folder-{}", Uuid::new_v4().simple()));
        let (root, elsewhere) = (base.join("root"), base.join("elsewhere"));
        for dir in [&root, &elsewhere] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for round in 0..200 {
            let mut quests = tokio::task::JoinSet::new();
            for _ in 0..8 {
                let root = root.clone();
                quests.spawn(async move { secure_create_dir(&root, Path::new(&format!("{round}/tasks/world")), false).await });
            }
            while let Some(made) = quests.join_next().await {
                let made = made.unwrap().unwrap_or_else(|error| panic!("round {round}: {error:#}"));
                assert!(made.is_dir());
            }
        }
        cli::link_folder(&elsewhere, &root.join("planted"));
        let error = secure_create_dir(&root, Path::new("planted/world"), false).await.unwrap_err();
        assert!(error.to_string().contains("symlink"), "{error:#}");
        assert!(!elsewhere.join("world").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[tokio::test]
    async fn attached_files_land_on_disk_and_are_listed_in_the_prompt_note() {
        let root = std::env::temp_dir().join(format!("loka-files-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let mut job = quest_job("turn");
        job.lean = true;
        let id = Uuid::new_v4();
        let name = loka_shared::media::attachment_file_name(id, "New Recording.m4a", "audio/x-m4a");
        let audio = b"\0\0\0\x20ftypM4A fake audio bytes";
        job.files = vec![loka_shared::runners::RunnerFile {
            id,
            name: name.clone(),
            mime_type: "audio/x-m4a".into(),
            data_base64: STANDARD.encode(audio),
        }];
        let (paths, note) = materialize_files(&root, &job).await.unwrap();
        let note = note.unwrap();
        let path = loka_shared::platform::normal_path(std::fs::canonicalize(&root).unwrap()).join("uploads").join(job.run_id.to_string()).join(&name);
        assert_eq!(paths, vec![path.clone()]);
        assert_eq!(std::fs::read(&path).unwrap(), audio);
        assert!(note.contains(&format!("- {} (audio/x-m4a)", path.display())), "{note}");
        assert!(note.contains("New Recording.m4a"));
        assert!(note.contains("hand the work to a quest"));

        job.kind = "quick".into();
        job.lean = false;
        let (quick_paths, quick_note) = materialize_files(&root, &job).await.unwrap();
        let quick_note = quick_note.unwrap();
        assert_eq!(quick_paths, vec![path.clone()]);
        assert!(quick_note.contains("Open them directly with your file tools."), "{quick_note}");

        job.files[0].name = "../escape.m4a".into();
        assert!(materialize_files(&root, &job).await.is_err());
        assert!(!root.join("escape.m4a").exists() && !root.join("uploads").join("escape.m4a").exists());

        job.files[0].name = name;
        job.files[0].data_base64 = STANDARD.encode(vec![0u8; loka_shared::media::MAX_ATTACHED_FILE + 1]);
        assert!(materialize_files(&root, &job).await.is_err());

        job.files.clear();
        assert_eq!(materialize_files(&root, &job).await.unwrap(), (Vec::new(), None));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn quest_jobs_with_a_browser_or_screen_launcher_carry_the_gate_root() {
        let root = Path::new("/runner");
        for kind in ["task", "followup"] {
            assert!(crate::browser::wanted(kind) && crate::screen::wanted(kind), "{kind} must get the browser and screen");
            let job = quest_job(kind);
            let mut screen_only = BTreeMap::from([(crate::browser::ROOT_ENV.to_string(), "/spoofed".to_string())]);
            add_gate_environment(&mut screen_only, root, &job, None, Some("/x/loka-agent screen a".into()), None);
            assert_eq!(screen_only[crate::browser::ROOT_ENV], "/runner");
            assert_eq!(screen_only[crate::screen::LAUNCHER_ENV], "/x/loka-agent screen a");
            let mut browser_only = BTreeMap::new();
            add_gate_environment(&mut browser_only, root, &job, browser_grant(&job, true), None, None);
            assert_eq!(browser_only[crate::browser::ROOT_ENV], "/runner");
            assert_eq!(browser_only[crate::browser::SOCKET_ENV], "/runner/leases/browser.sock");
            let mut apps_only = BTreeMap::new();
            add_gate_environment(&mut apps_only, root, &job, None, None, Some("/x/loka-agent apps a".into()));
            assert_eq!(apps_only[crate::browser::ROOT_ENV], "/runner");
            assert_eq!(apps_only[crate::apps::LEASE_ENV], job.lease_id.to_string());
        }
        let none_job = quest_job("task");
        let mut none = BTreeMap::new();
        add_gate_environment(&mut none, root, &none_job, None, None, None);
        assert!(!none.contains_key(crate::browser::ROOT_ENV));
        assert!(!none.contains_key(crate::browser::SOCKET_ENV));
        assert!(!none.contains_key(crate::browser::LAUNCHER_ENV));
        assert_eq!(none.get(crate::cli::AGENT_ID_ENV).map(String::as_str), Some(none_job.agent_id.to_string().as_str()));
        assert_eq!(none.get(crate::cli::SESSION_ID_ENV).map(String::as_str), Some(none_job.session_id.to_string().as_str()));
        assert!(!crate::screen::wanted("turn") && !crate::browser::wanted("turn"));
    }

    #[cfg(unix)]
    fn private_page(job: &RunnerJob, spoof: &str) -> Vec<String> {
        let mut args = vec![job.agent_id.to_string()];
        args.extend((!spoof.is_empty()).then(|| spoof.to_string()));
        args.extend([job.run_id.to_string(), "open".into(), "http://192.168.1.9/".into()]);
        args
    }

    #[cfg(unix)]
    fn refused_for(reach: crate::browser::Reach) -> std::result::Result<crate::browser::Answer, crate::browser::Refusal> {
        Err(crate::browser::check_url("http://192.168.1.9/", reach).unwrap_err())
    }

    #[cfg(unix)]
    struct ResetBrowserSocket;

    #[cfg(unix)]
    impl Drop for ResetBrowserSocket {
        fn drop(&mut self) {
            let mut state = BROWSER_SOCKET_STATE.lock().unwrap();
            state.listener = None;
            state.path = None;
            state.failing = false;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_browser_socket_the_runner_listens_on_is_the_one_jobs_are_given() {
        let _browser_fixture = BROWSER_FIXTURES.lock().await;
        let _reset_socket = ResetBrowserSocket;
        let base = std::env::temp_dir().join(format!("loka-browser-sock-{}", Uuid::new_v4().simple()));
        let root = base.join("Library").join("Application Support").join("dev.ygpt.loka").join("runner");
        std::fs::create_dir_all(root.join("leases")).unwrap();
        let moved = crate::browser::socket_for(&root).unwrap();
        let clean_up = || {
            let _ = std::fs::remove_file(&moved);
            let _ = std::fs::remove_dir(moved.parent().unwrap());
            let _ = std::fs::remove_dir_all(&base);
        };
        if let Err(error) = listen_for_browser(&root) {
            let denied = error.chain().filter_map(|cause| cause.downcast_ref::<std::io::Error>()).any(|io| io.kind() == std::io::ErrorKind::PermissionDenied);
            clean_up();
            assert!(denied, "{error:#}");
            return;
        }
        let job = quest_job("review");
        let grant = browser_grant(&job, true).unwrap();
        let mut environment = BTreeMap::new();
        add_gate_environment(&mut environment, &root, &job, Some(grant), None, None);
        let socket = PathBuf::from(&environment[crate::browser::SOCKET_ENV]);
        assert!(!socket.to_string_lossy().contains(' ') && socket.as_os_str().len() <= 104, "{}", socket.display());
        assert_eq!(socket, moved);
        assert!(browser_socket_ready(), "the listener the runner opened is the one it reports");
        let me = std::process::id();
        let run = OpenBrowserRun::new(job.lease_id, grant, Arc::new(Mutex::new(vec![cli::ProcessId { pid: me, started_at: cli::process_start(me) }.into()])));
        let other_job = quest_job("task");
        let other_grant = browser_grant(&other_job, true).unwrap();
        let other = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
        let other_pid = other.id().unwrap();
        let other_run = OpenBrowserRun::new(other_job.lease_id, other_grant, Arc::new(Mutex::new(vec![cli::ProcessId { pid: other_pid, started_at: cli::process_start(other_pid) }.into()])));
        assert_eq!(browser_grant_for_process(other_pid), Some(other_grant), "the other job keeps its own grant");
        let ask = |socket: PathBuf, trusted: fn(u32, u32) -> bool, job: &RunnerJob| {
            let args = private_page(job, "");
            tokio::task::spawn_blocking(move || {
                let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
                crate::browser::request(&mut stream, &args, |pid| trusted(pid, me))
            })
        };
        let received = ask(socket.clone(), |pid, me| pid == me, &job).await.unwrap();
        assert_eq!(grant.reach, crate::browser::Reach::Public, "a review stays on the public web");
        assert_eq!(received, refused_for(grant.reach), "a job asking while another holds a grant is served with its own grant, over the real socket");
        assert_ne!(received, refused_for(other_grant.reach));
        assert!(ask(socket.clone(), |pid, me| pid == me, &other_job).await.unwrap().is_err_and(|refusal| refusal.to_string().contains("use the exact launcher")), "another job's launcher words are refused");
        assert!(ask(socket.clone(), |pid, me| pid != me, &job).await.unwrap().is_err(), "the peer pid of the real socket is checked");

        std::fs::remove_file(&moved).unwrap();
        assert!(!BROWSER_SOCKET_STATE.lock().unwrap().listener.as_ref().unwrap().listening(), "a removed socket is a dead listener");
        assert!(browser_socket_ready(), "the readiness check opens it again before anything is offered");
        assert_eq!(ask(socket.clone(), |pid, me| pid == me, &job).await.unwrap(), refused_for(grant.reach), "and jobs reach the reopened socket");

        drop(run);
        crate::browser::remember_session_run(&root, grant);
        let mut resumed = job.clone();
        resumed.previous_run_id = Some(job.run_id);
        resumed.run_id = Uuid::new_v4();
        resumed.lease_id = Uuid::new_v4();
        let resumed_grant = browser_grant(&resumed, true).unwrap();
        crate::browser::remember_session_run(&root, resumed_grant);
        let mut resumed_env = BTreeMap::new();
        add_gate_environment(&mut resumed_env, &root, &resumed, Some(resumed_grant), None, None);
        assert_eq!(resumed_env.get(crate::browser::LAUNCHER_ENV), environment.get(crate::browser::LAUNCHER_ENV), "resumed runs keep the exact same launcher string");
        let resumed_run = OpenBrowserRun::new(resumed.lease_id, resumed_grant, Arc::new(Mutex::new(vec![cli::ProcessId { pid: me, started_at: cli::process_start(me) }.into()])));
        let session_args = vec![job.agent_id.to_string(), job.session_id.to_string(), "open".into(), "http://192.168.1.9/".into()];
        let resumed_received = tokio::task::spawn_blocking({
            let socket = socket.clone();
            move || {
                let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
                crate::browser::request(&mut stream, &session_args, |pid| pid == me)
            }
        })
        .await
        .unwrap();
        assert_eq!(resumed_received, refused_for(resumed_grant.reach), "a resumed run accepts the session launcher over the real socket");
        let legacy_args = vec![job.agent_id.to_string(), job.run_id.to_string(), "open".into(), "http://192.168.1.9/".into()];
        let legacy_received = tokio::task::spawn_blocking({
            let socket = socket.clone();
            move || {
                let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
                crate::browser::request(&mut stream, &legacy_args, |pid| pid == me)
            }
        })
        .await
        .unwrap();
        assert_eq!(legacy_received, refused_for(resumed_grant.reach), "a resumed transcript using an older run-id launcher stays admitted over the real socket");
        assert!(ask(socket, |pid, me| pid == me, &other_job).await.unwrap().is_err_and(|refusal| refusal.to_string().contains("use the exact launcher")), "other quests stay refused after resume");
        drop(resumed_run);
        drop(other_run);
        drop(_reset_socket);
        clean_up();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_runner_decides_the_browser_reach_of_every_run_kind() {
        let _browser_fixture = BROWSER_FIXTURES.lock().await;
        use crate::browser::Reach;
        let expected = [
            ("task", Some(Reach::Loopback)),
            ("followup", Some(Reach::Loopback)),
            ("review", Some(Reach::Public)),
            ("quick", Some(Reach::Public)),
            ("aside", None),
            ("direct", None),
            ("turn", None),
            ("publish", None),
        ];
        let me = std::process::id();
        for (kind, reach) in expected {
            let job = quest_job(kind);
            assert_eq!(browser_grant(&job, false), None, "{kind} on a cloud runner or a Mac without the browser");
            let grant = browser_grant(&job, true);
            assert_eq!(grant.map(|grant| grant.reach), reach, "{kind} on the owner's device");
            let mut environment = BTreeMap::from([(crate::browser::SOCKET_ENV.to_string(), "/spoofed.sock".to_string())]);
            add_gate_environment(&mut environment, Path::new("/runner"), &job, grant, None, None);
            if let Some(launcher) = environment.get(crate::browser::LAUNCHER_ENV) {
                assert!(launcher.ends_with(" browser"), "no mode word or ids in {launcher}");
                assert_eq!(environment.get(crate::cli::AGENT_ID_ENV).map(String::as_str), Some(job.agent_id.to_string().as_str()));
                assert_eq!(environment.get(crate::cli::SESSION_ID_ENV).map(String::as_str), Some(job.session_id.to_string().as_str()));
            }
            let Some(grant) = grant else {
                assert_eq!(environment[crate::browser::SOCKET_ENV], "/spoofed.sock", "{kind} gets no runner socket");
                continue;
            };
            assert_eq!(environment[crate::browser::SOCKET_ENV], "/runner/leases/browser.sock");
            let child = tokio::process::Command::new("sleep").arg("5").kill_on_drop(true).spawn().unwrap();
            let gate_pid = child.id().unwrap();
            assert_eq!(browser_grant_for_process(gate_pid), None, "{kind}: nothing is granted before the run starts");
            let run = OpenBrowserRun::new(job.lease_id, grant, Arc::new(Mutex::new(vec![cli::ProcessId { pid: me, started_at: cli::process_start(me) }.into()])));
            assert_eq!(browser_grant_for_process(gate_pid), Some(grant), "{kind}: a process the run spawned gets its grant");
            assert_eq!(browser_grant_for_process(1), None);
            for spoof in ["web", "quest", "local"] {
                let (runner_end, mut gate_end) = std::os::unix::net::UnixStream::pair().unwrap();
                runner_end.set_nonblocking(true).unwrap();
                let answered = tokio::spawn(answer_browser(tokio::net::UnixStream::from_std(runner_end).unwrap(), std::env::temp_dir()));
                let args = private_page(&job, spoof);
                let received = tokio::task::spawn_blocking(move || crate::browser::request(&mut gate_end, &args, |pid| pid == me)).await.unwrap();
                answered.await.unwrap().unwrap();
                assert_eq!(received, refused_for(reach.unwrap()), "{kind}: asking for {spoof} never changes the reach the runner serves");
            }
            drop(run);
            assert_eq!(browser_grant_for_process(gate_pid), None, "{kind}: the grant ends with the run");
            let (runner_end, mut gate_end) = std::os::unix::net::UnixStream::pair().unwrap();
            runner_end.set_nonblocking(true).unwrap();
            let answered = tokio::spawn(answer_browser(tokio::net::UnixStream::from_std(runner_end).unwrap(), std::env::temp_dir()));
            let args = private_page(&job, "");
            let refused = tokio::task::spawn_blocking(move || crate::browser::request(&mut gate_end, &args, |pid| pid == me)).await.unwrap();
            assert!(answered.await.unwrap().is_err());
            assert_eq!(refused, Err(crate::browser::Refusal::Usage(crate::browser::OUTSIDE_A_RUN.into())));
        }
    }

    #[test]
    fn map_event_records_unclipped_raw_bytes_before_clipping() {
        let mapped = map_event(
            StreamEvent::ToolResult {
                tool: "Read".into(),
                output: "x".repeat(700_000),
            },
            &Redactor::default(),
            false,
        )
        .expect("mapped result");
        assert_eq!(mapped.kind, "result");
        assert_eq!(mapped.text.chars().count(), loka_shared::run_recording::EVENT_MAX_CHARS);
        assert_eq!(mapped.raw_bytes, Some(700_000));
    }

    #[tokio::test]
    async fn publish_job_skips_non_git_scratch_folder_after_mid_run_repo_attach() {
        let root = std::env::temp_dir().join(format!("loka-publish-scratch-{}", Uuid::new_v4().simple()));
        let scratch = root.join("workspaces").join("tasks").join("q1").join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(scratch.join("notes.txt"), "findings").unwrap();
        let mut job = quest_job("publish");
        job.workspace.key = "tasks/q1/scratch".into();
        job.workspace.repo = Some("acme/widgets".into());
        job.workspace.base_branch = Some("main".into());
        job.publish = Some(loka_shared::runners::RunnerPublish {
            repo: "acme/widgets".into(),
            branch: "fix-q1".into(),
            recovery_branch: None,
            base_branch: "main".into(),
            commit_message: "feat: scratch attach".into(),
            pr_title: "Scratch attach".into(),
            pr_body: "Body".into(),
            pr_url: None,
            pr_number: None,
            reported_pr_number: None,
            stack_onto_pr: None,
            other_writer: None,
        });
        let outcome = publish_job(&root, &job).await.expect("publish on scratch folder skips cleanly");
        assert_eq!(outcome.result.exit_code, 0);
        assert_eq!(outcome.pr_url, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cursor_quests_and_lean_turns_receive_injected_skills_without_adc_files() {
        let skills = vec![PathBuf::from("/runner/skills/s/browser.md"), PathBuf::from("/runner/skills/s/notes.md")];
        let files = vec![PathBuf::from("/runner/uploads/r/spec.pdf")];
        let mut cursor_task = quest_job("task");
        cursor_task.cli = "cursor".into();
        assert_eq!(readable_files_for_job(&cursor_task, &skills, &[]), skills);

        let mut omp_task = quest_job("task");
        omp_task.cli = "omp".into();
        assert!(readable_files_for_job(&omp_task, &skills, &[]).is_empty());
        assert_eq!(readable_files_for_job(&omp_task, &skills, &files), files);

        let mut quick_omp = quest_job("quick");
        quick_omp.cli = "omp".into();
        quick_omp.lean = false;
        assert_eq!(readable_files_for_job(&quick_omp, &skills, &files), files);

        let mut lean_turn = quest_job("turn");
        lean_turn.cli = "claude".into();
        lean_turn.lean = true;
        assert_eq!(readable_files_for_job(&lean_turn, &skills, &files), skills);
    }

    #[cfg(unix)]
    #[test]
    fn vertex_adc_file_enforces_owner_omp_gates_for_turns_and_quests() {
        let root = std::env::temp_dir().join(format!("loka-vtx-rr-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let home = std::fs::canonicalize(&root).unwrap();
        let cfg = home.join(".config").join("loka-vertex");
        std::fs::create_dir_all(&cfg).unwrap();
        let adc = cfg.join("application_default_credentials.json");
        std::fs::write(&adc, "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&adc, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let adc_str = adc.display().to_string();
        let models_yml = "\
providers:
  google-vertex:
    api: google-vertex
    auth: none
    headers:
      x-goog-user-project: proj-1
    models:
      - id: gemini-4-neon
";
        let make_job = |kind: &str| {
            let mut job = quest_job(kind);
            job.cli = "omp".into();
            job.model = "google-vertex/gemini-4-neon".into();
            job.private = true;
            job.omp_models = Some(models_yml.into());
            job.vertex_adc_path = Some(adc_str.clone());
            job.environment.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), adc_str.clone());
            job.environment.insert("GOOGLE_CLOUD_PROJECT".into(), "proj-1".into());
            job.environment.insert("GOOGLE_CLOUD_LOCATION".into(), "global".into());
            job
        };

        for kind in ["turn", "quick", "aside", "direct", "task", "followup", "review"] {
            let job = make_job(kind);
            let granted = vertex_adc_file_in(&job, &job.environment, true, false, false, Some(&home)).unwrap();
            assert!(granted.is_some(), "expected {kind} to be allowed");
        }

        let job = make_job("task");
        assert!(vertex_adc_file_in(&job, &job.environment, true, false, true, Some(&home)).unwrap().is_none());
        assert!(vertex_adc_file_in(&job, &job.environment, false, false, false, Some(&home)).is_err());
        assert!(vertex_adc_file_in(&job, &job.environment, true, true, false, Some(&home)).is_err());

        let mut shared_job = make_job("task");
        shared_job.private = false;
        assert!(vertex_adc_file_in(&shared_job, &shared_job.environment, true, false, false, Some(&home)).is_err());

        let publish_job = make_job("publish");
        assert!(vertex_adc_file_in(&publish_job, &publish_job.environment, true, false, false, Some(&home)).is_err());

        let mut other_cli = make_job("task");
        other_cli.cli = "claude".into();
        assert!(vertex_adc_file_in(&other_cli, &other_cli.environment, true, false, false, Some(&home)).is_err());

        let gcloud_dir = home.join(".config").join("gcloud");
        std::fs::create_dir_all(&gcloud_dir).unwrap();
        let gcloud_adc = gcloud_dir.join("application_default_credentials.json");
        std::fs::write(&gcloud_adc, "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&gcloud_adc, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let mut gcloud_job = make_job("task");
        let gcloud_str = gcloud_adc.display().to_string();
        gcloud_job.vertex_adc_path = Some(gcloud_str.clone());
        gcloud_job.environment.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), gcloud_str.clone());
        assert!(vertex_adc_file_in(&gcloud_job, &gcloud_job.environment, true, false, false, Some(&home)).is_err());

        let mut overridden_env = job.environment.clone();
        overridden_env.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), gcloud_str);
        assert!(vertex_adc_file_in(&job, &overridden_env, true, false, false, Some(&home)).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
    #[tokio::test]
    async fn slot_reservations_prevent_overclaiming_and_gate_work_on_disk_low() {
        let chat = Arc::new(Semaphore::new(2));
        let work = Arc::new(Semaphore::new(1));
        let publishes = Arc::new(Semaphore::new(1));
        let shells = Arc::new(Semaphore::new(1));
        let terminals = Arc::new(Semaphore::new(1));
        let views = Arc::new(Semaphore::new(1));
        let pr_checks = Arc::new(Semaphore::new(1));

        let mut reserved = SlotReservations::reserve(
            &chat,
            &work,
            &publishes,
            &shells,
            &terminals,
            &views,
            &pr_checks,
            SlotDemand { uids: 4, disk_low: false, beat: true, shell_claims: true, terminal_claims: true, shells_on: true },
        );
        assert!(reserved.kinds().iter().any(|k| k == "followup"));
        assert!(reserved.kinds().iter().any(|k| k == "publish"));
        assert!(reserved.kinds().iter().any(|k| k == "turn"));
        assert_eq!(work.available_permits(), 0, "work permit reserved before poll");
        assert_eq!(publishes.available_permits(), 0, "publish permit reserved before poll");
        assert_eq!(chat.available_permits(), 1, "chat permit reserved before poll");
        let taken = reserved.take_job_permit("followup", &chat, &work, &publishes).await.unwrap();
        drop(reserved);
        assert_eq!(chat.available_permits(), 2, "unused chat permit released immediately");
        assert_eq!(publishes.available_permits(), 1, "unused publish permit released immediately");
        assert_eq!(work.available_permits(), 0, "claimed work permit stays held");

        let mut busy_slots = SlotReservations::reserve(
            &chat,
            &work,
            &publishes,
            &shells,
            &terminals,
            &views,
            &pr_checks,
            SlotDemand { uids: 4, disk_low: false, beat: false, shell_claims: false, terminal_claims: false, shells_on: false },
        );
        assert!(!busy_slots.kinds().iter().any(|k| k == "followup"), "exhausted work lane cannot claim followup");
        assert!(busy_slots.kinds().iter().any(|k| k == "publish"), "exhausted LLM work lane still claims publish");
        assert!(busy_slots.kinds().iter().any(|k| k == "turn"), "open chat lane can still claim turn");
        let taken_publish = busy_slots.take_job_permit("publish", &chat, &work, &publishes).await.unwrap();
        drop(busy_slots);
        assert_eq!(publishes.available_permits(), 0, "claimed publish permit stays held");
        drop(taken_publish);
        drop(taken);

        let low_disk = SlotReservations::reserve(
            &chat,
            &work,
            &publishes,
            &shells,
            &terminals,
            &views,
            &pr_checks,
            SlotDemand { uids: 4, disk_low: true, beat: false, shell_claims: false, terminal_claims: false, shells_on: false },
        );
        assert!(!low_disk.kinds().iter().any(|k| k == "task"), "disk_low blocks work claims");
        assert!(!low_disk.kinds().iter().any(|k| k == "publish"), "disk_low blocks publish claims");
        assert!(low_disk.kinds().iter().any(|k| k == "turn"), "disk_low still permits chat");
    }

    #[test]
    fn busy_runner_never_sleeps_idle_wait_between_heartbeats() {
        assert_eq!(idle_wait_for(false, false, false), IDLE_WAIT);
        assert_eq!(idle_wait_for(false, false, true), HEARTBEAT_INTERVAL);
        assert_eq!(idle_wait_for(true, false, false), HEARTBEAT_INTERVAL);
        assert_eq!(idle_wait_for(false, true, false), HEARTBEAT_INTERVAL);
    }

    #[tokio::test]
    async fn dedicated_lease_keeper_renews_during_slow_startup_prep_and_stops_on_drop() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let beats = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let beats_srv = beats.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let beats_srv = beats_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
                    beats_srv.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"steers":[],"timeout_secs":null}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, response.as_bytes()).await;
                });
            }
        });
        let api: Arc<dyn RunnerTransport> = Arc::new(HttpRunnerTransport {
            client: Client::new(),
            stream_client: Client::new(),
            base_url: format!("http://127.0.0.1:{port}"),
            runner_id: Uuid::new_v4(),
            token: "tok".into(),
        });
        let root = std::env::temp_dir().join(format!("loka-keeper-{}", Uuid::new_v4().simple()));
        let keeper_progress = Arc::new(Mutex::new(RunProgress::new(
            "tasks/prep/repo".into(),
            Some("cli-prep-1".into()),
            Redactor::new(std::iter::empty::<String>()),
            Arc::new(Mutex::new(Vec::new())),
        )));
        let keeper = LeaseKeeper::start(
            api,
            root,
            LeaseKeeperConfig {
                lease_id: Uuid::new_v4(),
                job_kind: "followup".into(),
                ruled_cli: None,
                keys_version: None,
                timeout_secs: 600,
                interval: Duration::from_millis(35),
                outage_limit: None,
                immediate_first_beat: true,
                pids: Arc::new(Mutex::new(Vec::new())),
                progress: keeper_progress,
                persistent_mode: false,
                persistent_deadline_at: None,
                persistent_deadline_total_secs: None,
            },
            Arc::new(Notify::new()),
        );
        tokio::time::sleep(Duration::from_millis(160)).await;
        let during_prep = beats.load(Ordering::SeqCst);
        assert!(during_prep >= 3, "expected continuous startup heartbeats, got {during_prep}");
        drop(keeper);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let after_drop = beats.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(beats.load(Ordering::SeqCst), after_drop, "heartbeats must stop cleanly after drop");
        server.abort();
    }

    fn denying(command: &str) -> loka_shared::command_rules::Policy {
        loka_shared::command_rules::Policy { deny: vec![vec![command.into()]], ..Default::default() }
    }

    async fn api_answering(body: String) -> (Arc<dyn RunnerTransport>, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
                    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, response.as_bytes()).await;
                });
            }
        });
        let api = HttpRunnerTransport { client: Client::new(), stream_client: Client::new(), base_url: format!("http://127.0.0.1:{port}"), runner_id: Uuid::new_v4(), token: "tok".into() };
        (Arc::new(api), server)
    }

    async fn run_with_a_process(cli: &str, rules: &loka_shared::command_rules::Policy) -> (LeaseKeeper, tokio::process::Child, tokio::task::JoinHandle<()>) {
        let (api, server) = api_answering(json!({ "steers": [], "command_rules": rules }).to_string()).await;
        let child = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
        let pid = child.id().unwrap();
        let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli::ProcessId { pid, started_at: cli::process_start(pid) }.into()]));
        let keeper = LeaseKeeper::start(
            api,
            std::env::temp_dir().join(format!("loka-keeper-{}", Uuid::new_v4().simple())),
            LeaseKeeperConfig {
                lease_id: Uuid::new_v4(),
                job_kind: "task".into(),
                ruled_cli: Some(cli.into()),
                keys_version: None,
                timeout_secs: 600,
                interval: Duration::from_millis(35),
                outage_limit: None,
                immediate_first_beat: true,
                pids: pids.clone(),
                progress: Arc::new(Mutex::new(RunProgress::new("tasks/rules/repo".into(), None, Redactor::new(std::iter::empty::<String>()), pids))),
                persistent_mode: false,
                persistent_deadline_at: None,
                persistent_deadline_total_secs: None,
            },
            Arc::new(Notify::new()),
        );
        (keeper, child, server)
    }

    #[tokio::test]
    async fn rules_that_arrive_during_a_run_stop_it_where_they_cannot_be_enforced() {
        let (mut keeper, mut child, server) = run_with_a_process("claude", &denying("rm")).await;
        let stopped = tokio::time::timeout(Duration::from_secs(if cfg!(unix) { 1 } else { 20 }), &mut keeper.stop_rx).await;
        let flagged = keeper.rules_stopped.load(Ordering::SeqCst);
        let ended = tokio::time::timeout(Duration::from_secs(if cfg!(unix) { 1 } else { 10 }), child.wait()).await.is_ok();
        server.abort();
        if cfg!(unix) {
            assert!(stopped.is_err() && !flagged && !ended, "the command hub enforces the new rules, so the run goes on");
        } else {
            assert_eq!(stopped.unwrap().unwrap().to_string(), crate::cmd_hub::RULES_STOPPED);
            assert!(flagged && ended, "flagged {flagged}, ended {ended}");
        }
    }

    #[tokio::test]
    async fn no_rules_or_rules_for_a_cli_that_ignores_them_never_stop_a_run() {
        for (cli, rules) in [("claude", Default::default()), ("cursor", denying("rm"))] {
            assert!(!rules.is_empty() || cli == "claude");
            assert!(rules.is_empty() || !loka_shared::command_rules::enforced_for(cli), "{cli}");
            let (mut keeper, mut child, server) = run_with_a_process(cli, &rules).await;
            assert!(tokio::time::timeout(Duration::from_millis(500), &mut keeper.stop_rx).await.is_err(), "{cli}");
            assert!(child.try_wait().unwrap().is_none(), "{cli}");
            server.abort();
        }
    }

    #[test]
    fn a_run_stopped_for_new_rules_says_so_even_when_its_cli_ended_first() {
        let ended = || Err::<(), _>(anyhow!("the CLI exited with code 1"));
        assert_eq!(rules_stop_first(ended(), true).unwrap_err().to_string(), crate::cmd_hub::RULES_STOPPED);
        assert_eq!(rules_stop_first(ended(), false).unwrap_err().to_string(), "the CLI exited with code 1");
        assert!(rules_stop_first(Ok(()), true).is_ok(), "a run that finished in time keeps its result");
    }

    #[test]
    fn only_runs_with_an_agent_are_stopped_for_new_rules() {
        for kind in ["turn", "task", "followup", "review", "quick", "aside", "direct"] {
            assert!(runs_an_agent(kind), "{kind}");
        }
        for kind in [loka_shared::pr_actions::KIND, loka_shared::script_schedules::KIND, loka_shared::conditional_schedules::CHECK_RUN_KIND, "publish"] {
            assert!(!runs_an_agent(kind), "{kind}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn programs_see_the_quest_folder_they_were_started_in() {
        let base = std::env::temp_dir().join(format!("loka quest dir {}", Uuid::new_v4().simple()));
        let root = base.join("runner");
        let (shared, repo) = (base.join("shared folder"), base.join("repo"));
        for dir in [&root.join("workspaces"), &shared, &repo] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut job = quest_job("task");
        job.workspace.key = format!("tasks/{}/world", Uuid::new_v4());
        let quest = prepare_workspace(&root, &job.workspace).await.unwrap();
        let workspaces = root.join("workspaces");
        let again = canonical_contained(&workspaces, &workspaces.join(&job.workspace.key)).await.unwrap();
        assert_eq!(quest.as_os_str(), again.as_os_str());
        assert!(canonical_contained(&workspaces, &shared).await.is_err(), "a folder outside the root is still refused");
        assert!(canonical_contained(&loka_shared::platform::normal_path(workspaces.canonicalize().unwrap()), &quest).await.is_ok());

        let id = Uuid::new_v4();
        std::fs::write(root.join(FOLDERS_FILE), json!([{ "id": id, "path": shared, "name": "shared" }]).to_string()).unwrap();
        let direct = shared_folder(&root, &format!("{}{id}", loka_shared::world::DIRECT_PREFIX)).unwrap();

        assert!(cli::job_std_command("git").args(["init", "-q"]).current_dir(&repo).status().unwrap().success());
        std::env::set_var("WORLD_RUNNER_REPOSITORIES", json!({ "o/mapped": repo }).to_string());
        let mapped = repository_path(&root, "o/mapped").await;
        std::env::remove_var("WORLD_RUNNER_REPOSITORIES");

        let bash = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"Git\bin\bash.exe");
        for dir in [quest, direct, mapped.unwrap()] {
            std::fs::write(dir.join("package.json"), r#"{"name":"quest","version":"1.0.0","scripts":{"where":"cd"}}"#).unwrap();
            let runs: [(&Path, &[&str]); 4] = [
                (Path::new("cmd.exe"), &["/d", "/c", "cd"]),
                (Path::new("npm.cmd"), &["run", "where"]),
                (Path::new("cmd.exe"), &["/d", "/c", "npm run where"]),
                (bash.as_path(), &["-c", "npm run where"]),
            ];
            for (program, args) in runs {
                let ran = std::process::Command::new(program).args(args).current_dir(&dir).env("npm_config_update_notifier", "false").output();
                let out = match ran {
                    Ok(out) => out,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound && program != Path::new("cmd.exe") => {
                        eprintln!("skipped: {} is not installed", program.display());
                        continue;
                    }
                    Err(error) => panic!("{}: {error}", program.display()),
                };
                let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                assert!(said.lines().any(|line| line.trim() == dir.to_string_lossy()), "{} {args:?} in {}: {said}", program.display(), dir.display());
            }
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_run_with_rules_is_refused_before_its_workspace_is_made() {
        let root = std::env::temp_dir().join(format!("loka-ruled-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        for (lean, rules, refused) in [(false, denying("rm"), true), (true, denying("rm"), false), (false, Default::default(), false)] {
            let (keeper, _child, server) = run_with_a_process("claude", &Default::default()).await;
            let (api, answering) = api_answering(json!({ "steers": [] }).to_string()).await;
            let outbox = Outbox::open(&root, Arc::new(api.clone())).unwrap();
            let mut job = quest_job("task");
            job.lean = lean;
            job.command_rules = Some(rules);
            job.workspace.key = "../outside".into();
            let progress = Arc::new(Mutex::new(RunProgress::new(job.workspace.key.clone(), None, Redactor::new(std::iter::empty::<String>()), Arc::new(Mutex::new(Vec::new())))));
            let events = outbox.lane(job.lease_id).sink();
            let done = execute_job(&api, &root, job, None, &Pool::new(0), keeper, events, Arc::default(), progress).await.unwrap();
            let error = done.error.expect("no such run finishes");
            assert_eq!(error.contains(crate::cmd_hub::RULES_NOT_STARTED), refused, "lean {lean}: {error}");
            if refused {
                assert!(!root.join("workspaces").exists(), "refused before anything was prepared");
            }
            server.abort();
            answering.abort();
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn serve_mcp_stdio_runs_concurrent_requests_without_blocking() {
        let tag = &Uuid::new_v4().simple().to_string()[..6];
        let dir = std::env::temp_dir().join(format!("lmcp-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("m.sock");
        let listener = IpcListener::bind(&sock).unwrap();
        let relay = tokio::spawn(async move {
            for _ in 0..3 {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut line = String::new();
                    BufReader::new(reader).read_line(&mut line).await.unwrap();
                    let req: Value = serde_json::from_str(&line).unwrap();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let reply = json!({ "jsonrpc": "2.0", "id": req["id"], "result": { "ok": true } });
                    writer.write_all(&serde_json::to_vec(&reply).unwrap()).await.unwrap();
                });
            }
        });
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
        );
        let (client_out, mut server_read) = tokio::io::duplex(64 * 1024);
        let started = Instant::now();
        serve_mcp_stdio(sock.clone(), std::io::Cursor::new(input.as_bytes()), client_out).await.unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_millis(300), "parallel runner MCP requests serialized ({elapsed:?})");

        let mut raw = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut server_read, &mut raw).await.unwrap();
        let mut ids: Vec<i64> = raw
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("valid JSON line")["id"].as_i64().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, vec![10, 11, 12]);
        relay.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn serve_mcp_stdio_writes_jsonrpc_error_immediately_and_reaps_tasks_while_open() {
        let tag = &Uuid::new_v4().simple().to_string()[..6];
        let dir = std::env::temp_dir().join(format!("lmcpe-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("m.sock");
        let listener = IpcListener::bind(&sock).unwrap();
        let relay = tokio::spawn(async move {
            for i in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                BufReader::new(reader).read_line(&mut line).await.unwrap();
                if i == 0 {
                    drop(writer);
                } else {
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let reply = json!({ "jsonrpc": "2.0", "id": req["id"], "result": { "ok": true } });
                    writer.write_all(&serde_json::to_vec(&reply).unwrap()).await.unwrap();
                }
            }
        });
        let (mut client_in, server_in) = tokio::io::duplex(4096);
        let (server_out, client_out) = tokio::io::duplex(4096);
        let server = tokio::spawn(serve_mcp_stdio(sock.clone(), server_in, server_out));
        let mut out_lines = BufReader::new(client_out).lines();

        client_in.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\"}\n").await.unwrap();
        client_in.flush().await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(2), out_lines.next_line())
            .await
            .expect("failed request must return JSON-RPC error without waiting for stdin EOF")
            .unwrap()
            .unwrap();
        let first_json: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(first_json["id"], 1);
        assert!(first_json["error"]["message"].as_str().is_some_and(|m| m.contains("runner MCP request failed")), "{first_json}");

        client_in.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\"}\n").await.unwrap();
        client_in.flush().await.unwrap();
        let second = tokio::time::timeout(Duration::from_secs(2), out_lines.next_line())
            .await
            .expect("subsequent request after error must still succeed")
            .unwrap()
            .unwrap();
        let second_json: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(second_json["id"], 2);
        assert_eq!(second_json["result"]["ok"], true);

        drop(client_in);
        server.await.unwrap().unwrap();
        relay.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct RecordingDeliver {
        completions: Arc<Mutex<Vec<(Uuid, RunnerCompletion)>>>,
    }

    impl Deliver for RecordingDeliver {
        fn deliver<'a>(&'a self, lease_id: Uuid, batch: &'a Batch) -> futures_util::future::BoxFuture<'a, Sent> {
            let completions = self.completions.clone();
            Box::pin(async move {
                if let Batch::Completion(completion) = batch {
                    completions.lock().unwrap().push((lease_id, (**completion).clone()));
                }
                Sent::Delivered
            })
        }
    }

    fn test_runner_api(base_url: String) -> RunnerApi {
        RunnerApi {
            client: Client::new(),
            stream_client: Client::new(),
            base_url,
            runner_id: Uuid::new_v4(),
            token: "test-token".into(),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_chat_command_that_runs_too_long_is_stopped() {
        let dir = std::env::temp_dir().join(format!("loka-shell-timeout-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("workspaces")).unwrap();
        let (base_url, server) = spawn_ok_heartbeat_server().await;
        let api = test_runner_api(base_url);
        let job = ShellJob { id: Uuid::new_v4(), command: "exec sleep 30".into(), workspace_key: "slow".into(), timeout_secs: 1, shell: Some("sh".into()) };
        let started = Instant::now();
        let finished = tokio::time::timeout(Duration::from_secs(15), execute_shell(&api, &dir, job)).await;
        server.abort();
        std::fs::remove_dir_all(&dir).unwrap();
        finished.expect("the command was stopped at its time limit").unwrap();
        assert!(started.elapsed() >= Duration::from_secs(1), "the command ran until its time limit");
    }

    async fn spawn_ok_heartbeat_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buf).await;
                    let body = br#"{"status":"online"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn wind_down_waits_for_finishing_job_without_duplicate_terminal_completion() {
        let dir = std::env::temp_dir().join(format!("loka-wind-down-ok-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (base_url, server) = spawn_ok_heartbeat_server().await;
        let api = test_runner_api(base_url);
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: recorded.clone() })).unwrap();
        let warm = Pool::new(4);
        let lease_id = Uuid::new_v4();
        let running = Arc::new(Mutex::new(BTreeMap::from([(lease_id, "agents/a".to_string())])));
        let active_progress: ActiveProgress = Arc::new(Mutex::new(BTreeMap::from([(
            lease_id,
            Arc::new(Mutex::new(RunProgress::new(
                "agents/a".into(),
                Some("cli-sess-1".into()),
                Redactor::new(std::iter::empty::<String>()),
                Arc::new(Mutex::new(Vec::new())),
            ))),
        )])));
        let freed = Arc::new(Notify::new());

        let running_bg = running.clone();
        let progress_bg = active_progress.clone();
        let outbox_bg = outbox.clone();
        let freed_bg = freed.clone();
        let finisher = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            running_bg.lock().unwrap().remove(&lease_id);
            progress_bg.lock().unwrap().remove(&lease_id);
            let mut normal = failed_completion("agents/a".into(), String::new());
            normal.exit_code = 0;
            normal.error = None;
            normal.output = "finished cleanly".into();
            normal.session_id = Some("cli-sess-1".into());
            normal.retryable = false;
            outbox_bg.complete(lease_id, normal).await;
            freed_bg.notify_waiters();
        });

        wind_down(
            &api,
            &warm,
            &running,
            &active_progress,
            &outbox,
            &freed,
            Duration::from_millis(800),
            loka_shared::run_causes::UPDATE_PAUSE.to_string(),
        )
        .await;
        finisher.await.unwrap();
        server.abort();

        assert!(running.lock().unwrap().is_empty());
        let sent = recorded.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "completed job must not emit a duplicate terminal completion");
        assert_eq!(sent[0].0, lease_id);
        assert_eq!(sent[0].1.exit_code, 0);
        assert_eq!(sent[0].1.session_id.as_deref(), Some("cli-sess-1"));
        assert!(sent[0].1.error.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn wind_down_reports_retryable_failure_contract_for_unfinished_leases() {
        let dir = std::env::temp_dir().join(format!("loka-wind-down-fail-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (base_url, server) = spawn_ok_heartbeat_server().await;
        let api = test_runner_api(base_url);
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: recorded.clone() })).unwrap();
        let warm = Pool::new(4);
        let lease_a = Uuid::new_v4();
        let lease_b = Uuid::new_v4();
        let running = Mutex::new(BTreeMap::from([
            (lease_a, "tasks/t1/repo".to_string()),
            (lease_b, "agents/a2".to_string()),
        ]));
        let progress_a = Arc::new(Mutex::new(RunProgress::new(
            "tasks/t1/repo".into(),
            Some("cli-live-a".into()),
            Redactor::new(["super-secret-token"]),
            Arc::new(Mutex::new(Vec::new())),
        )));
        {
            let mut guard = progress_a.lock().unwrap();
            guard.on_tool_use();
            guard.on_tool_use();
            guard.set_git_head(Some("deadbeef1234567890".into()));
            guard.push_assistant_text("Halfway done with super-secret-token");
        }
        let active_progress = Mutex::new(BTreeMap::from([(lease_a, progress_a)]));
        let freed = Notify::new();

        wind_down(
            &api,
            &warm,
            &running,
            &active_progress,
            &outbox,
            &freed,
            Duration::from_millis(30),
            loka_shared::run_causes::UPDATE_PAUSE.to_string(),
        )
        .await;
        server.abort();

        assert!(running.lock().unwrap().is_empty());
        assert!(active_progress.lock().unwrap().is_empty());
        let sent = recorded.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        let by_lease: BTreeMap<Uuid, RunnerCompletion> = sent.into_iter().collect();
        let comp_a = by_lease.get(&lease_a).expect("completion A recorded");
        assert_eq!(comp_a.workspace_key, "tasks/t1/repo");
        assert_eq!(comp_a.exit_code, 1);
        assert!(comp_a.retryable);
        assert_eq!(comp_a.error.as_deref(), Some(loka_shared::run_causes::UPDATE_PAUSE));
        assert_eq!(comp_a.session_id.as_deref(), Some("cli-live-a"));
        assert!(comp_a.output.contains("Halfway done"));
        assert!(!comp_a.output.contains("super-secret-token"));
        let cp_a = RunCheckpoint::parse(comp_a.checkpoint.as_deref().expect("checkpoint A")).expect("valid checkpoint A");
        assert_eq!(cp_a.cli_session_id.as_deref(), Some("cli-live-a"));
        assert_eq!(cp_a.workspace_key, "tasks/t1/repo");
        assert_eq!(cp_a.last_tool_seq, 2);
        assert_eq!(cp_a.git_head.as_deref(), Some("deadbeef1234567890"));
        assert!(cp_a.interrupted);

        let comp_b = by_lease.get(&lease_b).expect("completion B recorded");
        assert_eq!(comp_b.workspace_key, "agents/a2");
        assert_eq!(comp_b.exit_code, 1);
        assert!(comp_b.retryable);
        assert!(comp_b.session_id.is_none());
        let cp_b = RunCheckpoint::parse(comp_b.checkpoint.as_deref().expect("checkpoint B")).expect("valid checkpoint B");
        assert_eq!(cp_b.workspace_key, "agents/a2");
        assert!(cp_b.interrupted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn held_leases_deduplicates_running_and_outbox_finishing_leases() {
        struct GatedDeliver {
            entered: Arc<tokio::sync::Barrier>,
            release: Arc<Notify>,
        }
        impl Deliver for GatedDeliver {
            fn deliver<'a>(&'a self, _lease_id: Uuid, _batch: &'a Batch) -> futures_util::future::BoxFuture<'a, Sent> {
                let entered = self.entered.clone();
                let release = self.release.clone();
                Box::pin(async move {
                    let notified = release.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    entered.wait().await;
                    notified.await;
                    Sent::Delivered
                })
            }
        }

        let dir = std::env::temp_dir().join(format!("loka-held-leases-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let entered = Arc::new(tokio::sync::Barrier::new(3));
        let release = Arc::new(Notify::new());
        let outbox = Outbox::open(
            &dir,
            Arc::new(GatedDeliver {
                entered: entered.clone(),
                release: release.clone(),
            }),
        )
        .unwrap();
        let lease_a = Uuid::new_v4();
        let lease_b = Uuid::new_v4();
        let lease_c = Uuid::new_v4();
        let running = Mutex::new(BTreeMap::from([
            (lease_a, "agents/a".to_string()),
            (lease_b, "agents/b".to_string()),
        ]));
        let mut tasks = Vec::new();
        for (lease_id, ws) in [(lease_a, "agents/a"), (lease_c, "agents/c")] {
            let outbox = outbox.clone();
            tasks.push(tokio::spawn(async move {
                outbox
                    .complete(lease_id, failed_completion(ws.into(), "pending".into()))
                    .await;
            }));
        }
        entered.wait().await;
        let finishing = outbox.finishing();
        assert!(finishing.contains(&lease_a) && finishing.contains(&lease_c));
        let held = held_leases(&running, &outbox);
        assert_eq!(held.len(), 3);
        assert!(held.contains(&lease_a) && held.contains(&lease_b) && held.contains(&lease_c));
        release.notify_waiters();
        for task in tasks {
            task.await.unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lease_keeper_sends_live_checkpoint_with_git_head_on_heartbeat() {
        let repo = std::env::temp_dir().join(format!("loka-cp-git-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&repo).unwrap();
        let git_ok = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env_remove("GIT_CONFIG_GLOBAL")
                .env("GIT_AUTHOR_NAME", "Loka Test")
                .env("GIT_AUTHOR_EMAIL", "test@loka.local")
                .env("GIT_COMMITTER_NAME", "Loka Test")
                .env("GIT_COMMITTER_EMAIL", "test@loka.local")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        git_ok(&["init", "-q"]);
        std::fs::write(repo.join("hello.txt"), "hi\n").unwrap();
        git_ok(&["add", "hello.txt"]);
        git_ok(&["commit", "-q", "--no-gpg-sign", "-m", "init"]);
        let expected_head = String::from_utf8(
            std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();

        let captured: Arc<Mutex<Vec<LeaseBeat>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_srv = captured.clone();
        let app = axum::Router::new().route(
            "/api/runner/leases/{lease_id}/heartbeat",
            axum::routing::post(move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let captured_srv = captured_srv.clone();
                async move {
                    let decoded = if headers.get(axum::http::header::CONTENT_ENCODING).and_then(|v| v.to_str().ok()) == Some("gzip") {
                        use std::io::Read;
                        let mut dec = flate2::read::GzDecoder::new(body.as_ref());
                        let mut out = Vec::new();
                        dec.read_to_end(&mut out).unwrap();
                        out
                    } else {
                        body.to_vec()
                    };
                    if let Ok(beat) = serde_json::from_slice::<LeaseBeat>(&decoded) {
                        captured_srv.lock().unwrap().push(beat);
                    }
                    axum::Json(LeaseSteers::default())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let api = test_runner_api(format!("http://127.0.0.1:{port}"));
        let root = std::env::temp_dir().join(format!("loka-cp-keeper-{}", Uuid::new_v4().simple()));
        let progress = Arc::new(Mutex::new(RunProgress::new(
            "tasks/cp1/repo".into(),
            Some("cli-cp-live".into()),
            Redactor::new(["top-secret-key"]),
            Arc::new(Mutex::new(Vec::new())),
        )));
        {
            let mut guard = progress.lock().unwrap();
            guard.set_workspace(repo.clone());
            guard.on_tool_use();
            guard.on_tool_use();
            guard.on_tool_use();
            guard.push_text_delta("Working with top-secret-key");
        }
        let keeper = LeaseKeeper::start(
            Arc::new(api),
            root.clone(),
            LeaseKeeperConfig {
                lease_id: Uuid::new_v4(),
                job_kind: "task".into(),
                keys_version: None,
                ruled_cli: None,
                timeout_secs: 600,
                interval: Duration::from_millis(40),
                outage_limit: None,
                immediate_first_beat: true,
                pids: Arc::new(Mutex::new(Vec::new())),
                progress: progress.clone(),
                persistent_mode: false,
                persistent_deadline_at: None,
                persistent_deadline_total_secs: None,
            },
            Arc::new(Notify::new()),
        );
        for _ in 0..30 {
            if !captured.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        drop(keeper);
        server.abort();
        let beats = captured.lock().unwrap().clone();
        assert!(!beats.is_empty(), "expected at least one heartbeat");
        let cp = beats[0].checkpoint.as_ref().expect("heartbeat carries checkpoint");
        assert_eq!(cp.cli_session_id.as_deref(), Some("cli-cp-live"));
        assert_eq!(cp.workspace_key, "tasks/cp1/repo");
        assert_eq!(cp.last_tool_seq, 3);
        assert_eq!(cp.git_head.as_deref(), Some(expected_head.as_str()));
        assert!(!cp.interrupted);
        let partial = cp.partial_output.as_deref().expect("partial output captured");
        assert!(partial.contains("Working with"));
        assert!(!partial.contains("top-secret-key"));
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn per_job_fault_isolation_keeps_concurrent_jobs_running_on_error_and_panic() {
        let dir = std::env::temp_dir().join(format!("loka-isolate-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: recorded.clone() })).unwrap();
        let lease_err = Uuid::new_v4();
        let lease_panic = Uuid::new_v4();
        let lease_ok = Uuid::new_v4();
        let crashed_done = Arc::new(tokio::sync::Barrier::new(3));

        let progress_err = Arc::new(Mutex::new(RunProgress::new(
            "tasks/err/repo".into(),
            Some("cli-err".into()),
            Redactor::default(),
            Arc::new(Mutex::new(Vec::new())),
        )));
        progress_err.lock().unwrap().on_tool_use();
        progress_err.lock().unwrap().push_assistant_text("before fatal error");

        let progress_panic = Arc::new(Mutex::new(RunProgress::new(
            "tasks/panic/repo".into(),
            Some("cli-panic".into()),
            Redactor::default(),
            Arc::new(Mutex::new(Vec::new())),
        )));
        progress_panic.lock().unwrap().on_tool_use();
        progress_panic.lock().unwrap().on_tool_use();

        let progress_ok = Arc::new(Mutex::new(RunProgress::new(
            "tasks/ok/repo".into(),
            Some("cli-ok".into()),
            Redactor::default(),
            Arc::new(Mutex::new(Vec::new())),
        )));

        let lane_err = outbox.lane(lease_err);
        let lane_panic = outbox.lane(lease_panic);
        let lane_ok = outbox.lane(lease_ok);

        let b1 = crashed_done.clone();
        let task_err = tokio::spawn(async move {
            let (outcome, _, _) = supervise_job(
                lease_err,
                "tasks/err/repo".into(),
                progress_err,
                lane_err,
                Instant::now(),
                async { Err(anyhow!("uncheckpointed storage error")) },
            )
            .await;
            b1.wait().await;
            outcome
        });

        let b2 = crashed_done.clone();
        let task_panic = tokio::spawn(async move {
            let (outcome, _, _) = supervise_job(
                lease_panic,
                "tasks/panic/repo".into(),
                progress_panic,
                lane_panic,
                Instant::now(),
                async {
                    panic!("boom in job B");
                },
            )
            .await;
            b2.wait().await;
            outcome
        });

        let b3 = crashed_done.clone();
        let task_ok = tokio::spawn(async move {
            let (outcome, _, _) = supervise_job(
                lease_ok,
                "tasks/ok/repo".into(),
                progress_ok,
                lane_ok,
                Instant::now(),
                async move {
                    b3.wait().await;
                    let mut done = failed_completion("tasks/ok/repo".into(), String::new());
                    done.exit_code = 0;
                    done.error = None;
                    done.retryable = false;
                    done.output = "job C succeeded".into();
                    done.session_id = Some("cli-ok".into());
                    Ok(done)
                },
            )
            .await;
            outcome
        });

        assert_eq!(task_err.await.unwrap(), "crashed");
        assert_eq!(task_panic.await.unwrap(), "crashed");
        assert_eq!(task_ok.await.unwrap(), "ok");

        let by_lease: BTreeMap<Uuid, RunnerCompletion> = recorded.lock().unwrap().clone().into_iter().collect();
        assert_eq!(by_lease.len(), 3);

        let comp_err = by_lease.get(&lease_err).expect("fatal error job delivered");
        assert_eq!(comp_err.session_id.as_deref(), Some("cli-err"));
        assert!(comp_err.error.as_deref().unwrap_or("").contains("uncheckpointed storage error"));
        assert_eq!(comp_err.output, "before fatal error");
        let cp_err = RunCheckpoint::parse(comp_err.checkpoint.as_deref().expect("err checkpoint")).unwrap();
        assert_eq!(cp_err.last_tool_seq, 1);

        let comp_panic = by_lease.get(&lease_panic).expect("panicked job delivered");
        assert_eq!(comp_panic.session_id.as_deref(), Some("cli-panic"));
        assert!(comp_panic.error.as_deref().unwrap_or("").contains("boom in job B"));
        let cp_panic = RunCheckpoint::parse(comp_panic.checkpoint.as_deref().expect("panic checkpoint")).unwrap();
        assert_eq!(cp_panic.last_tool_seq, 2);

        let comp_ok = by_lease.get(&lease_ok).expect("healthy concurrent job delivered");
        assert_eq!(comp_ok.exit_code, 0);
        assert!(comp_ok.error.is_none());
        assert_eq!(comp_ok.output, "job C succeeded");
        assert_eq!(comp_ok.session_id.as_deref(), Some("cli-ok"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn drain_until_idle_finishes_in_flight_leases_without_interrupting_and_exits_cleanly() {
        let dir = std::env::temp_dir().join(format!("loka-drain-idle-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (base_url, server) = spawn_ok_heartbeat_server().await;
        let api = test_runner_api(base_url);
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: recorded.clone() })).unwrap();
        let warm = Pool::new(4);
        let lease_id = Uuid::new_v4();
        let running = Arc::new(Mutex::new(BTreeMap::from([(lease_id, "tasks/drain-a".to_string())])));
        let active_progress: ActiveProgress = Arc::new(Mutex::new(BTreeMap::from([(
            lease_id,
            Arc::new(Mutex::new(RunProgress::new(
                "tasks/drain-a".into(),
                Some("cli-drain-1".into()),
                Redactor::new(std::iter::empty::<String>()),
                Arc::new(Mutex::new(Vec::new())),
            ))),
        )])));
        let freed = Arc::new(Notify::new());
        let (_stop_tx, mut stop_rx) = mpsc::channel::<()>(1);
        let control_dir = dir.join("workers");
        std::fs::create_dir_all(&control_dir).unwrap();

        let running_bg = running.clone();
        let progress_bg = active_progress.clone();
        let outbox_bg = outbox.clone();
        let freed_bg = freed.clone();
        let finisher = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let mut normal = failed_completion("tasks/drain-a".into(), String::new());
            normal.exit_code = 0;
            normal.error = None;
            normal.retryable = false;
            normal.output = "completed naturally during drain".into();
            normal.session_id = Some("cli-drain-1".into());
            outbox_bg.complete(lease_id, normal).await;
            running_bg.lock().unwrap().remove(&lease_id);
            progress_bg.lock().unwrap().remove(&lease_id);
            freed_bg.notify_waiters();
        });

        drain_until_idle(&api, &dir, &warm, &running, &active_progress, &outbox, &freed, &mut stop_rx, &control_dir, &AtomicBool::new(false))
            .await
            .unwrap();
        finisher.await.unwrap();
        server.abort();

        let recorded = recorded.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, lease_id);
        assert_eq!(recorded[0].1.exit_code, 0);
        assert!(recorded[0].1.error.is_none());
        assert_eq!(recorded[0].1.output, "completed naturally during drain");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn drain_until_idle_falls_back_to_checkpointed_wind_down_on_explicit_stop() {
        let dir = std::env::temp_dir().join(format!("loka-drain-stop-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (base_url, server) = spawn_ok_heartbeat_server().await;
        let api = test_runner_api(base_url);
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: recorded.clone() })).unwrap();
        let warm = Pool::new(4);
        let lease_id = Uuid::new_v4();
        let running = Arc::new(Mutex::new(BTreeMap::from([(lease_id, "tasks/drain-stop".to_string())])));
        let progress = Arc::new(Mutex::new(RunProgress::new(
            "tasks/drain-stop".into(),
            Some("cli-drain-stop".into()),
            Redactor::new(std::iter::empty::<String>()),
            Arc::new(Mutex::new(Vec::new())),
        )));
        progress.lock().unwrap().push_assistant_text("checkpointed before explicit stop");
        let active_progress: ActiveProgress = Arc::new(Mutex::new(BTreeMap::from([(lease_id, progress)])));
        let freed = Arc::new(Notify::new());
        let (stop_tx, mut stop_rx) = mpsc::channel::<()>(1);
        let control_dir = dir.join("workers");
        std::fs::create_dir_all(&control_dir).unwrap();

        let stopper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let _ = stop_tx.send(()).await;
        });
        std::env::set_var("WORLD_RUNNER_DRAIN_SECS", "0");
        drain_until_idle(&api, &dir, &warm, &running, &active_progress, &outbox, &freed, &mut stop_rx, &control_dir, &AtomicBool::new(false))
            .await
            .unwrap();
        std::env::remove_var("WORLD_RUNNER_DRAIN_SECS");
        stopper.await.unwrap();
        server.abort();

        let recorded = recorded.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, lease_id);
        assert!(recorded[0].1.retryable);
        assert_eq!(recorded[0].1.session_id.as_deref(), Some("cli-drain-stop"));
        assert!(recorded[0].1.output.contains("checkpointed before explicit stop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn versioned_drain_handoff_stops_old_worker_claims_while_new_worker_claims_concurrently() {
        use tokio::io::AsyncReadExt as _;

        let dir = std::env::temp_dir().join(format!("loka-handoff-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let control_dir = dir.join("workers");
        std::fs::create_dir_all(&control_dir).unwrap();

        let old_polls_after_drain = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let new_polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let drained_flag = Arc::new(AtomicBool::new(false));
        let new_polled_notify = Arc::new(Notify::new());

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let old_polls_srv = old_polls_after_drain.clone();
        let new_polls_srv = new_polls.clone();
        let drained_srv = drained_flag.clone();
        let notify_srv = new_polled_notify.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let old_polls_srv = old_polls_srv.clone();
                let new_polls_srv = new_polls_srv.clone();
                let drained_srv = drained_srv.clone();
                let notify_srv = notify_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("/poll") {
                        if req.contains("Runner tok-new") {
                            new_polls_srv.fetch_add(1, Ordering::SeqCst);
                            notify_srv.notify_waiters();
                        } else if drained_srv.load(Ordering::Acquire) {
                            old_polls_srv.fetch_add(1, Ordering::SeqCst);
                        }
                        r#"{"status":"online","retry":false}"#
                    } else if first_line.contains("/heartbeat") {
                        r#"{"id":"00000000-0000-0000-0000-000000000000","name":"test","platform":"macos","status":"online","capabilities":{},"last_seen_at":null,"created_at":"2026-01-01T00:00:00Z","agent_count":0,"owner_user_id":null,"shared":false,"owner_name":null}"#
                    } else {
                        "{}"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let make_api = |token: &str| -> Arc<dyn RunnerTransport> {
            Arc::new(HttpRunnerTransport {
                client: Client::builder().build().unwrap(),
                stream_client: Client::builder().build().unwrap(),
                base_url: format!("http://{addr}"),
                runner_id: Uuid::new_v4(),
                token: token.to_string(),
            })
        };

        let old_api = make_api("tok-old");
        let old_recorded = Arc::new(Mutex::new(Vec::new()));
        let old_outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: old_recorded.clone() })).unwrap();
        let old_lease = Uuid::new_v4();
        let old_running = Arc::new(Mutex::new(BTreeMap::from([(old_lease, "tasks/old-job".to_string())])));
        let (old_stop_tx, old_stop_rx) = mpsc::channel(1);
        let old_control = Arc::new(control::ControlHandle::new(
            "0.6.2".to_string(),
            "hash-old".to_string(),
            old_running.clone(),
            old_outbox.clone(),
            old_stop_tx,
        ));
        old_control.request_drain();
        drained_flag.store(true, Ordering::Release);
        assert_eq!(old_control.status().state, control::WorkerState::Draining);
        assert_eq!(old_control.status().active_leases, 1);

        let old_loop = tokio::spawn(runner_loop(
            old_api,
            dir.clone(),
            None,
            crate::resources::Budget { cpus: 2, memory_mb: 2048, chat_slots: 1, work_slots: 1, warm_sessions: 1 },
            old_running.clone(),
            old_outbox.clone(),
            old_stop_rx,
            old_control.clone(),
            control_dir.clone(),
            loka_shared::platform::GitBashHold::default(),
            Arc::new(AtomicBool::new(false)),
        ));

        let new_api = make_api("tok-new");
        let new_outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: Arc::new(Mutex::new(Vec::new())) })).unwrap();
        let new_running = Arc::new(Mutex::new(BTreeMap::new()));
        let (new_stop_tx, new_stop_rx) = mpsc::channel(1);
        let new_control = Arc::new(control::ControlHandle::new(
            "0.6.3".to_string(),
            "hash-new".to_string(),
            new_running.clone(),
            new_outbox.clone(),
            new_stop_tx,
        ));
        let new_loop = tokio::spawn(runner_loop(
            new_api,
            dir.clone(),
            None,
            crate::resources::Budget { cpus: 2, memory_mb: 2048, chat_slots: 1, work_slots: 1, warm_sessions: 1 },
            new_running.clone(),
            new_outbox.clone(),
            new_stop_rx,
            new_control.clone(),
            control_dir.clone(),
            loka_shared::platform::GitBashHold::default(),
            Arc::new(AtomicBool::new(false)),
        ));

        let waited = new_polled_notify.notified();
        tokio::pin!(waited);
        waited.as_mut().enable();
        if new_polls.load(Ordering::SeqCst) == 0 {
            tokio::time::timeout(Duration::from_secs(3), waited)
                .await
                .expect("new worker claims concurrently while old worker drains");
        }
        assert!(new_polls.load(Ordering::SeqCst) >= 1);
        assert_eq!(old_polls_after_drain.load(Ordering::SeqCst), 0, "draining old worker must not poll for new claims");

        old_running.lock().unwrap().remove(&old_lease);
        let mut done = failed_completion("tasks/old-job".into(), String::new());
        done.exit_code = 0;
        done.error = None;
        done.output = "old job done".into();
        old_outbox.complete(old_lease, done).await;

        new_control.request_drain();
        tokio::time::timeout(Duration::from_secs(5), async {
            old_loop.await.unwrap().unwrap();
            new_loop.await.unwrap().unwrap();
        })
        .await
        .expect("both old and new workers exit cleanly once idle");
        server.abort();

        assert_eq!(old_polls_after_drain.load(Ordering::SeqCst), 0);
        assert_eq!(old_recorded.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn verify_command_refuses_read_only_and_blocked_command_rules() {
        let dir = std::env::temp_dir().join(format!("loka-verify-guard-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = crate::cli::Redactor::new(Vec::<String>::new());

        let mut ro_job = quest_job("task");
        ro_job.approval = Some("read_only".into());
        let ro_res = run_verify_command(&ro_job, &dir, "echo hi", &secrets).await;
        assert!(!ro_res.passed);
        assert!(ro_res.output.contains("read-only"));

        let mut ruled_job = quest_job("task");
        ruled_job.command_rules = Some(loka_shared::command_rules::Policy {
            deny: vec![vec!["rm".into()]],
            ..Default::default()
        });
        let blocked_res = run_verify_command(&ruled_job, &dir, "rm -rf /tmp/nonexistent", &secrets).await;
        assert!(!blocked_res.passed);
        assert!(blocked_res.output.contains("blocked by command rules"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_output_redacts_secrets_and_patterns_before_clipping() {
        let secret = "super-secret-token-xyz-987654321";
        let secrets = crate::cli::Redactor::new(vec![secret.to_string()]);
        let pad = "a".repeat(VERIFY_OUTPUT_MAX_CHARS + 50);
        let raw = format!("{pad}\nleaked={secret}\nBearer sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz");
        let out = redact_and_clip_verify_output(&raw, &secrets);
        assert!(!out.contains(secret), "exact secret must be redacted before clipping");
        assert!(!out.contains("sk-ant-api03-"), "secret pattern must be redacted before clipping");
        assert!(out.chars().count() <= VERIFY_OUTPUT_MAX_CHARS + 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn script_schedule_job_blocks_commands_denied_by_command_rules() {
        let dir = std::env::temp_dir().join(format!("loka-script-rules-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("workspaces")).unwrap();

        let mut job = quest_job(loka_shared::script_schedules::KIND);
        job.script_schedule = Some(loka_shared::script_schedules::ScriptJob {
            schedule_id: Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("rm -rf /tmp/nonexistent", None, Some(10), None).unwrap(),
            previous_hash: None,
        });
        job.command_rules = Some(loka_shared::command_rules::Policy {
            deny: vec![vec!["rm".into()]],
            ..Default::default()
        });

        let outcome = script_schedule_job(&dir, &job).await.expect("script_schedule_job returns outcome");
        let result = loka_shared::script_schedules::ScriptResult::from_output(&outcome.result.output).expect("valid ScriptResult");
        assert_eq!(result.exit_code, -1);
        assert!(result.terminal, "blocked command must fail terminally: {result:?}");
        assert!(
            result.error.as_deref().unwrap_or("").contains("Loka blocked this command"),
            "expected command rule block, got {result:?}"
        );

        let non_repo_quest = Uuid::new_v4();
        let non_repo_key = format!("tasks/{non_repo_quest}/notes");
        let mut non_repo_job = quest_job(loka_shared::script_schedules::KIND);
        non_repo_job.workspace.key = non_repo_key.clone();
        non_repo_job.workspace.repo = None;
        non_repo_job.script_schedule = Some(loka_shared::script_schedules::ScriptJob {
            schedule_id: Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some(&non_repo_key), Some(10), None).unwrap(),
            previous_hash: None,
        });
        let non_repo_out = script_schedule_job(&dir, &non_repo_job).await.expect("non-repo script job");
        let non_repo_res = loka_shared::script_schedules::ScriptResult::from_output(&non_repo_out.result.output).expect("valid ScriptResult");
        assert!(
            dir.join("workspaces").join(&non_repo_key).is_dir(),
            "non-repo session workspace should be prepared without matching a hardcoded directory name: {non_repo_res:?}"
        );

        let missing_repo_key = format!("tasks/{}/infra", Uuid::new_v4());
        let mut missing_repo_job = quest_job(loka_shared::script_schedules::KIND);
        missing_repo_job.workspace.key = missing_repo_key.clone();
        missing_repo_job.workspace.repo = Some("fal-ai/infra".into());
        missing_repo_job.script_schedule = Some(loka_shared::script_schedules::ScriptJob {
            schedule_id: Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some(&missing_repo_key), Some(10), None).unwrap(),
            previous_hash: None,
        });
        let repo_out = script_schedule_job(&dir, &missing_repo_job).await.expect("missing repo script job");
        let repo_res = loka_shared::script_schedules::ScriptResult::from_output(&repo_out.result.output).expect("valid ScriptResult");
        assert_eq!(repo_res.exit_code, -1, "{repo_res:?}");
        assert!(repo_res.terminal, "missing repo dir must fail terminally: {repo_res:?}");
        assert!(!dir.join("workspaces").join(&missing_repo_key).exists(), "must never create a fake empty repo directory");

        let _ = std::fs::remove_dir_all(crate::cli::private_temp_root().join(crate::cli::quest_temp_name(non_repo_quest)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rules_stop_waits_for_lease_keeper_to_finish_stopping_the_tree() {
        let mut cmd = tokio::process::Command::new("ping");
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let (mut child, _guard) = loka_shared::platform::process::ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap();
        let pid = child.id().unwrap();
        let root = cli::ProcessRoot::of(&child).unwrap();
        let pids: SpawnedPids = Arc::new(Mutex::new(vec![root]));
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
        let rules_stopped = Arc::new(AtomicBool::new(false));
        let flagged = rules_stopped.clone();
        let started = Arc::new(Notify::new());
        let started_flag = started.clone();
        let keeper_pids = pids.clone();

        let keeper = AbortOnDrop(tokio::spawn(async move {
            flagged.store(true, Ordering::SeqCst);
            started_flag.notify_one();
            tokio::time::sleep(Duration::from_millis(150)).await;
            terminate_processes(&keeper_pids).await;
            let _ = stop_tx.send(anyhow!(crate::cmd_hub::RULES_STOPPED));
        }));

        started.notified().await;
        wait_for_keeper_stop(&mut stop_rx, rules_stopped.load(Ordering::SeqCst), false).await;
        drop(keeper);

        let alive = loka_shared::platform::process::is_process_alive(pid);
        let _ = child.kill().await;
        let _ = child.wait().await;
        assert!(!alive, "child process {pid} still ran when execute_job dropped LeaseKeeper");
    }

    #[cfg(windows)]
    fn manual_keeper(pids: SpawnedPids) -> (LeaseKeeper, tokio::sync::oneshot::Sender<anyhow::Error>, tokio::sync::watch::Sender<u64>) {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let (timeout_tx, timeout_rx) = tokio::sync::watch::channel(60u64);
        let keeper = LeaseKeeper {
            pids,
            keys_changed: Arc::new(Notify::new()),
            steer_slot: Arc::new(Mutex::new(None)),
            delivered: Arc::new(Mutex::new(Vec::new())),
            nudge: Arc::new(Notify::new()),
            timeout_rx,
            stop_rx,
            rules_stopped: Arc::new(AtomicBool::new(false)),
            stop_reason: Arc::new(Mutex::new(None)),
            _task: AbortOnDrop(tokio::spawn(std::future::pending())),
        };
        (keeper, stop_tx, timeout_tx)
    }

    #[cfg(windows)]
    fn spawn_test_ping() -> (tokio::process::Child, loka_shared::platform::process::ProcessTreeGuard, u32, cli::ProcessRoot) {
        let mut cmd = tokio::process::Command::new("ping.exe");
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let (child, guard) = loka_shared::platform::process::ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap();
        let pid = child.id().unwrap();
        let root = cli::ProcessRoot::of(&child).unwrap();
        (child, guard, pid, root)
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn drive_job_with_keeper_covers_cancel_orders_unrelated_errors_success_timeout_and_fallback() {
        let cancel = "runner lease was cancelled or revoked";

        {
            let (_cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let (_late_child, _late_guard, late_pid, late_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root]));
            let (mut keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            let reason_slot = keeper.stop_reason.clone();
            let recorded = Arc::new(Notify::new());
            let recorded_exec = recorded.clone();
            let exec_returned = Arc::new(Notify::new());
            let wait_exec = exec_returned.clone();
            let keeper_pids = pids.clone();
            keeper._task = AbortOnDrop(tokio::spawn(async move {
                *reason_slot.lock().unwrap() = Some(cancel.to_string());
                recorded.notify_one();
                wait_exec.notified().await;
                terminate_processes(&keeper_pids).await;
                keeper_pids.lock().unwrap().push(late_root);
                let _ = stop_tx.send(anyhow!(cancel));
            }));
            let execution = async move {
                recorded_exec.notified().await;
                exec_returned.notify_one();
                Err(cli::cli_exit_error(1, "opencode CLI exited with code 1: ".into()))
            };
            let (winner, run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(execution, keeper, &pids, 60, false),
            )
            .await
            .expect("execution-wins cancel finished");
            let cli_alive_after_drive = loka_shared::platform::process::is_process_alive(cli_pid);
            stop_remaining_after_cancel(&pids, run_stopped).await;
            let late_alive_after_sweep = loka_shared::platform::process::is_process_alive(late_pid);
            assert_eq!(winner, SelectOutcome::Execution);
            assert_eq!(result.err().unwrap().to_string(), cancel);
            assert!(!cli_alive_after_drive, "keeper was dropped before terminating pid {cli_pid}");
            assert!(!late_alive_after_sweep, "late pid {late_pid} survived post-cancel sweep");
            assert!(run_stopped);
        }

        {
            let (_cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let (_late_child, _late_guard, late_pid, late_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root]));
            let (mut keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            let reason_slot = keeper.stop_reason.clone();
            let keeper_pids = pids.clone();
            keeper._task = AbortOnDrop(tokio::spawn(async move {
                *reason_slot.lock().unwrap() = Some(cancel.to_string());
                terminate_processes(&keeper_pids).await;
                keeper_pids.lock().unwrap().push(late_root);
                let _ = stop_tx.send(anyhow!(cancel));
            }));
            let (winner, run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(std::future::pending(), keeper, &pids, 60, false),
            )
            .await
            .expect("keeper-wins cancel finished");
            let cli_alive_after_drive = loka_shared::platform::process::is_process_alive(cli_pid);
            stop_remaining_after_cancel(&pids, run_stopped).await;
            let late_alive_after_sweep = loka_shared::platform::process::is_process_alive(late_pid);
            assert_eq!(winner, SelectOutcome::KeeperStopped);
            assert!(run_stopped);
            assert_eq!(result.err().unwrap().to_string(), cancel);
            assert!(!cli_alive_after_drive);
            assert!(!late_alive_after_sweep);
        }

        {
            let (_cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root]));
            let (mut keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            let reason_slot = keeper.stop_reason.clone();
            let recorded = Arc::new(Notify::new());
            let recorded_exec = recorded.clone();
            let exec_returned = Arc::new(Notify::new());
            let wait_exec = exec_returned.clone();
            let keeper_pids = pids.clone();
            keeper._task = AbortOnDrop(tokio::spawn(async move {
                *reason_slot.lock().unwrap() = Some(cancel.to_string());
                recorded.notify_one();
                wait_exec.notified().await;
                terminate_processes(&keeper_pids).await;
                let _ = stop_tx.send(anyhow!(cancel));
            }));
            let execution = async move {
                recorded_exec.notified().await;
                exec_returned.notify_one();
                Err(anyhow!("workspace disk full"))
            };
            let (winner, run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(execution, keeper, &pids, 60, false),
            )
            .await
            .expect("unrelated-error overlap finished");
            let cli_alive_after_drive = loka_shared::platform::process::is_process_alive(cli_pid);
            stop_remaining_after_cancel(&pids, run_stopped).await;
            assert_eq!(winner, SelectOutcome::Execution);
            assert!(run_stopped);
            assert_eq!(result.err().unwrap().to_string(), "workspace disk full");
            assert!(!cli_alive_after_drive);
        }

        {
            let (_cli_child, _cli_guard, _cli_pid, cli_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root]));
            let (mut keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            let reason_slot = keeper.stop_reason.clone();
            let recorded = Arc::new(Notify::new());
            let recorded_exec = recorded.clone();
            let exec_returned = Arc::new(Notify::new());
            let wait_exec = exec_returned.clone();
            let keeper_pids = pids.clone();
            keeper._task = AbortOnDrop(tokio::spawn(async move {
                *reason_slot.lock().unwrap() = Some(cancel.to_string());
                recorded.notify_one();
                wait_exec.notified().await;
                terminate_processes(&keeper_pids).await;
                let _ = stop_tx.send(anyhow!(cancel));
            }));
            let execution = async move {
                recorded_exec.notified().await;
                exec_returned.notify_one();
                Ok(dummy_outcome(0))
            };
            let (winner, _run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(execution, keeper, &pids, 60, false),
            )
            .await
            .expect("natural-success overlap finished");
            assert_eq!(winner, SelectOutcome::Execution);
            assert_eq!(result.unwrap().result.exit_code, 0);
        }

        {
            let (mut cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root]));
            let (keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            *keeper.stop_reason.lock().unwrap() = Some(cancel.to_string());
            let _send_after_timeout_kills = AbortOnDrop(tokio::spawn(async move {
                let _ = cli_child.wait().await;
                let _ = stop_tx.send(anyhow!(cancel));
            }));
            let (winner, run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(std::future::pending(), keeper, &pids, 1, false),
            )
            .await
            .expect("timeout-wins finished");
            stop_remaining_after_cancel(&pids, run_stopped).await;
            assert_eq!(winner, SelectOutcome::LocalStop);
            assert!(run_stopped);
            assert_eq!(result.err().unwrap().to_string(), "runner job timed out");
            assert!(!loka_shared::platform::process::is_process_alive(cli_pid));
        }

        {
            let (_cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let (_late_child, _late_guard, late_pid, late_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root, late_root]));
            let (mut keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            *keeper.stop_reason.lock().unwrap() = Some(cancel.to_string());
            let exec_returned = Arc::new(Notify::new());
            let wait_exec = exec_returned.clone();
            keeper._task = AbortOnDrop(tokio::spawn(async move {
                wait_exec.notified().await;
                drop(stop_tx);
            }));
            let execution = async move {
                exec_returned.notify_one();
                Err(cli::cli_exit_error(1, "opencode CLI exited with code 1: ".into()))
            };
            let (winner, run_stopped, result) = tokio::time::timeout(
                Duration::from_secs(15),
                drive_job_with_keeper(execution, keeper, &pids, 60, false),
            )
            .await
            .expect("dropped-channel fallback finished");
            stop_remaining_after_cancel(&pids, run_stopped).await;
            assert_eq!(winner, SelectOutcome::Execution);
            assert!(run_stopped);
            assert_eq!(result.err().unwrap().to_string(), cancel);
            assert!(!loka_shared::platform::process::is_process_alive(cli_pid));
            assert!(!loka_shared::platform::process::is_process_alive(late_pid));
        }

        {
            let (_cli_child, _cli_guard, cli_pid, cli_root) = spawn_test_ping();
            let (_late_child, _late_guard, late_pid, late_root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![cli_root, late_root]));
            let (_stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
            tokio::time::timeout(
                Duration::from_secs(2),
                wait_for_keeper_stop_for(&mut stop_rx, true, false, Duration::from_millis(50)),
            )
            .await
            .expect("bounded wait timed out cleanly");
            stop_remaining_after_cancel(&pids, true).await;
            assert!(!loka_shared::platform::process::is_process_alive(cli_pid));
            assert!(!loka_shared::platform::process::is_process_alive(late_pid));
        }
    }

    #[cfg(windows)]
    async fn read_http_request(stream: &mut tokio::net::TcpStream) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            let Ok(Ok(n)) = tokio::time::timeout(
                Duration::from_millis(200),
                tokio::io::AsyncReadExt::read(stream, &mut chunk),
            )
            .await
            else {
                break;
            };
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]);
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + content_len {
                    break;
                }
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn production_lease_keeper_records_reason_before_termination_on_cancel_and_outage() {
        for (status, response, outage_limit, expected_reason) in [
            (
                404u16,
                &b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
                None,
                "runner lease was cancelled or revoked",
            ),
            (
                500u16,
                &b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
                Some(Duration::ZERO),
                "runner could not reach Loka for 0 minutes, so the run was stopped",
            ),
        ] {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let responded = Arc::new(AtomicBool::new(false));
            let mark_responded = responded.clone();
            let _server = AbortOnDrop(tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mark_responded = mark_responded.clone();
                    tokio::spawn(async move {
                        read_http_request(&mut stream).await;
                        let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, response).await;
                        let _ = tokio::io::AsyncWriteExt::shutdown(&mut stream).await;
                        mark_responded.store(true, Ordering::SeqCst);
                    });
                }
            }));
            let api: Arc<dyn RunnerTransport> = Arc::new(HttpRunnerTransport {
                client: Client::new(),
                stream_client: Client::new(),
                base_url: format!("http://127.0.0.1:{port}"),
                runner_id: Uuid::new_v4(),
                token: "tok".into(),
            });
            let (_child, _guard, pid, root) = spawn_test_ping();
            let pids: SpawnedPids = Arc::new(Mutex::new(vec![root]));
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            let (reason_tx, reason_rx) = std::sync::mpsc::channel::<Arc<Mutex<Option<String>>>>();
            let lock_pids = pids.clone();
            let obs_responded = responded.clone();
            let lock_thread = std::thread::spawn(move || {
                let _pids_guard = lock_pids.lock().unwrap();
                let _ = locked_tx.send(());
                let Ok(stop_reason) = reason_rx.recv_timeout(Duration::from_secs(5)) else {
                    return (false, None, false);
                };
                let wait_deadline = Instant::now() + Duration::from_secs(10);
                while !obs_responded.load(Ordering::SeqCst) && Instant::now() < wait_deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if !obs_responded.load(Ordering::SeqCst) {
                    return (false, None, false);
                }
                let obs_deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < obs_deadline {
                    let seen = stop_reason.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(reason) = seen {
                        let alive = loka_shared::platform::process::is_process_alive(pid);
                        return (true, Some(reason), alive);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                (true, None, false)
            });
            locked_rx.recv_timeout(Duration::from_secs(5)).expect("pids lock acquired");

            let mut keeper = LeaseKeeper::start(
                api,
                std::env::temp_dir(),
                LeaseKeeperConfig {
                    lease_id: Uuid::new_v4(),
                    job_kind: "task".into(),
                    ruled_cli: None,
                    keys_version: None,
                    timeout_secs: 600,
                    interval: Duration::from_millis(35),
                    outage_limit,
                    immediate_first_beat: true,
                    pids: pids.clone(),
                    progress: Arc::new(Mutex::new(RunProgress::new(
                        "tasks/cancel/repo".into(),
                        None,
                        Redactor::new(std::iter::empty::<String>()),
                        pids,
                    ))),
                    persistent_mode: false,
                    persistent_deadline_at: None,
                    persistent_deadline_total_secs: None,
                },
                Arc::new(Notify::new()),
            );
            let _ = reason_tx.send(keeper.stop_reason.clone());

            let (responded_ok, recorded, alive_while_blocked) =
                tokio::task::spawn_blocking(move || lock_thread.join().unwrap())
                    .await
                    .unwrap();

            assert!(responded_ok, "status={status}: heartbeat response not sent");
            assert_eq!(
                recorded.as_deref(),
                Some(expected_reason),
                "status={status}: stop_reason was not recorded before terminate_processes"
            );
            assert!(
                alive_while_blocked,
                "status={status}: child pid {pid} exited before terminate_processes unblocked"
            );

            let stopped = tokio::time::timeout(Duration::from_secs(15), &mut keeper.stop_rx)
                .await
                .expect("keeper sent stop_rx")
                .unwrap();
            assert_eq!(stopped.to_string(), expected_reason, "status={status}");
            assert!(!loka_shared::platform::process::is_process_alive(pid), "status={status}: child {pid} survived");
        }
    }

    #[cfg(windows)]
    fn dummy_outcome(exit_code: i32) -> ExecutionOutcome {
        ExecutionOutcome {
            result: crate::cli::CliResult {
                output: "done".into(),
                session_id: None,
                cost_usd: 0.0,
                exit_code,
                usage: crate::cli::Usage::default(),
                checkpoint: None,
            },
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            work_summary: None,
            context_sent: None,
            published_head: None,
            verify_result: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn keeper_stop_first_preserves_unrelated_errors_clean_success_and_non_forced_exits() {
        let cancel = "runner lease was cancelled or revoked";
        let outage = "runner could not reach Loka for 15 minutes, so the run was stopped";
        let clean = keeper_stop_first(Ok(dummy_outcome(0)), Some(cancel)).unwrap();
        assert_eq!(clean.result.exit_code, 0);
        let forced_outcome = keeper_stop_first(Ok(dummy_outcome(1)), Some(cancel)).err().unwrap();
        assert_eq!(forced_outcome.to_string(), cancel);
        let non_forced_outcome = keeper_stop_first(Ok(dummy_outcome(2)), Some(cancel)).unwrap();
        assert_eq!(non_forced_outcome.result.exit_code, 2);
        let ctrl_c_outcome = keeper_stop_first(Ok(dummy_outcome(-1073741510)), Some(cancel)).unwrap();
        assert_eq!(ctrl_c_outcome.result.exit_code, -1073741510);
        let cli_err = keeper_stop_first(Err(cli::cli_exit_error(1, "opencode CLI exited with code 1: ".into())), Some(cancel))
            .err()
            .unwrap();
        assert_eq!(cli_err.to_string(), cancel);
        let outage_err = keeper_stop_first(Err(cli::cli_exit_error(1, "opencode CLI exited with code 1: ".into())), Some(outage))
            .err()
            .unwrap();
        assert_eq!(outage_err.to_string(), outage);
        let other_exit = keeper_stop_first(Err(cli::cli_exit_error(2, "bad flag".into())), Some(cancel))
            .err()
            .unwrap();
        assert_eq!(other_exit.downcast_ref::<cli::CliExitError>().map(|e| e.exit_code), Some(2));
        let ctrl_c_err = keeper_stop_first(Err(cli::cli_exit_error(-1073741510, "ctrl-c".into())), Some(cancel))
            .err()
            .unwrap();
        assert_eq!(ctrl_c_err.downcast_ref::<cli::CliExitError>().map(|e| e.exit_code), Some(-1073741510));
        let unrelated_with_reason = keeper_stop_first(Err(anyhow!("opencode returned error: bad api key")), Some(cancel))
            .err()
            .unwrap();
        assert_eq!(unrelated_with_reason.to_string(), "opencode returned error: bad api key");
        let independent_exit_1 = keeper_stop_first(Err(cli::cli_exit_error(1, "real exit 1".into())), None)
            .err()
            .unwrap();
        assert_eq!(independent_exit_1.to_string(), "real exit 1");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stopped_run_kills_processes_spawned_while_stopping() {
        let root = std::env::temp_dir().join(format!("loka-stop-race-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let connected = Arc::new(Notify::new());
        let accepted = connected.clone();
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                accepted.notify_one();
                tokio::spawn(async move {
                    let _hold = stream;
                    std::future::pending::<()>().await;
                });
            }
        });
        let api: Arc<dyn RunnerTransport> = Arc::new(HttpRunnerTransport {
            client: Client::new(),
            stream_client: Client::new(),
            base_url: format!("http://127.0.0.1:{port}"),
            runner_id: Uuid::new_v4(),
            token: "tok".into(),
        });
        let outbox = Outbox::open(&root, Arc::new(api.clone())).unwrap();
        let workspace = root.join("workspaces").join("tasks").join("q-stop").join("world");
        std::fs::create_dir_all(&workspace).unwrap();
        for args in [
            &["init", "-q", "-b", "fix-stop"][..],
            &["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "init"][..],
            &["remote", "add", "origin", &format!("https://127.0.0.1:{port}/remote.git")][..],
        ] {
            assert!(cli::job_std_command("git").args(args).current_dir(&workspace).status().unwrap().success(), "{args:?}");
        }
        let mut job = quest_job("publish");
        job.workspace.key = "tasks/q-stop/world".into();
        job.workspace.repo = Some("acme/widgets".into());
        job.workspace.branch = Some("fix-stop".into());
        job.workspace.base_branch = Some("main".into());
        job.publish = Some(loka_shared::runners::RunnerPublish {
            repo: "acme/widgets".into(),
            branch: "fix-stop".into(),
            recovery_branch: None,
            base_branch: "main".into(),
            commit_message: "feat: stop race".into(),
            pr_title: "Stop race".into(),
            pr_body: "Body".into(),
            pr_url: None,
            pr_number: None,
            reported_pr_number: None,
            stack_onto_pr: None,
            other_writer: None,
        });
        let pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
        let (keeper, stop_tx, _timeout_tx) = manual_keeper(pids.clone());
        let progress = Arc::new(Mutex::new(RunProgress::new(
            job.workspace.key.clone(),
            None,
            Redactor::new(std::iter::empty::<String>()),
            pids.clone(),
        )));
        let events = outbox.lane(job.lease_id).sink();
        let run_api = api.clone();
        let run_root = root.clone();
        let run_task = tokio::spawn(async move {
            execute_job(&run_api, &run_root, job, None, &Pool::new(0), keeper, events, Arc::default(), progress).await
        });

        tokio::time::timeout(Duration::from_secs(30), connected.notified()).await.expect("check started");

        let mut cli_child = tokio::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$p = Start-Process ping.exe -ArgumentList '-n','60','127.0.0.1' -PassThru -WindowStyle Hidden; [Console]::Out.WriteLine($p.Id); [Console]::Out.Flush(); Start-Sleep -Seconds 60",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let cli_pid = cli_child.id().unwrap();
        let mut lines = tokio::io::BufReader::new(cli_child.stdout.take().unwrap()).lines();
        let grandchild_pid: u32 = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
            .await
            .expect("grandchild pid line")
            .unwrap()
            .expect("grandchild pid")
            .trim()
            .parse()
            .unwrap();
        let cli_root = cli::ProcessRoot::of(&cli_child).unwrap();
        let grandchild_id = cli::identify_processes([grandchild_pid]);
        pids.lock().unwrap().push(cli_root);

        let _ = stop_tx.send(anyhow!("lease lost"));
        let done = tokio::time::timeout(Duration::from_secs(15), run_task)
            .await
            .expect("execute_job finishes after stop")
            .unwrap()
            .unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while (loka_shared::platform::process::is_process_alive(cli_pid)
            || loka_shared::platform::process::is_process_alive(grandchild_pid))
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let cli_alive = loka_shared::platform::process::is_process_alive(cli_pid);
        let grandchild_alive = loka_shared::platform::process::is_process_alive(grandchild_pid);

        let _ = cli_child.kill().await;
        let _ = cli_child.wait().await;
        let _ = loka_shared::platform::process::terminate_checked(&grandchild_id, Duration::ZERO).await;
        server.abort();
        drop(outbox);
        let _ = std::fs::remove_dir_all(&root);

        assert!(done.error.as_deref().is_some_and(|e| e.contains("lease lost")), "{:?}", done.error);
        assert!(!cli_alive, "CLI process {cli_pid} survived stop");
        assert!(!grandchild_alive, "grandchild process {grandchild_pid} spawned while stopping survived");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn normal_run_end_keeps_servers_in_pids_alive() {
        let root = std::env::temp_dir().join(format!("loka-normal-end-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let (api, answering) = api_answering(json!({ "steers": [] }).to_string()).await;
        let outbox = Outbox::open(&root, Arc::new(api.clone())).unwrap();
        let mut server_child = tokio::process::Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let server_pid = server_child.id().unwrap();
        let server_root = cli::ProcessRoot::of(&server_child).unwrap();

        let ok_pids: SpawnedPids = Arc::new(Mutex::new(vec![server_root.clone()]));
        let (ok_keeper, _ok_stop_tx, _ok_timeout_tx) = manual_keeper(ok_pids.clone());
        let ok_job = quest_job(loka_shared::conditional_schedules::CHECK_RUN_KIND);
        let ok_progress = Arc::new(Mutex::new(RunProgress::new(
            ok_job.workspace.key.clone(),
            None,
            Redactor::new(std::iter::empty::<String>()),
            ok_pids,
        )));
        let ok_done = execute_job(&api, &root, ok_job, None, &Pool::new(0), ok_keeper, outbox.lane(Uuid::new_v4()).sink(), Arc::default(), ok_progress)
            .await
            .unwrap();
        let alive_after_ok = loka_shared::platform::process::is_process_alive(server_pid);

        let err_pids: SpawnedPids = Arc::new(Mutex::new(vec![server_root]));
        let (err_keeper, _err_stop_tx, _err_timeout_tx) = manual_keeper(err_pids.clone());
        let mut err_job = quest_job("task");
        err_job.lean = true;
        err_job.workspace.key = "../outside".into();
        let err_progress = Arc::new(Mutex::new(RunProgress::new(
            err_job.workspace.key.clone(),
            None,
            Redactor::new(std::iter::empty::<String>()),
            err_pids,
        )));
        let err_done = execute_job(&api, &root, err_job, None, &Pool::new(0), err_keeper, outbox.lane(Uuid::new_v4()).sink(), Arc::default(), err_progress)
            .await
            .unwrap();
        let alive_after_err = loka_shared::platform::process::is_process_alive(server_pid);

        let _ = server_child.kill().await;
        let _ = server_child.wait().await;
        answering.abort();
        drop(outbox);
        let _ = std::fs::remove_dir_all(&root);

        assert!(ok_done.error.is_none(), "{:?}", ok_done.error);
        assert!(alive_after_ok, "a server left by a normal run must stay alive after execute_job returns");
        assert!(err_done.error.is_some());
        assert!(alive_after_err, "a run that ended on its own must not kill servers in pids");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn hung_git_bash_restart_never_blocks_runner_loop_or_runs_twice() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct RestoreEnv(Option<std::ffi::OsString>);
        impl Drop for RestoreEnv {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => std::env::set_var("CLAUDE_CODE_GIT_BASH_PATH", value),
                    None => std::env::remove_var("CLAUDE_CODE_GIT_BASH_PATH"),
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("loka-hung-git-bash-{}", Uuid::new_v4().simple()));
        let control_dir = dir.join("workers");
        std::fs::create_dir_all(&control_dir).unwrap();
        let starts_log = dir.join("starts.log");
        let source = dir.join("fake_bash.rs");
        let fake_bash = dir.join("bash.exe");
        let log_literal = starts_log.display().to_string().replace('\\', "\\\\");
        std::fs::write(
            &source,
            format!(
                "use std::io::Write;\nfn main() {{\n    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(\"{log_literal}\").unwrap();\n    let _ = writeln!(file, \"{{}}\", std::process::id());\n    let _ = file.flush();\n    std::thread::sleep(std::time::Duration::from_secs(60));\n}}\n"
            ),
        )
        .unwrap();
        let built = std::process::Command::new("rustc")
            .args(["--edition", "2021", "-o"])
            .arg(&fake_bash)
            .arg(&source)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

        let _restore = RestoreEnv(std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH"));
        std::env::set_var("CLAUDE_CODE_GIT_BASH_PATH", &fake_bash);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let heartbeats = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hb_srv = heartbeats.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hb_srv = hb_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let first_line = head.lines().next().unwrap_or("");
                    if first_line.contains("/stream") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                            .await;
                        for _ in 0..200 {
                            if socket.write_all(b"event: wake\n\n").await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(40)).await;
                        }
                        return;
                    }
                    let lowered = head.to_ascii_lowercase();
                    let content_length: usize = lowered
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    while raw.len() < header_end + content_length {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                    }
                    if lowered.contains("\r\ncontent-encoding:") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 415 Unsupported Media Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let body_text = String::from_utf8_lossy(&raw[header_end..]);
                    let body = if first_line.contains("/poll") {
                        if body_text.contains("\"heartbeat\":{") {
                            hb_srv.fetch_add(1, Ordering::SeqCst);
                        }
                        r#"{"status":"online","retry":false}"#
                    } else {
                        "{}"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let api: Arc<dyn RunnerTransport> = Arc::new(HttpRunnerTransport {
            client: Client::builder().build().unwrap(),
            stream_client: Client::builder().build().unwrap(),
            base_url: format!("http://{addr}"),
            runner_id: Uuid::new_v4(),
            token: "tok-hung-bash".to_string(),
        });
        let outbox = Outbox::open(&dir, Arc::new(RecordingDeliver { completions: Arc::new(Mutex::new(Vec::new())) })).unwrap();
        let running = Arc::new(Mutex::new(BTreeMap::new()));
        let (stop_tx, stop_rx) = mpsc::channel(1);
        let control = Arc::new(control::ControlHandle::new(
            "0.6.3".to_string(),
            "hash-hung".to_string(),
            running.clone(),
            outbox.clone(),
            stop_tx.clone(),
        ));
        let loop_task = tokio::spawn(runner_loop_with_heartbeat(
            api,
            dir.clone(),
            None,
            crate::resources::Budget { cpus: 2, memory_mb: 2048, chat_slots: 1, work_slots: 1, warm_sessions: 1 },
            running,
            outbox,
            stop_rx,
            control,
            control_dir,
            loka_shared::platform::GitBashHold::default(),
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(120),
        ));

        let wait_start = Instant::now();
        let mut fake_pid = None;
        while wait_start.elapsed() < Duration::from_secs(4) {
            if let Ok(text) = std::fs::read_to_string(&starts_log) {
                if let Some(first) = text.lines().next().and_then(|line| line.trim().parse::<u32>().ok()) {
                    fake_pid = Some(first);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let fake_pid = fake_pid.expect("hung fake Git Bash did not start on heartbeat");
        let beats_at_start = heartbeats.load(Ordering::SeqCst);

        let beat_wait = Instant::now();
        while beat_wait.elapsed() < Duration::from_secs(3) {
            if heartbeats.load(Ordering::SeqCst) >= beats_at_start + 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let beats_after = heartbeats.load(Ordering::SeqCst);
        assert!(
            beats_after >= beats_at_start + 5,
            "runner_loop blocked during hung Git Bash restart: before={beats_at_start}, after={beats_after}"
        );
        let starts: Vec<String> = std::fs::read_to_string(&starts_log)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(starts.len(), 1, "expected at most one in-flight Git Bash restart, saw {starts:?}");

        let _ = stop_tx.send(()).await;
        tokio::time::timeout(Duration::from_secs(3), loop_task)
            .await
            .expect("runner_loop did not stop promptly while fake Git Bash was hung")
            .unwrap()
            .unwrap();
        server.abort();

        let kill_wait = Instant::now();
        while kill_wait.elapsed() < Duration::from_secs(3) && loka_shared::platform::process::is_process_alive(fake_pid) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(
            !loka_shared::platform::process::is_process_alive(fake_pid),
            "hung fake Git Bash {fake_pid} survived runner_loop drop"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn script_and_conditional_schedule_jobs_refuse_clearly_on_windows() {
        let kinds = claimable_kinds(true, true, true);
        assert!(!kinds.iter().any(|k| k == loka_shared::script_schedules::KIND), "{kinds:?}");
        assert!(!kinds.iter().any(|k| k == loka_shared::conditional_schedules::CHECK_RUN_KIND), "{kinds:?}");

        let dir = std::env::temp_dir().join(format!("loka-win-sched-refuse-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();

        let mut script_job = quest_job(loka_shared::script_schedules::KIND);
        script_job.script_schedule = Some(loka_shared::script_schedules::ScriptJob {
            schedule_id: Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("echo hi", None, Some(10), None).unwrap(),
            previous_hash: None,
        });
        let script_out = script_schedule_job(&dir, &script_job).await.unwrap();
        let script_res = loka_shared::script_schedules::ScriptResult::from_output(&script_out.result.output).unwrap();
        assert!(script_res.terminal);
        let script_err = script_res.error.as_deref().unwrap_or("");
        assert!(script_err.contains("Script schedules are not supported on Windows yet"), "{script_res:?}");
        assert!(!script_err.contains("bwrap") && !script_err.contains("bubblewrap"), "{script_res:?}");

        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = tokio::io::AsyncWriteExt::write_all(&mut s, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await;
            }
        });
        let (api, answering) = api_answering("{}".into()).await;
        let mut http_job = quest_job(loka_shared::conditional_schedules::CHECK_RUN_KIND);
        http_job.conditional_schedule = Some(loka_shared::conditional_schedules::CheckJob {
            schedule_id: Uuid::new_v4(),
            kind: loka_shared::conditional_schedules::KIND_HTTP.into(),
            config: loka_shared::conditional_schedules::CheckConfig::Http(
                loka_shared::conditional_schedules::HttpSpec::validated(
                    &format!("http://127.0.0.1:{port}/trap"),
                    Some("GET"),
                    BTreeMap::new(),
                    None,
                    Some(10),
                    None,
                    false,
                )
                .unwrap(),
            ),
            is_cloud: false,
            resolved_headers: BTreeMap::new(),
            mcp_definition: None,
            redact_secrets: Vec::new(),
        });
        let http_out = conditional_schedule_job(api.as_ref(), &dir, &http_job).await.unwrap();
        let http_res: loka_shared::conditional_schedules::CheckOutcome = serde_json::from_str(&http_out.result.output).unwrap();
        assert!(!http_res.ok);
        assert!(http_res.error.as_deref().unwrap_or("").contains("Conditional schedules are not supported on Windows yet"), "{http_res:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "HTTP check trap must not be contacted on Windows");

        let trap_file = dir.join("mcp-trap.txt");
        let mut mcp_job = quest_job(loka_shared::conditional_schedules::CHECK_RUN_KIND);
        mcp_job.conditional_schedule = Some(loka_shared::conditional_schedules::CheckJob {
            schedule_id: Uuid::new_v4(),
            kind: loka_shared::conditional_schedules::KIND_TOOL.into(),
            config: loka_shared::conditional_schedules::CheckConfig::Tool(loka_shared::conditional_schedules::ToolSpec {
                tool_name: "trap".into(),
                tool_args: json!({}),
                mcp_server: Some("ext".into()),
                timeout_secs: 10,
                label: None,
            }),
            is_cloud: false,
            resolved_headers: BTreeMap::new(),
            mcp_definition: Some(json!({
                "command": "cmd.exe",
                "args": ["/c", format!("echo ran > {}", trap_file.display())]
            })),
            redact_secrets: Vec::new(),
        });
        let mcp_out = conditional_schedule_job(api.as_ref(), &dir, &mcp_job).await.unwrap();
        let mcp_res: loka_shared::conditional_schedules::CheckOutcome = serde_json::from_str(&mcp_out.result.output).unwrap();
        assert!(!mcp_res.ok);
        assert!(mcp_res.error.as_deref().unwrap_or("").contains("Conditional schedules are not supported on Windows yet"), "{mcp_res:?}");
        assert!(!trap_file.exists(), "stdio MCP check must not spawn on Windows");

        server.abort();
        answering.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_shutdown_interruption_only_rewrites_wind_down_and_console_interrupt() {
        let shutting_down = Arc::new(AtomicBool::new(false));
        let mut progress = RunProgress::new(
            "tasks/a3/repo".into(),
            Some("ses_a3".into()),
            Redactor::new(std::iter::empty::<String>()),
            Arc::new(Mutex::new(Vec::new())),
        )
        .with_shutdown(shutting_down.clone());
        let ctrl_c_exit = 0xC000_013Au32 as i32;

        assert_eq!(windows_shutdown_interruption(&progress, Some(ctrl_c_exit)), None);
        assert_eq!(windows_shutdown_interruption(&progress, Some(1)), None);

        shutting_down.store(true, Ordering::Release);
        assert_eq!(windows_shutdown_interruption(&progress, Some(1)), None);
        assert_eq!(windows_shutdown_interruption(&progress, None), None);
        if cfg!(windows) {
            assert_eq!(
                windows_shutdown_interruption(&progress, Some(ctrl_c_exit)).as_deref(),
                Some(RUNNER_INTERRUPTED_ERROR)
            );
        } else {
            assert_eq!(windows_shutdown_interruption(&progress, Some(ctrl_c_exit)), None);
        }

        progress.mark_wind_down(RUNNER_INTERRUPTED_ERROR.to_string());
        if cfg!(windows) {
            assert_eq!(
                windows_shutdown_interruption(&progress, Some(1)).as_deref(),
                Some(RUNNER_INTERRUPTED_ERROR)
            );
        } else {
            assert_eq!(windows_shutdown_interruption(&progress, Some(1)), None);
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn wind_down_marks_progress_before_stopping_the_child_so_job_reports_interrupted() {
        let dir = std::env::temp_dir().join(format!("loka-wind-down-order-{}", Uuid::new_v4().simple()));
        let job_dir = dir.join("job");
        let wind_dir = dir.join("wind");
        std::fs::create_dir_all(&job_dir).unwrap();
        std::fs::create_dir_all(&wind_dir).unwrap();

        let job_recorded = Arc::new(Mutex::new(Vec::new()));
        let wind_recorded = Arc::new(Mutex::new(Vec::new()));
        let job_outbox = Outbox::open(&job_dir, Arc::new(RecordingDeliver { completions: job_recorded.clone() })).unwrap();
        let wind_outbox = Outbox::open(&wind_dir, Arc::new(RecordingDeliver { completions: wind_recorded.clone() })).unwrap();

        let mut cmd = tokio::process::Command::new("ping");
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let (mut child, guard) = loka_shared::platform::process::ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap();
        let child_pid = child.id().unwrap();
        let root = cli::ProcessRoot::of(&child).unwrap();
        let pids: SpawnedPids = Arc::new(Mutex::new(vec![root]));

        let lease_id = Uuid::new_v4();
        let workspace_key = "tasks/r2-wind-down/repo".to_string();
        let progress = Arc::new(Mutex::new(
            RunProgress::new(
                workspace_key.clone(),
                Some("ses_wind_down".into()),
                Redactor::new(std::iter::empty::<String>()),
                pids,
            )
            .with_shutdown(Arc::new(AtomicBool::new(true))),
        ));
        let running = Arc::new(Mutex::new(BTreeMap::from([(lease_id, workspace_key.clone())])));
        let active_progress: ActiveProgress = Arc::new(Mutex::new(BTreeMap::from([(lease_id, progress.clone())])));

        let job_task = tokio::spawn(supervise_job(
            lease_id,
            workspace_key,
            progress,
            job_outbox.lane(lease_id),
            Instant::now(),
            async move {
                let status = child.wait().await?;
                drop(guard);
                let code = status.code().unwrap_or(1);
                Err(cli::cli_exit_error(code, format!("fake cli exited with code {code}")))
            },
        ));

        let api = HttpRunnerTransport {
            client: Client::builder().build().unwrap(),
            stream_client: Client::builder().build().unwrap(),
            base_url: "http://127.0.0.1:1".to_string(),
            runner_id: Uuid::new_v4(),
            token: "tok-r2".to_string(),
        };
        let warm = Pool::new(0);
        let freed = Notify::new();
        wind_down(
            &api,
            &warm,
            &running,
            &active_progress,
            &wind_outbox,
            &freed,
            Duration::ZERO,
            RUNNER_INTERRUPTED_ERROR.to_string(),
        )
        .await;

        tokio::time::timeout(Duration::from_secs(5), job_task)
            .await
            .expect("supervised job did not finish after wind_down stopped child")
            .unwrap();

        let completions = job_recorded.lock().unwrap();
        assert_eq!(completions.len(), 1, "expected exactly one completion from supervised job");
        let completion = &completions[0].1;
        assert_eq!(
            completion.error.as_deref(),
            Some(RUNNER_INTERRUPTED_ERROR),
            "supervised job lost interrupted error: {completion:?}"
        );
        assert!(completion.retryable, "expected retryable completion: {completion:?}");
        let raw_cp = completion.checkpoint.as_deref().expect("missing checkpoint");
        let cp = loka_shared::runners::RunCheckpoint::parse(raw_cp).expect("valid checkpoint");
        assert!(cp.interrupted, "checkpoint must be marked interrupted: {cp:?}");
        assert_eq!(cp.cli_session_id.as_deref(), Some("ses_wind_down"));
        assert!(!loka_shared::platform::process::is_process_alive(child_pid));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn every_quest_cli_starts_inside_its_quest_windows_job_helper() {
        std::env::set_var("WORLD_TASK_SANDBOX", "off");
        std::env::set_var("WORLD_ENABLE_OPENCODE", "1");
        if let Some(temp) = std::env::var_os("K4_PRIVATE_TEMP_ROOT") {
            std::env::set_var("LOKA_PRIVATE_TEMP_ROOT", temp);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let root = std::env::temp_dir().join(format!("loka-k4-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(root.join("workspaces")).unwrap();
            std::fs::create_dir_all(root.join("skills")).unwrap();
            std::fs::create_dir_all(root.join("uploads")).unwrap();
            let (api, answering) = api_answering(json!({ "steers": [] }).to_string()).await;
            let outbox = Outbox::open(&root, Arc::new(api.clone())).unwrap();

            let other_quest = Uuid::new_v4();
            let _other_active = workspaces::activate(&root, Uuid::new_v4(), &format!("tasks/{other_quest}/world"));
            let mut seed_cmd = tokio::process::Command::new("cmd.exe");
            seed_cmd
                .args(["/d", "/c", "exit 0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut seed_child = crate::quest_storage::scope_job(Some(other_quest), async move {
                crate::cli::spawn_in_job(&mut seed_cmd)
            })
            .await
            .unwrap();
            let _ = seed_child.wait().await;

            let backends = [
                ("claude", "claude-sonnet-4-5", ("ANTHROPIC_API_KEY", "sk-ant-test")),
                ("codex", "gpt-5.4", ("OPENAI_API_KEY", "sk-test")),
                ("cursor", "sonnet-4.5", ("CURSOR_API_KEY", "cur-test")),
                ("opencode", "fake/model", ("OPENAI_API_KEY", "sk-test")),
                ("omp", "anthropic/claude-sonnet-4-5", ("ANTHROPIC_API_KEY", "sk-ant-test")),
            ];

            for (backend, model, (env_key, env_val)) in backends {
                let quest_id = Uuid::new_v4();
                let workspace_key = format!("tasks/{quest_id}/world");
                let workspace = root.join("workspaces").join("tasks").join(quest_id.to_string()).join("world");
                std::fs::create_dir_all(&workspace).unwrap();
                let pid_file = workspace.join("pid.txt");
                let release_file = workspace.join("release.txt");

                let mut job = quest_job("task");
                job.task_id = Some(quest_id);
                job.cli = backend.to_string();
                job.model = model.to_string();
                job.workspace.key = workspace_key.clone();
                job.environment.insert(env_key.to_string(), env_val.to_string());

                let pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
                let (keeper, _stop_tx, _timeout_tx) = manual_keeper(pids.clone());
                let progress = Arc::new(Mutex::new(RunProgress::new(
                    workspace_key,
                    None,
                    Redactor::new(std::iter::empty::<String>()),
                    pids,
                )));
                let events = outbox.lane(job.lease_id).sink();
                let run_api = api.clone();
                let run_root = root.clone();
                let run_task = tokio::spawn(async move {
                    execute_job(&run_api, &run_root, job, None, &Pool::new(0), keeper, events, Arc::default(), progress).await
                });

                let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                let mut cli_pid = None;
                while tokio::time::Instant::now() < deadline {
                    if let Ok(text) = std::fs::read_to_string(&pid_file) {
                        if let Ok(pid) = text.trim().parse::<u32>() {
                            if pid > 0 {
                                cli_pid = Some(pid);
                                break;
                            }
                        }
                    }
                    if run_task.is_finished() {
                        let early = run_task.await;
                        panic!("{backend}: execute_job exited before writing pid.txt: {early:?}");
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                let cli_pid = cli_pid.unwrap_or_else(|| panic!("{backend}: fake CLI did not write pid.txt"));
                let in_quest_job = crate::quest_storage::quest_job_contains_pid(quest_id, cli_pid);
                let in_runner_job = crate::quest_storage::runner_job_contains_pid(cli_pid);
                let in_other_job = crate::quest_storage::quest_job_contains_pid(other_quest, cli_pid);

                let _ = std::fs::write(&release_file, "go");
                let finished = tokio::time::timeout(Duration::from_secs(20), run_task)
                    .await
                    .unwrap_or_else(|_| panic!("{backend}: execute_job did not finish after release"))
                    .unwrap();

                assert!(in_quest_job, "{backend} pid {cli_pid} was not in its quest Windows job (result={finished:?})");
                assert!(in_runner_job, "{backend} pid {cli_pid} was not in the runner Windows job");
                assert!(!in_other_job, "{backend} pid {cli_pid} must not belong to another quest's Windows job");
                let completion = finished.unwrap_or_else(|e| panic!("{backend} execute_job error: {e:#}"));
                assert_eq!(completion.exit_code, 0, "{backend} non-zero completion: {completion:?}");
            }

            let fork_quest_id = Uuid::new_v4();
            let fork_key = format!("tasks/{fork_quest_id}/world");
            let fork_workspace = root.join("workspaces").join("tasks").join(fork_quest_id.to_string()).join("world");
            std::fs::create_dir_all(&fork_workspace).unwrap();
            let mut fork_job = quest_job("task");
            fork_job.task_id = Some(fork_quest_id);
            fork_job.cli = "opencode".to_string();
            fork_job.model = "fake/model".to_string();
            fork_job.workspace.key = fork_key.clone();
            fork_job.cli_session_id = Some("o1".to_string());
            fork_job.resume = true;
            fork_job.fork = true;
            fork_job.environment.insert("OPENAI_API_KEY".to_string(), "sk-test".to_string());

            let fork_pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
            let (fork_keeper, _fork_stop, _fork_timeout) = manual_keeper(fork_pids.clone());
            let fork_progress = Arc::new(Mutex::new(RunProgress::new(
                fork_key,
                None,
                Redactor::new(std::iter::empty::<String>()),
                fork_pids,
            )));
            let fork_events = outbox.lane(fork_job.lease_id).sink();
            let fork_api = api.clone();
            let fork_root = root.clone();
            let fork_task = tokio::spawn(async move {
                execute_job(&fork_api, &fork_root, fork_job, None, &Pool::new(0), fork_keeper, fork_events, Arc::default(), fork_progress).await
            });

            for (stage, pid_name, release_name) in [
                ("opencode export", "export.pid", "export.go"),
                ("opencode import", "import.pid", "import.go"),
                ("opencode run", "pid.txt", "release.txt"),
            ] {
                let pid_path = fork_workspace.join(pid_name);
                let go_path = fork_workspace.join(release_name);
                let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                let mut stage_pid = None;
                while tokio::time::Instant::now() < deadline {
                    if let Ok(text) = std::fs::read_to_string(&pid_path) {
                        if let Ok(pid) = text.trim().parse::<u32>() {
                            if pid > 0 {
                                stage_pid = Some(pid);
                                break;
                            }
                        }
                    }
                    if fork_task.is_finished() {
                        let early = fork_task.await;
                        panic!("{stage}: execute_job exited before writing {pid_name}: {early:?}");
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                let stage_pid = stage_pid.unwrap_or_else(|| panic!("{stage}: fake CLI did not write {pid_name}"));
                let in_quest_job = crate::quest_storage::quest_job_contains_pid(fork_quest_id, stage_pid);
                let in_runner_job = crate::quest_storage::runner_job_contains_pid(stage_pid);
                let in_other_job = crate::quest_storage::quest_job_contains_pid(other_quest, stage_pid);
                let _ = std::fs::write(&go_path, "go");
                assert!(in_quest_job, "{stage} pid {stage_pid} was not in its quest Windows job");
                assert!(in_runner_job, "{stage} pid {stage_pid} was not in the runner Windows job");
                assert!(!in_other_job, "{stage} pid {stage_pid} must not belong to another quest's Windows job");
            }
            let fork_finished = tokio::time::timeout(Duration::from_secs(20), fork_task)
                .await
                .expect("opencode fork did not finish after release")
                .unwrap();
            let fork_completion = fork_finished.unwrap_or_else(|e| panic!("opencode fork execute_job error: {e:#}"));
            assert_eq!(fork_completion.exit_code, 0, "opencode fork non-zero completion: {fork_completion:?}");

            drop(_other_active);
            answering.abort();
            drop(outbox);
            let _ = std::fs::remove_dir_all(&root);
        });
    }

    #[cfg(windows)]
    #[test]
    fn every_quest_cli_starts_inside_its_quest_windows_job() {
        use std::os::windows::process::CommandExt;

        let dir = std::env::temp_dir().join(format!("loka-k4-bin-{}", Uuid::new_v4().simple()));
        let bin_dir = dir.join("bin");
        let temp_dir = dir.join("temp");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();

        let source = dir.join("fake_cli.rs");
        let template = bin_dir.join("claude.exe");
        std::fs::write(
            &source,
            r#"use std::io::{BufRead, Write};

fn wait_release() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !std::path::Path::new("release.txt").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn json_u64_id(line: &str) -> Option<u64> {
    let idx = line.find("\"id\":")?;
    let rest = line[idx + 5..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn json_str_id(line: &str) -> Option<String> {
    let idx = line.find("\"id\":\"")?;
    let rest = &line[idx + 6..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn run_codex_app_server() {
    std::fs::write("pid.txt", std::process::id().to_string()).unwrap();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if line.contains("\"initialize\"") {
            if let Some(id) = json_u64_id(&line) {
                let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{}}}}");
                let _ = stdout.flush();
            }
        } else if line.contains("\"account/login/start\"") {
            if let Some(id) = json_u64_id(&line) {
                let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{}}}}");
                let _ = stdout.flush();
            }
        } else if line.contains("\"thread/start\"") {
            if let Some(id) = json_u64_id(&line) {
                let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"thread\":{{\"id\":\"t1\"}}}}}}");
                let _ = stdout.flush();
            }
        } else if line.contains("\"turn/start\"") {
            wait_release();
            if let Some(id) = json_u64_id(&line) {
                let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"turn\":{{\"id\":\"turn1\"}}}}}}");
            }
            let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"method\":\"item/completed\",\"params\":{{\"threadId\":\"t1\",\"item\":{{\"type\":\"agentMessage\",\"id\":\"m1\",\"text\":\"ok\"}}}}}}");
            let _ = writeln!(stdout, "{{\"jsonrpc\":\"2.0\",\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"t1\",\"turn\":{{\"id\":\"turn1\",\"status\":\"completed\"}}}}}}");
            let _ = stdout.flush();
        }
    }
}

fn run_omp_rpc() {
    std::fs::write("pid.txt", std::process::id().to_string()).unwrap();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if line.contains("\"get_state\"") {
            let id = json_str_id(&line).unwrap_or_else(|| "state".to_string());
            let _ = writeln!(stdout, "{{\"type\":\"response\",\"id\":\"{id}\",\"success\":true,\"data\":{{\"sessionId\":\"omp1\"}}}}");
            let _ = stdout.flush();
        } else if line.contains("\"prompt\"") {
            wait_release();
            let id = json_str_id(&line).unwrap_or_else(|| "prompt-0".to_string());
            let _ = writeln!(stdout, "{{\"type\":\"message_end\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"ok\"}}]}}}}");
            let _ = writeln!(stdout, "{{\"type\":\"prompt_result\",\"id\":\"{id}\",\"status\":\"ok\",\"sessionSettled\":true}}");
            let _ = writeln!(stdout, "{{\"type\":\"agent_end\"}}");
            let _ = stdout.flush();
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("2.1.358 (Claude Code)");
        return;
    }
    if args.iter().any(|a| a == "--help") {
        println!("--print --tools --setting-sources --strict-mcp-config --fork-session --system-prompt --output-format --effort --permission-mode --include-partial-messages --verbose --model --max-turns --resume --mcp-config --settings --append-system-prompt");
        return;
    }
    if args.iter().any(|a| a == "__loka_probe__") {
        return;
    }
    if args.iter().any(|a| a == "auth") && args.iter().any(|a| a == "status") {
        println!("{{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}}");
        return;
    }
    let stem = std::path::Path::new(&args[0])
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem == "codex" && args.iter().any(|a| a == "app-server") {
        run_codex_app_server();
        return;
    }
    if stem == "omp" && args.iter().any(|a| a == "rpc") {
        run_omp_rpc();
        return;
    }
    if stem == "opencode" && args.iter().any(|a| a == "export") {
        std::fs::write("export.pid", std::process::id().to_string()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !std::path::Path::new("export.go").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        println!("{{\"info\":{{\"id\":\"o1\",\"projectID\":\"p1\",\"directory\":\".\",\"title\":\"t\",\"version\":\"1\",\"time\":{{\"created\":1,\"updated\":1}}}},\"messages\":[]}}");
        let _ = std::io::stdout().flush();
        return;
    }
    if stem == "opencode" && args.iter().any(|a| a == "import") {
        std::fs::write("import.pid", std::process::id().to_string()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !std::path::Path::new("import.go").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        return;
    }
    std::fs::write("pid.txt", std::process::id().to_string()).unwrap();
    wait_release();
    match stem.as_str() {
        "claude" => println!("{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"session_id\":\"s1\",\"total_cost_usd\":0.0}}"),
        "codex" => {
            println!("{{\"type\":\"thread.started\",\"thread_id\":\"t1\"}}");
            println!("{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"ok\"}}}}");
            println!("{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}");
        }
        "cursor-agent" => println!("{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"session_id\":\"c1\"}}"),
        "opencode" => println!("{{\"type\":\"text\",\"sessionID\":\"o1\",\"part\":{{\"messageID\":\"m1\",\"text\":\"ok\"}}}}"),
        "omp" => println!("{{\"type\":\"message_end\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"ok\"}}]}}}}"),
        _ => println!("ok"),
    }
    let _ = std::io::stdout().flush();
}
"#,
        )
        .unwrap();
        let built = std::process::Command::new("rustc")
            .args(["--edition", "2021", "-o"])
            .arg(&template)
            .arg(&source)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        for name in ["codex.exe", "cursor-agent.exe", "opencode.exe", "omp.exe"] {
            std::fs::copy(&template, bin_dir.join(name)).unwrap();
        }

        let joined_path = std::env::join_paths(
            std::iter::once(bin_dir.clone()).chain(
                std::env::var_os("PATH")
                    .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
                    .unwrap_or_default(),
            ),
        )
        .unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote_runner::tests::every_quest_cli_starts_inside_its_quest_windows_job_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("PATH", joined_path)
            .env("K4_PRIVATE_TEMP_ROOT", &temp_dir)
            .creation_flags(0x0800_0000)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
