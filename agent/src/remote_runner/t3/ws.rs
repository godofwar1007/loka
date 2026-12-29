use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use super::T3Error;

pub const METHOD_SERVER_GET_CONFIG: &str = "server.getConfig";
pub const METHOD_SERVER_SUBSCRIBE_CONFIG: &str = "subscribeServerConfig";
pub const METHOD_PROJECTS_ENSURE_SCRATCH: &str = "projects.ensureScratch";
pub const METHOD_PROJECTS_LIST_ENTRIES: &str = "projects.listEntries";
pub const METHOD_PROJECTS_SEARCH_ENTRIES: &str = "projects.searchEntries";
pub const METHOD_VCS_CREATE_WORKTREE: &str = "vcs.createWorktree";
pub const METHOD_ORCHESTRATION_DISPATCH: &str = "orchestration.dispatchCommand";
pub const METHOD_ORCHESTRATION_GET_THREAD_PROJECTION: &str = "orchestration.getThreadProjection";
pub const METHOD_ORCHESTRATION_SUBSCRIBE_THREAD: &str = "orchestration.subscribeThread";
pub const METHOD_ORCHESTRATION_SUBSCRIBE_SHELL: &str = "orchestration.subscribeShell";
pub const METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF: &str = "orchestration.getFullThreadDiff";
pub const METHOD_ORCHESTRATION_GET_TURN_DIFF: &str = "orchestration.getTurnDiff";
pub const CMD_THREAD_CREATE: &str = "thread.create";
pub const CMD_MESSAGE_DISPATCH: &str = "message.dispatch";
pub const CMD_RUN_INTERRUPT: &str = "run.interrupt";
pub const CMD_THREAD_STOP: &str = "thread.stop";
pub const CMD_CHECKPOINT_ROLLBACK: &str = "checkpoint.rollback";
pub const CMD_RUNTIME_REQUEST_RESPOND: &str = "runtime-request.respond";

const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(30);

enum PendingEntry {
    Unary(oneshot::Sender<Result<Value, T3Error>>),
    Stream(mpsc::UnboundedSender<Result<Value, T3Error>>),
}

struct SharedState {
    pending: Mutex<HashMap<String, PendingEntry>>,
    closed: AtomicBool,
}

impl SharedState {
    fn new() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }
    }

    async fn fail_all(&self, reason: &str) {
        self.closed.store(true, Ordering::SeqCst);
        let mut map = self.pending.lock().await;
        for (_, entry) in map.drain() {
            match entry {
                PendingEntry::Unary(tx) => {
                    let _ = tx.send(Err(T3Error::StreamClosed(reason.to_string())));
                }
                PendingEntry::Stream(tx) => {
                    let _ = tx.send(Err(T3Error::StreamClosed(reason.to_string())));
                }
            }
        }
    }
}

pub struct T3Subscription {
    request_id: String,
    rx: mpsc::UnboundedReceiver<Result<Value, T3Error>>,
    outbound: mpsc::UnboundedSender<Message>,
    shared: Arc<SharedState>,
    interrupted: bool,
}

impl T3Subscription {
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub async fn recv(&mut self) -> Option<Result<Value, T3Error>> {
        self.rx.recv().await
    }

    pub async fn interrupt(mut self) -> Result<(), T3Error> {
        self.interrupted = true;
        self.shared.pending.lock().await.remove(&self.request_id);
        let frame = encode_interrupt_frame(&self.request_id);
        self.outbound
            .send(Message::Text(frame.into()))
            .map_err(|_| T3Error::StreamClosed("websocket writer closed".into()))
    }
}

impl Drop for T3Subscription {
    fn drop(&mut self) {
        if !self.interrupted && !self.shared.closed.load(Ordering::SeqCst) {
            let frame = encode_interrupt_frame(&self.request_id);
            let _ = self.outbound.send(Message::Text(frame.into()));
            let shared = self.shared.clone();
            let id = self.request_id.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    shared.pending.lock().await.remove(&id);
                });
            }
        }
    }
}

pub struct T3WsClient {
    next_id: AtomicU64,
    outbound: mpsc::UnboundedSender<Message>,
    shared: Arc<SharedState>,
    call_timeout: Duration,
    io_task: Mutex<Option<JoinHandle<()>>>,
}

impl T3WsClient {
    pub async fn connect(ws_url: &str) -> Result<Self, T3Error> {
        Self::connect_with_timeout(ws_url, DEFAULT_CALL_TIMEOUT).await
    }

