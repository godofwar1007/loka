use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use futures_util::future::BoxFuture;
use loka_shared::live_stream::{LiveCoalescer, LiveFrame, COALESCE_WINDOW_MS};
use loka_shared::redaction::Redactor;
use loka_shared::runners::{
    sanitize_t3_capabilities, t3_project_folder_id, LeaseBeat, LeaseSteers, RunCheckpoint,
    RunnerCompletion, RunnerEvent, RunnerJob, RunnerPolled, RunnerUsage, RunnerView,
    T3BridgedDevice, T3DiffFileSummary, T3PairRpcArgs, T3PairRpcResult, T3ProjectEntry,
    T3ProjectListItem, T3ProjectsListEntriesRpcArgs, T3ProjectsListEntriesRpcResult,
    T3ProjectsListRpcArgs, T3ProjectsListRpcResult, T3RepairRpcArgs, T3RetryRpcArgs,
    T3RuntimeRequestClear, T3RuntimeRequestReport, T3RuntimeRequestRespondRpcArgs,
    T3RuntimeRequestRespondRpcResult, T3ThreadDiffRpcArgs, T3ThreadDiffRpcResult, T3UnpairRpcArgs,
    T3UserInputQuestion, T3VirtualHeartbeat, USAGE_EVENT,
};
use serde_json::{json, Value};
use tokio::sync::{Notify, RwLock, Semaphore};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::auth::{
    build_ws_connect_url, ClientMetadata, SecretStore, StoredT3Secret, T3AuthClient,
};
use super::dpop::{now_unix_secs, DpopKeyPair};
use super::provider_map::{map_server_config, MappedCapabilities};
use super::ws::{T3Subscription, T3WsClient};
use super::T3Error;

const T3_POLL_KINDS: &[&str] = &["turn", "task", "followup", "review", "direct", "quick"];
const MAX_PENDING_EVENTS_BATCH: usize = 50;
const ABORT_POST_ESCALATION_GRACE: Duration = Duration::from_secs(2);
const MAX_T3_DIFF_BYTES: usize = 1024 * 1024;
const MAX_RESOLVED_REQUEST_TOMBSTONES: usize = 512;

pub trait BridgeApi: Send + Sync + 'static {
    fn list_bridged_devices(&self) -> BoxFuture<'_, Result<Vec<T3BridgedDevice>>>;
    fn heartbeat_virtual_device(
        &self,
        device_id: Uuid,
        beat: T3VirtualHeartbeat,
    ) -> BoxFuture<'_, Result<RunnerView>>;
    fn poll_virtual_device(
        &self,
        device_id: Uuid,
        kinds: Vec<String>,
    ) -> BoxFuture<'_, Result<RunnerPolled>>;
    fn heartbeat_lease(
        &self,
        lease_id: Uuid,
        beat: Option<LeaseBeat>,
    ) -> BoxFuture<'_, Result<Option<LeaseSteers>>>;
    fn send_events(&self, lease_id: Uuid, events: Vec<RunnerEvent>) -> BoxFuture<'_, Result<bool>>;
    fn send_live(&self, lease_id: Uuid, frames: Vec<LiveFrame>) -> BoxFuture<'_, Result<bool>>;
    fn complete(
        &self,
        lease_id: Uuid,
        completion: RunnerCompletion,
    ) -> BoxFuture<'_, Result<bool>>;
    fn report_runtime_request(
        &self,
        lease_id: Uuid,
        report: T3RuntimeRequestReport,
    ) -> BoxFuture<'_, Result<bool>>;
    fn clear_runtime_requests(
        &self,
        lease_id: Uuid,
        clear: T3RuntimeRequestClear,
    ) -> BoxFuture<'_, Result<bool>>;
}

#[derive(Debug, Clone)]
pub struct T3BridgeConfig {
    pub renewal_interval: Duration,
    pub renewal_leeway: Duration,
    pub heartbeat_interval: Duration,
    pub poll_interval: Duration,
    pub lease_heartbeat_interval: Duration,
    pub abort_escalation_delay: Duration,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub device_sync_interval: Duration,
    pub max_concurrent_runs_per_device: usize,
    pub client_label: String,
}

impl Default for T3BridgeConfig {
    fn default() -> Self {
        let host = hostname::get()
            .ok()
            .and_then(|name| name.into_string().ok())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "loka-bridge".to_string());
        Self {
            renewal_interval: Duration::from_secs(45 * 60),
            renewal_leeway: Duration::from_secs(15 * 60),
            heartbeat_interval: Duration::from_secs(15),
            poll_interval: Duration::from_secs(5),
            lease_heartbeat_interval: Duration::from_secs(2),
            abort_escalation_delay: Duration::from_secs(5),
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            device_sync_interval: Duration::from_secs(60),
            max_concurrent_runs_per_device: 4,
            client_label: format!("Loka Bridge ({host})"),
        }
    }
}

#[derive(Debug, Clone)]
struct PendingRuntimeRequest {
    lease_id: Uuid,
    kind: String,
    question_ids: Vec<String>,
}

#[derive(Clone, Default)]
struct RuntimeRequestTracker {
    pending: Arc<Mutex<HashMap<String, PendingRuntimeRequest>>>,
    resolved: Arc<Mutex<HashSet<String>>>,
}

impl RuntimeRequestTracker {
    fn record_pending(
        &self,
        request_id: &str,
        lease_id: Uuid,
        kind: &str,
        question_ids: Vec<String>,
    ) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.contains_key(request_id) {
            return false;
        }
        pending.insert(
            request_id.to_string(),
            PendingRuntimeRequest {
                lease_id,
                kind: kind.to_string(),
                question_ids,
            },
        );
        true
    }

    fn is_resolved(&self, request_id: &str) -> bool {
        self.resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(request_id)
    }

    fn mark_resolved(&self, request_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(request_id);
        let mut resolved = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
        if resolved.len() >= MAX_RESOLVED_REQUEST_TOMBSTONES {
            resolved.clear();
        }
        resolved.insert(request_id.to_string());
    }

    fn clear_for_lease(&self, lease_id: Uuid) -> Vec<String> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let removed: Vec<String> = pending
            .iter()
            .filter(|(_, entry)| entry.lease_id == lease_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &removed {
            pending.remove(id);
        }
        drop(pending);
        if !removed.is_empty() {
            let mut resolved = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
            if resolved.len() + removed.len() >= MAX_RESOLVED_REQUEST_TOMBSTONES {
                resolved.clear();
            }
            for id in &removed {
                resolved.insert(id.clone());
            }
        }
        removed
    }

    fn clear_all(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

struct DeviceSlot {
    device_id: Uuid,
    retry_notify: Arc<Notify>,
    wake_notify: Arc<Notify>,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
    active_leases: Arc<Mutex<HashSet<Uuid>>>,
    ws: RwLock<Option<Arc<T3WsClient>>>,
    requests: RuntimeRequestTracker,
    task: Mutex<Option<JoinHandle<()>>>,
    created_at: tokio::time::Instant,
}

impl DeviceSlot {
    fn new(device_id: Uuid) -> Self {
        Self {
            device_id,
            retry_notify: Arc::new(Notify::new()),
            wake_notify: Arc::new(Notify::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
            shutdown_notify: Arc::new(Notify::new()),
            active_leases: Arc::new(Mutex::new(HashSet::new())),
            ws: RwLock::new(None),
            requests: RuntimeRequestTracker::default(),
            task: Mutex::new(None),
            created_at: tokio::time::Instant::now(),
        }
    }

    fn stop(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_notify.notify_waiters();
        if let Ok(mut guard) = self.ws.try_write() {
            *guard = None;
        }
        self.requests.clear_all();
        if let Some(handle) = self.task.lock().unwrap_or_else(|e| e.into_inner()).take() {
            handle.abort();
        }
    }
}

struct LeaseGuard {
    leases: Arc<Mutex<HashSet<Uuid>>>,
    lease_id: Uuid,
}

impl LeaseGuard {
    fn insert(leases: Arc<Mutex<HashSet<Uuid>>>, lease_id: Uuid) -> Self {
        leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(lease_id);
        Self { leases, lease_id }
    }
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        self.leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.lease_id);
    }
}

pub struct T3BridgeManager {
    api: Arc<dyn BridgeApi>,
    secret_store: Arc<dyn SecretStore>,
    auth_client: T3AuthClient,
    config: T3BridgeConfig,
    slots: RwLock<HashMap<Uuid, Arc<DeviceSlot>>>,
}

impl T3BridgeManager {
    pub fn new(
        api: Arc<dyn BridgeApi>,
        secret_store: Arc<dyn SecretStore>,
        config: T3BridgeConfig,
    ) -> Result<Self> {
        let auth_client = T3AuthClient::new()?;
        Ok(Self {
            api,
            secret_store,
            auth_client,
            config,
            slots: RwLock::new(HashMap::new()),
        })
    }

    pub fn spawn_background(self: &Arc<Self>) -> JoinHandle<()> {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(manager.config.device_sync_interval);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                if let Err(error) = manager.sync_devices().await {
                    debug!(%error, "T3 bridge device sync failed");
                }
            }
        })
    }

    pub async fn sync_devices(&self) -> Result<()> {
        let bridged = self.api.list_bridged_devices().await?;
        let active_ids: HashSet<Uuid> = bridged.iter().map(|d| d.id).collect();
        let mut to_stop = Vec::new();
        {
            let mut slots = self.slots.write().await;
            let grace = self.config.device_sync_interval;
            let stale: Vec<Uuid> = slots
                .iter()
                .filter(|(id, slot)| !active_ids.contains(id) && slot.created_at.elapsed() >= grace)
                .map(|(id, _)| *id)
                .collect();
            for id in stale {
                if let Some(slot) = slots.remove(&id) {
                    to_stop.push(slot);
                }
            }
        }
        for slot in to_stop {
            let id = slot.device_id;
            slot.stop();
            let _ = self.secret_store.delete(&id.to_string());
        }
        for device in bridged {
            self.ensure_supervised(device.id).await;
        }
        Ok(())
    }

    pub async fn wake_all(&self) {
        let slots = self.slots.read().await;
        for slot in slots.values() {
            slot.wake_notify.notify_one();
        }
    }

    pub async fn shutdown(&self) {
        let drained: Vec<Arc<DeviceSlot>> = {
            let mut slots = self.slots.write().await;
            slots.drain().map(|(_, slot)| slot).collect()
        };
        for slot in drained {
            slot.stop();
        }
    }

    pub async fn handle_pair(&self, args: T3PairRpcArgs) -> std::result::Result<T3PairRpcResult, String> {
        self.pair_or_repair(args.device_id, &args.base_url, &args.pairing_code)
            .await
    }

    pub async fn handle_repair(
        &self,
        args: T3RepairRpcArgs,
    ) -> std::result::Result<T3PairRpcResult, String> {
        self.pair_or_repair(args.device_id, &args.base_url, &args.pairing_code)
            .await
    }

    pub async fn handle_unpair(&self, args: T3UnpairRpcArgs) -> std::result::Result<Value, String> {
        let slot = {
            let mut slots = self.slots.write().await;
            slots.remove(&args.device_id)
        };
        if let Some(slot) = slot {
            slot.stop();
        }
        self.secret_store
            .delete(&args.device_id.to_string())
            .map_err(|error| error.to_string())?;
        Ok(json!({ "unpaired": true }))
    }

    pub async fn handle_retry(&self, args: T3RetryRpcArgs) -> std::result::Result<Value, String> {
        let existing = {
            let slots = self.slots.read().await;
            slots.get(&args.device_id).cloned()
        };
        if let Some(slot) = existing {
            slot.retry_notify.notify_one();
            return Ok(json!({ "retried": true }));
        }
        let _ = self.sync_devices().await;
        let slot = {
            let slots = self.slots.read().await;
            slots.get(&args.device_id).cloned()
        };
        if let Some(slot) = slot {
            slot.retry_notify.notify_one();
            Ok(json!({ "retried": true }))
        } else {
            self.ensure_supervised(args.device_id).await;
            Ok(json!({ "retried": true }))
        }
    }

    async fn active_slot_and_ws(
        &self,
        device_id: Uuid,
    ) -> std::result::Result<(Arc<DeviceSlot>, Arc<T3WsClient>), String> {
        let slot = {
            let slots = self.slots.read().await;
            slots.get(&device_id).cloned()
        }
        .ok_or_else(|| {
            "T3 Code device is offline. Reconnect your bridge or device and try again.".to_string()
        })?;
        let ws = slot.ws.read().await.clone().ok_or_else(|| {
            "T3 Code device is offline. Reconnect your bridge or device and try again.".to_string()
        })?;
        if ws.is_closed() {
            return Err(
                "T3 Code device connection dropped. Reconnecting; try again in a moment."
                    .to_string(),
            );
        }
        Ok((slot, ws))
    }

    pub async fn handle_runtime_request_respond(
        &self,
        args: T3RuntimeRequestRespondRpcArgs,
    ) -> std::result::Result<T3RuntimeRequestRespondRpcResult, String> {
        let request_id = args.request_id.trim();
        if request_id.is_empty() {
            return Err("Runtime request id is required".to_string());
        }
        let (slot, ws) = self.active_slot_and_ws(args.device_id).await?;
        if slot.requests.is_resolved(request_id) {
            return Ok(T3RuntimeRequestRespondRpcResult {
                ok: true,
                already_resolved: true,
            });
        }
        let (effective_kind, tracked_question_ids) = {
            let pending = slot
                .requests
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending
                .get(request_id)
                .map(|entry| (entry.kind.clone(), entry.question_ids.clone()))
                .unwrap_or_else(|| (args.kind.clone(), Vec::new()))
        };

        let call_result = if effective_kind == "user_input" {
            let answers = match args.answers {
                Some(val) if val.is_object() => val,
                _ => {
                    let mut map = serde_json::Map::new();
                    if let Some(response) = args.response.as_deref() {
                        let key = tracked_question_ids
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "answer".to_string());
                        map.insert(key, json!(response));
                    }
                    Value::Object(map)
                }
            };
            let params = json!({
                "commandId": Uuid::new_v4().to_string(),
                "threadId": args.thread_id,
                "requestId": request_id,
                "answers": answers,
            });
            ws.orchestration_respond_user_input(params).await
        } else {
            let decision = args
                .decision
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    loka_shared::app_control::t3_approval_decision(
                        args.response.as_deref().unwrap_or(""),
                    )
                });
            let params = json!({
                "commandId": Uuid::new_v4().to_string(),
                "threadId": args.thread_id,
                "requestId": request_id,
                "decision": decision,
            });
            ws.orchestration_respond_approval(params).await
        };

        match call_result {
            Ok(_) => {
                slot.requests.mark_resolved(request_id);
                Ok(T3RuntimeRequestRespondRpcResult {
                    ok: true,
                    already_resolved: false,
                })
            }
            Err(error) if is_stale_runtime_request_error(&error) => {
                slot.requests.mark_resolved(request_id);
                Ok(T3RuntimeRequestRespondRpcResult {
                    ok: true,
                    already_resolved: true,
                })
            }
            Err(error) => Err(format_t3_rpc_error(error)),
        }
    }

    pub async fn handle_projects_list(
        &self,
        args: T3ProjectsListRpcArgs,
    ) -> std::result::Result<T3ProjectsListRpcResult, String> {
        let (_slot, ws) = self.active_slot_and_ws(args.device_id).await?;
        let raw = fetch_projects_checked(&ws)
            .await
            .map_err(format_t3_rpc_error)?;
        Ok(T3ProjectsListRpcResult {
            projects: parse_project_list_items(&Value::Array(raw)),
        })
    }

    pub async fn handle_projects_list_entries(
        &self,
        args: T3ProjectsListEntriesRpcArgs,
    ) -> std::result::Result<T3ProjectsListEntriesRpcResult, String> {
        if let Some(rel) = args.path.as_deref() {
            if rel.contains('\0')
                || rel.split(['/', '\\']).any(|segment| segment == "..")
            {
                return Err("Invalid directory path".to_string());
            }
        }
        let (_slot, ws) = self.active_slot_and_ws(args.device_id).await?;
        let mut resolved_cwd = args
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if resolved_cwd.is_none() {
            if let Some(pid) = args
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Ok(projects) = fetch_projects_checked(&ws).await {
                    resolved_cwd = projects.iter().find_map(|p| {
                        if p.get("id").and_then(Value::as_str) == Some(pid) {
                            p.get("workspaceRoot")
                                .or_else(|| p.get("cwd"))
                                .or_else(|| p.get("path"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        } else {
                            None
                        }
                    });
                }
            }
        }
        let Some(cwd) = resolved_cwd else {
            return Err("Project workspace directory (cwd) is required".to_string());
        };
        let mut params = json!({ "cwd": cwd });
        let req_path = args
            .path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if !req_path.is_empty() {
            params["directoryPath"] = json!(req_path);
        }
        let raw = ws
            .projects_list_entries(params)
            .await
            .map_err(format_t3_rpc_error)?;
        Ok(T3ProjectsListEntriesRpcResult {
            project_id: args.project_id,
            cwd: Some(cwd),
            path: req_path.to_string(),
            entries: parse_project_entries(&raw),
        })
    }

    pub async fn handle_thread_diff(
        &self,
        args: T3ThreadDiffRpcArgs,
    ) -> std::result::Result<T3ThreadDiffRpcResult, String> {
        let thread_id = args.thread_id.trim();
        if thread_id.is_empty() {
            return Err("Thread id is required".to_string());
        }
        let (_slot, ws) = self.active_slot_and_ws(args.device_id).await?;
        let raw = if args.turn_id.is_some() || args.from_turn_count.is_some() {
            let (from_turn, to_turn) = match (args.from_turn_count, args.to_turn_count) {
                (Some(from), Some(to)) if from <= to => (from, to),
                _ => {
                    let projection = ws
                        .orchestration_get_thread_projection(json!({
                            "threadId": thread_id,
                            "fields": ["checkpoints", "runs"],
                            "omitCheckpointFiles": true
                        }))
                        .await
                        .map_err(format_t3_rpc_error)?;
                    resolve_turn_diff_range(
                        &projection,
                        args.turn_id.as_deref(),
                        args.from_turn_count,
                        args.to_turn_count,
                    )
                }
            };
            ws.orchestration_get_turn_diff(json!({
                "threadId": thread_id,
                "fromTurnCount": from_turn,
                "toTurnCount": to_turn,
            }))
            .await
            .map_err(format_t3_rpc_error)?
        } else {
            let to_turn_count = match args.to_turn_count {
                Some(to) => to,
                None => {
                    let projection = ws
                        .orchestration_get_thread_projection(json!({
                            "threadId": thread_id,
                            "fields": ["checkpoints"],
                            "omitCheckpointFiles": true
                        }))
                        .await
                        .map_err(format_t3_rpc_error)?;
                    max_checkpoint_turn_count(&projection)
                }
            };
            ws.orchestration_get_full_thread_diff(json!({
                "threadId": thread_id,
                "toTurnCount": to_turn_count,
            }))
            .await
            .map_err(format_t3_rpc_error)?
        };
        Ok(parse_thread_diff_result(thread_id, args.turn_id, &raw))
    }

    async fn pair_or_repair(
        &self,
        device_id: Uuid,
        base_url: &str,
        pairing_code: &str,
    ) -> std::result::Result<T3PairRpcResult, String> {
        let descriptor = self
            .auth_client
            .discover_environment(base_url)
            .await
            .map_err(format_t3_rpc_error)?;

        let keypair = DpopKeyPair::generate().map_err(format_t3_rpc_error)?;
        let metadata = ClientMetadata {
            label: Some(self.config.client_label.clone()),
            device_type: Some("desktop".to_string()),
            os: Some(std::env::consts::OS.to_string()),
            scope: None,
        };
        let token = self
            .auth_client
            .bootstrap(base_url, pairing_code, &keypair, Some(&metadata))
            .await
            .map_err(format_t3_rpc_error)?;

        let secret = StoredT3Secret::from_parts(
            base_url.trim_end_matches('/'),
            descriptor.environment_id.clone(),
            &keypair,
            &token,
        );
        let ticket = self
            .auth_client
            .mint_ws_ticket(base_url, &token.access_token, &keypair)
            .await
            .map_err(format_t3_rpc_error)?;
        let ws_url = build_ws_connect_url(base_url, &ticket.ticket, &keypair)
            .map_err(format_t3_rpc_error)?;
        let ws = T3WsClient::connect(&ws_url)
            .await
            .map_err(format_t3_rpc_error)?;

        let config_val = ws
            .server_get_config()
            .await
            .map_err(format_t3_rpc_error)?;
        let mapped = map_server_config(&config_val);
        let projects = fetch_projects(&ws).await;
        let _ = ws.close().await;
        self.secret_store
            .save(&device_id.to_string(), &secret)
            .map_err(format_t3_rpc_error)?;

        let capabilities = sanitize_t3_capabilities(&mapped.to_capabilities_json(), &projects);

        let had_slot = {
            let slots = self.slots.read().await;
            if let Some(slot) = slots.get(&device_id) {
                slot.retry_notify.notify_one();
                true
            } else {
                false
            }
        };
        if !had_slot {
            self.ensure_supervised(device_id).await;
        }

        Ok(T3PairRpcResult {
            environment_id: descriptor.environment_id,
            label: descriptor.label,
            server_version: descriptor.server_version,
            capabilities,
            projects,
        })
    }

    async fn ensure_supervised(&self, device_id: Uuid) {
        let mut slots = self.slots.write().await;
        if slots.contains_key(&device_id) {
            return;
        }
        let slot = Arc::new(DeviceSlot::new(device_id));
        let ctx = SupervisorCtx {
            device_id,
            api: Arc::clone(&self.api),
            secret_store: Arc::clone(&self.secret_store),
            auth_client: self.auth_client.clone(),
            config: self.config.clone(),
            slot: Arc::clone(&slot),
        };
        let handle = tokio::spawn(run_device_supervisor(ctx));
        *slot.task.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        slots.insert(device_id, slot);
    }
}

struct SupervisorCtx {
    device_id: Uuid,
    api: Arc<dyn BridgeApi>,
    secret_store: Arc<dyn SecretStore>,
    auth_client: T3AuthClient,
    config: T3BridgeConfig,
    slot: Arc<DeviceSlot>,
}