    pub async fn connect_with_timeout(
        ws_url: &str,
        call_timeout: Duration,
    ) -> Result<Self, T3Error> {
        if !(ws_url.starts_with("wss://") || ws_url.starts_with("ws://")) {
            return Err(T3Error::InvalidUrl(format!(
                "ws_url must start with ws:// or wss://: {ws_url}"
            )));
        }
        let (ws_stream, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| map_ws_connect_error(&e))?;
        let (mut sink, mut stream) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let shared = Arc::new(SharedState::new());
        let shared_io = shared.clone();
        let out_tx_reader = out_tx.clone();

        let io_task = tokio::spawn(async move {
            let writer = tokio::spawn(async move {
                while let Some(msg) = out_rx.recv().await {
                    let is_close = matches!(msg, Message::Close(_));
                    if sink.send(msg).await.is_err() {
                        break;
                    }
                    if is_close {
                        break;
                    }
                }
            });

            let close_reason = loop {
                match stream.next().await {
                    Some(Ok(Message::Text(text))) => {
                        if let Err(err) =
                            handle_server_text(&text, &shared_io, &out_tx_reader).await
                        {
                            break err;
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            if let Err(err) =
                                handle_server_text(text, &shared_io, &out_tx_reader).await
                            {
                                break err;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = out_tx_reader.send(Message::Pong(payload));
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        let msg = frame
                            .map(|f| format!("code={} reason={}", f.code, f.reason))
                            .unwrap_or_else(|| "remote closed websocket".into());
                        break msg;
                    }
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(err)) => {
                        break format!("websocket read error: {err}");
                    }
                    None => {
                        break "websocket stream ended".into();
                    }
                }
            };

            writer.abort();
            shared_io.fail_all(&close_reason).await;
        });

        Ok(Self {
            next_id: AtomicU64::new(1),
            outbound: out_tx,
            shared,
            call_timeout,
            io_task: Mutex::new(Some(io_task)),
        })
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub async fn ping(&self) -> Result<(), T3Error> {
        self.send_text(encode_ping_frame())
    }

    pub async fn close(&self) -> Result<(), T3Error> {
        let _ = self.outbound.send(Message::Close(None));
        self.shared.fail_all("client closed websocket").await;
        if let Some(handle) = self.io_task.lock().await.take() {
            handle.abort();
        }
        Ok(())
    }

    pub async fn call(&self, tag: &str, payload: Value) -> Result<Value, T3Error> {
        if self.is_closed() {
            return Err(T3Error::StreamClosed("websocket already closed".into()));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let (tx, rx) = oneshot::channel();
        self.shared
            .pending
            .lock()
            .await
            .insert(id.clone(), PendingEntry::Unary(tx));

        let frame = encode_request_frame(&id, tag, payload);
        if let Err(err) = self.send_text(frame) {
            self.shared.pending.lock().await.remove(&id);
            return Err(err);
        }

        match tokio::time::timeout(self.call_timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(T3Error::StreamClosed(format!(
                "rpc {tag} response channel dropped"
            ))),
            Err(_) => {
                self.shared.pending.lock().await.remove(&id);
                let _ = self.send_text(encode_interrupt_frame(&id));
                Err(T3Error::Timeout(format!(
                    "rpc {tag} timed out after {}s",
                    self.call_timeout.as_secs()
                )))
            }
        }
    }

    pub async fn subscribe(&self, tag: &str, payload: Value) -> Result<T3Subscription, T3Error> {
        if self.is_closed() {
            return Err(T3Error::StreamClosed("websocket already closed".into()));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let (tx, rx) = mpsc::unbounded_channel();
        self.shared
            .pending
            .lock()
            .await
            .insert(id.clone(), PendingEntry::Stream(tx));

        let frame = encode_request_frame(&id, tag, payload);
        if let Err(err) = self.send_text(frame) {
            self.shared.pending.lock().await.remove(&id);
            return Err(err);
        }

        Ok(T3Subscription {
            request_id: id,
            rx,
            outbound: self.outbound.clone(),
            shared: self.shared.clone(),
            interrupted: false,
        })
    }

    pub async fn server_get_config(&self) -> Result<Value, T3Error> {
        self.call(METHOD_SERVER_GET_CONFIG, json!({})).await
    }

    pub async fn server_subscribe_config(&self) -> Result<T3Subscription, T3Error> {
        self.subscribe(METHOD_SERVER_SUBSCRIBE_CONFIG, json!({}))
            .await
    }

    pub async fn projects_ensure_scratch(&self) -> Result<Value, T3Error> {
        self.call(METHOD_PROJECTS_ENSURE_SCRATCH, json!({})).await
    }

    pub async fn projects_list_entries(&self, params: Value) -> Result<Value, T3Error> {
        self.call(METHOD_PROJECTS_LIST_ENTRIES, params).await
    }

    pub async fn projects_search_entries(&self, params: Value) -> Result<Value, T3Error> {
        self.call(METHOD_PROJECTS_SEARCH_ENTRIES, params).await
    }

    pub async fn vcs_create_worktree(&self, params: Value) -> Result<Value, T3Error> {
        self.call(METHOD_VCS_CREATE_WORKTREE, params).await
    }

    pub async fn orchestration_dispatch(&self, command: Value) -> Result<Value, T3Error> {
        self.call(METHOD_ORCHESTRATION_DISPATCH, command).await
    }

    pub async fn orchestration_get_thread_projection(
        &self,
        params: Value,
    ) -> Result<Value, T3Error> {
        self.call(METHOD_ORCHESTRATION_GET_THREAD_PROJECTION, params)
            .await
    }

    pub async fn orchestration_create_thread(&self, params: Value) -> Result<Value, T3Error> {
        let mut cmd = with_command_type(CMD_THREAD_CREATE, params);
        ensure_creation_fields(&mut cmd);
        self.orchestration_dispatch(cmd).await
    }

    pub async fn orchestration_send_turn(&self, params: Value) -> Result<Value, T3Error> {
        let mut cmd = with_command_type(CMD_MESSAGE_DISPATCH, params);
        ensure_creation_fields(&mut cmd);
        if let Some(obj) = cmd.as_object_mut() {
            obj.entry("attachments".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            obj.entry("dispatchMode".to_string())
                .or_insert_with(|| json!({ "type": "start_immediately" }));
        }
        self.orchestration_dispatch(cmd).await
    }

    pub async fn orchestration_steer_active(&self, params: Value) -> Result<Value, T3Error> {
        let mut cmd = with_command_type(CMD_MESSAGE_DISPATCH, params);
        ensure_creation_fields(&mut cmd);
        if let Some(obj) = cmd.as_object_mut() {
            obj.entry("attachments".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !obj.contains_key("dispatchMode") {
                let target_run_id = obj
                    .remove("targetRunId")
                    .or_else(|| obj.remove("runId"))
                    .and_then(|v| v.as_str().map(str::to_string))
                    .filter(|s| !s.trim().is_empty());
                let mode = match target_run_id {
                    Some(rid) => json!({ "type": "steer_active", "targetRunId": rid }),
                    None => json!({ "type": "queue_after_active" }),
                };
                obj.insert("dispatchMode".to_string(), mode);
            }
        }
        self.orchestration_dispatch(cmd).await
    }

    pub async fn orchestration_interrupt_run(&self, params: Value) -> Result<Value, T3Error> {
        self.orchestration_dispatch(with_command_type(CMD_RUN_INTERRUPT, params))
            .await
    }

    pub async fn orchestration_stop_thread(&self, params: Value) -> Result<Value, T3Error> {
        self.orchestration_dispatch(with_command_type(CMD_THREAD_STOP, params))
            .await
    }

    pub async fn orchestration_revert_thread(&self, params: Value) -> Result<Value, T3Error> {
        self.orchestration_dispatch(with_command_type(CMD_CHECKPOINT_ROLLBACK, params))
            .await
    }

    pub async fn orchestration_respond_approval(&self, params: Value) -> Result<Value, T3Error> {
        let mut cmd = with_command_type(CMD_RUNTIME_REQUEST_RESPOND, params);
        ensure_creation_fields(&mut cmd);
        self.orchestration_dispatch(cmd).await
    }

    pub async fn orchestration_respond_user_input(&self, params: Value) -> Result<Value, T3Error> {
        let mut cmd = with_command_type(CMD_RUNTIME_REQUEST_RESPOND, params);
        ensure_creation_fields(&mut cmd);
        self.orchestration_dispatch(cmd).await
    }

    pub async fn orchestration_get_full_thread_diff(&self, params: Value) -> Result<Value, T3Error> {
        self.call(METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF, params)
            .await
    }

    pub async fn orchestration_get_turn_diff(&self, params: Value) -> Result<Value, T3Error> {
        self.call(METHOD_ORCHESTRATION_GET_TURN_DIFF, params).await
    }

    pub async fn orchestration_subscribe_thread(
        &self,
        params: Value,
    ) -> Result<T3Subscription, T3Error> {
        self.subscribe(METHOD_ORCHESTRATION_SUBSCRIBE_THREAD, params)
            .await
    }

    pub async fn orchestration_subscribe_shell(
        &self,
        params: Value,
    ) -> Result<T3Subscription, T3Error> {
        self.subscribe(METHOD_ORCHESTRATION_SUBSCRIBE_SHELL, params)
            .await
    }

    fn send_text(&self, frame: String) -> Result<(), T3Error> {
        self.outbound
            .send(Message::Text(frame.into()))
            .map_err(|_| T3Error::StreamClosed("websocket writer closed".into()))
    }
}

impl Drop for T3WsClient {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        let _ = self.outbound.send(Message::Close(None));
        if let Ok(mut guard) = self.io_task.try_lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

fn with_command_type(cmd_type: &str, params: Value) -> Value {
    let mut obj = match params {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    obj.insert("type".to_string(), Value::String(cmd_type.to_string()));
    Value::Object(obj)
}

fn ensure_creation_fields(cmd: &mut Value) {
    if let Some(obj) = cmd.as_object_mut() {
        obj.entry("createdBy".to_string())
            .or_insert_with(|| Value::String("user".to_string()));
        obj.entry("creationSource".to_string())
            .or_insert_with(|| Value::String("web".to_string()));
    }
}

pub fn encode_request_frame(id: &str, tag: &str, payload: Value) -> String {
    json!({
        "_tag": "Request",
        "id": id,
        "tag": tag,
        "payload": payload,
        "headers": [],
    })
    .to_string()
}

pub fn encode_ack_frame(request_id: &str) -> String {
    json!({
        "_tag": "Ack",
        "requestId": request_id,
    })
    .to_string()
}

pub fn encode_interrupt_frame(request_id: &str) -> String {
    json!({
        "_tag": "Interrupt",
        "requestId": request_id,
    })
    .to_string()
}

pub fn encode_ping_frame() -> String {
    json!({ "_tag": "Ping" }).to_string()
}

async fn handle_server_text(
    text: &str,
    shared: &Arc<SharedState>,
    outbound: &mpsc::UnboundedSender<Message>,
) -> Result<(), String> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|e| format!("invalid json frame from t3 server: {e}"))?;
    match parsed {
        Value::Array(items) => {
            for item in items {
                handle_server_frame(item, shared, outbound).await?;
            }
        }
        Value::Object(_) => {
            handle_server_frame(parsed, shared, outbound).await?;
        }
        _ => {
            return Err("unexpected non-object json frame from t3 server".into());
        }
    }
    Ok(())
}

async fn handle_server_frame(
    frame: Value,
    shared: &Arc<SharedState>,
    outbound: &mpsc::UnboundedSender<Message>,
) -> Result<(), String> {
    let tag = frame.get("_tag").and_then(Value::as_str).unwrap_or("");
    match tag {
        "Pong" => Ok(()),
        "Chunk" => {
            let Some(req_id) = extract_request_id(&frame) else {
                return Ok(());
            };
            let values = frame
                .get("values")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut active = false;
            {
                let mut map = shared.pending.lock().await;
                if let Some(PendingEntry::Stream(tx)) = map.get(&req_id) {
                    active = true;
                    for value in values {
                        if tx.send(Ok(value)).is_err() {
                            active = false;
                            break;
                        }
                    }
                    if !active {
                        map.remove(&req_id);
                    }
                }
            }
            if active {
                let ack = encode_ack_frame(&req_id);
                let _ = outbound.send(Message::Text(ack.into()));
            }
            Ok(())
        }
        "Exit" => {
            let Some(req_id) = extract_request_id(&frame) else {
                return Ok(());
            };
            let entry = shared.pending.lock().await.remove(&req_id);
            let Some(entry) = entry else {
                return Ok(());
            };
            let exit = frame.get("exit").cloned().unwrap_or(Value::Null);
            let outcome = decode_exit(&exit);
            match entry {
                PendingEntry::Unary(tx) => {
                    let _ = tx.send(outcome);
                }
                PendingEntry::Stream(tx) => {
                    if let Err(err) = outcome {
                        let _ = tx.send(Err(err));
                    }
                }
            }
            Ok(())
        }
        "Defect" | "ClientProtocolError" => {
            let detail = frame
                .get("defect")
                .or_else(|| frame.get("error"))
                .map(extract_error_message)
                .unwrap_or_else(|| tag.to_string());
            Err(format!("t3 server {tag}: {detail}"))
        }
        _ => Ok(()),
    }
}

fn extract_request_id(frame: &Value) -> Option<String> {
    let raw = frame.get("requestId").or_else(|| frame.get("id"))?;
    match raw {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn decode_exit(exit: &Value) -> Result<Value, T3Error> {
    match exit.get("_tag").and_then(Value::as_str) {
        Some("Success") => Ok(exit.get("value").cloned().unwrap_or(Value::Null)),
        Some("Failure") => {
            let cause = exit.get("cause").cloned().unwrap_or(Value::Null);
            Err(decode_cause(&cause))
        }
        _ => Err(T3Error::Serialization(format!(
            "unrecognized effect exit envelope: {exit}"
        ))),
    }
}

fn decode_cause(cause: &Value) -> T3Error {
    let failure_obj = cause
        .get("reasons")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|r| r.get("error").or_else(|| r.get("defect")).or(Some(r)))
        .or_else(|| cause.get("error"))
        .or_else(|| cause.get("defect"))
        .unwrap_or(cause);

    let tag = failure_obj
        .get("_tag")
        .and_then(Value::as_str)
        .or_else(|| cause.get("_tag").and_then(Value::as_str))
        .unwrap_or("RpcFailure")
        .to_string();
    let message = extract_error_message(failure_obj);
    let lower = format!("{tag} {message}").to_ascii_lowercase();
    if lower.contains("unauthorized") || lower.contains("auth_invalid") {
        return T3Error::AuthExpired(message);
    }
    T3Error::RpcError {
        tag,
        message,
        raw: Some(cause.clone()),
    }
}

fn extract_error_message(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(msg) = val
        .get("message")
        .or_else(|| val.get("reason"))
        .or_else(|| val.get("description"))
        .and_then(Value::as_str)
    {
        return msg.to_string();
    }
    val.to_string()
}

fn map_ws_connect_error(err: &tokio_tungstenite::tungstenite::Error) -> T3Error {
    if let tokio_tungstenite::tungstenite::Error::Http(resp) = err {
        let code = resp.status().as_u16();
        if code == 401 || code == 403 {
            return T3Error::AuthExpired(format!("websocket upgrade rejected with HTTP {code}"));
        }
    }
    T3Error::NetworkUnreachable(format!("websocket connect failed: {err}"))
}

#[cfg(test)]
pub(crate) fn validate_t3_rpc_payload(method: &str, payload: &Value) -> Result<(), String> {
    let Some(obj) = payload.as_object() else {
        return Err("Expected object payload".to_string());
    };
    let req_non_empty = |map: &Map<String, Value>, key: &str| -> Result<(), String> {
        match map.get(key) {
            None => Err(format!("Missing key at [\"{key}\"]")),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(()),
            _ => Err(format!("Expected non-empty string at [\"{key}\"]")),
        }
    };
    let req_string = |map: &Map<String, Value>, key: &str| -> Result<(), String> {
        match map.get(key) {
            None => Err(format!("Missing key at [\"{key}\"]")),
            Some(Value::String(_)) => Ok(()),
            _ => Err(format!("Expected string at [\"{key}\"]")),
        }
    };
    let req_nullable_non_empty = |map: &Map<String, Value>, key: &str| -> Result<(), String> {
        match map.get(key) {
            None => Err(format!("Missing key at [\"{key}\"]")),
            Some(Value::Null) => Ok(()),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(()),
            _ => Err(format!("Expected null or non-empty string at [\"{key}\"]")),
        }
    };
    let req_u64 = |map: &Map<String, Value>, key: &str| -> Result<u64, String> {
        match map.get(key) {
            None => Err(format!("Missing key at [\"{key}\"]")),
            Some(v) => v
                .as_u64()
                .ok_or_else(|| format!("Expected non-negative integer at [\"{key}\"]")),
        }
    };
    let req_literal = |map: &Map<String, Value>, key: &str, allowed: &[&str]| -> Result<(), String> {
        match map.get(key) {
            None => Err(format!("Missing key at [\"{key}\"]")),
            Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(()),
            _ => Err(format!("Invalid literal at [\"{key}\"]")),
        }
    };
    let req_model_selection = |map: &Map<String, Value>, key: &str| -> Result<(), String> {
        let Some(ms) = map.get(key).and_then(Value::as_object) else {
            return Err(format!("Missing key at [\"{key}\"]"));
        };
        let has_instance = ms
            .get("instanceId")
            .or_else(|| ms.get("provider"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_instance {
            return Err(format!("Missing key at [\"{key}\", \"instanceId\"]"));
        }
        req_non_empty(ms, "model")
    };

    match method {
        METHOD_SERVER_GET_CONFIG
        | METHOD_SERVER_SUBSCRIBE_CONFIG
        | METHOD_PROJECTS_ENSURE_SCRATCH
        | METHOD_ORCHESTRATION_SUBSCRIBE_SHELL => Ok(()),
        METHOD_PROJECTS_LIST_ENTRIES => {
            req_non_empty(obj, "cwd")?;
            if let Some(dir) = obj.get("directoryPath") {
                if !dir.is_string() {
                    return Err("Expected string at [\"directoryPath\"]".to_string());
                }
            }
            if obj.contains_key("path") {
                return Err("Unexpected legacy key [\"path\"] in projects.listEntries".to_string());
            }
            Ok(())
        }
        METHOD_VCS_CREATE_WORKTREE => {
            req_non_empty(obj, "cwd")?;
            req_non_empty(obj, "refName")?;
            match obj.get("path") {
                Some(Value::Null) => {}
                None => return Err("Missing key at [\"path\"]".to_string()),
                _ => return Err("Expected null at [\"path\"]".to_string()),
            }
            if let Some(v) = obj.get("newRefName") {
                if v.as_str().is_none_or(|s| s.trim().is_empty()) {
                    return Err("Expected non-empty string at [\"newRefName\"]".to_string());
                }
            }
            if let Some(v) = obj.get("baseRefName") {
                if v.as_str().is_none_or(|s| s.trim().is_empty()) {
                    return Err("Expected non-empty string at [\"baseRefName\"]".to_string());
                }
            }
            Ok(())
        }
        METHOD_ORCHESTRATION_GET_THREAD_PROJECTION | METHOD_ORCHESTRATION_SUBSCRIBE_THREAD => {
            req_non_empty(obj, "threadId")
        }
        METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF => {
            req_non_empty(obj, "threadId")?;
            req_u64(obj, "toTurnCount")?;
            Ok(())
        }
        METHOD_ORCHESTRATION_GET_TURN_DIFF => {
            req_non_empty(obj, "threadId")?;
            let from = req_u64(obj, "fromTurnCount")?;
            let to = req_u64(obj, "toTurnCount")?;
            if from > to {
                return Err("fromTurnCount must be less than or equal to toTurnCount".to_string());
            }
            Ok(())
        }
        METHOD_ORCHESTRATION_DISPATCH => {
            let cmd_type = obj
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing key at [\"type\"]".to_string())?;
            match cmd_type {
                CMD_THREAD_CREATE => {
                    req_literal(obj, "createdBy", &["user", "agent", "system"])?;
                    req_literal(
                        obj,
                        "creationSource",
                        &["web", "mobile", "mcp", "provider", "server"],
                    )?;
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    req_non_empty(obj, "projectId")?;
                    req_non_empty(obj, "title")?;
                    req_model_selection(obj, "modelSelection")?;
                    req_literal(
                        obj,
                        "runtimeMode",
                        &["approval-required", "auto-accept-edits", "auto", "full-access"],
                    )?;
                    req_literal(obj, "interactionMode", &["default", "plan"])?;
                    req_nullable_non_empty(obj, "branch")?;
                    req_nullable_non_empty(obj, "worktreePath")?;
                    Ok(())
                }
                CMD_MESSAGE_DISPATCH => {
                    req_literal(obj, "createdBy", &["user", "agent", "system"])?;
                    req_literal(
                        obj,
                        "creationSource",
                        &["web", "mobile", "mcp", "provider", "server"],
                    )?;
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    req_non_empty(obj, "messageId")?;
                    req_string(obj, "text")?;
                    match obj.get("attachments") {
                        None => return Err("Missing key at [\"attachments\"]".to_string()),
                        Some(Value::Array(_)) => {}
                        _ => return Err("Expected array at [\"attachments\"]".to_string()),
                    }
                    if obj.contains_key("modelSelection") {
                        req_model_selection(obj, "modelSelection")?;
                    }
                    if obj.contains_key("deliveryMode") {
                        return Err(
                            "Unexpected legacy key [\"deliveryMode\"] in message.dispatch"
                                .to_string(),
                        );
                    }
                    let Some(mode) = obj.get("dispatchMode").and_then(Value::as_object) else {
                        return Err("Missing key at [\"dispatchMode\"]".to_string());
                    };
                    let mode_type = mode
                        .get("type")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "Missing key at [\"dispatchMode\", \"type\"]".to_string())?;
                    match mode_type {
                        "start_immediately" | "queue_after_active" | "defer_start" => Ok(()),
                        "steer_active" | "restart_active" => req_non_empty(mode, "targetRunId"),
                        _ => Err(format!("Invalid dispatchMode type: {mode_type}")),
                    }
                }
                CMD_RUN_INTERRUPT => {
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    req_non_empty(obj, "runId")?;
                    Ok(())
                }
                CMD_THREAD_STOP => {
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    Ok(())
                }
                CMD_CHECKPOINT_ROLLBACK => {
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    req_non_empty(obj, "scopeId")?;
                    req_non_empty(obj, "checkpointId")?;
                    Ok(())
                }
                CMD_RUNTIME_REQUEST_RESPOND => {
                    req_non_empty(obj, "commandId")?;
                    req_non_empty(obj, "threadId")?;
                    req_non_empty(obj, "requestId")?;
                    if obj.contains_key("decision") {
                        req_literal(
                            obj,
                            "decision",
                            &["accept", "acceptForSession", "acceptAlways", "decline", "cancel"],
                        )?;
                    }
                    if let Some(answers) = obj.get("answers") {
                        if !answers.is_object() {
                            return Err("Expected record object at [\"answers\"]".to_string());
                        }
                    }
                    if obj.contains_key("createdBy") {
                        req_literal(obj, "createdBy", &["user", "agent", "system"])?;
                    }
                    if obj.contains_key("creationSource") {
                        req_literal(
                            obj,
                            "creationSource",
                            &["web", "mobile", "mcp", "provider", "server"],
                        )?;
                    }
                    Ok(())
                }
                other => Err(format!("Unknown orchestration command type: {other}")),
            }
        }
        other => Err(format!("Unknown RPC method tag: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::net::TcpListener;

    use super::*;

    async fn spawn_mock_ws<F, Fut>(handler: F) -> (String, JoinHandle<()>)
    where
        F: Fn(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Fut
            + Send
            + Sync
            + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                        handler(ws).await;
                    }
                });
            }
        });
        (format!("ws://127.0.0.1:{}/ws", addr.port()), task)
    }

    #[tokio::test]
    async fn concurrent_rpc_calls_typed_wrappers_and_error_decoding() {
        let (ws_url, server) = spawn_mock_ws(|mut ws| async move {
            let mut held_first: Option<String> = None;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: Value = serde_json::from_str(&text).unwrap();
                let tag = frame["_tag"].as_str().unwrap_or("");
                if tag == "Ping" {
                    let _ = ws.send(Message::Text(json!({ "_tag": "Pong" }).to_string().into())).await;
                    continue;
                }
                if tag != "Request" {
                    continue;
                }
                let id = frame["id"].as_str().unwrap().to_string();
                let method = frame["tag"].as_str().unwrap();
                let payload = &frame["payload"];
                if let Err(reason) = validate_t3_rpc_payload(method, payload) {
                    let fail = json!({
                        "_tag": "Exit",
                        "requestId": id,
                        "exit": {
                            "_tag": "Failure",
                            "cause": {
                                "_tag": "Die",
                                "defect": reason
                            }
                        }
                    });
                    let _ = ws.send(Message::Text(fail.to_string().into())).await;
                    continue;
                }
                match method {
                    METHOD_SERVER_GET_CONFIG => {
                        held_first = Some(id);
                    }
                    METHOD_PROJECTS_ENSURE_SCRATCH => {
                        let resp_second = json!({
                            "_tag": "Exit",
                            "requestId": id,
                            "exit": { "_tag": "Success", "value": { "projectId": "p-scratch" } }
                        });
                        let _ = ws.send(Message::Text(resp_second.to_string().into())).await;
                        if let Some(first_id) = held_first.take() {
                            let resp_first = json!({
                                "_tag": "Exit",
                                "requestId": first_id,
                                "exit": { "_tag": "Success", "value": { "providers": [], "cwd": "/srv" } }
                            });
                            let _ = ws.send(Message::Text(resp_first.to_string().into())).await;
                        }
                    }
                    METHOD_VCS_CREATE_WORKTREE => {
                        let ok = json!({
                            "_tag": "Exit",
                            "requestId": id,
                            "exit": { "_tag": "Success", "value": { "worktree": { "path": "/srv/wt-1", "refName": "feat/x" } } }
                        });
                        let _ = ws.send(Message::Text(ok.to_string().into())).await;
                    }
                    METHOD_ORCHESTRATION_DISPATCH => {
                        let cmd_type = payload["type"].as_str().unwrap_or("");
                        if cmd_type == "thread.stop" && payload["threadId"].as_str() == Some("missing") {
                            let fail = json!({
                                "_tag": "Exit",
                                "requestId": id,
                                "exit": {
                                    "_tag": "Failure",
                                    "cause": {
                                        "_tag": "Fail",
                                        "error": { "_tag": "ThreadNotFoundError", "message": "thread missing" }
                                    }
                                }
                            });
                            let _ = ws.send(Message::Text(fail.to_string().into())).await;
                        } else {
                            let ok = json!({
                                "_tag": "Exit",
                                "requestId": id,
                                "exit": { "_tag": "Success", "value": { "sequence": 1, "echoType": cmd_type, "dispatchMode": payload.get("dispatchMode") } }
                            });
                            let _ = ws.send(Message::Text(ok.to_string().into())).await;
                        }
                    }
                    METHOD_ORCHESTRATION_GET_FULL_THREAD_DIFF | METHOD_ORCHESTRATION_GET_TURN_DIFF => {
                        let ok = json!({
                            "_tag": "Exit",
                            "requestId": id,
                            "exit": { "_tag": "Success", "value": { "threadId": payload["threadId"], "fromTurnCount": 0, "toTurnCount": payload["toTurnCount"], "diff": "+hello" } }
                        });
                        let _ = ws.send(Message::Text(ok.to_string().into())).await;
                    }
                    _ => {}
                }
            }
        })
        .await;

        let client = T3WsClient::connect(&ws_url).await.unwrap();
        client.ping().await.unwrap();

        let (cfg_res, scratch_res) =
            tokio::join!(client.server_get_config(), client.projects_ensure_scratch());
        assert_eq!(cfg_res.unwrap()["cwd"], "/srv");
        assert_eq!(scratch_res.unwrap()["projectId"], "p-scratch");

        let wt = client
            .vcs_create_worktree(json!({
                "cwd": "/srv/world",
                "refName": "main",
                "newRefName": "feat/x",
                "baseRefName": "main",
                "path": Value::Null
            }))
            .await
            .unwrap();
        assert_eq!(wt["worktree"]["path"], "/srv/wt-1");

        let created = client
            .orchestration_create_thread(json!({
                "commandId": "cmd-1",
                "threadId": "t1",
                "projectId": "p1",
                "title": "world",
                "modelSelection": { "instanceId": "claude-inst-1", "model": "claude-sonnet-4-5" },
                "runtimeMode": "full-access",
                "interactionMode": "default",
                "branch": Value::Null,
                "worktreePath": Value::Null
            }))
            .await
            .unwrap();
        assert_eq!(created["echoType"], CMD_THREAD_CREATE);

        let sent = client
            .orchestration_send_turn(json!({
                "commandId": "cmd-2",
                "threadId": "t1",
                "messageId": "m1",
                "text": "hi"
            }))
            .await
            .unwrap();
        assert_eq!(sent["echoType"], CMD_MESSAGE_DISPATCH);
        assert_eq!(sent["dispatchMode"]["type"], "start_immediately");

        let steered = client
            .orchestration_steer_active(json!({
                "commandId": "cmd-3",
                "threadId": "t1",
                "messageId": "m2",
                "text": "pivot",
                "targetRunId": "run-1"
            }))
            .await
            .unwrap();
        assert_eq!(steered["echoType"], CMD_MESSAGE_DISPATCH);
        assert_eq!(steered["dispatchMode"]["type"], "steer_active");
        assert_eq!(steered["dispatchMode"]["targetRunId"], "run-1");

        let intr = client
            .orchestration_interrupt_run(json!({
                "commandId": "cmd-4",
                "threadId": "t1",
                "runId": "run-1"
            }))
            .await
            .unwrap();
        assert_eq!(intr["echoType"], CMD_RUN_INTERRUPT);

        let reverted = client
            .orchestration_revert_thread(json!({
                "commandId": "cmd-5",
                "threadId": "t1",
                "scopeId": "scope-1",
                "checkpointId": "cp-1"
            }))
            .await
            .unwrap();
        assert_eq!(reverted["echoType"], CMD_CHECKPOINT_ROLLBACK);

        let approved = client
            .orchestration_respond_approval(json!({
                "commandId": "cmd-6",
                "threadId": "t1",
                "requestId": "r1",
                "decision": "accept"
            }))
            .await
            .unwrap();
        assert_eq!(approved["echoType"], CMD_RUNTIME_REQUEST_RESPOND);

        let diff = client
            .orchestration_get_full_thread_diff(json!({
                "threadId": "t1",
                "toTurnCount": 2
            }))
            .await
            .unwrap();
        assert_eq!(diff["diff"], "+hello");

        let err = client
            .orchestration_stop_thread(json!({
                "commandId": "cmd-7",
                "threadId": "missing"
            }))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            T3Error::RpcError { ref tag, ref message, .. }
                if tag == "ThreadNotFoundError" && message == "thread missing"
        ));

        let missing_field_err = client
            .orchestration_dispatch(json!({
                "type": CMD_THREAD_CREATE,
                "commandId": "cmd-bad",
                "threadId": "t-bad"
            }))
            .await
            .unwrap_err();
        assert!(missing_field_err.to_string().contains("createdBy"));

        client.close().await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn stream_subscription_delivers_chunks_acks_and_handles_disconnect() {
        let ack_count = Arc::new(AtomicUsize::new(0));
        let ack_counter = ack_count.clone();
        let (ws_url, server) = spawn_mock_ws(move |mut ws| {
            let ack_counter = ack_counter.clone();
            async move {
                let mut stream_id: Option<String> = None;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    match frame["_tag"].as_str() {
                        Some("Request") => {
                            let id = frame["id"].as_str().unwrap().to_string();
                            stream_id = Some(id.clone());
                            let batch = json!([
                                {
                                    "_tag": "Chunk",
                                    "requestId": id,
                                    "values": [
                                        { "type": "message.updated", "seq": 1 },
                                        { "type": "turn-item.updated", "seq": 2 }
                                    ]
                                }
                            ]);
                            let _ = ws.send(Message::Text(batch.to_string().into())).await;
                        }
                        Some("Ack") => {
                            let count = ack_counter.fetch_add(1, Ordering::SeqCst) + 1;
                            if count == 1 {
                                if let Some(id) = &stream_id {
                                    let next_chunk = json!({
                                        "_tag": "Chunk",
                                        "requestId": id,
                                        "values": [{ "type": "run.updated", "seq": 3 }]
                                    });
                                    let _ = ws.send(Message::Text(next_chunk.to_string().into())).await;
                                }
                            } else {
                                let _ = ws.send(Message::Close(None)).await;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
        })
        .await;

        let client = T3WsClient::connect(&ws_url).await.unwrap();
        let mut sub = client
            .orchestration_subscribe_thread(json!({ "threadId": "t-stream" }))
            .await
            .unwrap();

        let e1 = sub.recv().await.unwrap().unwrap();
        let e2 = sub.recv().await.unwrap().unwrap();
        let e3 = sub.recv().await.unwrap().unwrap();
        assert_eq!(e1["seq"], 1);
        assert_eq!(e2["seq"], 2);
        assert_eq!(e3["seq"], 3);

        let closed = sub.recv().await.unwrap();
        assert!(matches!(closed, Err(T3Error::StreamClosed(_))));
        assert!(ack_count.load(Ordering::SeqCst) >= 2);
        assert!(client.is_closed());

        server.abort();
    }
}