async fn run_device_supervisor(ctx: SupervisorCtx) {
    let mut backoff = ctx.config.initial_backoff;
    let run_slots = Arc::new(Semaphore::new(
        ctx.config.max_concurrent_runs_per_device.max(1),
    ));

    loop {
        if ctx.slot.shutdown.load(Ordering::Acquire) {
            break;
        }

        let loaded = match ctx.secret_store.load(&ctx.device_id.to_string()) {
            Ok(Some(secret)) => secret,
            Ok(None) => {
                report_offline(
                    &ctx,
                    "auth_revoked",
                    "Local T3 Code credentials are missing. Re-pair this device to reconnect.",
                    None,
                )
                .await;
                wait_for_retry_or_shutdown(&ctx.slot).await;
                backoff = ctx.config.initial_backoff;
                continue;
            }
            Err(error) => {
                report_offline(
                    &ctx,
                    "auth_revoked",
                    &format!("Local T3 Code credentials could not be read: {error}"),
                    None,
                )
                .await;
                wait_for_retry_or_shutdown(&ctx.slot).await;
                backoff = ctx.config.initial_backoff;
                continue;
            }
        };

        let keypair = match loaded.keypair() {
            Ok(kp) => kp,
            Err(error) => {
                report_offline(
                    &ctx,
                    "auth_revoked",
                    &format!("Stored T3 Code DPoP key is invalid: {error}"),
                    Some(loaded.environment_id.clone()),
                )
                .await;
                wait_for_retry_or_shutdown(&ctx.slot).await;
                backoff = ctx.config.initial_backoff;
                continue;
            }
        };

        let mut secret = loaded;
        if secret
            .access_token()
            .needs_renewal(now_unix_secs(), ctx.config.renewal_leeway.as_secs() as i64)
        {
            match renew_and_persist(&ctx, &secret, &keypair).await {
                Ok(updated) => secret = updated,
                Err(error) => {
                    let (code, msg, terminal) = classify_t3_error(&secret.base_url, &error);
                    report_offline(&ctx, code, &msg, Some(secret.environment_id.clone())).await;
                    if terminal {
                        wait_for_retry_or_shutdown(&ctx.slot).await;
                        backoff = ctx.config.initial_backoff;
                    } else {
                        backoff = sleep_backoff_or_signal(&ctx.slot, backoff, ctx.config.max_backoff).await;
                    }
                    continue;
                }
            }
        }

        let descriptor = match ctx
            .auth_client
            .discover_environment(&secret.base_url)
            .await
        {
            Ok(desc) => desc,
            Err(error) => {
                let (code, msg, terminal) = classify_t3_error(&secret.base_url, &error);
                report_offline(&ctx, code, &msg, Some(secret.environment_id.clone())).await;
                if terminal {
                    wait_for_retry_or_shutdown(&ctx.slot).await;
                    backoff = ctx.config.initial_backoff;
                } else {
                    backoff = sleep_backoff_or_signal(&ctx.slot, backoff, ctx.config.max_backoff).await;
                }
                continue;
            }
        };

        let ws = match connect_authenticated_ws(&ctx, &mut secret, &keypair).await {
            Ok(client) => Arc::new(client),
            Err(error) => {
                let (code, msg, terminal) = classify_t3_error(&secret.base_url, &error);
                report_offline(&ctx, code, &msg, Some(descriptor.environment_id.clone())).await;
                if terminal {
                    wait_for_retry_or_shutdown(&ctx.slot).await;
                    backoff = ctx.config.initial_backoff;
                } else {
                    backoff = sleep_backoff_or_signal(&ctx.slot, backoff, ctx.config.max_backoff).await;
                }
                continue;
            }
        };

        let initial_config = match ws.server_get_config().await {
            Ok(cfg) => cfg,
            Err(error) => {
                let (code, msg, terminal) = classify_t3_error(&secret.base_url, &error);
                let _ = ws.close().await;
                report_offline(&ctx, code, &msg, Some(descriptor.environment_id.clone())).await;
                if terminal {
                    wait_for_retry_or_shutdown(&ctx.slot).await;
                    backoff = ctx.config.initial_backoff;
                } else {
                    backoff = sleep_backoff_or_signal(&ctx.slot, backoff, ctx.config.max_backoff).await;
                }
                continue;
            }
        };

        let mut mapped = map_server_config(&initial_config);
        let mut projects = fetch_projects(&ws).await;
        let mut config_sub = ws.server_subscribe_config().await.ok();

        *ctx.slot.ws.write().await = Some(Arc::clone(&ws));
        backoff = ctx.config.initial_backoff;
        info!(device_id = %ctx.device_id, url = %secret.base_url, "T3 Code virtual device connected");

        let shared_caps = Arc::new(RwLock::new(mapped.clone()));
        let shared_projects = Arc::new(RwLock::new(projects.clone()));

        send_online_heartbeat(&ctx, &mapped, &projects, &descriptor.environment_id).await;

        let mut hb_tick = tokio::time::interval(ctx.config.heartbeat_interval);
        hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        hb_tick.tick().await;

        let mut poll_tick = tokio::time::interval(ctx.config.poll_interval);
        poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let mut renew_tick = tokio::time::interval(ctx.config.renewal_interval);
        renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        renew_tick.tick().await;

        let mut terminal_auth_failure = false;

        loop {
            if ctx.slot.shutdown.load(Ordering::Acquire) || ws.is_closed() {
                break;
            }

            tokio::select! {
                biased;

                _ = ctx.slot.shutdown_notify.notified() => {
                    let _ = ws.close().await;
                    return;
                }

                _ = ctx.slot.retry_notify.notified() => {
                    if let Ok(Some(fresh)) = ctx.secret_store.load(&ctx.device_id.to_string()) {
                        if fresh.access_token != secret.access_token || fresh.base_url != secret.base_url {
                            let _ = ws.close().await;
                            break;
                        }
                    }
                    if let Ok(cfg) = ws.server_get_config().await {
                        mapped = map_server_config(&cfg);
                        projects = fetch_projects(&ws).await;
                        *shared_caps.write().await = mapped.clone();
                        *shared_projects.write().await = projects.clone();
                        send_online_heartbeat(&ctx, &mapped, &projects, &descriptor.environment_id).await;
                    } else {
                        let _ = ws.close().await;
                        break;
                    }
                }

                maybe_cfg = recv_optional_stream(&mut config_sub) => {
                    match maybe_cfg {
                        Some(Ok(cfg_event)) => {
                            let next_mapped = match cfg_event.get("type").and_then(Value::as_str) {
                                Some("snapshot" | "compactSnapshot") => {
                                    cfg_event.get("config").map(map_server_config)
                                }
                                Some("providerStatuses") => {
                                    cfg_event.get("payload").map(map_server_config)
                                }
                                Some("providerStatusDeltas") => {
                                    ws.server_get_config().await.ok().map(|cfg| map_server_config(&cfg))
                                }
                                None if cfg_event.get("providers").is_some() => {
                                    Some(map_server_config(&cfg_event))
                                }
                                None => cfg_event.get("config").map(map_server_config),
                                Some(_) => None,
                            };
                            if let Some(updated) = next_mapped {
                                mapped = updated;
                                projects = fetch_projects(&ws).await;
                                *shared_caps.write().await = mapped.clone();
                                *shared_projects.write().await = projects.clone();
                                send_online_heartbeat(&ctx, &mapped, &projects, &descriptor.environment_id).await;
                            }
                        }
                        Some(Err(error)) => {
                            debug!(device_id = %ctx.device_id, %error, "T3 config subscription closed");
                            config_sub = None;
                            if ws.is_closed() {
                                break;
                            }
                        }
                        None => {
                            config_sub = None;
                            if ws.is_closed() {
                                break;
                            }
                        }
                    }
                }
                _ = renew_tick.tick() => {
                    match renew_and_persist(&ctx, &secret, &keypair).await {
                        Ok(updated) => {
                            secret = updated;
                            debug!(device_id = %ctx.device_id, "Renewed T3 Code rolling session token");
                        }
                        Err(error) => {
                            let (code, msg, terminal) = classify_t3_error(&secret.base_url, &error);
                            if terminal {
                                report_offline(&ctx, code, &msg, Some(descriptor.environment_id.clone())).await;
                                terminal_auth_failure = true;
                                let _ = ws.close().await;
                                break;
                            }
                            warn!(device_id = %ctx.device_id, %error, "Transient T3 token renewal failure");
                        }
                    }
                }

                _ = hb_tick.tick() => {
                    if let Err(error) = ws.ping().await {
                        let (code, msg, _) = classify_t3_error(&secret.base_url, &error);
                        report_offline(&ctx, code, &msg, Some(descriptor.environment_id.clone())).await;
                        let _ = ws.close().await;
                        break;
                    }
                    send_online_heartbeat(&ctx, &mapped, &projects, &descriptor.environment_id).await;
                }

                _ = ctx.slot.wake_notify.notified() => {
                    try_poll_and_spawn(&ctx, &ws, &run_slots, &shared_caps, &shared_projects).await;
                }

                _ = poll_tick.tick() => {
                    try_poll_and_spawn(&ctx, &ws, &run_slots, &shared_caps, &shared_projects).await;
                }
            }
        }
        *ctx.slot.ws.write().await = None;
        ctx.slot.requests.clear_all();

        if ctx.slot.shutdown.load(Ordering::Acquire) {
            break;
        }
        if terminal_auth_failure {
            wait_for_retry_or_shutdown(&ctx.slot).await;
            backoff = ctx.config.initial_backoff;
        } else {
            report_offline(
                &ctx,
                "disconnected",
                &format!(
                    "Connection to {} dropped. Reconnecting...",
                    display_host(&secret.base_url)
                ),
                Some(descriptor.environment_id.clone()),
            )
            .await;
            backoff = sleep_backoff_or_signal(&ctx.slot, backoff, ctx.config.max_backoff).await;
        }
    }
}

async fn recv_optional_stream(
    sub: &mut Option<T3Subscription>,
) -> Option<std::result::Result<Value, T3Error>> {
    match sub {
        Some(stream) => stream.recv().await,
        None => std::future::pending().await,
    }
}

async fn connect_authenticated_ws(
    ctx: &SupervisorCtx,
    secret: &mut StoredT3Secret,
    keypair: &DpopKeyPair,
) -> std::result::Result<T3WsClient, T3Error> {
    let ticket = match ctx
        .auth_client
        .mint_ws_ticket(&secret.base_url, &secret.access_token, keypair)
        .await
    {
        Ok(ticket) => ticket,
        Err(T3Error::AuthExpired(_)) => {
            let renewed = renew_and_persist(ctx, secret, keypair).await?;
            *secret = renewed;
            ctx.auth_client
                .mint_ws_ticket(&secret.base_url, &secret.access_token, keypair)
                .await?
        }
        Err(error) => return Err(error),
    };
    let ws_url = build_ws_connect_url(&secret.base_url, &ticket.ticket, keypair)?;
    T3WsClient::connect(&ws_url).await
}

async fn renew_and_persist(
    ctx: &SupervisorCtx,
    secret: &StoredT3Secret,
    keypair: &DpopKeyPair,
) -> std::result::Result<StoredT3Secret, T3Error> {
    let renewed = ctx
        .auth_client
        .renew(&secret.base_url, &secret.access_token, keypair)
        .await?;
    let updated = StoredT3Secret::from_parts(
        secret.base_url.clone(),
        secret.environment_id.clone(),
        keypair,
        &renewed,
    );
    ctx.secret_store.save(&ctx.device_id.to_string(), &updated)?;
    Ok(updated)
}

const SHELL_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

async fn fetch_projects_checked(ws: &T3WsClient) -> std::result::Result<Vec<Value>, T3Error> {
    let mut sub = ws
        .orchestration_subscribe_shell(json!({
            "omitIdleSubagents": true,
            "omitOlderSettled": true,
        }))
        .await?;
    let deadline = tokio::time::Instant::now() + SHELL_SNAPSHOT_TIMEOUT;
    let result = loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break Err(T3Error::Timeout(
                "orchestration.subscribeShell timed out waiting for snapshot".to_string(),
            ));
        }
        match tokio::time::timeout(deadline - now, sub.recv()).await {
            Ok(Some(Ok(item))) => {
                if item.get("kind").and_then(Value::as_str) == Some("snapshot") {
                    let projects = item
                        .get("snapshot")
                        .map(extract_projects)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|p| p.get("archivedAt").is_none_or(Value::is_null))
                        .collect();
                    break Ok(projects);
                }
            }
            Ok(Some(Err(err))) => {
                break Err(err);
            }
            Ok(None) => {
                break Err(T3Error::StreamClosed(
                    "orchestration.subscribeShell closed before snapshot".to_string(),
                ));
            }
            Err(_) => {
                break Err(T3Error::Timeout(
                    "orchestration.subscribeShell timed out waiting for snapshot".to_string(),
                ));
            }
        }
    };
    let _ = sub.interrupt().await;
    result
}

async fn fetch_projects(ws: &T3WsClient) -> Vec<Value> {
    match fetch_projects_checked(ws).await {
        Ok(projects) => projects,
        Err(error) => {
            debug!(%error, "T3 orchestration.subscribeShell snapshot failed");
            Vec::new()
        }
    }
}

fn extract_projects(value: &Value) -> Vec<Value> {
    if let Some(arr) = value.as_array() {
        return arr.clone();
    }
    for key in ["projects", "items", "entries"] {
        if let Some(arr) = value.get(key).and_then(Value::as_array) {
            return arr.clone();
        }
    }
    Vec::new()
}

async fn send_online_heartbeat(
    ctx: &SupervisorCtx,
    mapped: &MappedCapabilities,
    projects: &[Value],
    environment_id: &str,
) {
    let leases: Vec<Uuid> = ctx
        .slot
        .active_leases
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .copied()
        .collect();
    let beat = T3VirtualHeartbeat {
        online: true,
        capabilities: mapped.to_capabilities_json(),
        projects: projects.to_vec(),
        error_code: None,
        error_message: None,
        remote_environment_id: Some(environment_id.to_string()),
        leases,
    };
    if let Err(error) = ctx.api.heartbeat_virtual_device(ctx.device_id, beat).await {
        warn!(device_id = %ctx.device_id, %error, "T3 virtual online heartbeat failed");
    }
}

async fn report_offline(
    ctx: &SupervisorCtx,
    error_code: &str,
    error_message: &str,
    environment_id: Option<String>,
) {
    let leases: Vec<Uuid> = ctx
        .slot
        .active_leases
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .copied()
        .collect();
    let beat = T3VirtualHeartbeat {
        online: false,
        capabilities: Value::Null,
        projects: Vec::new(),
        error_code: Some(error_code.to_string()),
        error_message: Some(error_message.to_string()),
        remote_environment_id: environment_id,
        leases,
    };
    if let Err(error) = ctx.api.heartbeat_virtual_device(ctx.device_id, beat).await {
        debug!(device_id = %ctx.device_id, %error, "T3 virtual offline heartbeat failed");
    }
}

async fn wait_for_retry_or_shutdown(slot: &DeviceSlot) {
    tokio::select! {
        _ = slot.shutdown_notify.notified() => {}
        _ = slot.retry_notify.notified() => {}
    }
}

async fn sleep_backoff_or_signal(
    slot: &DeviceSlot,
    current: Duration,
    max_backoff: Duration,
) -> Duration {
    tokio::select! {
        _ = slot.shutdown_notify.notified() => current,
        _ = slot.retry_notify.notified() => Duration::from_secs(1).min(max_backoff),
        _ = tokio::time::sleep(current) => (current * 2).min(max_backoff),
    }
}

async fn try_poll_and_spawn(
    ctx: &SupervisorCtx,
    ws: &Arc<T3WsClient>,
    run_slots: &Arc<Semaphore>,
    shared_caps: &Arc<RwLock<MappedCapabilities>>,
    shared_projects: &Arc<RwLock<Vec<Value>>>,
) {
    let Ok(permit) = Arc::clone(run_slots).try_acquire_owned() else {
        return;
    };
    let kinds: Vec<String> = T3_POLL_KINDS.iter().map(|k| (*k).to_string()).collect();
    let polled = match ctx.api.poll_virtual_device(ctx.device_id, kinds).await {
        Ok(polled) => polled,
        Err(error) => {
            debug!(device_id = %ctx.device_id, %error, "T3 virtual poll failed");
            return;
        }
    };
    let Some(job) = polled.job else {
        return;
    };
    let api = Arc::clone(&ctx.api);
    let ws = Arc::clone(ws);
    let config = ctx.config.clone();
    let leases = Arc::clone(&ctx.slot.active_leases);
    let caps = shared_caps.read().await.clone();
    let projects = shared_projects.read().await.clone();
    let wake = Arc::clone(&ctx.slot.wake_notify);
    let requests = ctx.slot.requests.clone();
    tokio::spawn(async move {
        let _permit = permit;
        let _guard = LeaseGuard::insert(leases, job.lease_id);
        execute_t3_job_with_tracker(api, ws, job, caps, projects, config, requests).await;
        wake.notify_one();
    });
}

#[derive(Debug, Clone)]
struct MatchedProject {
    id: Option<String>,
    cwd: Option<String>,
}

fn resolve_project_cwd(pcwd: Option<&str>, explicit_path: Option<&str>) -> Option<String> {
    match (pcwd, explicit_path) {
        (_, Some(path)) if path.starts_with('/') => Some(path.to_string()),
        (Some(root), Some(rel)) => {
            let trimmed_root = root.trim_end_matches('/');
            let trimmed_rel = rel.trim_matches('/');
            if trimmed_rel.is_empty() {
                Some(root.to_string())
            } else {
                Some(format!("{trimmed_root}/{trimmed_rel}"))
            }
        }
        (None, Some(path)) => Some(path.to_string()),
        (Some(root), None) => Some(root.to_string()),
        (None, None) => None,
    }
}

fn match_project(job: &RunnerJob, projects: &[Value]) -> MatchedProject {
    let explicit_pid = job
        .workspace
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_path = job
        .workspace
        .folder_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let folder_uuid = job
        .workspace
        .key
        .strip_prefix("folders/")
        .and_then(|s| s.parse::<Uuid>().ok());
    let repo_short = job
        .workspace
        .repo
        .as_deref()
        .and_then(|r| r.rsplit('/').next())
        .map(str::to_lowercase);
    let key = job.workspace.key.trim();

    for project in projects {
        let pid = project.get("id").and_then(Value::as_str);
        let pname = project
            .get("title")
            .or_else(|| project.get("name"))
            .and_then(Value::as_str);
        let pcwd = project
            .get("workspaceRoot")
            .or_else(|| project.get("cwd"))
            .or_else(|| project.get("path"))
            .and_then(Value::as_str);
        let pkey = pid.or(pcwd).or(pname);

        if explicit_pid.is_some() && pid == explicit_pid {
            return MatchedProject {
                id: pid.map(str::to_string),
                cwd: resolve_project_cwd(pcwd, explicit_path),
            };
        }
        if let (Some(want_folder), Some(proj_key)) = (folder_uuid, pkey) {
            if t3_project_folder_id(job.runner_id, proj_key) == want_folder {
                return MatchedProject {
                    id: pid.map(str::to_string),
                    cwd: resolve_project_cwd(pcwd, explicit_path),
                };
            }
        }
        if pid == Some(key) || pname == Some(key) || pcwd == Some(key) {
            return MatchedProject {
                id: pid.map(str::to_string),
                cwd: resolve_project_cwd(pcwd, explicit_path),
            };
        }
        if let Some(repo_name) = &repo_short {
            let name_match = pname.is_some_and(|n| n.eq_ignore_ascii_case(repo_name));
            let cwd_match = pcwd.is_some_and(|c| {
                c.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .is_some_and(|seg| seg.eq_ignore_ascii_case(repo_name))
            });
            if name_match || cwd_match {
                return MatchedProject {
                    id: pid.map(str::to_string),
                    cwd: explicit_path.or(pcwd).map(str::to_string),
                };
            }
        }
    }

    if explicit_pid.is_some() || explicit_path.is_some() {
        return MatchedProject {
            id: explicit_pid.map(str::to_string),
            cwd: explicit_path.map(str::to_string),
        };
    }

    if let Some(first) = projects.first() {
        return MatchedProject {
            id: first.get("id").and_then(Value::as_str).map(str::to_string),
            cwd: first
                .get("workspaceRoot")
                .or_else(|| first.get("cwd"))
                .or_else(|| first.get("path"))
                .and_then(Value::as_str)
                .map(str::to_string),
        };
    }

    MatchedProject {
        id: None,
        cwd: None,
    }
}

fn resolve_provider_selection(job: &RunnerJob, caps: &MappedCapabilities) -> (String, Value) {
    let instance_id = caps
        .providers
        .iter()
        .find(|p| p.ready && p.cli == job.cli)
        .or_else(|| caps.providers.iter().find(|p| p.cli == job.cli))
        .map(|p| p.instance_id.clone())
        .unwrap_or_else(|| job.cli.clone());

    let mut selection = json!({
        "instanceId": instance_id,
        "model": job.model,
    });
    if let Some(effort) = job.effort.as_deref().filter(|e| !e.trim().is_empty()) {
        selection["options"] = json!({ "reasoningEffort": effort });
    }
    (instance_id, selection)
}

fn resolve_runtime_mode(approval: Option<&str>) -> &'static str {
    match approval.map(str::trim) {
        Some("read_only" | "approval-required") => "approval-required",
        Some("auto-accept-edits") => "auto-accept-edits",
        Some("auto") => "auto",
        _ => "full-access",
    }
}

fn max_checkpoint_turn_count(projection: &Value) -> u64 {
    projection
        .get("checkpoints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|cp| {
            cp.get("ordinalWithinScope")
                .or_else(|| cp.get("appRunOrdinal"))
                .and_then(Value::as_u64)
        })
        .max()
        .unwrap_or(0)
}

fn resolve_turn_diff_range(
    projection: &Value,
    turn_id: Option<&str>,
    from_turn: Option<u64>,
    to_turn: Option<u64>,
) -> (u64, u64) {
    let checkpoints = projection
        .get("checkpoints")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let target_ordinal = turn_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|tid| {
            checkpoints
                .iter()
                .find(|cp| {
                    cp.get("id").and_then(Value::as_str) == Some(tid)
                        || cp.get("runId").and_then(Value::as_str) == Some(tid)
                })
                .and_then(|cp| {
                    cp.get("ordinalWithinScope")
                        .or_else(|| cp.get("appRunOrdinal"))
                        .and_then(Value::as_u64)
                })
                .or_else(|| {
                    tid.strip_prefix("turn-")
                        .unwrap_or(tid)
                        .parse::<u64>()
                        .ok()
                })
        });
    let to = to_turn
        .or(target_ordinal)
        .unwrap_or_else(|| max_checkpoint_turn_count(projection));
    let from = from_turn
        .unwrap_or_else(|| to.saturating_sub(1))
        .min(to);
    (from, to)
}

fn resolve_rollback_target(projection: &Value, rewind_target: &str) -> Option<(String, String)> {
    let checkpoints = projection
        .get("checkpoints")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if let Some(cp) = checkpoints
        .iter()
        .find(|cp| cp.get("id").and_then(Value::as_str) == Some(rewind_target))
    {
        if let (Some(scope_id), Some(cp_id)) = (
            cp.get("scopeId").and_then(Value::as_str),
            cp.get("id").and_then(Value::as_str),
        ) {
            return Some((scope_id.to_string(), cp_id.to_string()));
        }
    }
    if let Ok(ordinal) = rewind_target.parse::<u64>() {
        if let Some(cp) = checkpoints.iter().find(|cp| {
            cp.get("appRunOrdinal").and_then(Value::as_u64) == Some(ordinal)
                || cp.get("ordinalWithinScope").and_then(Value::as_u64) == Some(ordinal)
        }) {
            if let (Some(scope_id), Some(cp_id)) = (
                cp.get("scopeId").and_then(Value::as_str),
                cp.get("id").and_then(Value::as_str),
            ) {
                return Some((scope_id.to_string(), cp_id.to_string()));
            }
        }
    }
    projection
        .get("checkpointScopes")
        .and_then(Value::as_array)
        .and_then(|scopes| scopes.first())
        .and_then(|scope| scope.get("id").and_then(Value::as_str))
        .map(|scope_id| (scope_id.to_string(), rewind_target.to_string()))
}

pub async fn execute_t3_job(
    api: Arc<dyn BridgeApi>,
    ws: Arc<T3WsClient>,
    job: RunnerJob,
    caps: MappedCapabilities,
    projects: Vec<Value>,
    config: T3BridgeConfig,
) {
    execute_t3_job_with_tracker(
        api,
        ws,
        job,
        caps,
        projects,
        config,
        RuntimeRequestTracker::default(),
    )
    .await;
}

async fn execute_t3_job_with_tracker(
    api: Arc<dyn BridgeApi>,
    ws: Arc<T3WsClient>,
    job: RunnerJob,
    caps: MappedCapabilities,
    projects: Vec<Value>,
    config: T3BridgeConfig,
    requests: RuntimeRequestTracker,
) {
    let redactor = Redactor::new(
        job.environment
            .values()
            .chain(job.provider_keys.values()),
    );
    let started = Instant::now();
    let project = match_project(&job, &projects);
    let (_provider_instance_id, model_selection) = resolve_provider_selection(&job, &caps);

    let mut worktree_path: Option<String> = None;
    let mut worktree_branch: Option<String> = None;
    let should_create_worktree = job.workspace.repo.is_some()
        && job.workspace.create
        && job.cli_session_id.is_none()
        && (project.id.is_some() || project.cwd.is_some());

    if should_create_worktree {
        let Some(cwd) = project
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            finish_with_error(
                &api,
                &job,
                None,
                "T3 Code vcs.createWorktree requires a project workspace path; refusing to run in the main checkout".to_string(),
                Vec::new(),
                RunnerUsage::default(),
                0.0,
                false,
            )
            .await;
            return;
        };
        let base_ref = job
            .workspace
            .base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let new_branch = job
            .workspace
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let ref_name = base_ref.unwrap_or("HEAD");
        let mut wt_params = json!({
            "cwd": cwd,
            "refName": ref_name,
            "path": Value::Null,
        });
        if let Some(new_ref) = new_branch {
            wt_params["newRefName"] = json!(new_ref);
        }
        if let Some(base) = base_ref {
            wt_params["baseRefName"] = json!(base);
        }
        match ws.vcs_create_worktree(wt_params).await {
            Ok(result) => {
                let worktree_obj = result.get("worktree");
                worktree_path = worktree_obj
                    .and_then(|w| w.get("path"))
                    .or_else(|| result.get("worktreePath"))
                    .or_else(|| result.get("path"))
                    .or_else(|| result.get("cwd"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                worktree_branch = worktree_obj
                    .and_then(|w| w.get("refName"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if worktree_path.is_none() {
                    finish_with_error(
                        &api,
                        &job,
                        None,
                        "T3 Code vcs.createWorktree returned no worktree path; refusing to run in the main checkout".to_string(),
                        Vec::new(),
                        RunnerUsage::default(),
                        0.0,
                        false,
                    )
                    .await;
                    return;
                }
            }
            Err(error) => {
                let branch_label = job
                    .workspace
                    .branch
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("task branch");
                finish_with_error(
                    &api,
                    &job,
                    None,
                    format!("T3 Code vcs.createWorktree failed for {branch_label}: {error}"),
                    Vec::new(),
                    RunnerUsage::default(),
                    0.0,
                    false,
                )
                .await;
                return;
            }
        }
    }

    let reusing_thread = job.resume
        && !job.fork
        && job
            .cli_session_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());

    let thread_id = if reusing_thread {
        let existing = job.cli_session_id.clone().unwrap_or_default();
        if let Some(rewind_target) = job
            .rewind_to
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let projection = match ws
                .orchestration_get_thread_projection(json!({
                    "threadId": existing,
                    "fields": ["checkpoints", "checkpointScopes"],
                    "omitCheckpointFiles": true
                }))
                .await
            {
                Ok(proj) => proj,
                Err(error) => {
                    finish_with_error(
                        &api,
                        &job,
                        Some(existing),
                        format!("T3 Code checkpoint rollback lookup failed: {error}"),
                        Vec::new(),
                        RunnerUsage::default(),
                        0.0,
                        error.is_retryable(),
                    )
                    .await;
                    return;
                }
            };
            let Some((scope_id, checkpoint_id)) = resolve_rollback_target(&projection, rewind_target)
            else {
                finish_with_error(
                    &api,
                    &job,
                    Some(existing),
                    format!("T3 Code checkpoint rollback target {rewind_target} not found"),
                    Vec::new(),
                    RunnerUsage::default(),
                    0.0,
                    false,
                )
                .await;
                return;
            };
            let rollback = json!({
                "commandId": Uuid::new_v4().to_string(),
                "threadId": existing,
                "scopeId": scope_id,
                "checkpointId": checkpoint_id,
                "restoreFiles": true,
            });
            if let Err(error) = ws.orchestration_revert_thread(rollback).await {
                finish_with_error(
                    &api,
                    &job,
                    Some(existing),
                    format!("T3 Code checkpoint rollback failed: {error}"),
                    Vec::new(),
                    RunnerUsage::default(),
                    0.0,
                    false,
                )
                .await;
                return;
            }
        }
        existing
    } else {
        let project_id = match project.id.clone() {
            Some(pid) => pid,
            None => match ws.projects_ensure_scratch().await {
                Ok(resp) => match resp
                    .get("projectId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(pid) => pid.to_string(),
                    None => {
                        finish_with_error(
                            &api,
                            &job,
                            None,
                            "T3 Code projects.ensureScratch returned no projectId".to_string(),
                            Vec::new(),
                            RunnerUsage::default(),
                            0.0,
                            false,
                        )
                        .await;
                        return;
                    }
                },
                Err(error) => {
                    finish_with_error(
                        &api,
                        &job,
                        None,
                        format!("T3 Code projects.ensureScratch failed: {error}"),
                        Vec::new(),
                        RunnerUsage::default(),
                        0.0,
                        error.is_retryable(),
                    )
                    .await;
                    return;
                }
            },
        };
        let candidate_id = Uuid::new_v4().to_string();
        let title = job.workspace.key.trim();
        let title = if title.is_empty() {
            "Loka session"
        } else {
            title
        };
        let branch_val = worktree_branch
            .as_deref()
            .or(job.workspace.branch.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
            .unwrap_or(Value::Null);
        let worktree_val = worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
            .unwrap_or(Value::Null);
        let create_params = json!({
            "createdBy": "user",
            "creationSource": "web",
            "commandId": Uuid::new_v4().to_string(),
            "threadId": candidate_id,
            "projectId": project_id,
            "title": title,
            "modelSelection": model_selection,
            "runtimeMode": resolve_runtime_mode(job.approval.as_deref()),
            "interactionMode": "default",
            "branch": branch_val,
            "worktreePath": worktree_val,
        });
        match ws.orchestration_create_thread(create_params).await {
            Ok(resp) => resp
                .get("threadId")
                .or_else(|| resp.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or(candidate_id),
            Err(error) => {
                finish_with_error(
                    &api,
                    &job,
                    None,
                    format!("T3 Code thread creation failed: {error}"),
                    Vec::new(),
                    RunnerUsage::default(),
                    0.0,
                    error.is_retryable(),
                )
                .await;
                return;
            }
        }
    };

    let mut sub = match ws
        .orchestration_subscribe_thread(json!({
            "threadId": thread_id,
            "acceptTextDeltas": true,
        }))
        .await
    {
        Ok(stream) => stream,
        Err(error) => {
            finish_with_error(
                &api,
                &job,
                Some(thread_id),
                format!("T3 Code thread subscription failed: {error}"),
                Vec::new(),
                RunnerUsage::default(),
                0.0,
                error.is_retryable(),
            )
            .await;
            return;
        }
    };

    let dispatched_message_id = Uuid::new_v4().to_string();
    let turn_params = json!({
        "createdBy": "user",
        "creationSource": "web",
        "commandId": Uuid::new_v4().to_string(),
        "threadId": thread_id,
        "messageId": dispatched_message_id,
        "text": job.prompt,
        "attachments": [],
        "modelSelection": model_selection,
        "dispatchMode": { "type": "start_immediately" },
    });

    let mut active_t3_run_id = match ws.orchestration_send_turn(turn_params).await {
        Ok(resp) => resp
            .get("runId")
            .or_else(|| resp.get("turnId"))
            .and_then(Value::as_str)
            .map(str::to_string),
        Err(error) => {
            finish_with_error(
                &api,
                &job,
                Some(thread_id),
                format!("T3 Code turn dispatch failed: {error}"),
                Vec::new(),
                RunnerUsage::default(),
                0.0,
                error.is_retryable(),
            )
            .await;
            return;
        }
    };
    let mut decoder = T3ThreadStreamDecoder::new(dispatched_message_id, active_t3_run_id.clone());
    let mut coalescer = LiveCoalescer::new(job.kind.clone(), redactor.clone());
    let mut fallback_final_text: Option<String> = None;
    let mut pending_events: Vec<RunnerEvent> = Vec::new();
    let mut delivered_steers: Vec<Uuid> = Vec::new();
    let mut seen_steers: HashSet<Uuid> = HashSet::new();
    let mut usage = RunnerUsage::default();
    let mut cost_usd: f64 = 0.0;
    let mut tool_seq: u64 = 0;

    let mut run_error: Option<String> = None;
    let mut retryable = false;
    let mut aborted = false;
    let mut abort_escalated = false;
    let mut abort_deadline: Option<tokio::time::Instant> = None;

    let timeout_deadline = tokio::time::Instant::now()
        + Duration::from_secs(job.timeout_secs.max(1));

    let mut flush_tick = tokio::time::interval(Duration::from_millis(COALESCE_WINDOW_MS));
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut lease_tick = tokio::time::interval(config.lease_heartbeat_interval);
    lease_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        let now_ms = started.elapsed().as_millis() as u64;
        let abort_sleep = async {
            match abort_deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            biased;

            maybe_frame = sub.recv() => {
                match maybe_frame {
                    Some(Ok(event)) => {
                        let parsed = decoder.decode(&event);
                        if let Some(rid) = parsed.run_id {
                            active_t3_run_id = Some(rid);
                        }
                        if parsed.demote_text {
                            let frames = coalescer.demote_text_to_submessage(now_ms);
                            if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                                trigger_abort(
                                    &ws,
                                    &thread_id,
                                    active_t3_run_id.as_deref(),
                                    &config,
                                    &mut aborted,
                                    &mut abort_deadline,
                                    &mut run_error,
                                    "Run was stopped",
                                )
                                .await;
                            }
                        }
                        if let Some(thinking) = parsed.thinking_delta {
                            let frames = coalescer.push_thinking(&thinking, false, now_ms);
                            if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                                trigger_abort(
                                    &ws,
                                    &thread_id,
                                    active_t3_run_id.as_deref(),
                                    &config,
                                    &mut aborted,
                                    &mut abort_deadline,
                                    &mut run_error,
                                    "Run was stopped",
                                )
                                .await;
                            }
                        }
                        if let Some(submessage) = parsed.submessage_delta {
                            let frames = coalescer.push_submessage(&submessage, false, now_ms);
                            if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                                trigger_abort(
                                    &ws,
                                    &thread_id,
                                    active_t3_run_id.as_deref(),
                                    &config,
                                    &mut aborted,
                                    &mut abort_deadline,
                                    &mut run_error,
                                    "Run was stopped",
                                )
                                .await;
                            }
                        }
                        if parsed.new_text_message {
                            let frames = coalescer.finish(now_ms);
                            if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                                trigger_abort(
                                    &ws,
                                    &thread_id,
                                    active_t3_run_id.as_deref(),
                                    &config,
                                    &mut aborted,
                                    &mut abort_deadline,
                                    &mut run_error,
                                    "Run was stopped",
                                )
                                .await;
                            }
                        }
                        if let Some(text) = parsed.text_delta {
                            let frames = coalescer.push_text(&text, false, now_ms);
                            if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                                trigger_abort(
                                    &ws,
                                    &thread_id,
                                    active_t3_run_id.as_deref(),
                                    &config,
                                    &mut aborted,
                                    &mut abort_deadline,
                                    &mut run_error,
                                    "Run was stopped",
                                )
                                .await;
                            }
                        }
                        if let Some(tool_ev) = parsed.tool_event {
                            tool_seq += 1;
                            let frames = coalescer.on_tool(now_ms);
                            if !frames.is_empty() {
                                let _ = send_live_checked(&api, job.lease_id, frames).await;
                            }
                            pending_events.push(RunnerEvent {
                                kind: tool_ev.kind,
                                tool: tool_ev.tool,
                                text: redactor.redact(&tool_ev.text),
                                raw_bytes: None,
                            });
                            if pending_events.len() >= MAX_PENDING_EVENTS_BATCH {
                                let batch = std::mem::take(&mut pending_events);
                                let _ = api.send_events(job.lease_id, batch).await;
                            }
                        }
                        if let Some((ev_usage, ev_cost)) = parsed.usage {
                            merge_usage(&mut usage, ev_usage);
                            if let Some(cost) = ev_cost {
                                cost_usd = cost;
                            }
                            if let Ok(text) = serde_json::to_string(&usage) {
                                pending_events.push(RunnerEvent {
                                    kind: USAGE_EVENT.to_string(),
                                    tool: None,
                                    text,
                                    raw_bytes: None,
                                });
                            }
                        }
                        if let Some(mut runtime_req) = parsed.runtime_request {
                            runtime_req.thread_id = thread_id.clone();
                            if runtime_req.run_id.is_none() {
                                runtime_req.run_id = active_t3_run_id.clone();
                            }
                            if let Some(cmd) = runtime_req.command.as_mut() {
                                *cmd = redactor.redact(cmd);
                            }
                            if let Some(detail) = runtime_req.detail.as_mut() {
                                *detail = redactor.redact(detail);
                            }
                            if let Some(diff) = runtime_req.diff.as_mut() {
                                *diff = redactor.redact(diff);
                            }
                            let question_ids: Vec<String> = runtime_req
                                .questions
                                .iter()
                                .map(|q| q.id.clone())
                                .collect();
                            if requests.record_pending(
                                &runtime_req.request_id,
                                job.lease_id,
                                &runtime_req.kind,
                                question_ids,
                            ) {
                                match api.report_runtime_request(job.lease_id, runtime_req).await {
                                    Ok(false) => {
                                        trigger_abort(
                                            &ws,
                                            &thread_id,
                                            active_t3_run_id.as_deref(),
                                            &config,
                                            &mut aborted,
                                            &mut abort_deadline,
                                            &mut run_error,
                                            "Run was stopped",
                                        )
                                        .await;
                                    }
                                    Ok(true) => {}
                                    Err(error) => {
                                        warn!(lease_id = %job.lease_id, %error, "Failed to report T3 runtime request");
                                    }
                                }
                            }
                        }
                        if let Some(resolved_id) = parsed.runtime_request_resolved {
                            requests.mark_resolved(&resolved_id);
                            let _ = api
                                .clear_runtime_requests(
                                    job.lease_id,
                                    T3RuntimeRequestClear {
                                        request_ids: vec![resolved_id],
                                        reason: Some("resolved".to_string()),
                                    },
                                )
                                .await;
                        }
                        if let Some(terminal) = parsed.terminal {
                            if let Some(final_text) = terminal.final_text {
                                if decoder.final_output().is_empty() && !final_text.is_empty() {
                                    fallback_final_text = Some(final_text.clone());
                                    let frames = coalescer.push_text(&final_text, true, now_ms);
                                    if !frames.is_empty() {
                                        let _ = send_live_checked(&api, job.lease_id, frames).await;
                                    }
                                }
                            }
                            if let Some(err) = terminal.error {
                                if run_error.is_none() {
                                    run_error = Some(err);
                                    retryable = terminal.retryable;
                                }
                            }
                            break;
                        }
                    }
                    Some(Err(error)) => {
                        if !aborted && run_error.is_none() {
                            run_error = Some(format!("T3 Code stream interrupted: {error}"));
                            retryable = error.is_retryable();
                        }
                        break;
                    }
                    None => {
                        if !aborted && run_error.is_none() {
                            run_error = Some("T3 Code thread stream closed unexpectedly".to_string());
                            retryable = true;
                        }
                        break;
                    }
                }
            }

            _ = flush_tick.tick() => {
                let frames = coalescer.flush_due(now_ms);
                if !frames.is_empty() && !send_live_checked(&api, job.lease_id, frames).await {
                    trigger_abort(
                        &ws,
                        &thread_id,
                        active_t3_run_id.as_deref(),
                        &config,
                        &mut aborted,
                        &mut abort_deadline,
                        &mut run_error,
                        "Run was stopped",
                    )
                    .await;
                }
                if !pending_events.is_empty() {
                    let batch = std::mem::take(&mut pending_events);
                    if matches!(api.send_events(job.lease_id, batch).await, Ok(false)) {
                        trigger_abort(
                            &ws,
                            &thread_id,
                            active_t3_run_id.as_deref(),
                            &config,
                            &mut aborted,
                            &mut abort_deadline,
                            &mut run_error,
                            "Run was stopped",
                        )
                        .await;
                    }
                }
            }

            _ = lease_tick.tick() => {
                let partial = decoder.final_output();
                let checkpoint = RunCheckpoint {
                    cli_session_id: Some(thread_id.clone()),
                    workspace_key: job.workspace.key.clone(),
                    last_tool_seq: tool_seq,
                    git_head: None,
                    partial_output: RunCheckpoint::clip_partial_output(&redactor.redact(&partial)),
                    interrupted: aborted,
                };
                let beat = LeaseBeat {
                    steer: true,
                    delivered: delivered_steers.clone(),
                    checkpoint: Some(checkpoint),
                };
                match api.heartbeat_lease(job.lease_id, Some(beat)).await {
                    Ok(Some(lease_steers)) => {
                        for steer in lease_steers.steers {
                            if !seen_steers.insert(steer.id) {
                                continue;
                            }
                            let dispatch_mode = match &active_t3_run_id {
                                Some(rid) => json!({ "type": "steer_active", "targetRunId": rid }),
                                None => json!({ "type": "queue_after_active" }),
                            };
                            let steer_params = json!({
                                "createdBy": "user",
                                "creationSource": "web",
                                "commandId": Uuid::new_v4().to_string(),
                                "threadId": thread_id,
                                "messageId": Uuid::new_v4().to_string(),
                                "text": steer.text,
                                "attachments": [],
                                "dispatchMode": dispatch_mode,
                            });
                            match ws.orchestration_steer_active(steer_params).await {
                                Ok(_) => {
                                    delivered_steers.push(steer.id);
                                }
                                Err(error) => {
                                    warn!(lease_id = %job.lease_id, steer_id = %steer.id, %error, "T3 steer_active failed");
                                }
                            }
                        }
                    }
                    Ok(None) => {
                        trigger_abort(
                            &ws,
                            &thread_id,
                            active_t3_run_id.as_deref(),
                            &config,
                            &mut aborted,
                            &mut abort_deadline,
                            &mut run_error,
                            "Run was stopped",
                        )
                        .await;
                    }
                    Err(error) => {
                        debug!(lease_id = %job.lease_id, %error, "Transient lease heartbeat error on T3 run");
                    }
                }
            }

            _ = tokio::time::sleep_until(timeout_deadline), if !aborted => {
                trigger_abort(
                    &ws,
                    &thread_id,
                    active_t3_run_id.as_deref(),
                    &config,
                    &mut aborted,
                    &mut abort_deadline,
                    &mut run_error,
                    "Run timed out",
                )
                .await;
            }

            _ = abort_sleep => {
                if !abort_escalated {
                    abort_escalated = true;
                    let stop_params = json!({
                        "commandId": Uuid::new_v4().to_string(),
                        "threadId": thread_id,
                    });
                    if let Err(error) = ws.orchestration_stop_thread(stop_params).await {
                        warn!(lease_id = %job.lease_id, %error, "T3 thread.stop escalation failed");
                    }
                    abort_deadline = Some(tokio::time::Instant::now() + ABORT_POST_ESCALATION_GRACE);
                } else {
                    break;
                }
            }
        }
    }

    let stale_requests = requests.clear_for_lease(job.lease_id);
    if !stale_requests.is_empty() {
        let reason = if aborted {
            "aborted"
        } else if run_error.is_some() {
            "failed"
        } else {
            "completed"
        };
        let _ = api
            .clear_runtime_requests(
                job.lease_id,
                T3RuntimeRequestClear {
                    request_ids: stale_requests,
                    reason: Some(reason.to_string()),
                },
            )
            .await;
    }

    let final_ms = started.elapsed().as_millis() as u64;
    let remaining_frames = coalescer.finish(final_ms);
    if !remaining_frames.is_empty() {
        let _ = api.send_live(job.lease_id, remaining_frames).await;
    }
    if !pending_events.is_empty() {
        for chunk in pending_events.chunks(MAX_PENDING_EVENTS_BATCH) {
            let _ = api.send_events(job.lease_id, chunk.to_vec()).await;
        }
    }

    let decoded_output = decoder.final_output();
    let final_text = if !decoded_output.is_empty() {
        decoded_output
    } else {
        fallback_final_text.unwrap_or_default()
    };
    let output = redactor.redact(&final_text);
    let completion = RunnerCompletion {
        output,
        session_id: Some(thread_id),
        cost_usd,
        exit_code: if run_error.is_none() && !aborted { 0 } else { 1 },
        usage,
        error: run_error,
        workspace_key: job.workspace.key.clone(),
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        checkpoint: None,
        steered: delivered_steers,
        retryable,
        work_summary: None,
        context_sent: Some(job.context_sent.clone()),
        published_head: None,
        transcript_span: None,
        verify_result: None,
        compaction: None,
    };
    if let Err(error) = api.complete(job.lease_id, completion).await {
        warn!(lease_id = %job.lease_id, %error, "Failed to submit T3 run completion");
    }
}

#[allow(clippy::too_many_arguments)]
async fn trigger_abort(
    ws: &T3WsClient,
    thread_id: &str,
    active_run_id: Option<&str>,
    config: &T3BridgeConfig,
    aborted: &mut bool,
    abort_deadline: &mut Option<tokio::time::Instant>,
    run_error: &mut Option<String>,
    reason: &str,
) {
    if *aborted {
        return;
    }
    *aborted = true;
    if run_error.is_none() {
        *run_error = Some(reason.to_string());
    }
    if let Some(rid) = active_run_id.filter(|s| !s.trim().is_empty()) {
        let interrupt_params = json!({
            "commandId": Uuid::new_v4().to_string(),
            "threadId": thread_id,
            "runId": rid,
            "reason": reason,
        });
        if let Err(error) = ws.orchestration_interrupt_run(interrupt_params).await {
            warn!(%thread_id, %error, "T3 run.interrupt failed; will escalate to thread.stop");
        }
    } else {
        let stop_params = json!({
            "commandId": Uuid::new_v4().to_string(),
            "threadId": thread_id,
            "reason": reason,
        });
        if let Err(error) = ws.orchestration_stop_thread(stop_params).await {
            warn!(%thread_id, %error, "T3 thread.stop fallback failed");
        }
    }
    *abort_deadline = Some(tokio::time::Instant::now() + config.abort_escalation_delay);
}

async fn send_live_checked(api: &Arc<dyn BridgeApi>, lease_id: Uuid, frames: Vec<LiveFrame>) -> bool {
    for chunk in frames.chunks(loka_shared::live_stream::MAX_BATCH_FRAMES) {
        match api.send_live(lease_id, chunk.to_vec()).await {
            Ok(false) => return false,
            Ok(true) => {}
            Err(error) => {
                debug!(%lease_id, %error, "Transient send_live failure on T3 run");
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn finish_with_error(
    api: &Arc<dyn BridgeApi>,
    job: &RunnerJob,
    session_id: Option<String>,
    error: String,
    steered: Vec<Uuid>,
    usage: RunnerUsage,
    cost_usd: f64,
    retryable: bool,
) {
    let completion = RunnerCompletion {
        output: String::new(),
        session_id,
        cost_usd,
        exit_code: 1,
        usage,
        error: Some(error),
        workspace_key: job.workspace.key.clone(),
        pr_url: None,
        pr_number: None,
        publish_pr_state: None,
        checked_pr_url: None,
        publish_pr_checked_at: None,
        checkpoint: None,
        steered,
        retryable,
        work_summary: None,
        context_sent: Some(job.context_sent.clone()),
        published_head: None,
        transcript_span: None,
        verify_result: None,
        compaction: None,
    };
    let _ = api.complete(job.lease_id, completion).await;
}

struct ParsedToolEvent {
    kind: String,
    tool: Option<String>,
    text: String,
}

struct ParsedTerminal {
    final_text: Option<String>,
    error: Option<String>,
    retryable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssistantPhase {
    Unknown,
    Thinking,
    Commentary,
    PartialAnswer,
    FinalAnswer,
}

#[derive(Clone, Debug)]
struct TrackedAssistantMessage {
    text: String,
    phase: AssistantPhase,
    tool_epoch: usize,
    emitted_as_text: bool,
}

#[derive(Default)]
struct DecodedT3Event {
    run_id: Option<String>,
    text_delta: Option<String>,
    submessage_delta: Option<String>,
    thinking_delta: Option<String>,
    demote_text: bool,
    new_text_message: bool,
    tool_event: Option<ParsedToolEvent>,
    runtime_request: Option<T3RuntimeRequestReport>,
    runtime_request_resolved: Option<String>,
    usage: Option<(RunnerUsage, Option<f64>)>,
    terminal: Option<ParsedTerminal>,
}

struct T3ThreadStreamDecoder {
    dispatched_message_id: String,
    active_run_id: Option<String>,
    old_run_ids: HashSet<String>,
    seeded_message_text: HashMap<String, String>,
    ignored_message_ids: HashSet<String>,
    assistant_messages: HashMap<String, TrackedAssistantMessage>,
    assistant_message_order: Vec<String>,
    assistant_message_phase: HashMap<String, AssistantPhase>,
    assistant_item_message_id: HashMap<String, String>,
    assistant_item_phase: HashMap<String, AssistantPhase>,
    reasoning_item_text: HashMap<String, String>,
    plan_text: HashMap<String, String>,
    plan_order: Vec<String>,
    tool_epoch: usize,
    last_text_message_id: Option<String>,
    last_error: Option<(String, bool)>,
}

impl T3ThreadStreamDecoder {
    fn new(dispatched_message_id: String, active_run_id: Option<String>) -> Self {
        Self {
            dispatched_message_id,
            active_run_id,
            old_run_ids: HashSet::new(),
            seeded_message_text: HashMap::new(),
            ignored_message_ids: HashSet::new(),
            assistant_messages: HashMap::new(),
            assistant_message_order: Vec::new(),
            assistant_message_phase: HashMap::new(),
            assistant_item_message_id: HashMap::new(),
            assistant_item_phase: HashMap::new(),
            reasoning_item_text: HashMap::new(),
            plan_text: HashMap::new(),
            plan_order: Vec::new(),
            tool_epoch: 0,
            last_text_message_id: None,
            last_error: None,
        }
    }

    fn is_ignored_run(&self, run_id: Option<&str>) -> bool {
        let Some(rid) = run_id.filter(|s| !s.trim().is_empty()) else {
            return false;
        };
        if self.old_run_ids.contains(rid) {
            return true;
        }
        if let Some(active) = self.active_run_id.as_deref() {
            return rid != active;
        }
        false
    }

    fn final_output(&self) -> String {
        let non_commentary: Vec<&TrackedAssistantMessage> = self
            .assistant_message_order
            .iter()
            .filter_map(|id| self.assistant_messages.get(id))
            .filter(|m| {
                !matches!(m.phase, AssistantPhase::Thinking | AssistantPhase::Commentary)
                    && !m.text.trim().is_empty()
            })
            .collect();

        let final_answers: Vec<&TrackedAssistantMessage> = non_commentary
            .iter()
            .copied()
            .filter(|m| m.phase == AssistantPhase::FinalAnswer)
            .collect();
        if let Some(max_epoch) = final_answers.iter().map(|m| m.tool_epoch).max() {
            return join_message_texts(
                final_answers
                    .into_iter()
                    .filter(|m| m.tool_epoch == max_epoch)
                    .map(|m| m.text.as_str()),
            );
        }

        if let Some(max_epoch) = non_commentary.iter().map(|m| m.tool_epoch).max() {
            return join_message_texts(
                non_commentary
                    .into_iter()
                    .filter(|m| m.tool_epoch == max_epoch)
                    .map(|m| m.text.as_str()),
            );
        }

        join_message_texts(
            self.plan_order
                .iter()
                .filter_map(|id| self.plan_text.get(id))
                .filter(|t| !t.trim().is_empty())
                .map(String::as_str),
        )
    }

    fn track_assistant_message(&mut self, msg_id: &str) -> &mut TrackedAssistantMessage {
        if !self.assistant_messages.contains_key(msg_id) {
            let initial_text = self
                .seeded_message_text
                .get(msg_id)
                .cloned()
                .unwrap_or_default();
            let phase = self
                .assistant_message_phase
                .get(msg_id)
                .copied()
                .unwrap_or(AssistantPhase::Unknown);
            self.assistant_message_order.push(msg_id.to_string());
            self.assistant_messages.insert(
                msg_id.to_string(),
                TrackedAssistantMessage {
                    text: initial_text,
                    phase,
                    tool_epoch: self.tool_epoch,
                    emitted_as_text: false,
                },
            );
        }
        self.assistant_messages.get_mut(msg_id).unwrap()
    }

    fn apply_assistant_phase(
        &mut self,
        msg_id: &str,
        phase: AssistantPhase,
        out: &mut DecodedT3Event,
    ) {
        if phase == AssistantPhase::Unknown {
            return;
        }
        self.assistant_message_phase
            .insert(msg_id.to_string(), phase);
        let Some(entry) = self.assistant_messages.get_mut(msg_id) else {
            return;
        };
        let prev_phase = entry.phase;
        entry.phase = phase;
        if matches!(phase, AssistantPhase::Commentary | AssistantPhase::Thinking)
            && entry.emitted_as_text
        {
            entry.emitted_as_text = false;
            if self.last_text_message_id.as_deref() == Some(msg_id) {
                self.last_text_message_id = None;
                out.demote_text = true;
            }
            if phase == AssistantPhase::Thinking
                && prev_phase != AssistantPhase::Thinking
                && !entry.text.is_empty()
            {
                append_delta(&mut out.thinking_delta, &entry.text);
            }
        }
    }

    fn emit_assistant_delta(
        &mut self,
        msg_id: &str,
        delta: String,
        out: &mut DecodedT3Event,
    ) {
        if delta.is_empty() {
            return;
        }
        let (phase, msg_epoch) = self
            .assistant_messages
            .get(msg_id)
            .map(|m| (m.phase, m.tool_epoch))
            .unwrap_or((AssistantPhase::Unknown, self.tool_epoch));
        match phase {
            AssistantPhase::Thinking => {
                append_delta(&mut out.thinking_delta, &delta);
            }
            AssistantPhase::Commentary => {
                append_delta(&mut out.submessage_delta, &delta);
            }
            AssistantPhase::Unknown
            | AssistantPhase::PartialAnswer
            | AssistantPhase::FinalAnswer => {
                if let Some(prev_id) = self.last_text_message_id.as_deref() {
                    if prev_id != msg_id {
                        let prev_phase = self
                            .assistant_messages
                            .get(prev_id)
                            .map(|m| m.phase)
                            .unwrap_or(AssistantPhase::Unknown);
                        let prev_epoch = self
                            .assistant_messages
                            .get(prev_id)
                            .map(|m| m.tool_epoch)
                            .unwrap_or(msg_epoch);
                        if phase == AssistantPhase::FinalAnswer
                            && prev_phase == AssistantPhase::PartialAnswer
                        {
                            out.demote_text = true;
                        } else if prev_epoch == msg_epoch {
                            out.new_text_message = true;
                        }
                    }
                }
                self.last_text_message_id = Some(msg_id.to_string());
                if let Some(entry) = self.assistant_messages.get_mut(msg_id) {
                    entry.emitted_as_text = true;
                }
                append_delta(&mut out.text_delta, &delta);
            }
        }
    }

    fn apply_assistant_cumulative(
        &mut self,
        msg_id: &str,
        phase: AssistantPhase,
        full_text: Option<&str>,
        reasoning_text: Option<&str>,
        out: &mut DecodedT3Event,
    ) {
        if msg_id.is_empty() || self.ignored_message_ids.contains(msg_id) {
            return;
        }
        if let Some(thinking) = reasoning_text {
            let key = format!("msg-reasoning:{msg_id}");
            let delta = apply_cumulative_text(&mut self.reasoning_item_text, &key, thinking);
            if !delta.is_empty() {
                append_delta(&mut out.thinking_delta, &delta);
            }
        }
        if !self.assistant_messages.contains_key(msg_id) {
            if let (Some(seeded), Some(full)) = (self.seeded_message_text.get(msg_id), full_text) {
                if seeded == full {
                    if phase != AssistantPhase::Unknown {
                        self.assistant_message_phase
                            .insert(msg_id.to_string(), phase);
                    }
                    return;
                }
            }
        }
        let _ = self.track_assistant_message(msg_id);
        self.apply_assistant_phase(msg_id, phase, out);
        if let Some(text) = full_text {
            let entry = self.assistant_messages.get_mut(msg_id).unwrap();
            let delta = apply_cumulative_text_in_place(&mut entry.text, text);
            self.emit_assistant_delta(msg_id, delta, out);
        }
    }

    fn apply_assistant_text_delta(
        &mut self,
        msg_id: &str,
        offset: usize,
        chunk: &str,
        out: &mut DecodedT3Event,
    ) {
        if msg_id.is_empty() || self.ignored_message_ids.contains(msg_id) {
            return;
        }
        if !self.assistant_messages.contains_key(msg_id) {
            if let Some(seeded) = self.seeded_message_text.get(msg_id) {
                let seeded_utf16 = seeded.encode_utf16().count();
                let chunk_utf16 = chunk.encode_utf16().count();
                if offset.saturating_add(chunk_utf16) <= seeded_utf16 {
                    return;
                }
            }
        }
        let entry = self.track_assistant_message(msg_id);
        let applied = apply_text_delta_in_place(&mut entry.text, offset, chunk);
        self.emit_assistant_delta(msg_id, applied, out);
    }

    fn record_ignored_event_ids(&mut self, kind: &str, payload: &Value) {
        match kind {
            "message.updated" => {
                if let Some(id) = payload.get("id").and_then(Value::as_str) {
                    if !self.assistant_messages.contains_key(id) {
                        self.ignored_message_ids.insert(id.to_string());
                    }
                }
            }
            "turn-item.updated" | "turn_item.updated" | "turnItem.updated" => {
                let item = payload.get("item").unwrap_or(payload);
                if let Some(mid) = item.get("messageId").and_then(Value::as_str) {
                    if !self.assistant_messages.contains_key(mid) {
                        self.ignored_message_ids.insert(mid.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn decode(&mut self, raw: &Value) -> DecodedT3Event {
        let stream_kind = raw.get("kind").and_then(Value::as_str);
        if stream_kind == Some("snapshot") {
            if let Some(projection) = raw.get("projection") {
                self.seed_from_snapshot(projection);
            }
            return DecodedT3Event::default();
        }
        if stream_kind == Some("synchronized") {
            return DecodedT3Event::default();
        }
        if stream_kind == Some("text-delta") {
            return self.decode_text_delta(raw);
        }

        let event = raw
            .get("event")
            .filter(|v| v.is_object())
            .unwrap_or(raw);
        let payload = event
            .get("payload")
            .filter(|v| v.is_object())
            .unwrap_or(event);
        let kind = event
            .get("type")
            .or_else(|| event.get("_tag"))
            .or_else(|| event.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");

        let mut out = DecodedT3Event::default();

        if matches!(kind, "run.created" | "run.updated") {
            let run_id = payload
                .get("id")
                .or_else(|| payload.get("runId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let user_msg_id = payload.get("userMessageId").and_then(Value::as_str);
            if let Some(rid) = run_id.as_deref() {
                if user_msg_id == Some(self.dispatched_message_id.as_str()) {
                    self.old_run_ids.remove(rid);
                    self.active_run_id = Some(rid.to_string());
                    out.run_id = Some(rid.to_string());
                } else if self.active_run_id.is_none() && !self.old_run_ids.contains(rid) {
                    self.active_run_id = Some(rid.to_string());
                    out.run_id = Some(rid.to_string());
                }
            }
            if self.is_ignored_run(run_id.as_deref()) {
                return DecodedT3Event::default();
            }
            if kind == "run.updated" {
                let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                match status {
                    "completed" | "done" => {
                        let final_text = payload
                            .get("text")
                            .or_else(|| payload.get("output").and_then(|o| o.get("text")))
                            .or_else(|| payload.get("output"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        out.terminal = Some(ParsedTerminal {
                            final_text,
                            error: None,
                            retryable: false,
                        });
                    }
                    "failed" | "error" => {
                        let (err, retryable) = self
                            .last_error
                            .clone()
                            .unwrap_or_else(|| {
                                let msg = payload
                                    .get("error")
                                    .and_then(|e| {
                                        e.as_str()
                                            .or_else(|| e.get("message").and_then(Value::as_str))
                                    })
                                    .unwrap_or("T3 Code run failed")
                                    .to_string();
                                (msg, false)
                            });
                        out.terminal = Some(ParsedTerminal {
                            final_text: None,
                            error: Some(err),
                            retryable,
                        });
                    }
                    "interrupted" | "cancelled" | "rolled_back" | "stopped" => {
                        out.terminal = Some(ParsedTerminal {
                            final_text: None,
                            error: Some("Run was stopped".to_string()),
                            retryable: false,
                        });
                    }
                    _ => {}
                }
            }
            return out;
        }

        let event_run_id = payload
            .get("runId")
            .or_else(|| event.get("runId"))
            .and_then(Value::as_str);
        if self.is_ignored_run(event_run_id) {
            self.record_ignored_event_ids(kind, payload);
            return DecodedT3Event::default();
        }
        if let Some(rid) = event_run_id {
            if self.active_run_id.is_none() && !self.old_run_ids.contains(rid) {
                self.active_run_id = Some(rid.to_string());
                out.run_id = Some(rid.to_string());
            }
        }

        if let Some(usage_obj) = payload
            .get("turnTokenUsage")
            .or_else(|| payload.get("tokenUsage"))
            .or_else(|| payload.get("usage"))
            .or_else(|| event.get("usage"))
        {
            if let Some(parsed) = parse_usage(
                usage_obj,
                payload.get("costUsd").or_else(|| event.get("costUsd")),
            ) {
                out.usage = Some(parsed);
            }
        }

        match kind {
            "provider-turn.updated" => {
                let mut merged = RunnerUsage::default();
                let mut any = false;
                let mut cost = None;
                if let Some(tu) = payload.get("turnTokenUsage") {
                    if let Some((u, c)) = parse_usage(tu, payload.get("costUsd")) {
                        merge_usage(&mut merged, u);
                        cost = c.or(cost);
                        any = true;
                    }
                }
                if let Some(tu) = payload.get("tokenUsage") {
                    if let Some((u, c)) = parse_usage(tu, payload.get("costUsd")) {
                        merge_usage(&mut merged, u);
                        cost = c.or(cost);
                        any = true;
                    }
                }
                if any {
                    out.usage = Some((merged, cost));
                }
            }
            "message.updated" => {
                let role = payload
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("assistant");
                if let Some(msg_id) = payload.get("id").and_then(Value::as_str) {
                    if role == "assistant" {
                        let phase = parse_assistant_phase(payload);
                        let (msg_text, reasoning_text) = extract_message_parts(payload);
                        self.apply_assistant_cumulative(
                            msg_id,
                            phase,
                            msg_text.as_deref(),
                            reasoning_text.as_deref(),
                            &mut out,
                        );
                    } else if matches!(role, "thinking" | "reasoning") {
                        self.ignored_message_ids.insert(msg_id.to_string());
                        if let Some(text) = extract_reasoning_text_from_item(payload) {
                            let delta = apply_cumulative_text(
                                &mut self.reasoning_item_text,
                                msg_id,
                                &text,
                            );
                            if !delta.is_empty() {
                                append_delta(&mut out.thinking_delta, &delta);
                            }
                        }
                    } else {
                        self.ignored_message_ids.insert(msg_id.to_string());
                    }
                }
            }
            "turn-item.updated" | "turn_item.updated" | "turnItem.updated" => {
                let item = payload.get("item").unwrap_or(payload);
                let item_type = item
                    .get("type")
                    .or_else(|| item.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let status = item.get("status").and_then(Value::as_str).unwrap_or("");
                let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
                match item_type {
                    "assistant_message" => {
                        let phase = parse_assistant_phase(item);
                        if !item_id.is_empty() && phase != AssistantPhase::Unknown {
                            self.assistant_item_phase
                                .insert(item_id.to_string(), phase);
                        }
                        let msg_id = item
                            .get("messageId")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| (!item_id.is_empty()).then_some(item_id));
                        if let Some(msg_id) = msg_id {
                            if !item_id.is_empty() {
                                self.assistant_item_message_id
                                    .insert(item_id.to_string(), msg_id.to_string());
                            }
                            let omitted =
                                item.get("textOmitted").and_then(Value::as_bool) == Some(true);
                            let (msg_text, reasoning_text) = if omitted {
                                (None, None)
                            } else {
                                extract_message_parts(item)
                            };
                            self.apply_assistant_cumulative(
                                msg_id,
                                phase,
                                msg_text.as_deref(),
                                reasoning_text.as_deref(),
                                &mut out,
                            );
                        }
                    }
                    "reasoning" | "thinking" => {
                        let key = if item_id.is_empty() { "reasoning" } else { item_id };
                        if let Some(text) = extract_reasoning_text_from_item(item) {
                            let delta =
                                apply_cumulative_text(&mut self.reasoning_item_text, key, &text);
                            if !delta.is_empty() {
                                append_delta(&mut out.thinking_delta, &delta);
                            }
                        } else {
                            self.reasoning_item_text
                                .entry(key.to_string())
                                .or_default();
                        }
                    }
                    "proposed_plan" => {
                        let key = if item_id.is_empty() { "plan" } else { item_id };
                        if let Some(markdown) = item
                            .get("markdown")
                            .or_else(|| item.get("text"))
                            .and_then(Value::as_str)
                        {
                            if !self.plan_text.contains_key(key) {
                                self.plan_order.push(key.to_string());
                            }
                            let entry = self.plan_text.entry(key.to_string()).or_default();
                            let delta = apply_cumulative_text_in_place(entry, markdown);
                            if !delta.is_empty() {
                                append_delta(&mut out.text_delta, &delta);
                            }
                        }
                    }
                    "command_execution"
                    | "file_change"
                    | "file_search"
                    | "web_search"
                    | "dynamic_tool"
                    | "tool_call"
                    | "tool_use"
                    | "mcp_tool_call" => {
                        self.tool_epoch += 1;
                        self.last_text_message_id = None;
                        let tool_name = item
                            .get("toolName")
                            .or_else(|| item.get("tool"))
                            .or_else(|| item.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or(match item_type {
                                "command_execution" => "bash",
                                "file_change" => "edit",
                                "file_search" => "search",
                                "web_search" => "web_search",
                                _ => item_type,
                            })
                            .to_string();
                        let is_result = matches!(
                            status,
                            "completed" | "failed" | "cancelled" | "interrupted" | "done"
                        );
                        out.tool_event = Some(ParsedToolEvent {
                            kind: if is_result { "tool_result" } else { "tool_use" }.to_string(),
                            tool: Some(tool_name),
                            text: summarize_tool_payload(item),
                        });
                    }
                    "subagent" => {
                        self.tool_epoch += 1;
                        self.last_text_message_id = None;
                    }
                    "approval_request" | "user_input_request" => {
                        if matches!(
                            status,
                            "pending"
                                | "running"
                                | "waiting"
                                | "awaiting_approval"
                                | "pending_approval"
                                | "needs_input"
                                | "waiting_for_input"
                        ) {
                            if let Some(req) = parse_runtime_request(item, event) {
                                out.runtime_request = Some(req);
                            }
                        } else if matches!(
                            status,
                            "completed" | "failed" | "cancelled" | "interrupted"
                        ) {
                            out.runtime_request_resolved = item
                                .get("requestId")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                        }
                    }
                    "error" => {
                        if let Some(failure) = item.get("failure") {
                            if let Some(msg) = failure
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                let retryable = failure
                                    .get("retryable")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                self.last_error = Some((msg.to_string(), retryable));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "runtime-request.updated" => {
                let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                if matches!(status, "resolved" | "expired" | "cancelled") {
                    out.runtime_request_resolved = payload
                        .get("id")
                        .or_else(|| payload.get("requestId"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                } else if status == "pending" {
                    let has_rich_detail = payload.get("prompt").is_some()
                        || payload.get("reason").is_some()
                        || payload.get("questions").is_some()
                        || payload.get("command").is_some()
                        || payload.get("detail").is_some();
                    if has_rich_detail {
                        if let Some(req) = parse_runtime_request(payload, event) {
                            out.runtime_request = Some(req);
                        }
                    }
                }
            }
            _ => {}
        }

        out
    }

    fn seed_turn_item(&mut self, item: &Value) {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            return;
        };
        let item_run_id = item.get("runId").and_then(Value::as_str);
        let is_active =
            self.active_run_id.is_some() && item_run_id == self.active_run_id.as_deref();
        let is_old = item_run_id.is_some_and(|rid| self.old_run_ids.contains(rid));
        match item
            .get("type")
            .or_else(|| item.get("kind"))
            .and_then(Value::as_str)
        {
            Some("reasoning" | "thinking") => {
                let text = extract_reasoning_text_from_item(item).unwrap_or_default();
                self.reasoning_item_text.insert(id.to_string(), text);
            }
            Some("assistant_message") => {
                let phase = parse_assistant_phase(item);
                if phase != AssistantPhase::Unknown {
                    self.assistant_item_phase.insert(id.to_string(), phase);
                }
                let msg_id = item
                    .get("messageId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                self.assistant_item_message_id
                    .insert(id.to_string(), msg_id.to_string());
                if phase != AssistantPhase::Unknown {
                    self.assistant_message_phase
                        .insert(msg_id.to_string(), phase);
                }
                if is_old {
                    self.ignored_message_ids.insert(msg_id.to_string());
                }
                let omitted = item.get("textOmitted").and_then(Value::as_bool) == Some(true);
                let (msg_text, reasoning_text) = if omitted {
                    (None, None)
                } else {
                    extract_message_parts(item)
                };
                if let Some(thinking) = reasoning_text {
                    self.reasoning_item_text
                        .insert(format!("msg-reasoning:{msg_id}"), thinking);
                }
                if is_active {
                    let current_epoch = self.tool_epoch;
                    let entry = self.track_assistant_message(msg_id);
                    entry.tool_epoch = current_epoch;
                    if phase != AssistantPhase::Unknown {
                        entry.phase = phase;
                    }
                    if let Some(text) = msg_text {
                        if text.len() > entry.text.len() || entry.text.is_empty() {
                            entry.text = text;
                        }
                    }
                } else if let Some(text) = msg_text {
                    self.seeded_message_text
                        .entry(msg_id.to_string())
                        .or_insert(text);
                }
            }
            Some("proposed_plan") if is_active => {
                if let Some(markdown) = item
                    .get("markdown")
                    .or_else(|| item.get("text"))
                    .and_then(Value::as_str)
                {
                    if !self.plan_text.contains_key(id) {
                        self.plan_order.push(id.to_string());
                    }
                    self.plan_text.insert(id.to_string(), markdown.to_string());
                }
            }
            Some(
                "command_execution"
                | "file_change"
                | "file_search"
                | "web_search"
                | "dynamic_tool"
                | "tool_call"
                | "tool_use"
                | "mcp_tool_call"
                | "subagent",
            ) if is_active => {
                self.tool_epoch += 1;
            }
            _ => {}
        }
    }

    fn seed_from_snapshot(&mut self, projection: &Value) {
        if let Some(runs) = projection.get("runs").and_then(Value::as_array) {
            for run in runs {
                let Some(rid) = run.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if run.get("userMessageId").and_then(Value::as_str)
                    == Some(self.dispatched_message_id.as_str())
                {
                    self.old_run_ids.remove(rid);
                    self.active_run_id = Some(rid.to_string());
                } else if self.active_run_id.as_deref() != Some(rid) {
                    self.old_run_ids.insert(rid.to_string());
                }
            }
        }
        if let Some(messages) = projection.get("messages").and_then(Value::as_array) {
            for msg in messages {
                let Some(id) = msg.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                if role != "assistant" {
                    self.ignored_message_ids.insert(id.to_string());
                    continue;
                }
                let msg_run_id = msg.get("runId").and_then(Value::as_str);
                let is_active =
                    self.active_run_id.is_some() && msg_run_id == self.active_run_id.as_deref();
                let is_old = msg_run_id.is_some_and(|rid| self.old_run_ids.contains(rid));
                if is_old {
                    self.ignored_message_ids.insert(id.to_string());
                }
                let phase = parse_assistant_phase(msg);
                if phase != AssistantPhase::Unknown {
                    self.assistant_message_phase.insert(id.to_string(), phase);
                }
                let (msg_text, reasoning_text) = extract_message_parts(msg);
                if let Some(thinking) = reasoning_text {
                    self.reasoning_item_text
                        .insert(format!("msg-reasoning:{id}"), thinking);
                }
                if let Some(text) = msg_text {
                    if is_active {
                        let entry = self.track_assistant_message(id);
                        if phase != AssistantPhase::Unknown {
                            entry.phase = phase;
                        }
                        entry.text = text;
                    } else {
                        self.seeded_message_text.insert(id.to_string(), text);
                    }
                }
            }
        }
        let mut seen_item_ids: HashSet<String> = HashSet::new();
        if let Some(rows) = projection.get("visibleTurnItems").and_then(Value::as_array) {
            for row in rows {
                let item = row.get("item").unwrap_or(row);
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    if !seen_item_ids.insert(id.to_string()) {
                        continue;
                    }
                }
                self.seed_turn_item(item);
            }
        }
        if let Some(items) = projection.get("turnItems").and_then(Value::as_array) {
            for item in items {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    if !seen_item_ids.insert(id.to_string()) {
                        continue;
                    }
                }
                self.seed_turn_item(item);
            }
        }
    }

    fn decode_text_delta(&mut self, raw: &Value) -> DecodedT3Event {
        let mut out = DecodedT3Event::default();
        let chunk = raw.get("chunk").and_then(Value::as_str).unwrap_or("");
        if chunk.is_empty() {
            return out;
        }
        let target = raw.get("target").and_then(Value::as_str).unwrap_or("");
        let id = raw.get("id").and_then(Value::as_str).unwrap_or("");
        let offset = raw.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        match target {
            "message" => {
                if let Some(mirror_id) = raw
                    .get("mirrorItemId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if !id.is_empty() {
                        self.assistant_item_message_id
                            .insert(mirror_id.to_string(), id.to_string());
                    }
                    if let Some(&phase) = self.assistant_item_phase.get(mirror_id) {
                        self.apply_assistant_phase(id, phase, &mut out);
                    }
                }
                self.apply_assistant_text_delta(id, offset, chunk, &mut out);
            }
            "turn-item" => {
                if self.reasoning_item_text.contains_key(id) {
                    let applied =
                        apply_text_delta_chunk(&mut self.reasoning_item_text, id, offset, chunk);
                    if !applied.is_empty() {
                        append_delta(&mut out.thinking_delta, &applied);
                    }
                } else if let Some(msg_id) = self.assistant_item_message_id.get(id).cloned() {
                    if let Some(&phase) = self.assistant_item_phase.get(id) {
                        self.apply_assistant_phase(&msg_id, phase, &mut out);
                    }
                    self.apply_assistant_text_delta(&msg_id, offset, chunk, &mut out);
                } else {
                    let applied =
                        apply_text_delta_chunk(&mut self.reasoning_item_text, id, offset, chunk);
                    if !applied.is_empty() {
                        append_delta(&mut out.thinking_delta, &applied);
                    }
                }
            }
            "plan" => {
                let key = if id.is_empty() { "plan" } else { id };
                if !self.plan_text.contains_key(key) {
                    self.plan_order.push(key.to_string());
                }
                let entry = self.plan_text.entry(key.to_string()).or_default();
                let applied = apply_text_delta_in_place(entry, offset, chunk);
                if !applied.is_empty() {
                    append_delta(&mut out.text_delta, &applied);
                }
            }
            _ => {}
        }
        out
    }
}

fn parse_assistant_phase(value: &Value) -> AssistantPhase {
    let raw = value
        .get("phase")
        .or_else(|| value.get("channel"))
        .or_else(|| value.get("stream"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match raw {
        "thinking" | "reasoning" => AssistantPhase::Thinking,
        "commentary" | "analysis" => AssistantPhase::Commentary,
        "partial_answer" => AssistantPhase::PartialAnswer,
        "final_answer" | "final" => AssistantPhase::FinalAnswer,
        _ => AssistantPhase::Unknown,
    }
}

fn extract_reasoning_text_from_item(item: &Value) -> Option<String> {
    for key in ["text", "delta", "thinking", "reasoning"] {
        if let Some(s) = item.get(key).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    let mut parts = Vec::new();
    for key in ["summary", "content"] {
        match item.get(key) {
            Some(Value::String(s)) if !s.is_empty() => parts.push(s.clone()),
            Some(Value::Array(arr)) => {
                for entry in arr {
                    if let Some(s) = entry
                        .as_str()
                        .or_else(|| entry.get("text").and_then(Value::as_str))
                        .or_else(|| entry.get("thinking").and_then(Value::as_str))
                    {
                        if !s.is_empty() {
                            parts.push(s.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn extract_message_parts(value: &Value) -> (Option<String>, Option<String>) {
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        return (Some(text.to_string()), None);
    }
    if let Some(content) = value.get("content").and_then(Value::as_str) {
        return (Some(content.to_string()), None);
    }
    let parts_arr = value
        .get("parts")
        .or_else(|| value.get("content"))
        .and_then(Value::as_array);
    let Some(arr) = parts_arr else {
        return (None, None);
    };
    let mut text_parts = Vec::new();
    let mut reasoning_parts = Vec::new();
    for part in arr {
        let part_type = part
            .get("type")
            .or_else(|| part.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("text");
        match part_type {
            "thinking" | "reasoning" | "thought" => {
                if let Some(t) = extract_reasoning_text_from_item(part) {
                    if !t.is_empty() {
                        reasoning_parts.push(t);
                    }
                }
            }
            "text" | "output_text" => {
                if let Some(t) = part
                    .get("text")
                    .or_else(|| part.get("value"))
                    .and_then(Value::as_str)
                {
                    if !t.is_empty() {
                        text_parts.push(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let msg = (!text_parts.is_empty()).then(|| text_parts.join(""));
    let reasoning = (!reasoning_parts.is_empty()).then(|| reasoning_parts.join("\n"));
    (msg, reasoning)
}

fn append_delta(slot: &mut Option<String>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    match slot {
        Some(existing) => existing.push_str(delta),
        None => *slot = Some(delta.to_string()),
    }
}

fn join_message_texts<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for text in texts {
        if text.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(text);
    }
    out
}

fn apply_cumulative_text_in_place(prev: &mut String, full: &str) -> String {
    if full.starts_with(prev.as_str()) {
        let suffix = full[prev.len()..].to_string();
        if !suffix.is_empty() {
            *prev = full.to_string();
        }
        return suffix;
    }
    if prev == full {
        return String::new();
    }
    *prev = full.to_string();
    String::new()
}

fn apply_cumulative_text(store: &mut HashMap<String, String>, id: &str, full: &str) -> String {
    let entry = store.entry(id.to_string()).or_default();
    apply_cumulative_text_in_place(entry, full)
}

fn utf16_prefix_byte_len(s: &str, skip_utf16: usize) -> usize {
    let mut seen_utf16 = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if seen_utf16 >= skip_utf16 {
            return byte_idx;
        }
        seen_utf16 += ch.len_utf16();
    }
    s.len()
}

fn apply_text_delta_in_place(entry: &mut String, offset: usize, chunk: &str) -> String {
    let current_utf16 = entry.encode_utf16().count();
    if offset >= current_utf16 {
        entry.push_str(chunk);
        return chunk.to_string();
    }
    let chunk_utf16 = chunk.encode_utf16().count();
    let end_after = offset.saturating_add(chunk_utf16);
    if end_after <= current_utf16 {
        return String::new();
    }
    let skip_utf16 = current_utf16 - offset;
    let byte_idx = utf16_prefix_byte_len(chunk, skip_utf16);
    let tail = &chunk[byte_idx..];
    entry.push_str(tail);
    tail.to_string()
}

fn apply_text_delta_chunk(
    store: &mut HashMap<String, String>,
    id: &str,
    offset: usize,
    chunk: &str,
) -> String {
    let entry = store.entry(id.to_string()).or_default();
    apply_text_delta_in_place(entry, offset, chunk)
}
fn summarize_tool_payload(payload: &Value) -> String {
    for key in [
        "summary",
        "description",
        "command",
        "fileName",
        "pattern",
        "input",
        "output",
        "text",
        "title",
        "path",
    ] {
        if let Some(s) = payload.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return s.chars().take(500).collect();
        }
    }
    if let Some(patterns) = payload.get("patterns").and_then(Value::as_array) {
        let joined: Vec<&str> = patterns.iter().filter_map(Value::as_str).collect();
        if !joined.is_empty() {
            return joined.join(", ").chars().take(500).collect();
        }
    }
    if let Some(input) = payload.get("input").or_else(|| payload.get("arguments")) {
        if let Ok(encoded) = serde_json::to_string(input) {
            return encoded.chars().take(500).collect();
        }
    }
    String::new()
}

fn normalize_runtime_request_kind(raw: &str, event_type: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "command_execution" | "command" | "exec" | "shell" | "bash" | "run_command" => {
            "command_execution".to_string()
        }
        "file_change" | "file-change" | "file-read" | "file_read" | "file_edit" | "file"
        | "patch" | "write_file" | "edit" => "file_change".to_string(),
        "user_input" | "user_input_request" | "question" | "ask_user" | "input" | "prompt" => {
            "user_input".to_string()
        }
        _ => {
            let ev = event_type.to_ascii_lowercase();
            if ev.contains("user_input") || ev.contains("userinput") || ev.contains("question") {
                "user_input".to_string()
            } else if ev.contains("file") {
                "file_change".to_string()
            } else {
                "command_execution".to_string()
            }
        }
    }
}

fn parse_runtime_request(obj: &Value, event: &Value) -> Option<T3RuntimeRequestReport> {
    let request_id = obj
        .get("requestId")
        .or_else(|| obj.get("id"))
        .or_else(|| event.get("requestId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let event_type = event
        .get("type")
        .or_else(|| event.get("_tag"))
        .or_else(|| event.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw_kind = obj
        .get("requestKind")
        .or_else(|| obj.get("kind"))
        .or_else(|| obj.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let kind = normalize_runtime_request_kind(raw_kind, event_type);
    let thread_id = obj
        .get("threadId")
        .or_else(|| event.get("threadId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let run_id = obj
        .get("runId")
        .or_else(|| event.get("runId"))
        .or_else(|| obj.get("turnId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let title = obj
        .get("title")
        .or_else(|| obj.get("header"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let detail = obj
        .get("detail")
        .or_else(|| obj.get("description"))
        .or_else(|| obj.get("reason"))
        .or_else(|| obj.get("prompt"))
        .or_else(|| obj.get("question"))
        .or_else(|| obj.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let command = obj
        .get("command")
        .or_else(|| obj.get("cmd"))
        .and_then(|v| {
            v.as_str().map(str::to_string).or_else(|| {
                v.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
            })
        })
        .filter(|s| !s.trim().is_empty());
    let path = obj
        .get("path")
        .or_else(|| obj.get("filePath"))
        .or_else(|| obj.get("file"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let diff = obj
        .get("diff")
        .or_else(|| obj.get("patch"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let choices = obj
        .get("choices")
        .or_else(|| obj.get("options"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.get("label").and_then(Value::as_str))
                        .or_else(|| v.get("value").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let questions = obj
        .get("questions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(idx, q)| {
                    let prompt = q
                        .get("question")
                        .or_else(|| q.get("prompt"))
                        .or_else(|| q.get("text"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?
                        .to_string();
                    let id = q
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("q{}", idx + 1));
                    let header = q
                        .get("header")
                        .or_else(|| q.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let options = q
                        .get("options")
                        .or_else(|| q.get("choices"))
                        .and_then(Value::as_array)
                        .map(|opts| {
                            opts.iter()
                                .filter_map(|opt| {
                                    opt.as_str()
                                        .or_else(|| opt.get("label").and_then(Value::as_str))
                                        .or_else(|| opt.get("value").and_then(Value::as_str))
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let allow_other = q
                        .get("allowCustomAnswer")
                        .or_else(|| q.get("allowOther"))
                        .or_else(|| q.get("allow_other"))
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    Some(T3UserInputQuestion {
                        id,
                        header,
                        prompt,
                        options,
                        allow_other,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(T3RuntimeRequestReport {
        request_id,
        kind,
        thread_id,
        run_id,
        title,
        detail,
        command,
        path,
        diff,
        choices,
        questions,
    })
}

fn is_stale_runtime_request_error(error: &T3Error) -> bool {
    let msg = error.to_string().to_ascii_lowercase();
    msg.contains("not found")
        || msg.contains("no longer exists")
        || msg.contains("already resolved")
        || msg.contains("already answered")
        || msg.contains("already completed")
        || msg.contains("is resolved")
        || msg.contains("is expired")
        || msg.contains("is cancelled")
        || msg.contains("not_resumable")
        || msg.contains("expired")
        || msg.contains("unknown request")
}

fn parse_project_list_items(raw: &Value) -> Vec<T3ProjectListItem> {
    let arr = raw
        .get("projects")
        .or_else(|| raw.get("items"))
        .and_then(Value::as_array)
        .or_else(|| raw.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let cwd = item
                .get("workspaceRoot")
                .or_else(|| item.get("cwd"))
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| cwd.clone())?;
            let name = item
                .get("name")
                .or_else(|| item.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    cwd.as_deref()
                        .and_then(|p| p.trim_end_matches('/').rsplit('/').next())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| id.clone());
            let branch = item
                .get("branch")
                .or_else(|| item.get("defaultBranch"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let repo = item
                .get("repo")
                .or_else(|| item.get("repository"))
                .and_then(Value::as_str)
                .map(str::to_string);
            Some(T3ProjectListItem {
                id,
                name,
                cwd,
                branch,
                repo,
            })
        })
        .collect()
}

fn parse_project_entries(raw: &Value) -> Vec<T3ProjectEntry> {
    let arr = raw
        .get("entries")
        .or_else(|| raw.get("items"))
        .or_else(|| raw.get("files"))
        .and_then(Value::as_array)
        .or_else(|| raw.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            if let Some(path_str) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let is_dir = path_str.ends_with('/');
                let clean = path_str.trim_end_matches('/');
                let name = clean.rsplit('/').next().unwrap_or(clean).to_string();
                return Some(T3ProjectEntry {
                    path: clean.to_string(),
                    name,
                    kind: if is_dir { "dir" } else { "file" }.to_string(),
                    size: None,
                });
            }
            let path = item
                .get("path")
                .or_else(|| item.get("relativePath"))
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    path.trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or(&path)
                        .to_string()
                });
            let raw_kind = item
                .get("kind")
                .or_else(|| item.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let is_dir = item.get("isDirectory").and_then(Value::as_bool).unwrap_or(false)
                || matches!(raw_kind.to_ascii_lowercase().as_str(), "dir" | "directory" | "folder");
            let size = item.get("size").and_then(Value::as_u64);
            Some(T3ProjectEntry {
                path: path.trim_end_matches('/').to_string(),
                name,
                kind: if is_dir { "dir" } else { "file" }.to_string(),
                size,
            })
        })
        .collect()
}

fn parse_unified_diff_files(diff: &str) -> Vec<T3DiffFileSummary> {
    let mut files: Vec<T3DiffFileSummary> = Vec::new();
    let mut current: Option<T3DiffFileSummary> = None;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(prev) = current.take() {
                files.push(prev);
            }
            let path = rest
                .split_whitespace()
                .nth(1)
                .map(|p| p.strip_prefix("b/").unwrap_or(p))
                .unwrap_or("")
                .to_string();
            if !path.is_empty() {
                current = Some(T3DiffFileSummary {
                    path,
                    status: "modified".to_string(),
                    additions: 0,
                    deletions: 0,
                });
            }
        } else if let Some(cur) = &mut current {
            if line.starts_with("new file mode ") {
                cur.status = "added".to_string();
            } else if line.starts_with("deleted file mode ") {
                cur.status = "deleted".to_string();
            } else if line.starts_with("rename from ") {
                cur.status = "renamed".to_string();
            } else if line.starts_with('+') && !line.starts_with("+++ ") {
                cur.additions += 1;
            } else if line.starts_with('-') && !line.starts_with("--- ") {
                cur.deletions += 1;
            }
        }
    }
    if let Some(last) = current {
        files.push(last);
    }
    files
}

fn parse_thread_diff_result(
    thread_id: &str,
    turn_id: Option<String>,
    raw: &Value,
) -> T3ThreadDiffRpcResult {
    let mut combined_diff = raw
        .as_str()
        .or_else(|| raw.get("diff").and_then(Value::as_str))
        .or_else(|| raw.get("patch").and_then(Value::as_str))
        .or_else(|| raw.get("unifiedDiff").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    if combined_diff.is_empty() {
        if let Some(repos) = raw.get("repositories").and_then(Value::as_array) {
            let parts: Vec<&str> = repos
                .iter()
                .filter_map(|r| r.get("diff").and_then(Value::as_str))
                .filter(|d| !d.is_empty())
                .collect();
            if !parts.is_empty() {
                combined_diff = parts.join("\n");
            }
        }
    }
    let (diff, truncated) = if combined_diff.len() > MAX_T3_DIFF_BYTES {
        let mut end = MAX_T3_DIFF_BYTES;
        while end > 0 && !combined_diff.is_char_boundary(end) {
            end -= 1;
        }
        (combined_diff[..end].to_string(), true)
    } else {
        (combined_diff, false)
    };
    let files = raw
        .get("files")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let path = f
                        .get("path")
                        .or_else(|| f.get("newPath"))
                        .or_else(|| f.get("oldPath"))
                        .and_then(Value::as_str)?
                        .to_string();
                    let status = f
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("modified")
                        .to_string();
                    let additions = f.get("additions").and_then(Value::as_u64).unwrap_or(0);
                    let deletions = f.get("deletions").and_then(Value::as_u64).unwrap_or(0);
                    Some(T3DiffFileSummary {
                        path,
                        status,
                        additions,
                        deletions,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| parse_unified_diff_files(&diff));
    T3ThreadDiffRpcResult {
        thread_id: thread_id.to_string(),
        turn_id,
        diff,
        files,
        truncated,
    }
}

fn parse_usage(obj: &Value, top_cost: Option<&Value>) -> Option<(RunnerUsage, Option<f64>)> {
    let map = obj.as_object()?;
    let input = map
        .get("inputTokens")
        .or_else(|| map.get("input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = map
        .get("outputTokens")
        .or_else(|| map.get("output_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached = map
        .get("cacheReadTokens")
        .or_else(|| map.get("cachedInputTokens"))
        .or_else(|| map.get("cached_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = map
        .get("cacheCreationTokens")
        .or_else(|| map.get("cacheWriteInputTokens"))
        .or_else(|| map.get("cache_write_input_tokens"))
        .and_then(Value::as_u64);
    let context = map
        .get("usedTokens")
        .or_else(|| map.get("contextTokens"))
        .or_else(|| map.get("context_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cost = map
        .get("costUsd")
        .or_else(|| map.get("cost_usd"))
        .or(top_cost)
        .and_then(Value::as_f64);
    if input == 0
        && output == 0
        && cached == 0
        && context == 0
        && cache_write.is_none()
        && cost.is_none()
    {
        return None;
    }
    Some((
        RunnerUsage {
            input_tokens: input,
            cached_input_tokens: cached,
            cache_usage_measured: cached > 0 || cache_write.is_some(),
            cache_write_input_tokens: cache_write,
            output_tokens: output,
            context_tokens: context,
        },
        cost,
    ))
}

fn merge_usage(target: &mut RunnerUsage, next: RunnerUsage) {
    target.input_tokens = target.input_tokens.max(next.input_tokens);
    target.output_tokens = target.output_tokens.max(next.output_tokens);
    target.cached_input_tokens = target.cached_input_tokens.max(next.cached_input_tokens);
    target.cache_usage_measured |= next.cache_usage_measured;
    if let Some(cw) = next.cache_write_input_tokens {
        target.cache_write_input_tokens = Some(target.cache_write_input_tokens.unwrap_or(0).max(cw));
    }
    target.context_tokens = target.context_tokens.max(next.context_tokens);
}

fn display_host(base_url: &str) -> String {
    url::Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| base_url.to_string())
}

fn format_t3_rpc_error(error: T3Error) -> String {
    match error {
        T3Error::ProtocolMismatch { expected, actual } => {
            format!("protocol_mismatch: expected protocol v{expected}, server reported {actual}")
        }
        T3Error::AuthExpired(msg) => format!("auth_expired: {msg}"),
        T3Error::AuthRevoked(msg) => format!("auth_revoked: {msg}"),
        other => other.to_string(),
    }
}

pub fn classify_t3_error(base_url: &str, error: &T3Error) -> (&'static str, String, bool) {
    let host = display_host(base_url);
    match error {
        T3Error::AuthExpired(_) => (
            "auth_expired",
            format!("T3 Code session on {host} expired. Re-pair this device to continue."),
            true,
        ),
        T3Error::AuthRevoked(_) => (
            "auth_revoked",
            format!("T3 Code access on {host} was revoked. Re-pair this device to continue."),
            true,
        ),
        T3Error::ProtocolMismatch { expected, actual } => (
            "protocol_mismatch",
            format!("T3 Code protocol mismatch on {host}: expected v{expected}, got {actual}."),
            true,
        ),
        T3Error::NetworkUnreachable(msg) => (
            "network_unreachable",
            format!("Cannot reach {host} over Tailscale ({msg})."),
            false,
        ),
        T3Error::Timeout(msg) => (
            "timeout",
            format!("Timed out connecting to {host} ({msg})."),
            false,
        ),
        T3Error::StreamClosed(msg) => (
            "disconnected",
            format!("Connection to {host} closed ({msg})."),
            false,
        ),
        T3Error::Storage(msg) => (
            "auth_revoked",
            format!("Local T3 Code credentials unavailable ({msg}). Re-pair this device."),
            true,
        ),
        other => ("bridge_error", format!("{host}: {other}"), false),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicUsize;

    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use axum::extract::{Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Form, Json, Router};
    use futures_util::{SinkExt, StreamExt};
    use loka_shared::live_stream::LiveKind;
    use loka_shared::runners::RunnerWorkspace;
    use loka_shared::world::PendingSteer;
    use tokio::sync::broadcast;

    use super::*;
    use crate::t3::auth::{FileSecretStore, ORCHESTRATION_PROTOCOL_VERSION};
    use crate::t3::ws::{
        validate_t3_rpc_payload, CMD_CHECKPOINT_ROLLBACK, CMD_MESSAGE_DISPATCH, CMD_RUN_INTERRUPT,
        CMD_RUNTIME_REQUEST_RESPOND, CMD_THREAD_CREATE, CMD_THREAD_STOP,
        METHOD_ORCHESTRATION_DISPATCH, METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF,
        METHOD_ORCHESTRATION_GET_THREAD_PROJECTION, METHOD_ORCHESTRATION_GET_TURN_DIFF,
        METHOD_ORCHESTRATION_SUBSCRIBE_SHELL, METHOD_ORCHESTRATION_SUBSCRIBE_THREAD,
        METHOD_PROJECTS_ENSURE_SCRATCH, METHOD_PROJECTS_LIST_ENTRIES, METHOD_SERVER_GET_CONFIG,
        METHOD_SERVER_SUBSCRIBE_CONFIG, METHOD_VCS_CREATE_WORKTREE,
    };
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum TurnScript {
        StreamAndWaitForSteer,
        HangUntilThreadStop,
        SimpleReply,
        DropWsMidTurn,
        ApprovalThenUserInput,
        ApprovalThenHangForAbort,
    }

    struct MockT3State {
        valid_codes: Mutex<HashSet<String>>,
        valid_tokens: Mutex<HashSet<String>>,
        reject_renewals: AtomicBool,
        issued_seq: AtomicUsize,
        commands_seen: Mutex<Vec<Value>>,
        worktrees_created: Mutex<Vec<Value>>,
        worktree_error: Mutex<Option<String>>,
        turn_script: Mutex<TurnScript>,
        config_tx: broadcast::Sender<Value>,
    }

    impl MockT3State {
        fn new(initial_code: &str) -> Arc<Self> {
            let mut codes = HashSet::new();
            codes.insert(initial_code.to_string());
            let (config_tx, _) = broadcast::channel(8);
            Arc::new(Self {
                valid_codes: Mutex::new(codes),
                valid_tokens: Mutex::new(HashSet::new()),
                reject_renewals: AtomicBool::new(false),
                issued_seq: AtomicUsize::new(0),
                commands_seen: Mutex::new(Vec::new()),
                worktrees_created: Mutex::new(Vec::new()),
                worktree_error: Mutex::new(None),
                turn_script: Mutex::new(TurnScript::StreamAndWaitForSteer),
                config_tx,
            })
        }

        fn next_token(&self) -> String {
            let n = self.issued_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let tok = format!("t3-access-token-{n}");
            self.valid_tokens.lock().unwrap().insert(tok.clone());
            tok
        }
    }

    async fn mock_well_known() -> Json<Value> {
        Json(json!({
            "environmentId": "env-devbox-01",
            "label": "devbox",
            "serverVersion": "0.19.0",
            "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
            "capabilities": { "rpc": true }
        }))
    }

    async fn mock_oauth_token(
        State(state): State<Arc<MockT3State>>,
        headers: HeaderMap,
        Form(form): Form<Vec<(String, String)>>,
    ) -> impl IntoResponse {
        let Some(dpop) = headers.get("dpop").and_then(|h| h.to_str().ok()) else {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "missing_dpop" }))).into_response();
        };
        if dpop.split('.').count() != 3 {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_dpop" }))).into_response();
        }
        let params: HashMap<String, String> = form.into_iter().collect();
        let subject = params.get("subject_token").cloned().unwrap_or_default();
        let subject_type = params.get("subject_token_type").cloned().unwrap_or_default();

        if subject_type.contains("bootstrap") {
            let ok = state.valid_codes.lock().unwrap().remove(&subject);
            if !ok {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "invalid_grant", "error_description": "Invalid pairing code" })),
                )
                    .into_response();
            }
            let tok = state.next_token();
            return Json(json!({
                "access_token": tok,
                "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
                "token_type": "DPoP",
                "expires_in": 3600,
                "scope": "rpc"
            }))
            .into_response();
        }

        if state.reject_renewals.load(Ordering::Acquire) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "invalid_grant", "error_description": "30-day session expired" })),
            )
                .into_response();
        }
        let valid = state.valid_tokens.lock().unwrap().contains(&subject);
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "invalid_token" })),
            )
                .into_response();
        }
        let tok = state.next_token();
        Json(json!({
            "access_token": tok,
            "issued_token_type": "urn:ietf:params:oauth:token-type:access_token",
            "token_type": "DPoP",
            "expires_in": 3600,
            "scope": "rpc"
        }))
        .into_response()
    }

    async fn mock_ws_ticket(
        State(state): State<Arc<MockT3State>>,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        let auth = headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let dpop = headers.get("dpop").and_then(|h| h.to_str().ok()).unwrap_or("");
        let token = auth.strip_prefix("DPoP ").unwrap_or("");
        if token.is_empty()
            || dpop.split('.').count() != 3
            || !state.valid_tokens.lock().unwrap().contains(token)
        {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_token" }))).into_response();
        }
        if state.reject_renewals.load(Ordering::Acquire) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "invalid_grant", "error_description": "token expired" })),
            )
                .into_response();
        }
        Json(json!({
            "ticket": "ws-ticket-valid",
            "expiresAt": "2099-01-01T00:00:00Z"
        }))
        .into_response()
    }

    async fn mock_ws_upgrade(
        State(state): State<Arc<MockT3State>>,
        Query(q): Query<HashMap<String, String>>,
        upgrade: WebSocketUpgrade,
    ) -> impl IntoResponse {
        if q.get("wsTicket").map(String::as_str) != Some("ws-ticket-valid")
            || q.get("orchestrationProtocol").map(String::as_str) != Some("2")
            || q.get("dpop").is_none_or(|p| p.split('.').count() != 3)
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        upgrade.on_upgrade(move |socket| serve_mock_t3_ws(socket, state))
    }

    async fn serve_mock_t3_ws(socket: WebSocket, state: Arc<MockT3State>) {
        let (mut write, mut read) = socket.split();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if write.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });

        let mut thread_subs: HashMap<String, String> = HashMap::new();
        let mut waiting_steer_sub: Option<String> = None;
        let mut config_rx = state.config_tx.subscribe();
        let mut config_sub_id: Option<String> = None;

        loop {
            tokio::select! {
                maybe_msg = read.next() => {
                    let Some(Ok(Message::Text(text))) = maybe_msg else { break; };
                    let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue; };
                    let tag = frame["_tag"].as_str().unwrap_or("");
                    if tag == "Ping" {
                        let _ = out_tx.send(json!({ "_tag": "Pong" }).to_string());
                        continue;
                    }
                    if tag != "Request" {
                        continue;
                    }
                    let req_id = frame["id"].as_str().unwrap_or("").to_string();
                    let method = frame["tag"].as_str().unwrap_or("");
                    let payload = &frame["payload"];
                    if let Err(schema_err) = validate_t3_rpc_payload(method, payload) {
                        let _ = out_tx.send(json!({
                            "_tag": "Exit",
                            "requestId": req_id,
                            "exit": {
                                "_tag": "Failure",
                                "cause": {
                                    "_tag": "Die",
                                    "defect": schema_err
                                }
                            }
                        }).to_string());
                        continue;
                    }
                    match method {
                        METHOD_SERVER_GET_CONFIG => {
                            let cfg = json!({
                                "providers": [
                                    {
                                        "instanceId": "claude-inst-1",
                                        "driver": "claudeAgent",
                                        "status": "ready",
                                        "models": [
                                            {
                                                "slug": "claude-sonnet-4-5",
                                                "name": "Claude Sonnet 4.5",
                                                "isDefault": true,
                                                "capabilities": {
                                                    "optionDescriptors": [
                                                        {
                                                            "id": "reasoningEffort",
                                                            "label": "Reasoning Effort",
                                                            "options": [
                                                                { "id": "low", "label": "Low" },
                                                                { "id": "medium", "label": "Medium" },
                                                                { "id": "high", "label": "High" }
                                                            ]
                                                        }
                                                    ]
                                                }
                                            }
                                        ]
                                    }
                                ]
                            });
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": { "_tag": "Success", "value": cfg }
                            }).to_string());
                        }
                        METHOD_SERVER_SUBSCRIBE_CONFIG => {
                            config_sub_id = Some(req_id);
                        }
                        METHOD_ORCHESTRATION_SUBSCRIBE_SHELL => {
                            let _ = out_tx.send(json!({
                                "_tag": "Chunk",
                                "requestId": req_id,
                                "values": [
                                    {
                                        "kind": "snapshot",
                                        "snapshot": {
                                            "snapshotSequence": 1,
                                            "projects": [
                                                {
                                                    "id": "proj-world",
                                                    "title": "world",
                                                    "workspaceRoot": "/srv/world",
                                                    "archivedAt": null
                                                },
                                                {
                                                    "id": "proj-archived",
                                                    "title": "old",
                                                    "workspaceRoot": "/srv/old",
                                                    "archivedAt": "2025-01-01T00:00:00Z"
                                                }
                                            ],
                                            "threads": [],
                                            "updatedAt": "2026-12-17T00:00:00Z"
                                        }
                                    }
                                ]
                            }).to_string());
                        }
                        METHOD_PROJECTS_ENSURE_SCRATCH => {
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Success",
                                    "value": { "projectId": "proj-scratch" }
                                }
                            }).to_string());
                        }
                        METHOD_PROJECTS_LIST_ENTRIES => {
                            let rel = payload["directoryPath"].as_str().unwrap_or("");
                            let entries = if rel == "src" {
                                json!([
                                    { "name": "world", "path": "src/world", "kind": "directory" },
                                    { "name": "main.rs", "path": "src/main.rs", "kind": "file", "size": 512 }
                                ])
                            } else {
                                json!([
                                    { "name": "src", "path": "src", "kind": "directory" },
                                    { "name": "frontend", "path": "frontend", "kind": "directory" },
                                    { "name": "Cargo.toml", "path": "Cargo.toml", "kind": "file", "size": 1024 }
                                ])
                            };
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Success",
                                    "value": {
                                        "entries": entries,
                                        "truncated": false
                                    }
                                }
                            }).to_string());
                        }
                        METHOD_ORCHESTRATION_GET_THREAD_PROJECTION => {
                            let tid = payload["threadId"].as_str().unwrap_or("thread-1");
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Success",
                                    "value": {
                                        "id": tid,
                                        "checkpointScopes": [
                                            { "id": "scope-main", "rootPath": "/srv/world" }
                                        ],
                                        "checkpoints": [
                                            {
                                                "id": "cp-1",
                                                "scopeId": "scope-main",
                                                "runId": "turn-1",
                                                "appRunOrdinal": 1,
                                                "ordinalWithinScope": 1
                                            },
                                            {
                                                "id": "cp-2",
                                                "scopeId": "scope-main",
                                                "runId": "turn-2",
                                                "appRunOrdinal": 2,
                                                "ordinalWithinScope": 2
                                            }
                                        ],
                                        "runs": []
                                    }
                                }
                            }).to_string());
                        }
                        METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF => {
                            let tid = payload["threadId"].as_str().unwrap_or("thread-1");
                            let to_turn = payload["toTurnCount"].as_u64().unwrap_or(0);
                            let patch = "diff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,3 @@\n pub fn hi() {}\n+pub fn bye() {}\n";
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Success",
                                    "value": {
                                        "threadId": tid,
                                        "fromTurnCount": 0,
                                        "toTurnCount": to_turn,
                                        "diff": patch
                                    }
                                }
                            }).to_string());
                        }
                        METHOD_ORCHESTRATION_GET_TURN_DIFF => {
                            let tid = payload["threadId"].as_str().unwrap_or("thread-1");
                            let from_turn = payload["fromTurnCount"].as_u64().unwrap_or(0);
                            let to_turn = payload["toTurnCount"].as_u64().unwrap_or(0);
                            let patch = "diff --git a/src/turn.rs b/src/turn.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/turn.rs\n@@ -0,0 +1 @@\n+pub const TURN: u32 = 2;\n";
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Success",
                                    "value": {
                                        "threadId": tid,
                                        "fromTurnCount": from_turn,
                                        "toTurnCount": to_turn,
                                        "diff": patch
                                    }
                                }
                            }).to_string());
                        }
                        METHOD_VCS_CREATE_WORKTREE => {
                            state.worktrees_created.lock().unwrap().push(payload.clone());
                            let err_msg = state.worktree_error.lock().unwrap().clone();
                            if let Some(msg) = err_msg {
                                let _ = out_tx.send(json!({
                                    "_tag": "Exit",
                                    "requestId": req_id,
                                    "exit": {
                                        "_tag": "Failure",
                                        "cause": { "message": msg }
                                    }
                                }).to_string());
                            } else {
                                let ref_out = payload["newRefName"]
                                    .as_str()
                                    .or_else(|| payload["refName"].as_str())
                                    .unwrap_or("HEAD");
                                let _ = out_tx.send(json!({
                                    "_tag": "Exit",
                                    "requestId": req_id,
                                    "exit": {
                                        "_tag": "Success",
                                        "value": {
                                            "worktree": {
                                                "path": "/srv/world/.worktrees/quest-1",
                                                "refName": ref_out
                                            }
                                        }
                                    }
                                }).to_string());
                            }
                        }
                        METHOD_ORCHESTRATION_SUBSCRIBE_THREAD => {
                            let tid = payload["threadId"].as_str().unwrap_or("").to_string();
                            let sub_id = req_id.clone();
                            thread_subs.insert(tid.clone(), req_id);
                            let _ = out_tx.send(json!({
                                "_tag": "Chunk",
                                "requestId": sub_id,
                                "values": [
                                    {
                                        "kind": "snapshot",
                                        "snapshotSequence": 1,
                                        "projection": {
                                            "id": tid,
                                            "runs": [
                                                {
                                                    "id": "t3-old-run-0",
                                                    "userMessageId": "old-msg-0",
                                                    "status": "completed"
                                                }
                                            ],
                                            "messages": [
                                                {
                                                    "id": "old-assistant-msg-0",
                                                    "role": "assistant",
                                                    "text": "Previous run answer"
                                                }
                                            ],
                                            "turnItems": []
                                        }
                                    },
                                    {
                                        "kind": "synchronized"
                                    }
                                ]
                            }).to_string());
                        }
                        METHOD_ORCHESTRATION_DISPATCH => {
                            state.commands_seen.lock().unwrap().push(payload.clone());
                            let cmd_type = payload["type"].as_str().unwrap_or("");
                            let tid = payload["threadId"].as_str().unwrap_or("").to_string();
                            match cmd_type {
                                CMD_THREAD_CREATE => {
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 1 } }
                                    }).to_string());
                                }
                                CMD_CHECKPOINT_ROLLBACK => {
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 2 } }
                                    }).to_string());
                                }
                                CMD_MESSAGE_DISPATCH => {
                                    let dispatch_type = payload["dispatchMode"]["type"]
                                        .as_str()
                                        .unwrap_or("start_immediately");
                                    let user_msg_id = payload["messageId"]
                                        .as_str()
                                        .unwrap_or("msg-1")
                                        .to_string();
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 3 } }
                                    }).to_string());
                                    if dispatch_type == "steer_active" {
                                        if let Some(sub_id) = waiting_steer_sub.take().or_else(|| thread_subs.get(&tid).cloned()) {
                                            let steered_text = payload["text"].as_str().unwrap_or("");
                                            let _ = out_tx.send(json!({
                                                "_tag": "Chunk",
                                                "requestId": sub_id,
                                                "values": [
                                                    {
                                                        "kind": "text-delta",
                                                        "sequence": 10,
                                                        "target": "message",
                                                        "id": "asst-msg-1",
                                                        "offset": 13,
                                                        "chunk": format!(" + steered:{steered_text}")
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 11,
                                                        "event": {
                                                            "type": "provider-turn.updated",
                                                            "payload": {
                                                                "runId": "t3-run-1",
                                                                "turnTokenUsage": {
                                                                    "inputTokens": 120,
                                                                    "outputTokens": 45,
                                                                    "costUsd": 0.012
                                                                }
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 12,
                                                        "event": {
                                                            "type": "run.updated",
                                                            "payload": {
                                                                "id": "t3-run-1",
                                                                "status": "completed"
                                                            }
                                                        }
                                                    }
                                                ]
                                            }).to_string());
                                        }
                                    } else if let Some(sub_id) = thread_subs.get(&tid).cloned() {
                                        let script = state.turn_script.lock().unwrap().clone();
                                        match script {
                                            TurnScript::StreamAndWaitForSteer => {
                                                waiting_steer_sub = Some(sub_id.clone());
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-1",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 3,
                                                            "event": {
                                                                "type": "turn-item.updated",
                                                                "payload": {
                                                                    "id": "ti-reason-1",
                                                                    "runId": "t3-run-1",
                                                                    "type": "reasoning",
                                                                    "status": "running",
                                                                    "text": "Checking files..."
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 4,
                                                            "event": {
                                                                "type": "turn-item.updated",
                                                                "payload": {
                                                                    "id": "ti-cmd-1",
                                                                    "runId": "t3-run-1",
                                                                    "type": "command_execution",
                                                                    "status": "running",
                                                                    "command": "cargo test"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 5,
                                                            "event": {
                                                                "type": "turn-item.updated",
                                                                "payload": {
                                                                    "id": "ti-cmd-1",
                                                                    "runId": "t3-run-1",
                                                                    "type": "command_execution",
                                                                    "status": "completed",
                                                                    "output": "ok"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "text-delta",
                                                            "sequence": 6,
                                                            "target": "message",
                                                            "id": "asst-msg-1",
                                                            "offset": 0,
                                                            "chunk": "Working on it"
                                                        }
                                                    ]
                                                }).to_string());
                                            }
                                            TurnScript::HangUntilThreadStop => {
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-hang",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "text-delta",
                                                            "sequence": 3,
                                                            "target": "message",
                                                            "id": "asst-msg-hang",
                                                            "offset": 0,
                                                            "chunk": "Still busy..."
                                                        }
                                                    ]
                                                }).to_string());
                                            }
                                            TurnScript::SimpleReply => {
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-simple",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 3,
                                                            "event": {
                                                                "type": "message.updated",
                                                                "payload": {
                                                                    "id": "asst-msg-simple",
                                                                    "runId": "t3-run-simple",
                                                                    "role": "assistant",
                                                                    "text": "Rewound and fixed"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 4,
                                                            "event": {
                                                                "type": "provider-turn.updated",
                                                                "payload": {
                                                                    "runId": "t3-run-simple",
                                                                    "turnTokenUsage": {
                                                                        "inputTokens": 50,
                                                                        "outputTokens": 20,
                                                                        "costUsd": 0.005
                                                                    }
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 5,
                                                            "event": {
                                                                "type": "run.updated",
                                                                "payload": {
                                                                    "id": "t3-run-simple",
                                                                    "status": "completed"
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }).to_string());
                                            }
                                            TurnScript::DropWsMidTurn => {
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-drop",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "text-delta",
                                                            "sequence": 3,
                                                            "target": "message",
                                                            "id": "asst-msg-drop",
                                                            "offset": 0,
                                                            "chunk": "Partial before drop"
                                                        }
                                                    ]
                                                }).to_string());
                                                tokio::time::sleep(Duration::from_millis(30)).await;
                                                break;
                                            }
                                            TurnScript::ApprovalThenUserInput => {
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-rr",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 3,
                                                            "event": {
                                                                "type": "turn-item.updated",
                                                                "payload": {
                                                                    "id": "ti-req-cmd-1",
                                                                    "runId": "t3-run-rr",
                                                                    "type": "approval_request",
                                                                    "status": "waiting",
                                                                    "requestId": "req-cmd-1",
                                                                    "requestKind": "command",
                                                                    "command": "cargo test --locked",
                                                                    "cwd": "/srv/world"
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }).to_string());
                                            }
                                            TurnScript::ApprovalThenHangForAbort => {
                                                let _ = out_tx.send(json!({
                                                    "_tag": "Chunk",
                                                    "requestId": sub_id,
                                                    "values": [
                                                        {
                                                            "kind": "event",
                                                            "sequence": 2,
                                                            "event": {
                                                                "type": "run.created",
                                                                "payload": {
                                                                    "id": "t3-run-abort",
                                                                    "userMessageId": user_msg_id,
                                                                    "status": "running"
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "kind": "event",
                                                            "sequence": 3,
                                                            "event": {
                                                                "type": "turn-item.updated",
                                                                "payload": {
                                                                    "id": "ti-req-abort-1",
                                                                    "runId": "t3-run-abort",
                                                                    "type": "approval_request",
                                                                    "status": "waiting",
                                                                    "requestId": "req-abort-1",
                                                                    "requestKind": "file-change",
                                                                    "filePath": "src/main.rs",
                                                                    "summary": "Update main entrypoint"
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }).to_string());
                                            }
                                        }
                                    }
                                }
                                CMD_RUN_INTERRUPT => {
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 4 } }
                                    }).to_string());
                                }
                                CMD_THREAD_STOP => {
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 5 } }
                                    }).to_string());
                                    if let Some(sub_id) = thread_subs.get(&tid).cloned() {
                                        let _ = out_tx.send(json!({
                                            "_tag": "Chunk",
                                            "requestId": sub_id,
                                            "values": [
                                                {
                                                    "kind": "event",
                                                    "sequence": 6,
                                                    "event": {
                                                        "type": "run.updated",
                                                        "payload": {
                                                            "id": "t3-run-hang",
                                                            "status": "interrupted"
                                                        }
                                                    }
                                                },
                                                {
                                                    "kind": "event",
                                                    "sequence": 7,
                                                    "event": {
                                                        "type": "run.updated",
                                                        "payload": {
                                                            "id": "t3-run-abort",
                                                            "status": "interrupted"
                                                        }
                                                    }
                                                }
                                            ]
                                        }).to_string());
                                    }
                                }
                                CMD_RUNTIME_REQUEST_RESPOND => {
                                    let rreq_id = payload["requestId"].as_str().unwrap_or("").to_string();
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": { "sequence": 8 } }
                                    }).to_string());
                                    if let Some(sub_id) = thread_subs.get(&tid).cloned() {
                                        if rreq_id == "req-cmd-1" {
                                            let _ = out_tx.send(json!({
                                                "_tag": "Chunk",
                                                "requestId": sub_id,
                                                "values": [
                                                    {
                                                        "kind": "event",
                                                        "sequence": 9,
                                                        "event": {
                                                            "type": "runtime-request.updated",
                                                            "payload": {
                                                                "id": "req-cmd-1",
                                                                "runId": "t3-run-rr",
                                                                "status": "resolved"
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 10,
                                                        "event": {
                                                            "type": "turn-item.updated",
                                                            "payload": {
                                                                "id": "ti-req-ui-2",
                                                                "runId": "t3-run-rr",
                                                                "type": "user_input_request",
                                                                "status": "waiting",
                                                                "requestId": "req-ui-2",
                                                                "questions": [
                                                                    {
                                                                        "id": "q1",
                                                                        "prompt": "Which environment?",
                                                                        "options": ["staging", "prod"],
                                                                        "allowCustomAnswer": true
                                                                    }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                ]
                                            }).to_string());
                                        } else if rreq_id == "req-ui-2" {
                                            let _ = out_tx.send(json!({
                                                "_tag": "Chunk",
                                                "requestId": sub_id,
                                                "values": [
                                                    {
                                                        "kind": "event",
                                                        "sequence": 11,
                                                        "event": {
                                                            "type": "runtime-request.updated",
                                                            "payload": {
                                                                "id": "req-ui-2",
                                                                "runId": "t3-run-rr",
                                                                "status": "resolved"
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 12,
                                                        "event": {
                                                            "type": "message.updated",
                                                            "payload": {
                                                                "id": "asst-msg-rr",
                                                                "runId": "t3-run-rr",
                                                                "role": "assistant",
                                                                "text": "Approved and answered"
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 13,
                                                        "event": {
                                                            "type": "provider-turn.updated",
                                                            "payload": {
                                                                "runId": "t3-run-rr",
                                                                "turnTokenUsage": {
                                                                    "inputTokens": 80,
                                                                    "outputTokens": 30,
                                                                    "costUsd": 0.008
                                                                }
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "kind": "event",
                                                        "sequence": 14,
                                                        "event": {
                                                            "type": "run.updated",
                                                            "payload": {
                                                                "id": "t3-run-rr",
                                                                "status": "completed"
                                                            }
                                                        }
                                                    }
                                                ]
                                            }).to_string());
                                        }
                                    }
                                }
                                _ => {
                                    let _ = out_tx.send(json!({
                                        "_tag": "Exit",
                                        "requestId": req_id,
                                        "exit": { "_tag": "Success", "value": {} }
                                    }).to_string());
                                }
                            }
                        }
                        _ => {
                            let _ = out_tx.send(json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": {
                                    "_tag": "Failure",
                                    "cause": {
                                        "_tag": "Die",
                                        "defect": format!("Unknown RPC method: {method}")
                                    }
                                }
                            }).to_string());
                        }
                    }
                }
                Ok(cfg_update) = config_rx.recv() => {
                    if let Some(sub_id) = &config_sub_id {
                        let _ = out_tx.send(json!({
                            "_tag": "Chunk",
                            "requestId": sub_id,
                            "values": [cfg_update]
                        }).to_string());
                    }
                }
            }
        }
        writer.abort();
    }

    async fn spawn_mock_t3(state: Arc<MockT3State>) -> (String, JoinHandle<()>) {
        let app = Router::new()
            .route("/.well-known/t3/environment", get(mock_well_known))
            .route("/oauth/token", post(mock_oauth_token))
            .route("/api/auth/websocket-ticket/rpc", post(mock_ws_ticket))
            .route("/ws", get(mock_ws_upgrade))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    struct MockBridgeApi {
        devices: Mutex<Vec<T3BridgedDevice>>,
        heartbeats: Mutex<Vec<(Uuid, T3VirtualHeartbeat)>>,
        queued_jobs: Mutex<Vec<RunnerJob>>,
        pending_steers: Mutex<Vec<PendingSteer>>,
        stop_lease: AtomicBool,
        events: Mutex<Vec<RunnerEvent>>,
        live_frames: Mutex<Vec<LiveFrame>>,
        completions: Mutex<Vec<(Uuid, RunnerCompletion)>>,
        runtime_requests: Mutex<Vec<(Uuid, T3RuntimeRequestReport)>>,
        cleared_requests: Mutex<Vec<(Uuid, T3RuntimeRequestClear)>>,
    }

    impl MockBridgeApi {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                devices: Mutex::new(Vec::new()),
                heartbeats: Mutex::new(Vec::new()),
                queued_jobs: Mutex::new(Vec::new()),
                pending_steers: Mutex::new(Vec::new()),
                stop_lease: AtomicBool::new(false),
                events: Mutex::new(Vec::new()),
                live_frames: Mutex::new(Vec::new()),
                completions: Mutex::new(Vec::new()),
                runtime_requests: Mutex::new(Vec::new()),
                cleared_requests: Mutex::new(Vec::new()),
            })
        }
    }

    impl BridgeApi for MockBridgeApi {
        fn list_bridged_devices(&self) -> BoxFuture<'_, Result<Vec<T3BridgedDevice>>> {
            let devices = self.devices.lock().unwrap().clone();
            Box::pin(async move { Ok(devices) })
        }

        fn heartbeat_virtual_device(
            &self,
            device_id: Uuid,
            beat: T3VirtualHeartbeat,
        ) -> BoxFuture<'_, Result<RunnerView>> {
            let status = if beat.online { "online" } else { "offline" }.to_string();
            let caps = beat.capabilities.clone();
            self.heartbeats.lock().unwrap().push((device_id, beat));
            Box::pin(async move {
                Ok(RunnerView {
                    id: device_id,
                    name: "devbox".into(),
                    platform: "t3code".into(),
                    status,
                    last_seen_at: Some(chrono::Utc::now()),
                    owner_user_id: Uuid::new_v4(),
                    capabilities: caps,
                    created_at: chrono::Utc::now(),
                    shared: false,
                    screen_access: false,
                    app_control: false,
                    org_id: None,
                    bridge_runner_id: None,
                    remote_url: None,
                    remote_environment_id: Some("env-devbox-01".into()),
                })
            })
        }

        fn poll_virtual_device(
            &self,
            device_id: Uuid,
            _kinds: Vec<String>,
        ) -> BoxFuture<'_, Result<RunnerPolled>> {
            let mut jobs = self.queued_jobs.lock().unwrap();
            let pos = jobs.iter().position(|j| j.runner_id == device_id);
            let job = pos.map(|idx| jobs.remove(idx));
            Box::pin(async move {
                Ok(RunnerPolled {
                    status: "online".into(),
                    job,
                    ..RunnerPolled::default()
                })
            })
        }

        fn heartbeat_lease(
            &self,
            _lease_id: Uuid,
            _beat: Option<LeaseBeat>,
        ) -> BoxFuture<'_, Result<Option<LeaseSteers>>> {
            if self.stop_lease.load(Ordering::Acquire) {
                return Box::pin(async { Ok(None) });
            }
            let steers = std::mem::take(&mut *self.pending_steers.lock().unwrap());
            Box::pin(async move {
                Ok(Some(LeaseSteers {
                    steers,
                    ..LeaseSteers::default()
                }))
            })
        }

        fn send_events(
            &self,
            _lease_id: Uuid,
            events: Vec<RunnerEvent>,
        ) -> BoxFuture<'_, Result<bool>> {
            self.events.lock().unwrap().extend(events);
            Box::pin(async { Ok(true) })
        }

        fn send_live(
            &self,
            _lease_id: Uuid,
            frames: Vec<LiveFrame>,
        ) -> BoxFuture<'_, Result<bool>> {
            self.live_frames.lock().unwrap().extend(frames);
            Box::pin(async { Ok(true) })
        }

        fn complete(
            &self,
            lease_id: Uuid,
            completion: RunnerCompletion,
        ) -> BoxFuture<'_, Result<bool>> {
            self.completions.lock().unwrap().push((lease_id, completion));
            Box::pin(async { Ok(true) })
        }

        fn report_runtime_request(
            &self,
            lease_id: Uuid,
            report: T3RuntimeRequestReport,
        ) -> BoxFuture<'_, Result<bool>> {
            self.runtime_requests.lock().unwrap().push((lease_id, report));
            Box::pin(async { Ok(true) })
        }

        fn clear_runtime_requests(
            &self,
            lease_id: Uuid,
            clear: T3RuntimeRequestClear,
        ) -> BoxFuture<'_, Result<bool>> {
            self.cleared_requests.lock().unwrap().push((lease_id, clear));
            Box::pin(async { Ok(true) })
        }
    }

    fn sample_job(
        device_id: Uuid,
        cli_session_id: Option<&str>,
        resume: bool,
        rewind_to: Option<&str>,
        repo: Option<&str>,
    ) -> RunnerJob {
        let workspace = RunnerWorkspace {
            key: "world".into(),
            repo: repo.map(str::to_string),
            branch: repo.map(|_| "feat/t3-test".to_string()),
            base_branch: repo.map(|_| "main".to_string()),
            create: repo.is_some(),
            detached_review: false,
            folder_path: None,
            project_id: None,
        };
        RunnerJob {
            lease_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            runner_id: device_id,
            kind: "task".into(),
            cli: "claude".into(),
            model: "claude-sonnet-4-5".into(),
            prompt: "Run the checks".into(),
            system_prompt: Some("Be concise".into()),
            workspace,
            cli_session_id: cli_session_id.map(str::to_string),
            resume,
            fork: false,
            lean: false,
            max_turns: 10,
            timeout_secs: 60,
            effort: Some("medium".into()),
            fast: false,
            mcp_token: "mcp-tok".into(),
            previous_run_id: None,
            mcp_servers: Value::Null,
            skills: Vec::new(),
            environment: BTreeMap::new(),
            vertex_adc_path: None,
            vertex_adc_denied: None,
            vault_refs: BTreeMap::new(),
            provider_keys: BTreeMap::new(),
            images: Vec::new(),
            files: Vec::new(),
            publish: None,
            rewind_to: rewind_to.map(str::to_string),
            approval: None,
            private: false,
            live_sessions: None,
            world_tools: false,
            room_answer: false,
            omp_models: None,
            omp_secrets: Vec::new(),
            command_rules: None,
            approved_actions: Vec::new(),
            host_grants: Default::default(),
            agent_handle: None,
            owner_id: None,
            keys_version: None,
            metered: false,
            setup_scan: None,
            context_sent: Default::default(),
            fresh_instructions: None,
            task_id: None,
            pr_action: None,
            script_schedule: None,
            conditional_schedule: None,
            compact_first: false,
            tool_timing: false,
            prior_workspace: None,
            persistent_mode: false,
            persistent_deadline_at: None,
            persistent_deadline_total_secs: None,
            verify_command: None,
        }
    }

    async fn wait_until<F: Fn() -> bool>(timeout: Duration, check: F) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if check() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("condition not met within {timeout:?}");
    }

    #[tokio::test]
    async fn full_t3_bridge_lifecycle_pair_stream_steer_abort_rewind_repair_unpair() {
        assert_eq!(
            T3BridgeConfig::default().abort_escalation_delay,
            Duration::from_secs(5)
        );

        let mock_t3 = MockT3State::new("pair-code-1");
        let (base_url, server) = spawn_mock_t3(Arc::clone(&mock_t3)).await;
        let mock_api = MockBridgeApi::new();

        let secret_dir = std::env::temp_dir().join(format!("loka-t3-bridge-test-{}", Uuid::new_v4()));
        let secret_store = Arc::new(FileSecretStore::new(&secret_dir));

        let config = T3BridgeConfig {
            renewal_interval: Duration::from_secs(600),
            renewal_leeway: Duration::from_secs(60),
            heartbeat_interval: Duration::from_secs(60),
            poll_interval: Duration::from_millis(60),
            lease_heartbeat_interval: Duration::from_millis(40),
            abort_escalation_delay: Duration::from_millis(120),
            initial_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(200),
            device_sync_interval: Duration::from_secs(60),
            max_concurrent_runs_per_device: 2,
            client_label: "Loka Bridge Test".into(),
        };

        let manager = Arc::new(
            T3BridgeManager::new(
                Arc::clone(&mock_api) as Arc<dyn BridgeApi>,
                Arc::clone(&secret_store) as Arc<dyn SecretStore>,
                config,
            )
            .unwrap(),
        );

        let device_id = Uuid::new_v4();
        let paired = manager
            .handle_pair(T3PairRpcArgs {
                device_id,
                base_url: base_url.clone(),
                pairing_code: "pair-code-1".into(),
                name: Some("devbox".into()),
            })
            .await
            .expect("headless pair must succeed");
        assert_eq!(paired.environment_id, "env-devbox-01");
        assert_eq!(paired.capabilities["backends"]["claude"], json!(true));
        assert_eq!(paired.projects.len(), 1);
        let paired_json = serde_json::to_string(&paired).unwrap();
        assert!(!paired_json.contains("t3-access-token"));
        assert!(!paired_json.contains("pair-code-1"));
        assert!(secret_store.load(&device_id.to_string()).unwrap().is_some());
        manager.sync_devices().await.expect("early sync_devices must not fail");
        assert!(
            secret_store.load(&device_id.to_string()).unwrap().is_some(),
            "freshly paired device secret must survive a sync_devices tick before API registration"
        );

        wait_until(Duration::from_secs(5), || {
            mock_api
                .heartbeats
                .lock()
                .unwrap()
                .iter()
                .any(|(id, hb)| *id == device_id && hb.online)
        })
        .await;

        let steer_id = Uuid::new_v4();
        mock_api.pending_steers.lock().unwrap().push(PendingSteer {
            id: steer_id,
            text: "focus on tests".into(),
            interrupt: false,
        });
        let job1 = sample_job(device_id, None, false, None, Some("acme/castle"));
        let lease1 = job1.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job1);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| *id == lease1)
        })
        .await;

        let comp1 = mock_api
            .completions
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| *id == lease1)
            .unwrap()
            .1
            .clone();
        assert_eq!(comp1.exit_code, 0);
        assert!(comp1.output.contains("Working on it"));
        assert!(comp1.output.contains("steered:focus on tests"));
        assert_eq!(comp1.steered, vec![steer_id]);
        assert_eq!(comp1.usage.input_tokens, 120);
        assert_eq!(comp1.usage.output_tokens, 45);
        assert!((comp1.cost_usd - 0.012).abs() < 1e-6);
        let thread_id = comp1.session_id.clone().expect("thread_id persisted");
        {
            let wts = mock_t3.worktrees_created.lock().unwrap();
            assert_eq!(wts.len(), 1);
            assert_eq!(wts[0]["cwd"].as_str(), Some("/srv/world"));
            assert_eq!(wts[0]["refName"].as_str(), Some("main"));
            assert_eq!(wts[0]["newRefName"].as_str(), Some("feat/t3-test"));
            assert!(wts[0]["path"].is_null());
        }
        {
            let cmds = mock_t3.commands_seen.lock().unwrap();
            let tc = cmds
                .iter()
                .find(|c| c["type"].as_str() == Some(CMD_THREAD_CREATE))
                .expect("thread.create must be dispatched");
            assert_eq!(tc["createdBy"].as_str(), Some("user"));
            assert_eq!(tc["creationSource"].as_str(), Some("web"));
            assert_eq!(tc["projectId"].as_str(), Some("proj-world"));
            assert_eq!(tc["runtimeMode"].as_str(), Some("full-access"));
            assert_eq!(tc["interactionMode"].as_str(), Some("default"));
            assert_eq!(tc["modelSelection"]["instanceId"].as_str(), Some("claude-inst-1"));
            assert_eq!(tc["worktreePath"].as_str(), Some("/srv/world/.worktrees/quest-1"));
            let steer_cmd = cmds
                .iter()
                .find(|c| {
                    c["type"].as_str() == Some(CMD_MESSAGE_DISPATCH)
                        && c["dispatchMode"]["type"].as_str() == Some("steer_active")
                })
                .expect("steer message.dispatch must use dispatchMode.steer_active");
            assert_eq!(steer_cmd["dispatchMode"]["targetRunId"].as_str(), Some("t3-run-1"));
        }
        let _ = mock_t3.config_tx.send(json!({
            "version": 1,
            "type": "keybindingsUpdated",
            "payload": { "issues": [] }
        }));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(mock_api
            .live_frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f.kind == LiveKind::Thinking));
        assert!(mock_api
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "tool_use" && e.tool.as_deref() == Some("bash")));

        *mock_t3.turn_script.lock().unwrap() = TurnScript::HangUntilThreadStop;
        mock_api.stop_lease.store(true, Ordering::Release);
        let job2 = sample_job(device_id, Some(&thread_id), true, None, None);
        let lease2 = job2.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job2);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| *id == lease2)
        })
        .await;
        {
            let cmds = mock_t3.commands_seen.lock().unwrap();
            let intr_pos = cmds
                .iter()
                .position(|c| c["type"].as_str() == Some(CMD_RUN_INTERRUPT))
                .expect("run.interrupt must be sent first");
            let stop_pos = cmds
                .iter()
                .position(|c| c["type"].as_str() == Some(CMD_THREAD_STOP))
                .expect("thread.stop escalation must follow after abort_escalation_delay");
            assert!(intr_pos < stop_pos);
        }

        mock_api.stop_lease.store(false, Ordering::Release);
        *mock_t3.turn_script.lock().unwrap() = TurnScript::SimpleReply;
        let job3 = sample_job(device_id, Some(&thread_id), true, Some("2"), None);
        let lease3 = job3.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job3);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| *id == lease3)
        })
        .await;
        {
            let cmds = mock_t3.commands_seen.lock().unwrap();
            let rb = cmds
                .iter()
                .find(|c| c["type"].as_str() == Some(CMD_CHECKPOINT_ROLLBACK))
                .expect("checkpoint.rollback must be called on rewind");
            assert_eq!(rb["threadId"].as_str(), Some(thread_id.as_str()));
            assert_eq!(rb["scopeId"].as_str(), Some("scope-main"));
            assert_eq!(rb["checkpointId"].as_str(), Some("cp-2"));
            assert_eq!(rb["restoreFiles"].as_bool(), Some(true));
        }
        mock_t3.valid_codes.lock().unwrap().insert("pair-code-2".into());
        mock_t3.reject_renewals.store(false, Ordering::Release);
        let repaired = manager
            .handle_repair(T3RepairRpcArgs {
                device_id,
                base_url: base_url.clone(),
                pairing_code: "pair-code-2".into(),
            })
            .await
            .expect("re-pair preserving device ID must succeed");
        assert_eq!(repaired.environment_id, "env-devbox-01");
        assert!(secret_store.load(&device_id.to_string()).unwrap().is_some());

        manager
            .handle_unpair(T3UnpairRpcArgs { device_id })
            .await
            .expect("unpair must succeed");
        assert!(secret_store.load(&device_id.to_string()).unwrap().is_none());

        manager.shutdown().await;
        server.abort();
        let _ = std::fs::remove_dir_all(&secret_dir);
    }

    #[tokio::test]
    async fn background_token_renewal_and_30_day_expiry_needs_repair_flow() {
        let mock_t3 = MockT3State::new("pair-renew-1");
        let (base_url, server) = spawn_mock_t3(Arc::clone(&mock_t3)).await;
        let mock_api = MockBridgeApi::new();

        let secret_dir = std::env::temp_dir().join(format!("loka-t3-renew-test-{}", Uuid::new_v4()));
        let secret_store = Arc::new(FileSecretStore::new(&secret_dir));

        let config = T3BridgeConfig {
            renewal_interval: Duration::from_millis(80),
            renewal_leeway: Duration::from_secs(60),
            heartbeat_interval: Duration::from_secs(60),
            poll_interval: Duration::from_secs(60),
            lease_heartbeat_interval: Duration::from_secs(60),
            abort_escalation_delay: Duration::from_secs(5),
            initial_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(200),
            device_sync_interval: Duration::from_secs(60),
            max_concurrent_runs_per_device: 1,
            client_label: "Loka Bridge Renew Test".into(),
        };

        let manager = Arc::new(
            T3BridgeManager::new(
                Arc::clone(&mock_api) as Arc<dyn BridgeApi>,
                Arc::clone(&secret_store) as Arc<dyn SecretStore>,
                config,
            )
            .unwrap(),
        );

        let device_id = Uuid::new_v4();
        manager
            .handle_pair(T3PairRpcArgs {
                device_id,
                base_url: base_url.clone(),
                pairing_code: "pair-renew-1".into(),
                name: Some("devbox".into()),
            })
            .await
            .unwrap();
        let initial_token = secret_store
            .load(&device_id.to_string())
            .unwrap()
            .unwrap()
            .access_token;

        wait_until(Duration::from_secs(5), || {
            secret_store
                .load(&device_id.to_string())
                .ok()
                .flatten()
                .is_some_and(|s| s.access_token != initial_token)
        })
        .await;

        mock_t3.reject_renewals.store(true, Ordering::Release);
        wait_until(Duration::from_secs(5), || {
            mock_api.heartbeats.lock().unwrap().iter().any(|(id, hb)| {
                *id == device_id
                    && !hb.online
                    && matches!(hb.error_code.as_deref(), Some("auth_expired" | "auth_revoked"))
            })
        })
        .await;

        mock_t3.reject_renewals.store(false, Ordering::Release);
        mock_t3.valid_codes.lock().unwrap().insert("pair-renew-2".into());
        manager
            .handle_repair(T3RepairRpcArgs {
                device_id,
                base_url: base_url.clone(),
                pairing_code: "pair-renew-2".into(),
            })
            .await
            .unwrap();

        let hb_before = mock_api.heartbeats.lock().unwrap().len();
        wait_until(Duration::from_secs(5), || {
            mock_api.heartbeats.lock().unwrap()[hb_before..]
                .iter()
                .any(|(id, hb)| *id == device_id && hb.online)
        })
        .await;

        manager.shutdown().await;
        server.abort();
        let _ = std::fs::remove_dir_all(&secret_dir);
    }

    #[tokio::test]
    async fn worktree_creation_failure_and_mid_turn_ws_drop_semantics() {
        let mock_t3 = MockT3State::new("pair-wt-1");
        let (base_url, server) = spawn_mock_t3(Arc::clone(&mock_t3)).await;
        let mock_api = MockBridgeApi::new();

        let secret_dir = std::env::temp_dir().join(format!("loka-t3-wt-test-{}", Uuid::new_v4()));
        let secret_store = Arc::new(FileSecretStore::new(&secret_dir));

        let config = T3BridgeConfig {
            renewal_interval: Duration::from_secs(60),
            renewal_leeway: Duration::from_secs(60),
            heartbeat_interval: Duration::from_millis(60),
            poll_interval: Duration::from_millis(40),
            lease_heartbeat_interval: Duration::from_millis(50),
            abort_escalation_delay: Duration::from_millis(120),
            initial_backoff: Duration::from_millis(40),
            max_backoff: Duration::from_millis(120),
            device_sync_interval: Duration::from_secs(60),
            max_concurrent_runs_per_device: 1,
            client_label: "Loka Bridge Worktree Test".into(),
        };

        let manager = Arc::new(
            T3BridgeManager::new(
                Arc::clone(&mock_api) as Arc<dyn BridgeApi>,
                Arc::clone(&secret_store) as Arc<dyn SecretStore>,
                config,
            )
            .unwrap(),
        );

        let device_id = Uuid::new_v4();
        manager
            .handle_pair(T3PairRpcArgs {
                device_id,
                base_url,
                pairing_code: "pair-wt-1".into(),
                name: Some("devbox".into()),
            })
            .await
            .expect("pair must succeed");

        wait_until(Duration::from_secs(5), || {
            mock_api
                .heartbeats
                .lock()
                .unwrap()
                .iter()
                .any(|(id, hb)| *id == device_id && hb.online)
        })
        .await;

        *mock_t3.worktree_error.lock().unwrap() =
            Some("fatal: a branch named 'feat/t3-test' already exists".into());
        let job_wt_fail = sample_job(device_id, None, false, None, Some("acme/castle"));
        let lease_wt_fail = job_wt_fail.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job_wt_fail);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| *id == lease_wt_fail)
        })
        .await;
        {
            let completions = mock_api.completions.lock().unwrap();
            let (_, c) = completions
                .iter()
                .find(|(id, _)| *id == lease_wt_fail)
                .unwrap();
            assert_eq!(c.exit_code, 1);
            assert!(!c.retryable);
            assert!(c.session_id.is_none());
            let err = c.error.as_deref().unwrap_or("");
            assert!(err.contains("vcs.createWorktree"), "unexpected error: {err}");
            assert!(err.contains("already exists"), "unexpected error: {err}");
        }
        {
            let cmds = mock_t3.commands_seen.lock().unwrap();
            assert!(
                !cmds.iter().any(|c| c["type"].as_str() == Some(CMD_THREAD_CREATE)),
                "thread.create must never run in main checkout when vcs.createWorktree fails"
            );
        }

        *mock_t3.worktree_error.lock().unwrap() = None;
        *mock_t3.turn_script.lock().unwrap() = TurnScript::DropWsMidTurn;
        let job_drop = sample_job(device_id, None, false, None, Some("acme/castle"));
        let lease_drop = job_drop.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job_drop);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| *id == lease_drop)
        })
        .await;
        {
            let completions = mock_api.completions.lock().unwrap();
            let (_, c) = completions
                .iter()
                .find(|(id, _)| *id == lease_drop)
                .unwrap();
            assert_eq!(c.exit_code, 1);
            assert!(c.retryable, "mid-turn WS drop must be marked retryable");
            assert!(
                c.session_id.as_deref().is_some_and(|s| !s.is_empty()),
                "mid-turn WS drop must preserve remote thread id"
            );
            assert!(
                c.output.contains("Partial before drop"),
                "partial output before WS drop should be preserved: {}",
                c.output
            );
        }

        manager.shutdown().await;
        server.abort();
        let _ = std::fs::remove_dir_all(&secret_dir);
    }

    #[tokio::test]
    async fn runtime_request_approval_and_user_input_round_trip_and_abort_clears_stale_requests() {
        let mock_t3 = MockT3State::new("pair-rr-1");
        *mock_t3.turn_script.lock().unwrap() = TurnScript::ApprovalThenUserInput;
        let (base_url, server) = spawn_mock_t3(Arc::clone(&mock_t3)).await;
        let mock_api = MockBridgeApi::new();
        let secret_dir = std::env::temp_dir().join(format!("loka-t3-rr-{}", Uuid::new_v4()));
        let secret_store = Arc::new(FileSecretStore::new(&secret_dir));
        let manager = Arc::new(
            T3BridgeManager::new(
                Arc::clone(&mock_api) as Arc<dyn BridgeApi>,
                secret_store,
                T3BridgeConfig {
                    poll_interval: Duration::from_millis(50),
                    heartbeat_interval: Duration::from_millis(120),
                    lease_heartbeat_interval: Duration::from_millis(50),
                    abort_escalation_delay: Duration::from_millis(150),
                    ..T3BridgeConfig::default()
                },
            )
            .unwrap(),
        );
        let device_id = Uuid::new_v4();
        manager
            .handle_pair(T3PairRpcArgs {
                device_id,
                name: Some("devbox".into()),
                base_url: base_url.clone(),
                pairing_code: "pair-rr-1".into(),
            })
            .await
            .unwrap();
        mock_api.devices.lock().unwrap().push(T3BridgedDevice {
            id: device_id,
            name: "devbox".into(),
            status: "online".into(),
            remote_url: Some(base_url.clone()),
            remote_environment_id: Some("env-devbox-01".into()),
        });
        manager.sync_devices().await.unwrap();
        wait_until(Duration::from_secs(3), || {
            mock_api
                .heartbeats
                .lock()
                .unwrap()
                .iter()
                .any(|(id, b)| *id == device_id && b.online)
        })
        .await;

        let job1 = sample_job(device_id, None, false, None, Some("acme/castle"));
        let lease1 = job1.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job1);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .runtime_requests
                .lock()
                .unwrap()
                .iter()
                .any(|(l, r)| *l == lease1 && r.request_id == "req-cmd-1")
        })
        .await;
        let cmd_req = mock_api
            .runtime_requests
            .lock()
            .unwrap()
            .iter()
            .find(|(l, r)| *l == lease1 && r.request_id == "req-cmd-1")
            .unwrap()
            .1
            .clone();
        assert_eq!(cmd_req.kind, "command_execution");
        assert_eq!(cmd_req.command.as_deref(), Some("cargo test --locked"));

        let res1 = manager
            .handle_runtime_request_respond(T3RuntimeRequestRespondRpcArgs {
                device_id,
                request_id: "req-cmd-1".into(),
                thread_id: cmd_req.thread_id.clone(),
                run_id: None,
                kind: "command_execution".into(),
                decision: Some("accept".into()),
                response: None,
                answers: None,
            })
            .await
            .unwrap();
        assert!(res1.ok);
        assert!(!res1.already_resolved);

        let dup = manager
            .handle_runtime_request_respond(T3RuntimeRequestRespondRpcArgs {
                device_id,
                request_id: "req-cmd-1".into(),
                thread_id: cmd_req.thread_id.clone(),
                run_id: None,
                kind: "command_execution".into(),
                decision: Some("accept".into()),
                response: None,
                answers: None,
            })
            .await
            .unwrap();
        assert!(dup.ok);
        assert!(dup.already_resolved);

        wait_until(Duration::from_secs(5), || {
            mock_api
                .runtime_requests
                .lock()
                .unwrap()
                .iter()
                .any(|(l, r)| *l == lease1 && r.request_id == "req-ui-2")
        })
        .await;
        let ui_req = mock_api
            .runtime_requests
            .lock()
            .unwrap()
            .iter()
            .find(|(l, r)| *l == lease1 && r.request_id == "req-ui-2")
            .unwrap()
            .1
            .clone();
        assert_eq!(ui_req.kind, "user_input");
        assert_eq!(ui_req.questions.len(), 1);

        let res2 = manager
            .handle_runtime_request_respond(T3RuntimeRequestRespondRpcArgs {
                device_id,
                request_id: "req-ui-2".into(),
                thread_id: ui_req.thread_id.clone(),
                run_id: None,
                kind: "user_input".into(),
                decision: None,
                response: Some("staging".into()),
                answers: Some(json!({ "q1": "staging" })),
            })
            .await
            .unwrap();
        assert!(res2.ok);

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(l, _)| *l == lease1)
        })
        .await;
        {
            let completions = mock_api.completions.lock().unwrap();
            let (_, c) = completions.iter().find(|(l, _)| *l == lease1).unwrap();
            assert_eq!(c.exit_code, 0);
            assert!(c.output.contains("Approved and answered"), "output={}", c.output);
        }

        *mock_t3.turn_script.lock().unwrap() = TurnScript::ApprovalThenHangForAbort;
        let job2 = sample_job(device_id, None, false, None, Some("acme/castle"));
        let lease2 = job2.lease_id;
        mock_api.queued_jobs.lock().unwrap().push(job2);
        manager.wake_all().await;

        wait_until(Duration::from_secs(5), || {
            mock_api
                .runtime_requests
                .lock()
                .unwrap()
                .iter()
                .any(|(l, r)| *l == lease2 && r.request_id == "req-abort-1")
        })
        .await;
        mock_api.stop_lease.store(true, Ordering::Release);

        wait_until(Duration::from_secs(5), || {
            mock_api
                .completions
                .lock()
                .unwrap()
                .iter()
                .any(|(l, _)| *l == lease2)
        })
        .await;
        {
            let cleared = mock_api.cleared_requests.lock().unwrap();
            assert!(
                cleared.iter().any(|(l, c)| *l == lease2 && c.request_ids.iter().any(|id| id == "req-abort-1")),
                "abort must clear stale runtime requests: {cleared:?}"
            );
        }

        let offline_err = manager
            .handle_runtime_request_respond(T3RuntimeRequestRespondRpcArgs {
                device_id: Uuid::new_v4(),
                request_id: "req-missing".into(),
                thread_id: "t-1".into(),
                run_id: None,
                kind: "command_execution".into(),
                decision: Some("accept".into()),
                response: None,
                answers: None,
            })
            .await
            .unwrap_err();
        assert!(
            offline_err.to_string().contains("offline"),
            "expected clear offline error, got: {offline_err}"
        );

        manager.shutdown().await;
        server.abort();
        let _ = std::fs::remove_dir_all(&secret_dir);
    }

    #[tokio::test]
    async fn remote_projects_list_entries_and_thread_turn_diff_round_trips() {
        let mock_t3 = MockT3State::new("pair-fs-1");
        let (base_url, server) = spawn_mock_t3(Arc::clone(&mock_t3)).await;
        let mock_api = MockBridgeApi::new();
        let secret_dir = std::env::temp_dir().join(format!("loka-t3-fs-{}", Uuid::new_v4()));
        let secret_store = Arc::new(FileSecretStore::new(&secret_dir));
        let manager = Arc::new(
            T3BridgeManager::new(
                Arc::clone(&mock_api) as Arc<dyn BridgeApi>,
                secret_store,
                T3BridgeConfig {
                    poll_interval: Duration::from_millis(50),
                    heartbeat_interval: Duration::from_millis(120),
                    ..T3BridgeConfig::default()
                },
            )
            .unwrap(),
        );
        let device_id = Uuid::new_v4();
        manager
            .handle_pair(T3PairRpcArgs {
                device_id,
                name: Some("devbox".into()),
                base_url: base_url.clone(),
                pairing_code: "pair-fs-1".into(),
            })
            .await
            .unwrap();
        mock_api.devices.lock().unwrap().push(T3BridgedDevice {
            id: device_id,
            name: "devbox".into(),
            status: "online".into(),
            remote_url: Some(base_url.clone()),
            remote_environment_id: Some("env-devbox-01".into()),
        });
        manager.sync_devices().await.unwrap();
        wait_until(Duration::from_secs(3), || {
            mock_api
                .heartbeats
                .lock()
                .unwrap()
                .iter()
                .any(|(id, b)| *id == device_id && b.online)
        })
        .await;

        let projects = manager
            .handle_projects_list(T3ProjectsListRpcArgs { device_id })
            .await
            .unwrap();
        assert_eq!(projects.projects.len(), 1);
        assert_eq!(projects.projects[0].id, "proj-world");
        assert_eq!(projects.projects[0].cwd.as_deref(), Some("/srv/world"));
        let root_entries = manager
            .handle_projects_list_entries(T3ProjectsListEntriesRpcArgs {
                device_id,
                project_id: Some("proj-world".into()),
                cwd: None,
                path: None,
            })
            .await
            .unwrap();
        assert_eq!(root_entries.entries.len(), 3);
        assert_eq!(root_entries.entries[0].kind, "dir");
        assert_eq!(root_entries.entries[0].name, "src");

        let sub_entries = manager
            .handle_projects_list_entries(T3ProjectsListEntriesRpcArgs {
                device_id,
                project_id: Some("proj-world".into()),
                cwd: None,
                path: Some("src".into()),
            })
            .await
            .unwrap();
        assert_eq!(sub_entries.entries.len(), 2);
        assert_eq!(sub_entries.entries[0].path, "src/world");

        let traversal_err = manager
            .handle_projects_list_entries(T3ProjectsListEntriesRpcArgs {
                device_id,
                project_id: Some("proj-world".into()),
                cwd: None,
                path: Some("../etc".into()),
            })
            .await
            .unwrap_err();
        assert!(traversal_err.to_string().contains("Invalid directory path"));

        let full_diff = manager
            .handle_thread_diff(T3ThreadDiffRpcArgs {
                device_id,
                thread_id: "thread-1".into(),
                turn_id: None,
                from_turn_count: None,
                to_turn_count: None,
            })
            .await
            .unwrap();
        assert!(full_diff.diff.contains("diff --git a/src/lib.rs b/src/lib.rs"));
        assert_eq!(full_diff.files.len(), 1);
        assert_eq!(full_diff.files[0].path, "src/lib.rs");
        assert_eq!(full_diff.files[0].additions, 1);

        let turn_diff = manager
            .handle_thread_diff(T3ThreadDiffRpcArgs {
                device_id,
                thread_id: "thread-1".into(),
                turn_id: Some("turn-2".into()),
                from_turn_count: None,
                to_turn_count: None,
            })
            .await
            .unwrap();
        assert!(turn_diff.diff.contains("diff --git a/src/turn.rs b/src/turn.rs"));
        assert_eq!(turn_diff.turn_id.as_deref(), Some("turn-2"));
        assert_eq!(turn_diff.files[0].status, "added");

        manager.shutdown().await;
        server.abort();
        let _ = std::fs::remove_dir_all(&secret_dir);
    }

    #[test]
    fn text_delta_offsets_track_utf16_code_units_across_multibyte_and_emoji() {
        let mut decoder = T3ThreadStreamDecoder::new("msg-u1".into(), Some("run-u1".into()));
        let mut streamed = String::new();

        let chunks = [
            (0usize, "Café "),
            (5, "🚀"),
            (7, " 日本語"),
            (11, " ok"),
        ];
        for (offset, chunk) in chunks {
            let ev = decoder.decode(&json!({
                "kind": "text-delta",
                "target": "message",
                "id": "asst-u1",
                "offset": offset,
                "chunk": chunk,
            }));
            streamed.push_str(ev.text_delta.as_deref().unwrap_or(""));
        }
        assert_eq!(streamed, "Café 🚀 日本語 ok");

        let dup = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "asst-u1",
            "offset": 5,
            "chunk": "🚀 日本語",
        }));
        assert_eq!(dup.text_delta, None);

        let overlap = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "asst-u1",
            "offset": 11,
            "chunk": " ok!",
        }));
        assert_eq!(overlap.text_delta.as_deref(), Some("!"));
        streamed.push_str(overlap.text_delta.as_deref().unwrap_or(""));
        assert_eq!(streamed, "Café 🚀 日本語 ok!");

        let mid_surrogate = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "asst-u2",
            "offset": 0,
            "chunk": "a🚀",
        }));
        assert_eq!(mid_surrogate.text_delta.as_deref(), Some("a🚀"));
        let boundary = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "asst-u2",
            "offset": 2,
            "chunk": "🚀b",
        }));
        assert_eq!(boundary.text_delta.as_deref(), Some("b"));

        let final_msg = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "asst-u1",
                    "runId": "run-u1",
                    "role": "assistant",
                    "text": "Café 🚀 日本語 ok!"
                }
            }
        }));
        assert_eq!(final_msg.text_delta, None);
    }

    #[test]
    fn commentary_before_tool_and_final_answer_stays_out_of_message_text() {
        let mut decoder = T3ThreadStreamDecoder::new("msg-user-1".into(), None);
        let mut coalescer = LiveCoalescer::new("turn", Redactor::new::<&str>([]));
        let mut all_frames: Vec<LiveFrame> = Vec::new();

        let _ = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "run.created",
                "payload": {
                    "id": "t3-run-real",
                    "userMessageId": "msg-user-1",
                    "status": "running"
                }
            }
        }));

        let r1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-reason-1",
                    "runId": "t3-run-real",
                    "type": "reasoning",
                    "text": "Checking 🔍 "
                }
            }
        }));
        assert_eq!(r1.thinking_delta.as_deref(), Some("Checking 🔍 "));
        assert_eq!(r1.text_delta, None);
        assert_eq!(r1.submessage_delta, None);
        all_frames.extend(coalescer.push_thinking(r1.thinking_delta.as_deref().unwrap(), false, 10));

        let r2 = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "turn-item",
            "id": "ti-reason-1",
            "offset": 12,
            "chunk": "who is visible in T3 Code."
        }));
        assert_eq!(r2.thinking_delta.as_deref(), Some("who is visible in T3 Code."));
        assert_eq!(r2.text_delta, None);
        all_frames.extend(coalescer.push_thinking(r2.thinking_delta.as_deref().unwrap(), false, 20));

        let c1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-commentary-1",
                    "runId": "t3-run-real",
                    "type": "assistant_message",
                    "phase": "commentary",
                    "messageId": "asst-commentary-1",
                    "text": "I'll check which people or agents "
                }
            }
        }));
        assert_eq!(c1.text_delta, None);
        assert_eq!(c1.thinking_delta, None);
        assert_eq!(c1.submessage_delta.as_deref(), Some("I'll check which people or agents "));
        all_frames.extend(coalescer.push_submessage(c1.submessage_delta.as_deref().unwrap(), false, 30));

        let c2 = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "turn-item",
            "id": "ti-commentary-1",
            "offset": 34,
            "chunk": "I can see in T3 Code."
        }));
        assert_eq!(c2.text_delta, None);
        assert_eq!(c2.submessage_delta.as_deref(), Some("I can see in T3 Code."));
        all_frames.extend(coalescer.push_submessage(c2.submessage_delta.as_deref().unwrap(), false, 40));

        let c3 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "asst-commentary-1",
                    "runId": "t3-run-real",
                    "role": "assistant",
                    "text": "I'll check which people or agents I can see in T3 Code."
                }
            }
        }));
        assert_eq!(c3.text_delta, None);
        assert_eq!(c3.submessage_delta, None);

        let tool_start = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-tool-1",
                    "runId": "t3-run-real",
                    "type": "dynamic_tool",
                    "toolName": "list_agents",
                    "status": "running"
                }
            }
        }));
        assert!(tool_start.tool_event.is_some());
        all_frames.extend(coalescer.on_tool(50));

        let tool_done = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-tool-1",
                    "runId": "t3-run-real",
                    "type": "dynamic_tool",
                    "toolName": "list_agents",
                    "status": "completed"
                }
            }
        }));
        assert!(tool_done.tool_event.is_some());
        all_frames.extend(coalescer.on_tool(60));

        let f1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-final-1",
                    "runId": "t3-run-real",
                    "type": "assistant_message",
                    "phase": "final_answer",
                    "messageId": "asst-final-1",
                    "text": "Yes! I can see Offset (Lead) and Offset (Sam), "
                }
            }
        }));
        assert_eq!(f1.text_delta.as_deref(), Some("Yes! I can see Offset (Lead) and Offset (Sam), "));
        assert_eq!(f1.thinking_delta, None);
        assert_eq!(f1.submessage_delta, None);
        all_frames.extend(coalescer.push_text(f1.text_delta.as_deref().unwrap(), false, 70));

        let f2 = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "asst-final-1",
            "mirrorItemId": "ti-final-1",
            "offset": 47,
            "chunk": "along with two of Sam's worker threads."
        }));
        assert_eq!(f2.text_delta.as_deref(), Some("along with two of Sam's worker threads."));
        all_frames.extend(coalescer.push_text(f2.text_delta.as_deref().unwrap(), false, 80));

        let f3 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "asst-final-1",
                    "runId": "t3-run-real",
                    "role": "assistant",
                    "text": "Yes! I can see Offset (Lead) and Offset (Sam), along with two of Sam's worker threads."
                }
            }
        }));
        assert_eq!(f3.text_delta, None);
        all_frames.extend(coalescer.finish(90));

        assert_eq!(
            decoder.final_output(),
            "Yes! I can see Offset (Lead) and Offset (Sam), along with two of Sam's worker threads."
        );
        assert!(!decoder.final_output().contains("I'll check"));
        assert!(!decoder.final_output().contains("Checking"));

        let live_text: String = all_frames
            .iter()
            .filter(|f| f.kind == LiveKind::Text)
            .map(|f| f.delta.as_str())
            .collect();
        assert_eq!(
            live_text,
            "Yes! I can see Offset (Lead) and Offset (Sam), along with two of Sam's worker threads."
        );
        let live_thinking: String = all_frames
            .iter()
            .filter(|f| f.kind == LiveKind::Thinking)
            .map(|f| f.delta.as_str())
            .collect();
        assert_eq!(live_thinking, "Checking 🔍 who is visible in T3 Code.");
    }

    #[test]
    fn message_updated_before_commentary_turn_item_demotes_text_cleanly() {
        let mut decoder = T3ThreadStreamDecoder::new("msg-u".into(), Some("run-1".into()));
        let mut coalescer = LiveCoalescer::new("turn", Redactor::new::<&str>([]));
        let mut all_frames: Vec<LiveFrame> = Vec::new();

        let m1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "asst-c1",
                    "runId": "run-1",
                    "role": "assistant",
                    "text": "I'll check which people or agents I can see in T3 Code."
                }
            }
        }));
        assert_eq!(
            m1.text_delta.as_deref(),
            Some("I'll check which people or agents I can see in T3 Code.")
        );
        all_frames.extend(coalescer.push_text(m1.text_delta.as_deref().unwrap(), false, 10));

        let ti1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-c1",
                    "runId": "run-1",
                    "type": "assistant_message",
                    "phase": "commentary",
                    "messageId": "asst-c1",
                    "text": "I'll check which people or agents I can see in T3 Code."
                }
            }
        }));
        assert!(ti1.demote_text);
        assert_eq!(ti1.text_delta, None);
        all_frames.extend(coalescer.demote_text_to_submessage(12));
        all_frames.extend(coalescer.on_tool(20));

        let f1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "asst-f1",
                    "runId": "run-1",
                    "role": "assistant",
                    "text": "Yes! I can see two agents."
                }
            }
        }));
        all_frames.extend(coalescer.push_text(f1.text_delta.as_deref().unwrap(), false, 30));
        all_frames.extend(coalescer.finish(40));

        assert_eq!(decoder.final_output(), "Yes! I can see two agents.");
        assert!(
            all_frames
                .iter()
                .filter(|f| f.kind == LiveKind::Text)
                .all(|f| !f.delta.contains("I'll check")),
            "commentary must never appear as LiveKind::Text: {all_frames:?}"
        );
    }

    #[test]
    fn unphased_pre_tool_narration_excluded_and_multi_part_answers_separated() {
        let mut decoder = T3ThreadStreamDecoder::new("msg-u".into(), Some("run-2".into()));

        let _ = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "m-pre",
                    "runId": "run-2",
                    "role": "assistant",
                    "text": "Let me inspect the repository."
                }
            }
        }));
        let _ = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "turn-item.updated",
                "payload": {
                    "id": "ti-cmd",
                    "runId": "run-2",
                    "type": "command_execution",
                    "status": "completed",
                    "command": "git status"
                }
            }
        }));
        let p1 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "m-ans-1",
                    "runId": "run-2",
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "text": "Verify clean tree." },
                        { "type": "text", "text": "First finding." }
                    ]
                }
            }
        }));
        assert_eq!(p1.thinking_delta.as_deref(), Some("Verify clean tree."));
        assert_eq!(p1.text_delta.as_deref(), Some("First finding."));
        assert!(!p1.new_text_message);

        let p2 = decoder.decode(&json!({
            "kind": "event",
            "event": {
                "type": "message.updated",
                "payload": {
                    "id": "m-ans-2",
                    "runId": "run-2",
                    "role": "assistant",
                    "text": "Second finding."
                }
            }
        }));
        assert!(p2.new_text_message);
        assert_eq!(p2.text_delta.as_deref(), Some("Second finding."));

        assert_eq!(decoder.final_output(), "First finding.\n\nSecond finding.");
    }

    #[test]
    fn snapshot_visible_turn_items_catchup_separates_thinking_commentary_and_final() {
        let mut decoder = T3ThreadStreamDecoder::new("msg-active".into(), None);
        let _ = decoder.decode(&json!({
            "kind": "snapshot",
            "turnItemsOmitLocalVisible": true,
            "projection": {
                "runs": [
                    { "id": "run-old", "userMessageId": "msg-old", "status": "completed" },
                    { "id": "run-active", "userMessageId": "msg-active", "status": "running" }
                ],
                "messages": [
                    { "id": "old-asst", "runId": "run-old", "role": "assistant", "text": "Stale reply" },
                    { "id": "user-m", "runId": "run-active", "role": "user", "text": "Who is in T3?" },
                    { "id": "c-msg", "runId": "run-active", "role": "assistant", "text": "Checking agents." },
                    { "id": "f-msg", "runId": "run-active", "role": "assistant", "text": "Found 🚀 " }
                ],
                "visibleTurnItems": [
                    {
                        "visibility": "local",
                        "item": {
                            "id": "ti-r",
                            "runId": "run-active",
                            "type": "reasoning",
                            "text": "Thinking 日本語 "
                        }
                    },
                    {
                        "visibility": "local",
                        "item": {
                            "id": "ti-c",
                            "runId": "run-active",
                            "type": "assistant_message",
                            "phase": "commentary",
                            "messageId": "c-msg",
                            "textOmitted": true
                        }
                    },
                    {
                        "visibility": "local",
                        "item": {
                            "id": "ti-t",
                            "runId": "run-active",
                            "type": "dynamic_tool",
                            "status": "completed"
                        }
                    },
                    {
                        "visibility": "local",
                        "item": {
                            "id": "ti-f",
                            "runId": "run-active",
                            "type": "assistant_message",
                            "phase": "final_answer",
                            "messageId": "f-msg",
                            "textOmitted": true
                        }
                    }
                ],
                "turnItems": []
            }
        }));

        let r_delta = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "turn-item",
            "id": "ti-r",
            "offset": 13,
            "chunk": "done."
        }));
        assert_eq!(r_delta.thinking_delta.as_deref(), Some("done."));
        assert_eq!(r_delta.text_delta, None);

        let c_dup = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "turn-item",
            "id": "ti-c",
            "offset": 0,
            "chunk": "Checking agents."
        }));
        assert_eq!(c_dup.text_delta, None);
        assert_eq!(c_dup.submessage_delta, None);

        let f_delta = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "f-msg",
            "mirrorItemId": "ti-f",
            "offset": 9,
            "chunk": "two agents."
        }));
        assert_eq!(f_delta.text_delta.as_deref(), Some("two agents."));
        assert_eq!(f_delta.thinking_delta, None);

        let stale_delta = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "old-asst",
            "offset": 0,
            "chunk": "Stale reply"
        }));
        assert_eq!(stale_delta.text_delta, None);

        let user_delta = decoder.decode(&json!({
            "kind": "text-delta",
            "target": "message",
            "id": "user-m",
            "offset": 0,
            "chunk": "Who is in T3?"
        }));
        assert_eq!(user_delta.text_delta, None);

        assert_eq!(decoder.final_output(), "Found 🚀 two agents.");
    }
}
