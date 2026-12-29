use std::convert::Infallible;

use axum::{
    body::Bytes,
    extract::{ws::WebSocketUpgrade, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Extension, Json,
};
use loka_agent::runner_server::RunnerCoordinator;
use loka_shared::runners::{
    default_t3_device_name, parse_t3_pairing_input, random_token, sanitize_t3_capabilities,
    AssignRunner, AssignRunnerError, BeginCompletion, CreateRunner, CreateT3Device, HandoffRunner,
    HandoffRunnerError, LeaseBeat, LeaseSteers, RevokeRunner, RunnerCompletion, RunnerEvents,
    RunnerHeartbeat, RunnerPoll, RunnerPolled, RunnerPrCheckResult, RunnerRegistration, RunnerView,
    T3BridgedDevice, T3PairRequest, T3PairRpcArgs, T3PairRpcResult,
    T3ProjectsListEntriesRpcArgs, T3ProjectsListEntriesRpcResult, T3ProjectsListRpcArgs,
    T3ProjectsListRpcResult, T3RepairRequest, T3RepairRpcArgs, T3RetryRpcArgs,
    T3RuntimeRequestClear, T3RuntimeRequestReport, T3RuntimeRequestRespondRpcArgs,
    T3RuntimeRequestRespondRpcResult, T3ThreadDiffRpcArgs, T3ThreadDiffRpcResult, T3UnpairRpcArgs,
    T3VirtualHeartbeat, T3VirtualPoll, UpdateRunner, PLATFORM_T3CODE, RPC_CMD_T3_PAIR,
    RPC_CMD_T3_PROJECTS_LIST, RPC_CMD_T3_PROJECTS_LIST_ENTRIES, RPC_CMD_T3_REPAIR,
    RPC_CMD_T3_RETRY, RPC_CMD_T3_RUNTIME_REQUEST_RESPOND, RPC_CMD_T3_THREAD_DIFF,
    RPC_CMD_T3_UNPAIR,
};
use base64::Engine;
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{auth::UserId, runner_rpc::RpcError, AppState};
use loka_shared::access::{Role, Viewer};
use loka_shared::readiness::SigningNotice;

type ApiError = (StatusCode, Json<Value>);

#[derive(Serialize)]
pub struct AgentRunner {
    runner: Option<RunnerView>,
}

fn problem(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

fn internal(error: anyhow::Error) -> ApiError {
    tracing::error!(error = %error, "runner route failed");
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal_error",
        "Runner operation failed",
    )
}

pub async fn finish_stopped(state: &AppState, stopped: &loka_shared::withdraw::StoppedWork) {
    if stopped.on_runners.is_empty() {
        return;
    }
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
    if let Err(error) = coordinator.handle_expired(&stopped.on_runners).await {
        tracing::warn!(%error, runs = stopped.on_runners.len(), "could not finish runs stopped when access was withdrawn");
    }
}

pub async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
) -> Result<Json<Vec<RunnerView>>, ApiError> {
    Ok(Json(state.runners.list_in(user.0, viewer.org()).await.map_err(internal)?))
}

pub async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(request): Json<CreateRunner>,
) -> Result<(StatusCode, Json<RunnerRegistration>), ApiError> {
    if request.name.trim().is_empty()
        || request.name.trim().chars().count() > 80
        || request.platform.trim().is_empty()
        || request.platform.trim().chars().count() > 40
    {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_runner",
            "Runner name or platform is invalid",
        ));
    }
    let registration = state.runners.register_in(user.0, Some(viewer.org()), &request).await.map_err(|error| {
        if error.downcast_ref::<loka_shared::runners::OneRunner>().is_some() {
            problem(StatusCode::CONFLICT, "one_runner", loka_shared::runners::ONE_RUNNER)
        } else {
            internal(error)
        }
    })?;
    Ok((StatusCode::CREATED, Json(registration)))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateRunner>,
) -> Result<Json<RunnerView>, ApiError> {
    if request
        .name
        .as_deref()
        .is_some_and(|name| name.trim().is_empty() || name.trim().chars().count() > 80)
    {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_runner",
            "Runner name is invalid",
        ));
    }
    let (runner, stopped) = state
        .runners
        .update_in(user.0, Some(viewer.org()), id, &request)
        .await
        .map_err(internal)?;
    forget_runner(id);
    if !stopped.is_empty() {
        RunnerCoordinator::new(state.db.clone(), state.world.clone())
            .handle_expired(&stopped)
            .await
            .map_err(internal)?;
    }
    runner.map(Json).ok_or_else(|| {
        problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "Runner not found",
        )
    })
}

fn t3_rpc_error(error: RpcError) -> ApiError {
    match error {
        RpcError::Offline => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "bridge_offline",
            "The bridge runner is offline. Start Loka on your Mac and try again.",
        ),
        RpcError::Timeout => problem(
            StatusCode::GATEWAY_TIMEOUT,
            "bridge_timeout",
            "Timed out waiting for the bridge runner to reach the T3 Code server",
        ),
        RpcError::Busy => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "bridge_busy",
            "The bridge runner is busy. Try again in a moment.",
        ),
        RpcError::Remote(message) => {
            let lower = message.to_lowercase();
            if lower.contains("protocol_mismatch") || lower.contains("protocol mismatch") {
                problem(StatusCode::CONFLICT, "protocol_mismatch", message)
            } else if lower.contains("auth_expired")
                || lower.contains("auth_revoked")
                || lower.contains("invalid_grant")
                || lower.contains("pairing")
                || lower.contains("unauthorized")
            {
                problem(StatusCode::UNPROCESSABLE_ENTITY, "t3_auth_failed", message)
            } else {
                problem(StatusCode::BAD_GATEWAY, "t3_bridge_error", message)
            }
        }
    }
}

async fn ensure_online_bridge(
    state: &AppState,
    owner: Uuid,
    org: Uuid,
    bridge_runner_id: Uuid,
) -> Result<RunnerView, ApiError> {
    let Some(bridge) = state
        .runners
        .get_live_in(bridge_runner_id, org)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "bridge_not_found",
            "Bridge runner not found",
        ));
    };
    if bridge.owner_user_id != owner {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "bridge_forbidden",
            "You can only bridge a T3 Code server through your own runner",
        ));
    }
    if bridge.platform == PLATFORM_T3CODE {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_bridge",
            "A T3 Code virtual device cannot act as a bridge runner",
        ));
    }
    if bridge.status != "online" {
        return Err(problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "bridge_offline",
            "The selected bridge runner is offline",
        ));
    }
    Ok(bridge)
}

pub async fn t3_pair(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(request): Json<T3PairRequest>,
) -> Result<(StatusCode, Json<RunnerView>), ApiError> {
    let org_admin = matches!(
        viewer.org_role,
        Some(loka_shared::orgs::OrgRole::Owner | loka_shared::orgs::OrgRole::Admin)
    );
    if !org_admin && viewer.role < Role::Admin && !viewer.instance_admin {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "admin_required",
            "Only organization admins or owners can pair a T3 Code server",
        ));
    }
    let (base_url, pairing_code) = parse_t3_pairing_input(
        request.pairing_url.as_deref(),
        request.pairing_code.as_deref(),
        None,
    )
    .map_err(|message| problem(StatusCode::BAD_REQUEST, "invalid_pairing_input", message))?;

    let requested_name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if requested_name.is_some_and(|value| value.chars().count() > 80) {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_runner",
            "Runner name must be at most 80 characters",
        ));
    }
    let bridge = ensure_online_bridge(&state, user.0, viewer.org(), request.bridge_runner_id).await?;
    let device_id = Uuid::new_v4();
    let rpc_args = serde_json::to_value(&T3PairRpcArgs {
        device_id,
        base_url: base_url.clone(),
        pairing_code,
        name: requested_name.map(str::to_string),
    })
    .map_err(|error| internal(error.into()))?;

    let rpc_value = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_PAIR,
            rpc_args,
            std::time::Duration::from_secs(30),
        )
        .await
        .map_err(t3_rpc_error)?;

    let paired: T3PairRpcResult = serde_json::from_value(rpc_value).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "t3_bridge_error",
            format!("Invalid pair response from bridge runner: {error}"),
        )
    })?;

    let final_name = requested_name
        .map(str::to_string)
        .unwrap_or_else(|| default_t3_device_name(&base_url, paired.label.as_deref()));
    let mut clean_caps = sanitize_t3_capabilities(&paired.capabilities, &paired.projects);
    if let Value::Object(map) = &mut clean_caps {
        map.insert("t3_status".to_string(), Value::String("connected".to_string()));
        if let Some(version) = paired.server_version.as_deref().filter(|v| !v.is_empty()) {
            map.insert("t3_server_version".to_string(), Value::String(version.to_string()));
        }
    }
    let create = CreateT3Device {
        name: final_name,
        bridge_runner_id: Some(bridge.id),
        remote_url: base_url.clone(),
        remote_environment_id: Some(paired.environment_id.clone()),
    };
    let registration = match state
        .runners
        .register_t3_device_with_id(device_id, user.0, viewer.org(), &create, &clean_caps, true)
        .await
    {
        Ok(reg) => reg,
        Err(error) => {
            let rpc = state.runner_rpc.clone();
            let bridge_id = bridge.id;
            tokio::spawn(async move {
                let _ = rpc
                    .call(
                        bridge_id,
                        RPC_CMD_T3_UNPAIR,
                        json!({ "device_id": device_id }),
                        std::time::Duration::from_secs(5),
                    )
                    .await;
            });
            return Err(internal(error));
        }
    };


    Ok((StatusCode::CREATED, Json(registration.runner)))
}

pub async fn t3_repair(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(request): Json<T3RepairRequest>,
) -> Result<Json<RunnerView>, ApiError> {
    let Some(existing) = state
        .runners
        .get_live_in(id, viewer.org())
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    };
    if existing.owner_user_id != user.0
        || existing.platform != PLATFORM_T3CODE
        || existing.org_id != Some(viewer.org())
    {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    }
    let Some(bridge_id) = request.bridge_runner_id.or(existing.bridge_runner_id) else {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "bridge_required",
            "Select an online bridge runner to re-pair this T3 Code device",
        ));
    };
    let bridge = ensure_online_bridge(&state, user.0, viewer.org(), bridge_id).await?;
    let (base_url, pairing_code) = parse_t3_pairing_input(
        request.pairing_url.as_deref(),
        request.pairing_code.as_deref(),
        existing.remote_url.as_deref(),
    )
    .map_err(|message| problem(StatusCode::BAD_REQUEST, "invalid_pairing_input", message))?;

    let rpc_args = serde_json::to_value(&T3RepairRpcArgs {
        device_id: id,
        base_url: base_url.clone(),
        pairing_code,
    })
    .map_err(|error| internal(error.into()))?;

    let rpc_value = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_REPAIR,
            rpc_args,
            std::time::Duration::from_secs(30),
        )
        .await
        .map_err(t3_rpc_error)?;

    let repaired: T3PairRpcResult = serde_json::from_value(rpc_value).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "t3_bridge_error",
            format!("Invalid re-pair response from bridge runner: {error}"),
        )
    })?;

    let updated = state
        .runners
        .repair_t3_device(
            user.0,
            viewer.org(),
            id,
            bridge.id,
            &base_url,
            Some(repaired.environment_id.as_str()),
            &repaired.capabilities,
            &repaired.projects,
        )
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "runner_not_found",
                "T3 Code device not found",
            )
        })?;
    forget_runner(id);
    state.runner_tx.wake(id);
    state.runner_tx.wake(bridge.id);
    if let Some(old_bridge_id) = existing.bridge_runner_id.filter(|old| *old != bridge.id) {
        let rpc = state.runner_rpc.clone();
        if let Ok(args) = serde_json::to_value(&T3UnpairRpcArgs { device_id: id }) {
            tokio::spawn(async move {
                let _ = rpc
                    .call(
                        old_bridge_id,
                        RPC_CMD_T3_UNPAIR,
                        args,
                        std::time::Duration::from_secs(5),
                    )
                    .await;
            });
        }
    }


    Ok(Json(updated))
}

pub async fn t3_retry(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(existing) = state
        .runners
        .get_live_in(id, viewer.org())
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    };
    if existing.owner_user_id != user.0
        || existing.platform != PLATFORM_T3CODE
        || existing.org_id != Some(viewer.org())
    {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    }
    let Some(bridge_id) = existing.bridge_runner_id else {
        return Err(problem(
            StatusCode::CONFLICT,
            "bridge_missing",
            "This T3 Code device has no bridge runner assigned",
        ));
    };
    let bridge = ensure_online_bridge(&state, user.0, viewer.org(), bridge_id).await?;
    let rpc_args = serde_json::to_value(&T3RetryRpcArgs { device_id: id })
        .map_err(|error| internal(error.into()))?;
    state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_RETRY,
            rpc_args,
            std::time::Duration::from_secs(15),
        )
        .await
        .map_err(t3_rpc_error)?;
    Ok(Json(json!({ "ok": true })))
}
async fn load_owned_t3_device_and_bridge(
    state: &AppState,
    user_id: Uuid,
    org_id: Uuid,
    device_id: Uuid,
) -> Result<(RunnerView, RunnerView), ApiError> {
    let Some(existing) = state
        .runners
        .get_live_in(device_id, org_id)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    };
    if existing.owner_user_id != user_id
        || existing.platform != PLATFORM_T3CODE
        || existing.org_id != Some(org_id)
    {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "T3 Code device not found",
        ));
    }
    let Some(bridge_id) = existing.bridge_runner_id else {
        return Err(problem(
            StatusCode::CONFLICT,
            "bridge_missing",
            "This T3 Code device has no bridge runner assigned",
        ));
    };
    let bridge = ensure_online_bridge(state, user_id, org_id, bridge_id).await?;
    Ok((existing, bridge))
}

pub async fn relay_t3_runtime_request_response(
    state: &AppState,
    user_id: Uuid,
    org_id: Uuid,
    args: T3RuntimeRequestRespondRpcArgs,
) -> Result<T3RuntimeRequestRespondRpcResult, ApiError> {
    let (_device, bridge) =
        load_owned_t3_device_and_bridge(state, user_id, org_id, args.device_id).await?;
    let rpc_args = serde_json::to_value(&args).map_err(|error| internal(error.into()))?;
    let raw = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_RUNTIME_REQUEST_RESPOND,
            rpc_args,
            std::time::Duration::from_secs(20),
        )
        .await
        .map_err(t3_rpc_error)?;
    serde_json::from_value(raw).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "invalid_bridge_response",
            format!("Bridge returned invalid runtime request response: {error}"),
        )
    })
}

#[derive(Deserialize)]
pub struct T3RespondRuntimeRequestBody {
    pub request_id: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub decision: Option<String>,
    #[serde(default)]
    pub response: Option<String>,
    #[serde(default)]
    pub answers: Option<Value>,
}

pub async fn t3_respond_runtime_request(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(body): Json<T3RespondRuntimeRequestBody>,
) -> Result<Json<T3RuntimeRequestRespondRpcResult>, ApiError> {
    let request_id = body.request_id.trim();
    if request_id.is_empty() || request_id.len() > 256 {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_request_id",
            "Runtime request id is required",
        ));
    }
    let (_device, _bridge) =
        load_owned_t3_device_and_bridge(&state, user.0, viewer.org(), id).await?;
    let card = state
        .world
        .t3_runtime_request_card_by_request_id(id, request_id)
        .await
        .map_err(internal)?;
    if let Some(meta) = &card {
        if meta.resolved {
            return Ok(Json(T3RuntimeRequestRespondRpcResult {
                ok: true,
                already_resolved: true,
            }));
        }
    }
    let kind = body
        .kind
        .or_else(|| card.as_ref().map(|c| c.kind.clone()))
        .unwrap_or_else(|| "command_execution".to_string());
    let thread_id = body
        .thread_id
        .or_else(|| card.as_ref().map(|c| c.thread_id.clone()))
        .unwrap_or_default();
    let run_id = body
        .run_id
        .or_else(|| card.as_ref().and_then(|c| c.run_id.clone()));
    let args = T3RuntimeRequestRespondRpcArgs {
        device_id: id,
        request_id: request_id.to_string(),
        kind,
        thread_id,
        run_id,
        decision: body.decision,
        response: body.response,
        answers: body.answers,
    };
    let result =
        relay_t3_runtime_request_response(&state, user.0, viewer.org(), args).await?;
    if let Some(meta) = card {
        let _ = state
            .world
            .resolve_message_input(
                meta.message_id,
                Some(meta.agent_id),
                loka_shared::world::INPUT_RESOLUTION_ANSWERED,
                Some(user.0),
            )
            .await;
    }
    Ok(Json(result))
}

pub async fn t3_projects_list(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<Json<T3ProjectsListRpcResult>, ApiError> {
    let (_device, bridge) =
        load_owned_t3_device_and_bridge(&state, user.0, viewer.org(), id).await?;
    let rpc_args = serde_json::to_value(&T3ProjectsListRpcArgs { device_id: id })
        .map_err(|error| internal(error.into()))?;
    let raw = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_PROJECTS_LIST,
            rpc_args,
            std::time::Duration::from_secs(20),
        )
        .await
        .map_err(t3_rpc_error)?;
    let parsed: T3ProjectsListRpcResult = serde_json::from_value(raw).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "invalid_bridge_response",
            format!("Bridge returned invalid project list: {error}"),
        )
    })?;
    Ok(Json(parsed))
}

#[derive(Deserialize)]
pub struct T3ProjectEntriesQuery {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

pub async fn t3_projects_list_entries(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Query(query): Query<T3ProjectEntriesQuery>,
) -> Result<Json<T3ProjectsListEntriesRpcResult>, ApiError> {
    if let Some(rel) = query.path.as_deref() {
        if rel.contains('\0')
            || rel.split(['/', '\\']).any(|segment| segment == "..")
        {
            return Err(problem(
                StatusCode::BAD_REQUEST,
                "invalid_path",
                "Directory path cannot traverse outside the project",
            ));
        }
    }
    let (_device, bridge) =
        load_owned_t3_device_and_bridge(&state, user.0, viewer.org(), id).await?;
    let rpc_args = serde_json::to_value(&T3ProjectsListEntriesRpcArgs {
        device_id: id,
        project_id: query.project_id,
        cwd: query.cwd,
        path: query.path,
    })
    .map_err(|error| internal(error.into()))?;
    let raw = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_PROJECTS_LIST_ENTRIES,
            rpc_args,
            std::time::Duration::from_secs(20),
        )
        .await
        .map_err(t3_rpc_error)?;
    let parsed: T3ProjectsListEntriesRpcResult = serde_json::from_value(raw).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "invalid_bridge_response",
            format!("Bridge returned invalid project entries: {error}"),
        )
    })?;
    Ok(Json(parsed))
}

#[derive(Deserialize)]
pub struct T3DiffQuery {
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub from_turn_count: Option<u64>,
    #[serde(default)]
    pub to_turn_count: Option<u64>,
}

pub async fn t3_thread_diff(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path((id, thread_id)): Path<(Uuid, String)>,
    Query(query): Query<T3DiffQuery>,
) -> Result<Json<T3ThreadDiffRpcResult>, ApiError> {
    let thread_id = thread_id.trim().to_string();
    if thread_id.is_empty() || thread_id.len() > 256 {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_thread_id",
            "Thread id is required",
        ));
    }
    let (_device, bridge) =
        load_owned_t3_device_and_bridge(&state, user.0, viewer.org(), id).await?;
    let rpc_args = serde_json::to_value(&T3ThreadDiffRpcArgs {
        device_id: id,
        thread_id,
        turn_id: query.turn_id,
        from_turn_count: query.from_turn_count,
        to_turn_count: query.to_turn_count,
    })
    .map_err(|error| internal(error.into()))?;
    let raw = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_THREAD_DIFF,
            rpc_args,
            std::time::Duration::from_secs(25),
        )
        .await
        .map_err(t3_rpc_error)?;
    let parsed: T3ThreadDiffRpcResult = serde_json::from_value(raw).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "invalid_bridge_response",
            format!("Bridge returned invalid thread diff: {error}"),
        )
    })?;
    Ok(Json(parsed))
}

pub async fn t3_session_diff(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(session_id): Path<Uuid>,
    Query(query): Query<T3DiffQuery>,
) -> Result<Json<T3ThreadDiffRpcResult>, ApiError> {
    let Some(session) = state
        .world
        .get_session(session_id)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Session not found",
        ));
    };
    let Some(agent) = state
        .world
        .get_agent(session.agent_id)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Session not found",
        ));
    };
    if agent.owner_user_id != Some(user.0) || agent.org_id != Some(viewer.org()) {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Session not found",
        ));
    }
    let session_runner_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT runner_id FROM agent_sessions WHERE id = $1",
    )
    .bind(session_id)
    .fetch_optional(state.world.pool())
    .await
    .map_err(|error| internal(error.into()))?
    .flatten();
    let Some(device_id) = session_runner_id.or(agent.runner_id) else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "This session is not linked to a T3 Code device",
        ));
    };
    let (_device, bridge) =
        load_owned_t3_device_and_bridge(&state, user.0, viewer.org(), device_id).await?;
    let Some(thread_id) = session
        .cli_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(Json(T3ThreadDiffRpcResult {
            thread_id: String::new(),
            turn_id: query.turn_id,
            diff: String::new(),
            files: Vec::new(),
            truncated: false,
        }));
    };
    let rpc_args = serde_json::to_value(&T3ThreadDiffRpcArgs {
        device_id,
        thread_id,
        turn_id: query.turn_id,
        from_turn_count: query.from_turn_count,
        to_turn_count: query.to_turn_count,
    })
    .map_err(|error| internal(error.into()))?;
    let raw = state
        .runner_rpc
        .call(
            bridge.id,
            RPC_CMD_T3_THREAD_DIFF,
            rpc_args,
            std::time::Duration::from_secs(25),
        )
        .await
        .map_err(t3_rpc_error)?;
    let parsed: T3ThreadDiffRpcResult = serde_json::from_value(raw).map_err(|error| {
        problem(
            StatusCode::BAD_GATEWAY,
            "invalid_bridge_response",
            format!("Bridge returned invalid thread diff: {error}"),
        )
    })?;
    Ok(Json(parsed))
}

pub async fn t3_bridged_devices(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Vec<T3BridgedDevice>>, ApiError> {
    authenticate_runner(&state, &headers, Some(runner_id)).await?;
    let devices = state
        .runners
        .list_bridged_t3_devices(runner_id)
        .await
        .map_err(internal)?;
    Ok(Json(devices))
}

pub async fn t3_virtual_heartbeat(
    State(state): State<AppState>,
    Path((bridge_id, device_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(beat): Json<T3VirtualHeartbeat>,
) -> Result<Json<RunnerView>, ApiError> {
    let bridge = authenticate_runner(&state, &headers, Some(bridge_id)).await?;
    let Some((device, newly_needs_repair)) = state
        .runners
        .heartbeat_t3_virtual(bridge.id, device_id, &beat)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "Bridged T3 Code device not found",
        ));
    };
    if !beat.leases.is_empty() {
        let mut leases = beat.leases;
        leases.truncate(64);
        if let Err(error) = state.runners.heartbeat_leases(device_id, &leases).await {
            tracing::warn!(%error, %device_id, "failed to renew bridged T3 leases on virtual heartbeat");
        }
    }
    if newly_needs_repair {
        let _ = state
            .world
            .emit(
                loka_shared::world::NewEvent::new("runner.t3.needs_repair")
                    .payload(json!({
                        "runner_id": device.id,
                        "name": device.name,
                        "owner_user_id": device.owner_user_id,
                        "org_id": device.org_id,
                        "error_code": beat.error_code,
                        "error_message": beat.error_message,
                    })),
                None,
            )
            .await;
    }
    Ok(Json(device))
}

pub async fn t3_virtual_poll(
    State(state): State<AppState>,
    Path((bridge_id, device_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(request): Json<T3VirtualPoll>,
) -> Result<Json<RunnerPolled>, ApiError> {
    let bridge = authenticate_runner(&state, &headers, Some(bridge_id)).await?;
    let Some(device) = state.runners.get_live(device_id).await.map_err(internal)? else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "runner_not_found",
            "Bridged T3 Code device not found",
        ));
    };
    if device.platform != PLATFORM_T3CODE
        || device.bridge_runner_id != Some(bridge.id)
        || device.owner_user_id != bridge.owner_user_id
    {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "bridge_forbidden",
            "This bridge runner does not own the requested T3 Code device",
        ));
    }
    let mut polled = RunnerPolled {
        status: device.status.clone(),
        ..RunnerPolled::default()
    };
    if device.status != "online" || request.kinds.is_empty() {
        return Ok(Json(polled));
    }
    match claim_job(&state, device_id, &request.kinds).await {
        Ok(job) => polled.job = job,
        Err(error) => {
            tracing::warn!(%error, %bridge_id, %device_id, "job claim failed during bridged T3 poll");
            polled.retry = true;
        }
    }
    Ok(Json(polled))
}

pub async fn revoke(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let existing = state
        .runners
        .get_live_in(id, viewer.org())
        .await
        .map_err(internal)?;
    forget_runner(id);
    let stopped = match state.runners.revoke_in(user.0, Some(viewer.org()), id).await.map_err(internal)? {
        RevokeRunner::Revoked(stopped) => stopped,
        RevokeRunner::NotFound => {
            return Err(problem(
                StatusCode::NOT_FOUND,
                "runner_not_found",
                "Runner not found",
            ));
        }
        RevokeRunner::InUse => {
            return Err(problem(
                StatusCode::CONFLICT,
                "runner_in_use",
                "Move this runner's agents before removing the device",
            ));
        }
    };
    if let Some(runner) = existing.filter(|r| r.platform == PLATFORM_T3CODE) {
        if let Some(bridge_id) = runner.bridge_runner_id {
            let rpc = state.runner_rpc.clone();
            if let Ok(args) = serde_json::to_value(&T3UnpairRpcArgs { device_id: id }) {
                tokio::spawn(async move {
                    let _ = rpc
                        .call(
                            bridge_id,
                            RPC_CMD_T3_UNPAIR,
                            args,
                            std::time::Duration::from_secs(5),
                        )
                        .await;
                });
            }
        }
    }
    if !stopped.is_empty() {
        RunnerCoordinator::new(state.db.clone(), state.world.clone())
            .handle_expired(&stopped)
            .await
            .map_err(internal)?;
    }
    Ok(StatusCode::NO_CONTENT)
}
pub async fn get_agent_runner(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(agent_id): Path<Uuid>,
) -> Result<Json<AgentRunner>, ApiError> {
    ensure_agent_owner(&state, user.0, agent_id).await?;
    let runner = state
        .runners
        .agent_runner(user.0, agent_id)
        .await
        .map_err(internal)?;
    Ok(Json(AgentRunner { runner }))
}

pub async fn set_agent_runner(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(agent_id): Path<Uuid>,
    Json(request): Json<AssignRunner>,
) -> Result<Json<AgentRunner>, ApiError> {
    ensure_agent_owner(&state, user.0, agent_id).await?;
    state
        .runners
        .assign_agent(user.0, agent_id, request.runner_id)
        .await
        .map_err(|error| match error {
            AssignRunnerError::AgentNotFound | AssignRunnerError::RunnerNotFound => problem(
                StatusCode::NOT_FOUND,
                "runner_not_found",
                "Agent or runner not found",
            ),
            AssignRunnerError::ActiveHistory => problem(
                StatusCode::CONFLICT,
                "session_handoff_required",
                "This agent already has session history. Move it with an explicit handoff.",
            ),
        })?;
    let runner = state
        .runners
        .agent_runner(user.0, agent_id)
        .await
        .map_err(internal)?;
    Ok(Json(AgentRunner { runner }))
}

pub async fn handoff_agent(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(agent_id): Path<Uuid>,
    Json(request): Json<HandoffRunner>,
) -> Result<Json<AgentRunner>, ApiError> {
    ensure_agent_owner(&state, user.0, agent_id).await?;
    state
        .runners
        .handoff_agent(user.0, agent_id, &request)
        .await
        .map_err(|error| match error {
            HandoffRunnerError::AgentNotFound | HandoffRunnerError::RunnerNotFound => problem(
                StatusCode::NOT_FOUND,
                "runner_not_found",
                "Agent or runner not found",
            ),
            HandoffRunnerError::Busy => problem(
                StatusCode::CONFLICT,
                "agent_busy",
                "Wait for the agent's current inbox or session work to finish, then try the handoff again",
            ),
            HandoffRunnerError::InvalidRequest(message) => {
                problem(StatusCode::BAD_REQUEST, "invalid_handoff", message)
            }
            HandoffRunnerError::Internal(error) => internal(error),
        })?;
    let runner = state
        .runners
        .agent_runner(user.0, agent_id)
        .await
        .map_err(internal)?;
    Ok(Json(AgentRunner { runner }))
}

pub async fn heartbeat(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<RunnerHeartbeat>,
) -> Result<Json<RunnerView>, ApiError> {
    authenticate_runner(&state, &headers, Some(runner_id)).await?;
    Ok(Json(beat(&state, runner_id, &request).await?))
}

type ToldSigning = std::sync::Mutex<Option<std::collections::HashSet<String>>>;

fn claim_signing_notice(told: &ToldSigning, key: &str) -> bool {
    told.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_with(Default::default).insert(key.to_string())
}

fn settle_signing_notice(told: &ToldSigning, key: &str, outcome: &anyhow::Result<SigningNotice>) {
    if matches!(outcome, Ok(SigningNotice::Sent | SigningNotice::AlreadySent | SigningNotice::NothingToSay)) {
        return;
    }
    if let Some(told) = told.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut() {
        told.remove(key);
    }
}

fn tell_signing_problem_once(state: &AppState, view: &RunnerView) {
    static TOLD: ToldSigning = std::sync::Mutex::new(None);
    let Some((key, _)) = loka_shared::readiness::signing_notice(view) else {
        return;
    };
    if !claim_signing_notice(&TOLD, &key) {
        return;
    }
    let world = state.world.clone();
    let view = view.clone();
    tokio::spawn(async move {
        let outcome = world.tell_signing_problem(&view).await;
        if let Err(error) = &outcome {
            tracing::warn!(%error, runner_id = %view.id, "could not tell the owner about commit signing");
        }
        settle_signing_notice(&TOLD, &key, &outcome);
    });
}

async fn beat(state: &AppState, runner_id: Uuid, request: &RunnerHeartbeat) -> Result<RunnerView, ApiError> {
    if !request.capabilities.is_object() {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_capabilities",
            "Runner capabilities must be an object",
        ));
    }
    let held: Vec<Uuid> = request.leases.iter().take(64).copied().collect();
    state
        .runners
        .heartbeat_leases(runner_id, &held)
        .await
        .map_err(internal)?;
    let view = state
        .runners
        .heartbeat(runner_id, &request.capabilities)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            problem(
                StatusCode::CONFLICT,
                "runner_unavailable",
                "Runner is revoked",
            )
        })?;
    tell_signing_problem_once(state, &view);
    match state.runners.set_disk_wait(runner_id, request.disk_low).await {
        Ok(0) => {}
        Ok(runs) => tracing::info!(%runner_id, runs, low = request.disk_low, "Marked queued runs as waiting for disk space or released them"),
        Err(error) => tracing::warn!(%error, %runner_id, "disk wait update failed during runner heartbeat"),
    }
    match state.runners.adopt_stranded(runner_id, None).await {
        Ok(adopted) if !adopted.is_empty() => {
            tracing::info!(%runner_id, count = adopted.len(), "Put agents with no device on this runner");
            state.runner_tx.wake(runner_id);
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "could not place agents on a runner"),
    }
    Ok(view)
}

pub async fn poll(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<RunnerPoll>,
) -> Result<Json<RunnerPolled>, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    let status = match &request.heartbeat {
        Some(heartbeat) => beat(&state, runner_id, heartbeat).await?.status,
        None => runner.status,
    };
    let mut polled = RunnerPolled { status, ..RunnerPolled::default() };
    if request.heartbeat.is_some() && runner.platform == "macos" {
        match state.world.github_feed_runner(runner_id).await {
            Ok(on) => polled.github_feed = Some(on),
            Err(error) => tracing::warn!(%error, %runner_id, "github feed lookup failed during runner poll"),
        }
        match state.runners.device_access(runner_id).await {
            Ok((screen, apps)) => {
                polled.screen = Some(screen);
                polled.apps = Some(apps);
            }
            Err(error) => tracing::warn!(%error, %runner_id, "screen access lookup failed during runner poll"),
        }
    }
    if request.heartbeat.is_some() {
        match state.runners.take_workspace_cleanup(runner_id).await {
            Ok(true) => polled.clean_workspaces = Some(true),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, %runner_id, "workspace cleanup lookup failed during runner poll"),
        }
    }
    if request.heartbeat.is_some() {
        match state.runners.take_cache_cleanup(runner_id).await {
            Ok(true) => polled.clean_caches = Some(true),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, %runner_id, "cache cleanup lookup failed during runner poll"),
        }
    }
    if polled.status == "paused" {
        return Ok(Json(polled));
    }
    let (shell, terminal, job, pr_check) = tokio::join!(
        async { if request.shell { Some(state.runners.claim_shell(runner_id).await) } else { None } },
        async {
            let room = loka_shared::terminal::TerminalRoom { shells: request.terminal, views: request.views };
            if room.any() { Some(state.runners.claim_terminal(runner_id, room).await) } else { None }
        },
        async { if request.kinds.is_empty() { None } else { Some(claim_job(&state, runner_id, &request.kinds).await) } },
        async {
            if request.pr_checks && request.heartbeat.is_some() {
                Some(state.runners.claim_pr_check(runner_id).await)
            } else {
                None
            }
        },
    );
    match shell {
        Some(Ok(claimed)) => polled.shell = claimed.map(shell_job),
        Some(Err(error)) => {
            tracing::warn!(%error, %runner_id, "shell claim failed during runner poll");
            polled.retry = true;
        }
        None => {}
    }
    match terminal {
        Some(Ok(claimed)) => {
            polled.terminal = claimed
        }
        Some(Err(error)) => {
            tracing::warn!(%error, %runner_id, "terminal claim failed during runner poll");
            polled.retry = true;
        }
        None => {}
    }
    match job {
        Some(Ok(job)) => polled.job = job,
        Some(Err(error)) => {
            tracing::warn!(%error, %runner_id, "job claim failed during runner poll");
            polled.retry = true;
        }
        None => {}
    }
    match pr_check {
        Some(Ok(pr_check)) => polled.pr_check = pr_check,
        Some(Err(error)) => {
            tracing::warn!(%error, %runner_id, "PR check claim failed during runner poll");
            polled.retry = true;
        }
        None => {}
    }
    Ok(Json(polled))
}

pub async fn pr_check(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(result): Json<RunnerPrCheckResult>,
) -> Result<StatusCode, ApiError> {
    authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if loka_shared::git_names::validate_repo(&result.repo).is_err()
        || !loka_shared::runners::pr_url_matches(&result.pr_url, &result.repo, result.pr_number)
    {
        return Err(problem(StatusCode::BAD_REQUEST, "invalid_pr", "Pull request does not match the quest repository"));
    }
    let merged = match result.state.as_str() {
        "merged" => true,
        "closed" => false,
        _ => return Err(problem(StatusCode::BAD_REQUEST, "invalid_state", "Pull request state is not final")),
    };
    state
        .world
        .settle_pr_from_runner_observed(result.task_id, &result.pr_url, merged, runner_id, result.observed_at)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize)]
pub struct SlackBatch {
    notifications: Vec<loka_shared::slack::SlackNotification>,
}

pub async fn slack(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(batch): Json<SlackBatch>,
) -> Result<Json<Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if batch.notifications.len() > 50 {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_many_notifications",
            "Send at most 50 Slack notifications at a time",
        ));
    }
    for notification in &batch.notifications {
        notification
            .validate()
            .map_err(|reason| problem(StatusCode::BAD_REQUEST, "invalid_notification", reason))?;
    }
    let mut created = 0;
    for notification in &batch.notifications {
        if state
            .world
            .record_slack_notification(runner.owner_user_id, notification)
            .await
            .map_err(internal)?
            .is_some()
        {
            created += 1;
        }
    }
    Ok(Json(json!({ "created": created })))
}

pub async fn slack_watches(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<loka_shared::slack::SlackWatchTargets>, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    Ok(Json(state.world.slack_watch_targets(runner.owner_user_id).await.map_err(internal)?))
}

#[derive(serde::Deserialize)]
pub struct GithubBatch {
    #[serde(default)]
    notifications: Vec<loka_shared::github_feed::GithubNotification>,
}

pub async fn github(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(batch): Json<GithubBatch>,
) -> Result<Json<Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if runner.platform != "macos" {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "github_feed_desktop_only",
            "The GitHub feed runs only on the owner's Mac",
        ));
    }
    if batch.notifications.len() > loka_shared::github_feed::BATCH_MAX {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_many_notifications",
            "Send at most 100 GitHub notifications at a time",
        ));
    }
    for notification in &batch.notifications {
        notification
            .validate()
            .map_err(|reason| problem(StatusCode::BAD_REQUEST, "invalid_notification", reason))?;
    }
    let recorded = state
        .world
        .record_github(runner.owner_user_id, &batch.notifications)
        .await
        .map_err(internal)?;
    Ok(Json(json!(recorded)))
}

#[derive(serde::Deserialize)]
pub struct WorkspaceTasks {
    #[serde(default)]
    tasks: Vec<Uuid>,
    #[serde(default)]
    sessions: Vec<Uuid>,
    #[serde(default)]
    pressure: bool,
    #[serde(default)]
    idle: bool,
    #[serde(default)]
    prefixes: Vec<String>,
}

pub async fn workspaces(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<WorkspaceTasks>,
) -> Result<Json<Value>, ApiError> {
    authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if !request.prefixes.is_empty() {
        let quests = state.runners.quests_by_prefix(runner_id, &request.prefixes).await.map_err(internal)?;
        let quests: Vec<Value> = quests.into_iter().map(|(prefix, id)| json!({ "prefix": prefix, "id": id })).collect();
        return Ok(Json(json!({ "quests": quests })));
    }
    if !request.sessions.is_empty() {
        let closed = state.runners.closed_sessions(runner_id, &request.sessions).await.map_err(internal)?;
        return Ok(Json(json!({ "closed_sessions": closed })));
    }
    let entries = state
        .runners
        .closed_tasks(runner_id, &request.tasks, request.pressure)
        .await
        .map_err(internal)?;
    let closed: Vec<Uuid> = entries.iter().map(|entry| entry.id).collect();
    let idle = if request.idle {
        state.runners.idle_tasks(runner_id, &request.tasks).await.map_err(internal)?
    } else {
        Vec::new()
    };
    Ok(Json(json!({ "closed": closed, "entries": entries, "idle": idle })))
}

pub async fn disk_low(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    Json(notice): Json<loka_shared::runners::DiskNotice>,
) -> Result<Json<Value>, ApiError> {
    authenticate_runner(&state, &headers, Some(runner_id)).await?;
    let sent = state.runners.warn_disk_low(runner_id, &notice).await.map_err(internal)?;
    Ok(Json(json!({ "sent": sent })))
}

#[derive(Default, serde::Deserialize)]
struct ClaimRequest {
    #[serde(default)]
    kinds: Vec<String>,
}

pub async fn claim(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let request: ClaimRequest = if body.is_empty() {
        ClaimRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if runner.status == "paused" {
        return Err(problem(
            StatusCode::CONFLICT,
            "runner_paused",
            "Runner is paused",
        ));
    }
    match claim_job(&state, runner_id, &request.kinds).await.map_err(internal)? {
        Some(job) => Ok(Json(job).into_response()),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

async fn claim_job(state: &AppState, runner_id: Uuid, kinds: &[String]) -> anyhow::Result<Option<loka_shared::runners::RunnerJob>> {
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
    if kinds.is_empty() || kinds.iter().any(|kind| kind == "turn") {
        coordinator.prepare_turn(runner_id).await?;
    }
    let mcp_token = random_token()?;
    let Some(claimed) = state.runners.claim_kinds(runner_id, &mcp_token, kinds).await? else {
        return Ok(None);
    };
    let lease_id = claimed.lease_id;
    let run_id = claimed.run_id;
    let built_at = std::time::Instant::now();
    match coordinator.build_job(claimed, mcp_token).await {
        Ok(job) => {
            if built_at.elapsed() >= std::time::Duration::from_secs(2) {
                let _ = state.runners.heartbeat_lease(runner_id, lease_id).await;
            }
            if matches!(job.kind.as_str(), "direct" | "task" | "review" | "followup" | "publish") {
                let _ = state
                    .world
                    .emit(
                        loka_shared::world::NewEvent::new("run.started")
                            .agent(job.agent_id)
                            .session(job.session_id)
                            .run(job.run_id)
                            .task(job.task_id)
                            .payload(json!({ "run_kind": job.kind, "quiet": true })),
                        None,
                    )
                    .await;
            }
            Ok(Some(job))
        }
        Err(error) => {
            state.runners.fail_claim(runner_id, lease_id, &error.to_string()).await?;
            coordinator.handle_expired(&[run_id]).await?;
            Err(error)
        }
    }
}

pub async fn stream(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if runner.status == "paused" {
        return Err(problem(
            StatusCode::CONFLICT,
            "runner_paused",
            "Runner is paused",
        ));
    }
    let mut wakes = state.runner_tx.subscribe(runner_id);
    let pending = state.runners.has_work(runner_id).await.map_err(internal)?;
    let event_stream = async_stream::stream! {
        let _open = crate::metrics::Open::new("runner");
        if pending {
            yield Ok::<Event, Infallible>(Event::default().event("wake").data("{}"));
        }
        while wakes.woken().await {
            yield Ok::<Event, Infallible>(Event::default().event("wake").data("{}"));
        }
    };
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-cache, no-transform"),
            (
                axum::http::HeaderName::from_static("x-accel-buffering"),
                "no",
            ),
        ],
        Sse::new(event_stream).keep_alive(KeepAlive::default()),
    ))
}

pub async fn rpc_socket(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if let Err(err) = authenticate_runner(&state, &headers, Some(runner_id)).await {
        return err.into_response();
    }
    let hub = state.runner_rpc.clone();
    upgrade
        .max_message_size(crate::runner_rpc::RPC_FRAME_MAX)
        .max_frame_size(crate::runner_rpc::RPC_FRAME_MAX)
        .on_upgrade(move |socket| crate::runner_rpc::serve_runner(socket, hub, runner_id))
}

pub async fn lease_heartbeat(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let parsed_beat = serde_json::from_slice::<LeaseBeat>(&body).ok();
    let encoded_checkpoint = match parsed_beat.as_ref().and_then(|beat| beat.checkpoint.as_ref()) {
        Some(cp) => {
            if !cp.valid() {
                return Err(problem(
                    StatusCode::BAD_REQUEST,
                    "invalid_checkpoint",
                    "Runner heartbeat checkpoint is invalid",
                ));
            }
            let cp = if cp.partial_output.is_some() {
                let Some(active) = state
                    .runners
                    .lease_for_runner(lease_runner_id, lease_id)
                    .await
                    .map_err(internal)?
                else {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "lease_stopped",
                        "Stop the local job",
                    ));
                };
                let environment = state
                    .world
                    .secrets_for_agent(active.agent_id)
                    .await
                    .map_err(internal)?;
                let redactor = loka_shared::redaction::Redactor::new(environment.values());
                cp.redacted(&redactor)
            } else {
                cp.clone()
            };
            Some(cp.encode().map_err(internal)?)
        }
        None => None,
    };
    let Some(renewed) = state
        .runners
        .heartbeat_lease_with_checkpoint(lease_runner_id, lease_id, encoded_checkpoint.as_deref())
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::CONFLICT,
            "lease_stopped",
            "Stop the local job",
        ));
    };
    let Some(beat) = parsed_beat else {
        return Ok(StatusCode::NO_CONTENT.into_response());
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
            return Ok(Vec::new());
        }
        mark_steered(&state, lease.agent_id, lease.run_id, &beat.delivered).await?;
        if steerable {
            state.world.pending_steers(lease.session_id).await.map_err(internal)
        } else {
            Ok(Vec::new())
        }
    };
    let keys = async { state.world.key_version(lease.agent_id).await.map_err(internal) };
    let apps = async {
        if matches!(lease.kind.as_str(), "task" | "followup") {
            state.world.apps_allowed_for_run(lease.run_id).await.map(Some).map_err(internal)
        } else {
            Ok(None)
        }
    };
    let work_run = matches!(lease.kind.as_str(), "task" | "followup" | "direct" | "quick" | "review");
    let grants = async {
        if !work_run {
            return Ok(None);
        }
        Ok::<_, ApiError>(match state.world.host_grants_for_run(lease.run_id).await {
            Ok(grants) => grants.map(|grants| grants.commands),
            Err(error) => {
                tracing::warn!(error = %error, "Could not load host grants for a lease heartbeat");
                None
            }
        })
    };
    let repo = async {
        if !matches!(lease.kind.as_str(), "task" | "followup" | "review") {
            return Ok((None, None));
        }
        Ok::<_, ApiError>(match state.world.task_repo_for_run(lease.run_id).await {
            Ok(Some((repo, base_branch))) => (Some(repo), base_branch),
            Ok(None) => (None, None),
            Err(error) => {
                tracing::warn!(error = %error, "Could not load task repository for a lease heartbeat");
                (None, None)
            }
        })
    };
    let command_rules = async {
        if !work_run {
            return Ok(None);
        }
        Ok::<_, ApiError>(match state.world.command_policy_for_agent(lease.agent_id).await {
            Ok(policy) => Some(policy),
            Err(error) => {
                tracing::warn!(error = %error, "Could not load command rules for a lease heartbeat");
                None
            }
        })
    };
    let persistent_deadline_at = async {
        if !matches!(lease.kind.as_str(), "task" | "followup") {
            return Ok(None);
        }
        Ok::<_, ApiError>(match state.world.task_persistent_deadline_for_run(lease.run_id).await {
            Ok(deadline) => deadline,
            Err(error) => {
                tracing::warn!(error = %error, "Could not load persistent deadline for a lease heartbeat");
                None
            }
        })
    };
    let (steers, keys, apps, host_grants, (repo, base_branch), command_rules, persistent_deadline_at) =
        tokio::try_join!(steering, keys, apps, grants, repo, command_rules, persistent_deadline_at)?;
    Ok(Json(LeaseSteers {
        steers,
        timeout_secs,
        keys: Some(keys),
        apps,
        host_grants,
        repo,
        base_branch,
        command_rules,
        persistent_deadline_at,
    })
    .into_response())
}

pub async fn claim_host_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((lease_id, grant)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let Some(renewed) = state.runners.heartbeat_lease(lease_runner_id, lease_id).await.map_err(internal)? else {
        return Err(problem(StatusCode::CONFLICT, "lease_stopped", "Stop the local job"));
    };
    let claimed = state.world.claim_host_grant(renewed.lease.run_id, grant).await.map_err(internal)?;
    Ok(Json(serde_json::json!({ "claimed": claimed })))
}

async fn mark_steered(state: &AppState, agent_id: Uuid, run_id: Uuid, delivered: &[Uuid]) -> Result<(), ApiError> {
    let mut delivered: Vec<Uuid> = delivered.iter().take(50).copied().collect();
    let mut seen = std::collections::HashSet::new();
    delivered.retain(|id| seen.insert(*id));
    let marked = state.world.mark_steered_many(&delivered, run_id).await.map_err(internal)?;
    for followup in delivered.iter().filter(|id| marked.contains(id)) {
        let _ = state
            .world
            .emit(
                loka_shared::world::NewEvent::new("run.steered")
                    .agent(agent_id)
                    .payload(json!({ "run_id": run_id, "followup_id": followup })),
                None,
            )
            .await;
    }
    Ok(())
}

pub async fn events(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<RunnerEvents>,
) -> Result<StatusCode, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    if request.events.len() > 100 {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "too_many_events",
            "Send at most 100 runner events at a time",
        ));
    }
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let lease = state
        .runners
        .lease_for_runner(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::CONFLICT, "lease_stopped", "Stop the local job"))?;
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
    coordinator
        .ingest_events(&lease, request.events)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn live(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<loka_shared::live_stream::RunnerLiveFrames>,
) -> Result<StatusCode, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    if request.frames.len() > loka_shared::live_stream::MAX_BATCH_FRAMES {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "too_many_live_frames",
            "Send at most 20 live frames at a time",
        ));
    }
    if request
        .frames
        .iter()
        .any(|frame| frame.delta.len() > loka_shared::live_stream::MAX_FRAME_BYTES)
    {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "live_frame_too_large",
            "Live frame exceeds size cap",
        ));
    }
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let lease = state
        .runners
        .lease_for_runner(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::CONFLICT, "lease_stopped", "Stop the local job"))?;
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
    coordinator
        .broadcast_live(&lease, request.frames)
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
pub async fn runtime_request(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(report): Json<T3RuntimeRequestReport>,
) -> Result<Json<Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    let req_id = report.request_id.trim();
    if req_id.is_empty() || req_id.len() > 256 {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_runtime_request",
            "Runtime request id is required",
        ));
    }
    if !matches!(
        report.kind.as_str(),
        "command_execution" | "file_change" | "user_input"
    ) {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_runtime_request",
            "Unsupported runtime request kind",
        ));
    }
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let lease = state
        .runners
        .lease_for_runner(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::CONFLICT, "lease_stopped", "Stop the local job"))?;
    let Some(agent) = state
        .world
        .get_agent(lease.agent_id)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "agent_not_found",
            "Agent not found",
        ));
    };
    let task_id = state
        .world
        .get_session(lease.session_id)
        .await
        .map_err(internal)?
        .and_then(|s| s.task_id);
    let (message_id, already_exists) = state
        .world
        .post_t3_runtime_request(
            &agent,
            lease_runner_id,
            lease.lease_id,
            lease.run_id,
            lease.session_id,
            task_id,
            &report,
        )
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "message_id": message_id,
        "already_exists": already_exists,
    })))
}

pub async fn clear_runtime_requests(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<T3RuntimeRequestClear>,
) -> Result<Json<Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let owns_lease = state
        .runners
        .lease_state(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
        .is_some();
    if !owns_lease {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "lease_not_found",
            "Lease not found for this runner",
        ));
    }
    let cleared = state
        .world
        .clear_t3_runtime_requests(Some(lease_id), None, &body.request_ids)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "cleared": cleared.len() })))
}

pub async fn complete(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(completion): Json<RunnerCompletion>,
) -> Result<Response, ApiError> {
    let runner = authenticate_runner(&state, &headers, None).await?;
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
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_completion",
            "Runner completion contains invalid usage or session data",
        ));
    }
    let lease_runner_id = state
        .runners
        .resolve_lease_runner(runner.id, lease_id)
        .await
        .map_err(internal)?
        .unwrap_or(runner.id);
    let Some(submission) = state.runners.lease_for_submission(lease_runner_id, lease_id).await.map_err(internal)? else {
        match state.runners.lease_state(lease_runner_id, lease_id).await {
            Ok(Some(lease)) => tracing::warn!(
                %lease_id,
                runner = %lease_runner_id,
                lease_status = %lease.lease_status,
                run_status = %lease.run_status,
                kind = %lease.kind,
                cause = ?lease.cause,
                stopped_by = ?lease.stop_requested_by,
                error = ?lease.error,
                settled_secs_ago = ?lease.settled_secs_ago,
                "Runner completion was stale"
            ),
            Ok(None) => tracing::warn!(%lease_id, runner = %lease_runner_id, "Runner completion named an unknown lease"),
            Err(error) => tracing::warn!(%error, %lease_id, "Could not read a stale lease"),
        }
        let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
        if let Err(error) = coordinator.keep_late_spend(lease_runner_id, lease_id, &completion).await {
            tracing::warn!(error = %format!("{error:#}"), %lease_id, "Could not keep the spend of a completion that arrived after its run was closed");
            return Err(problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "late_spend_failed",
                "The spend of a stopped run could not be saved yet, try again",
            ));
        }
        return Err(problem(StatusCode::CONFLICT, "lease_stopped", "Completion is stale"));
    };
    mark_steered(&state, submission.agent_id, submission.run_id, &completion.steered).await?;
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());
    let completion = coordinator
        .redact_completion(&submission, &completion)
        .await
        .map_err(internal)?;
    let encoded = serde_json::to_vec(&completion).map_err(|error| internal(error.into()))?;
    let completion_hash = digest::digest(&digest::SHA256, &encoded);
    match state
        .runners
        .begin_completion(lease_runner_id, lease_id, completion_hash.as_ref(), &completion)
        .await
        .map_err(internal)?
    {
        BeginCompletion::AlreadyCompleted => return Ok(StatusCode::OK.into_response()),
        BeginCompletion::Busy => {
            return Err(problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "completion_in_progress",
                "Completion is already being applied",
            ))
        }
        BeginCompletion::Conflict => {
            return Err(problem(
                StatusCode::CONFLICT,
                "lease_stopped",
                "Completion is stale or does not match",
            ))
        }
        BeginCompletion::Begun => {}
    }
    let lease = state
        .runners
        .lease_for_completion(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::CONFLICT, "lease_stopped", "Completion is stale"))?;
    if let Err(error) = coordinator.complete(&lease, &completion).await {
        return Err(internal(error));
    }
    if !state
        .runners
        .finish_completion(lease_runner_id, lease_id)
        .await
        .map_err(internal)?
    {
        return Err(problem(
            StatusCode::CONFLICT,
            "lease_stopped",
            "Completion was cancelled",
        ));
    }
    state.runner_tx.wake(lease_runner_id);
    if lease_runner_id != runner.id {
        state.runner_tx.wake(runner.id);
    }
    if let Err(error) = state.runners.apply_pending_move(lease.agent_id).await {
        tracing::error!(%error, agent_id = %lease.agent_id, "failed to apply pending device move");
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn mcp(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> Result<Response, ApiError> {
    let token = authorization(&headers, "RunnerMcp")?;
    let lease = state
        .runners
        .lease_for_mcp(token)
        .await
        .map_err(internal)?
        .filter(|lease| lease.lease_id == lease_id)
        .ok_or_else(|| {
            problem(
                StatusCode::UNAUTHORIZED,
                "invalid_mcp_lease",
                "MCP lease is invalid",
            )
    })?;
    let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone())
        .with_transcripts(crate::routes::world::transcript_fetcher(state.clone()));
    match coordinator.mcp(&lease, &message).await.map_err(internal)? {
        Some(response) => Ok(Json(response).into_response()),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

#[derive(serde::Deserialize)]
pub struct MediaQuery {
    name: Option<String>,
}

pub async fn media(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<MediaQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let token = authorization(&headers, "RunnerMcp")?;
    let lease = state
        .runners
        .lease_for_mcp(token)
        .await
        .map_err(internal)?
        .filter(|lease| lease.lease_id == lease_id && matches!(lease.kind.as_str(), "task" | "followup" | "turn" | "direct" | "quick"))
        .ok_or_else(|| problem(StatusCode::UNAUTHORIZED, "invalid_mcp_lease", "MCP lease is invalid"))?;
    let agent = state
        .world
        .get_agent(lease.agent_id)
        .await
        .map_err(internal)?
        .filter(|agent| lease.owner_user_id.is_some() && agent.owner_user_id == lease.owner_user_id)
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "agent_not_found", "The agent is gone"))?;
    let name = q.name.unwrap_or_default();
    match state.world.store_agent_media(&agent, &name, &bytes).await {
        Ok(up) => Ok((StatusCode::CREATED, Json(json!({ "id": up.id, "mime": up.mime, "name": up.name }))).into_response()),
        Err(error) => Err(problem(StatusCode::UNPROCESSABLE_ENTITY, "media_refused", error.to_string())),
    }
}

#[derive(serde::Deserialize)]
pub struct MediaRollbackBody {
    ids: Vec<Uuid>,
}

pub async fn media_rollback(
    State(state): State<AppState>,
    Path(lease_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<MediaRollbackBody>,
) -> Result<Response, ApiError> {
    let token = authorization(&headers, "RunnerMcp")?;
    let lease = state
        .runners
        .lease_for_mcp(token)
        .await
        .map_err(internal)?
        .filter(|lease| lease.lease_id == lease_id && matches!(lease.kind.as_str(), "task" | "followup" | "turn" | "direct" | "quick"))
        .ok_or_else(|| problem(StatusCode::UNAUTHORIZED, "invalid_mcp_lease", "MCP lease is invalid"))?;
    let agent = state
        .world
        .get_agent(lease.agent_id)
        .await
        .map_err(internal)?
        .filter(|agent| lease.owner_user_id.is_some() && agent.owner_user_id == lease.owner_user_id)
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "agent_not_found", "The agent is gone"))?;
    let rolled_back = state.world.rollback_agent_media(&agent, &body.ids).await.map_err(internal)?;
    Ok(Json(json!({ "rolled_back": rolled_back })).into_response())
}

pub async fn lease_upload(
    State(state): State<AppState>,
    Path((lease_id, upload_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let token = authorization(&headers, "RunnerMcp")?;
    let lease = state
        .runners
        .lease_for_mcp(token)
        .await
        .map_err(internal)?
        .filter(|lease| lease.lease_id == lease_id && matches!(lease.kind.as_str(), "task" | "followup"))
        .ok_or_else(|| problem(StatusCode::UNAUTHORIZED, "invalid_mcp_lease", "MCP lease is invalid"))?;
    let agent = state
        .world
        .get_agent(lease.agent_id)
        .await
        .map_err(internal)?
        .filter(|agent| lease.owner_user_id.is_some() && agent.owner_user_id == lease.owner_user_id)
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "agent_not_found", "The agent is gone"))?;
    let owner_user_id = lease
        .owner_user_id
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "agent_not_found", "The agent is gone"))?;
    let viewer = loka_shared::access::Viewer {
        user: owner_user_id,
        org: agent.org_id,
        role: loka_shared::access::Role::Write,
        org_role: None,
        instance_admin: false,
    };
    let (mime, bytes) = state
        .world
        .upload_for_viewer(upload_id, &viewer)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "upload_not_found", "No upload with that id is visible to your owner"))?;
    if bytes.len() > loka_shared::media::MAX_VIDEO {
        return Err(problem(StatusCode::PAYLOAD_TOO_LARGE, "upload_too_large", "The upload is larger than 25 MB"));
    }
    let name = state.world.upload_name(upload_id).await.map_err(internal)?.unwrap_or_default();
    Ok(Json(json!({ "id": upload_id, "name": name, "mime": mime, "data_base64": base64::engine::general_purpose::STANDARD.encode(bytes) })).into_response())
}

const RUNNER_AUTH_TTL: std::time::Duration = std::time::Duration::from_secs(10);
const RUNNER_AUTH_MAX: usize = 4096;

type AuthKey = (Option<Uuid>, Vec<u8>);

static RUNNER_AUTH: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<AuthKey, (RunnerView, std::time::Instant)>>> =
    std::sync::LazyLock::new(Default::default);

fn cached_runner(key: &AuthKey) -> Option<RunnerView> {
    let cache = RUNNER_AUTH.lock().unwrap_or_else(|e| e.into_inner());
    cache.get(key).filter(|(_, at)| at.elapsed() < RUNNER_AUTH_TTL).map(|(runner, _)| runner.clone())
}

fn remember_runner(key: AuthKey, runner: &RunnerView) {
    let mut cache = RUNNER_AUTH.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= RUNNER_AUTH_MAX {
        cache.retain(|_, (_, at)| at.elapsed() < RUNNER_AUTH_TTL);
        if cache.len() >= RUNNER_AUTH_MAX {
            cache.clear();
        }
    }
    cache.insert(key, (runner.clone(), std::time::Instant::now()));
}

pub(crate) fn forget_runner(id: Uuid) {
    RUNNER_AUTH.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (runner, _)| runner.id != id);
}

pub(crate) async fn authenticate_runner(
    state: &AppState,
    headers: &HeaderMap,
    expected: Option<Uuid>,
) -> Result<RunnerView, ApiError> {
    let token = authorization(headers, "Runner")?;
    let key = (expected, loka_shared::runners::token_hash(token));
    let found = match cached_runner(&key) {
        Some(runner) => Some(runner),
        None => {
            let fresh = match expected {
                Some(id) => state.runners.authenticate(id, token).await,
                None => state.runners.authenticate_token(token).await,
            }
            .map_err(internal)?;
            if let Some(runner) = &fresh {
                remember_runner(key, runner);
            }
            fresh
        }
    };
    let runner = found.ok_or_else(|| {
        problem(
            StatusCode::UNAUTHORIZED,
            "invalid_runner",
            "Runner credential is invalid",
        )
    })?;
    if expected.is_some_and(|id| id != runner.id) {
        return Err(problem(
            StatusCode::UNAUTHORIZED,
            "invalid_runner",
            "Runner credential is invalid",
        ));
    }
    Ok(runner)
}

fn authorization<'a>(headers: &'a HeaderMap, scheme: &str) -> Result<&'a str, ApiError> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            problem(
                StatusCode::UNAUTHORIZED,
                "missing_authorization",
                "Authorization is required",
            )
        })?;
    value
        .strip_prefix(scheme)
        .and_then(|value| value.strip_prefix(' '))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            problem(
                StatusCode::UNAUTHORIZED,
                "invalid_authorization",
                "Authorization scheme is invalid",
            )
        })
}

pub async fn shell_claim(
    State(state): State<AppState>,
    Path(runner_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if runner.status == "paused" {
        return Err(problem(
            StatusCode::CONFLICT,
            "runner_paused",
            "Runner is paused",
        ));
    }
    let Some(claimed) = state
        .runners
        .claim_shell(runner_id)
        .await
        .map_err(internal)?
    else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    Ok(Json(shell_job(claimed)).into_response())
}

fn shell_job(claimed: loka_shared::shell::ClaimedShell) -> loka_shared::shell::ShellJob {
    let shell = claimed
        .shell
        .as_deref()
        .and_then(|raw| loka_shared::shell::validate_shell(raw).ok().flatten())
        .map(str::to_string);
    loka_shared::shell::ShellJob {
        id: claimed.id,
        command: claimed.command,
        workspace_key: format!("agents/{}", claimed.agent_id),
        timeout_secs: loka_shared::shell::shell_timeout(),
        shell,
    }
}

pub async fn shell_output(
    State(state): State<AppState>,
    Path((runner_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(request): Json<loka_shared::shell::ShellOutput>,
) -> Result<Json<Value>, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if request.chunk.len() > 64 * 1024 {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "chunk_too_large",
            "Send output in smaller chunks",
        ));
    }
    match state
        .runners
        .append_shell_output(runner.id, run_id, &request.chunk)
        .await
        .map_err(internal)?
    {
        Some(cancel) => Ok(Json(json!({ "cancel": cancel }))),
        None => Err(problem(
            StatusCode::CONFLICT,
            "shell_stopped",
            "Stop the shell command",
        )),
    }
}

pub async fn shell_finish(
    State(state): State<AppState>,
    Path((runner_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(mut finish): Json<loka_shared::shell::ShellFinish>,
) -> Result<StatusCode, ApiError> {
    let runner = authenticate_runner(&state, &headers, Some(runner_id)).await?;
    if !matches!(finish.status.as_str(), "done" | "failed" | "cancelled") {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "invalid_status",
            "Shell finish status must be done, failed or cancelled",
        ));
    }
    if finish.output.chars().count() > loka_shared::shell::OUTPUT_CAP {
        let keep: String = finish
            .output
            .chars()
            .skip(finish.output.chars().count() - loka_shared::shell::OUTPUT_CAP)
            .collect();
        finish.output = keep;
        finish.truncated = true;
    }
    let Some(ended) = state
        .runners
        .finish_shell(runner.id, run_id, &finish)
        .await
        .map_err(internal)?
    else {
        return Err(problem(
            StatusCode::CONFLICT,
            "shell_stopped",
            "Shell run is not running anymore",
        ));
    };
    crate::routes::shell::announce_shell_end(&state, &ended).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn ensure_agent_owner(
    state: &AppState,
    user_id: Uuid,
    agent_id: Uuid,
) -> Result<(), ApiError> {
    let agent = state
        .world
        .get_agent(agent_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| problem(StatusCode::NOT_FOUND, "agent_not_found", "Agent not found"))?;
    if agent.owner_user_id != Some(user_id) {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "agent_not_found",
            "Agent not found",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod signing_notice_tests {
    use super::*;

    #[test]
    fn a_signing_notice_is_remembered_once_sent_and_retried_only_without_a_main_agent_or_on_errors() {
        let told: ToldSigning = std::sync::Mutex::new(None);
        assert!(claim_signing_notice(&told, "runner:loka"));
        assert!(!claim_signing_notice(&told, "runner:loka"), "a notice in flight is not sent twice");
        settle_signing_notice(&told, "runner:loka", &Ok(SigningNotice::NoMainAgent));
        assert!(claim_signing_notice(&told, "runner:loka"), "no main agent yet, so the next heartbeat tries again");
        settle_signing_notice(&told, "runner:loka", &Err(anyhow::anyhow!("database away")));
        assert!(claim_signing_notice(&told, "runner:loka"), "an error is retried on the next heartbeat");
        settle_signing_notice(&told, "runner:loka", &Ok(SigningNotice::Sent));
        assert!(!claim_signing_notice(&told, "runner:loka"), "a sent notice is remembered");
        assert!(claim_signing_notice(&told, "runner:unset"));
        settle_signing_notice(&told, "runner:unset", &Ok(SigningNotice::AlreadySent));
        assert!(!claim_signing_notice(&told, "runner:unset"), "a notice another replica or an earlier process sent is remembered");
        assert!(claim_signing_notice(&told, "other:unset"));
        settle_signing_notice(&told, "other:unset", &Ok(SigningNotice::NothingToSay));
        assert!(!claim_signing_notice(&told, "other:unset"), "nothing to say is not retried every heartbeat");
    }
}

#[cfg(test)]
mod runner_lease_route_tests {
    use super::*;
    use axum::routing::post;
    use loka_shared::runners::{RunnerCompletion, RunnerUsage};

    async fn test_state(url: &str) -> anyhow::Result<AppState> {
        let db = loka_shared::db::Database::connect(url).await?;
        let pool = db.pool().clone();
        Ok(AppState {
            db,
            config: crate::config::ApiConfig {
                repos: vec![],
                backends: indexmap::IndexMap::new(),
                skills: vec![],
                mcp_servers: vec![],
            },
            world: loka_shared::world::WorldStore::new(pool.clone()),
            runners: loka_shared::runners::RunnerStore::new(pool),
            world_tx: tokio::sync::broadcast::channel(8).0,
            signal_tx: tokio::sync::broadcast::channel(8).0,
            runner_tx: crate::runner_wakes::RunnerWakes::default(),
            term: crate::terminal::TermHub::new(),
            runner_rpc: crate::runner_rpc::RpcHub::new("test".into(), None),
        })
    }

    fn runner_router(state: AppState, owner: Uuid) -> axum::Router {
        axum::Router::new()
            .route("/runners/{id}/claim", post(claim))
            .route("/runners/{id}/heartbeat", post(heartbeat))
            .route("/runners/leases/{lease_id}/heartbeat", post(lease_heartbeat))
            .route("/runners/leases/{lease_id}/complete", post(complete))
            .route("/world/agents/{id}/runner/handoff", post(handoff_agent))
            .layer(axum::Extension(UserId(owner)))
            .with_state(state)
    }

    async fn spawn_router(app: axum::Router) -> anyhow::Result<(String, tokio::task::JoinHandle<()>)> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok((format!("http://{addr}"), handle))
    }

    struct Fixture {
        owner: Uuid,
        runner_id: Uuid,
        runner_token: String,
        agent_id: Uuid,
        session_id: Uuid,
        run_id: Uuid,
        workspace: String,
    }

    async fn setup_fixture(state: &AppState) -> anyhow::Result<Fixture> {
        let pool = state.db.pool();
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'RunOwn', 'write', $2) RETURNING id",
        )
        .bind(format!("runner-route-{tag}@example.test"))
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
            .bind(loka_shared::orgs::DEFAULT_ORG)
            .bind(owner)
            .execute(pool)
            .await?;
        let registered = state
            .runners
            .register(owner, &CreateRunner { name: format!("Mac-{tag}"), platform: "macos".into() })
            .await?;
        let runner_id = registered.runner.id;
        let runner_token = registered.token;
        let workspace = format!("agents/runner-route-{tag}");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, 'RunnerAgent', 'claude', 'sonnet', $2, $3, $4) RETURNING id",
        )
        .bind(format!("runner-route-{tag}"))
        .bind(owner)
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .bind(runner_id)
        .fetch_one(pool)
        .await?;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, status, backend, model, working_dir, runner_id)
             VALUES ($1, 'direct', 'active', 'claude', 'sonnet', $2, $3) RETURNING id",
        )
        .bind(agent_id)
        .bind(&workspace)
        .bind(runner_id)
        .fetch_one(pool)
        .await?;
        let run = state
            .world
            .create_run(loka_shared::world::NewRun {
                session_id,
                agent_id,
                task_id: None,
                kind: "direct",
                prompt: "say ok",
                request: None,
                fork_from: None,
                status: "queued",
                timeout_secs: 300,
            })
            .await?;
        Ok(Fixture {
            owner,
            runner_id,
            runner_token,
            agent_id,
            session_id,
            run_id: run.id,
            workspace,
        })
    }

    fn ok_completion(workspace_key: &str, output: &str) -> RunnerCompletion {
        RunnerCompletion {
            output: output.into(),
            session_id: Some("cli-session-1".into()),
            cost_usd: 0.01,
            exit_code: 0,
            usage: RunnerUsage { input_tokens: 100, output_tokens: 20, ..RunnerUsage::default() },
            error: None,
            workspace_key: workspace_key.into(),
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            checkpoint: None,
            steered: Vec::new(),
            retryable: false,
            work_summary: None,
            context_sent: None,
            published_head: None,
            transcript_span: None,
            verify_result: None,
            compaction: None,
        }
    }

    #[tokio::test]
    async fn runner_claim_heartbeat_stale_409_and_duplicate_completion_idempotency() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let fx = setup_fixture(&state).await?;
        let (base, server) = spawn_router(runner_router(state.clone(), fx.owner)).await?;
        let client = reqwest::Client::new();
        let auth = format!("Runner {}", fx.runner_token);

        let unauth = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, "Runner wrong-token")
            .send()
            .await?;
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let claimed_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(claimed_resp.status(), StatusCode::OK);
        let job: loka_shared::runners::RunnerJob = claimed_resp.json().await?;
        assert_eq!(job.run_id, fx.run_id);
        assert_eq!(job.agent_id, fx.agent_id);
        assert_eq!(job.session_id, fx.session_id);

        let empty_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(empty_resp.status(), StatusCode::NO_CONTENT);

        sqlx::query("UPDATE runner_leases SET expires_at = NOW() + INTERVAL '5 seconds' WHERE id = $1")
            .bind(job.lease_id)
            .execute(state.db.pool())
            .await?;
        let before_hb: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT expires_at FROM runner_leases WHERE id = $1")
            .bind(job.lease_id)
            .fetch_one(state.db.pool())
            .await?;

        let hb_resp = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "steer": true, "delivered": [] }))
            .send()
            .await?;
        assert_eq!(hb_resp.status(), StatusCode::OK);
        let hb_body: Value = hb_resp.json().await?;
        assert!(hb_body.get("keys").is_some());
        let after_hb: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT expires_at FROM runner_leases WHERE id = $1")
            .bind(job.lease_id)
            .fetch_one(state.db.pool())
            .await?;
        assert!(after_hb > before_hb, "lease heartbeat must extend expires_at");

        let completion = ok_completion(&fx.workspace, "done cleanly");
        let first_done = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&completion)
            .send()
            .await?;
        assert_eq!(first_done.status(), StatusCode::NO_CONTENT);

        let dup_done = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&completion)
            .send()
            .await?;
        assert_eq!(dup_done.status(), StatusCode::OK);

        let mismatch_done = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&ok_completion(&fx.workspace, "different output"))
            .send()
            .await?;
        assert_eq!(mismatch_done.status(), StatusCode::CONFLICT);

        let stale_hb = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "steer": true, "delivered": [] }))
            .send()
            .await?;
        assert_eq!(stale_hb.status(), StatusCode::CONFLICT);
        let stale_body: Value = stale_hb.json().await?;
        assert_eq!(stale_body["error"], "lease_stopped");

        sqlx::query("UPDATE world_runners SET status = 'paused' WHERE id = $1")
            .bind(fx.runner_id)
            .execute(state.db.pool())
            .await?;
        forget_runner(fx.runner_id);
        let paused_claim = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(paused_claim.status(), StatusCode::CONFLICT);

        server.abort();
        Ok(())
    }

    async fn setup_quest_fixture(state: &AppState) -> anyhow::Result<(Fixture, Uuid)> {
        let pool = state.db.pool();
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'QuestOwn', 'write', $2) RETURNING id",
        )
        .bind(format!("runner-quest-{tag}@example.test"))
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
            .bind(loka_shared::orgs::DEFAULT_ORG)
            .bind(owner)
            .execute(pool)
            .await?;
        let registered = state
            .runners
            .register(owner, &CreateRunner { name: format!("MacQ-{tag}"), platform: "macos".into() })
            .await?;
        let runner_id = registered.runner.id;
        let runner_token = registered.token;
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, 'QuestAgent', 'claude', 'sonnet', $2, $3, $4) RETURNING id",
        )
        .bind(format!("runner-quest-{tag}"))
        .bind(owner)
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .bind(runner_id)
        .fetch_one(pool)
        .await?;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (user_id, assigned_agent_id, title, description, status)
             VALUES ($1, $2, 'Checkpoint test quest', 'Do resilient work', 'in_progress') RETURNING id",
        )
        .bind(owner)
        .bind(agent_id)
        .fetch_one(pool)
        .await?;
        let workspace = format!("tasks/{task_id}/repo");
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, task_id, role, status, backend, model, working_dir, runner_id)
             VALUES ($1, $2, 'task', 'active', 'claude', 'sonnet', $3, $4) RETURNING id",
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(&workspace)
        .bind(runner_id)
        .fetch_one(pool)
        .await?;
        let run = state
            .world
            .create_run(loka_shared::world::NewRun {
                session_id,
                agent_id,
                task_id: Some(task_id),
                kind: "task",
                prompt: "Run the resilient task",
                request: None,
                fork_from: None,
                status: "queued",
                timeout_secs: 600,
            })
            .await?;
        Ok((
            Fixture {
                owner,
                runner_id,
                runner_token,
                agent_id,
                session_id,
                run_id: run.id,
                workspace,
            },
            task_id,
        ))
    }

    #[tokio::test]
    async fn lease_heartbeat_persists_checkpoint_atomically_and_rejects_stale_lease() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let fx = setup_fixture(&state).await?;
        let (base, server) = spawn_router(runner_router(state.clone(), fx.owner)).await?;
        let client = reqwest::Client::new();
        let auth = format!("Runner {}", fx.runner_token);

        let claimed_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(claimed_resp.status(), StatusCode::OK);
        let job: loka_shared::runners::RunnerJob = claimed_resp.json().await?;

        let first_cp = loka_shared::runners::RunCheckpoint {
            cli_session_id: Some("cli-hb-1".into()),
            workspace_key: fx.workspace.clone(),
            last_tool_seq: 5,
            git_head: Some("abcdef1234567890".into()),
            partial_output: Some("step 5 complete".into()),
            interrupted: false,
        };
        let hb1 = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&loka_shared::runners::LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: Some(first_cp.clone()),
            })
            .send()
            .await?;
        assert_eq!(hb1.status(), StatusCode::OK);
        let stored1: Option<String> = sqlx::query_scalar("SELECT checkpoint FROM session_runs WHERE id = $1")
            .bind(fx.run_id)
            .fetch_one(state.db.pool())
            .await?;
        let parsed1 = loka_shared::runners::RunCheckpoint::parse(stored1.as_deref().expect("checkpoint saved"))
            .expect("valid stored checkpoint");
        assert_eq!(parsed1, first_cp);

        let second_cp = loka_shared::runners::RunCheckpoint {
            cli_session_id: Some("cli-hb-1".into()),
            workspace_key: fx.workspace.clone(),
            last_tool_seq: 9,
            git_head: Some("1234567890abcdef".into()),
            partial_output: Some("step 9 complete".into()),
            interrupted: false,
        };
        let hb2 = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&loka_shared::runners::LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: Some(second_cp.clone()),
            })
            .send()
            .await?;
        assert_eq!(hb2.status(), StatusCode::OK);

        let bad_hb = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&loka_shared::runners::LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: Some(loka_shared::runners::RunCheckpoint {
                    cli_session_id: Some("cli-hb-1".into()),
                    workspace_key: fx.workspace.clone(),
                    last_tool_seq: 10,
                    git_head: Some("not-a-hex-sha!".into()),
                    partial_output: None,
                    interrupted: false,
                }),
            })
            .send()
            .await?;
        assert_eq!(bad_hb.status(), StatusCode::BAD_REQUEST);

        let done_resp = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&ok_completion(&fx.workspace, "all done"))
            .send()
            .await?;
        assert_eq!(done_resp.status(), StatusCode::NO_CONTENT);

        let stale_cp = loka_shared::runners::RunCheckpoint {
            cli_session_id: Some("cli-stale".into()),
            workspace_key: fx.workspace.clone(),
            last_tool_seq: 99,
            git_head: Some("ffffffffffffffff".into()),
            partial_output: Some("should not overwrite".into()),
            interrupted: false,
        };
        let stale_hb = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&loka_shared::runners::LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: Some(stale_cp),
            })
            .send()
            .await?;
        assert_eq!(stale_hb.status(), StatusCode::CONFLICT);
        let stored_after: Option<String> = sqlx::query_scalar("SELECT checkpoint FROM session_runs WHERE id = $1")
            .bind(fx.run_id)
            .fetch_one(state.db.pool())
            .await?;
        let parsed_after = loka_shared::runners::RunCheckpoint::parse(stored_after.as_deref().expect("checkpoint kept"))
            .expect("valid stored checkpoint");
        assert_eq!(parsed_after, second_cp, "stale heartbeat must never overwrite session_runs.checkpoint");

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn wind_down_completion_preserves_checkpoint_and_resumes_cleanly_without_duplicate_events() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let (fx, task_id) = setup_quest_fixture(&state).await?;
        let (base, server) = spawn_router(runner_router(state.clone(), fx.owner)).await?;
        let client = reqwest::Client::new();
        let auth = format!("Runner {}", fx.runner_token);

        let claimed_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["task"] }))
            .send()
            .await?;
        assert_eq!(claimed_resp.status(), StatusCode::OK);
        let job: loka_shared::runners::RunnerJob = claimed_resp.json().await?;

        let cp = loka_shared::runners::RunCheckpoint {
            cli_session_id: Some("cli-wind-down-42".into()),
            workspace_key: fx.workspace.clone(),
            last_tool_seq: 4,
            git_head: Some("aabbccdd11223344".into()),
            partial_output: Some("Finished step 4 before wind-down".into()),
            interrupted: true,
        };
        let interrupted = RunnerCompletion {
            output: "Finished step 4 before wind-down".into(),
            session_id: Some("cli-wind-down-42".into()),
            cost_usd: 0.0,
            exit_code: 1,
            usage: RunnerUsage::default(),
            error: Some(loka_shared::runners::RUNNER_INTERRUPTED_ERROR.into()),
            workspace_key: fx.workspace.clone(),
            pr_url: None,
            pr_number: None,
            publish_pr_state: None,
            checked_pr_url: None,
            publish_pr_checked_at: None,
            checkpoint: Some(cp.encode()?),
            steered: Vec::new(),
            retryable: true,
            work_summary: None,
            context_sent: None,
            published_head: None,
            transcript_span: None,
            verify_result: None,
            compaction: None,
        };
        let first_done = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&interrupted)
            .send()
            .await?;
        assert_eq!(first_done.status(), StatusCode::NO_CONTENT);

        let replay_done = client
            .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&interrupted)
            .send()
            .await?;
        assert_eq!(replay_done.status(), StatusCode::OK);

        let (sess_cli, sess_status): (Option<String>, String) = sqlx::query_as(
            "SELECT cli_session_id, status FROM agent_sessions WHERE id = $1",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(sess_cli.as_deref(), Some("cli-wind-down-42"));
        assert_eq!(sess_status, "active");

        let task_status: String = sqlx::query_scalar("SELECT status FROM agent_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(state.db.pool())
            .await?;
        assert_eq!(task_status, "in_progress");

        let (failed_events, retrying_events): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE type = 'run.failed'),
                    COUNT(*) FILTER (WHERE type = 'run.retrying')
             FROM world_events WHERE session_id = $1",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(failed_events, 0, "resumed wind-down must not emit a terminal run.failed event");
        assert_eq!(retrying_events, 1, "replayed wind-down completion must emit run.retrying once");

        let resumed_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["task", "followup"] }))
            .send()
            .await?;
        assert_eq!(resumed_resp.status(), StatusCode::OK);
        let resumed_job: loka_shared::runners::RunnerJob = resumed_resp.json().await?;
        assert_eq!(resumed_job.kind, "followup");
        assert_eq!(resumed_job.cli_session_id.as_deref(), Some("cli-wind-down-42"));
        assert!(resumed_job.resume);
        assert!(!resumed_job.fork);
        assert_eq!(resumed_job.workspace.key, fx.workspace);
        assert!(resumed_job.prompt.contains("step 4"));
        assert!(resumed_job.prompt.contains("aabbccdd1122"));

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn expire_stale_with_saved_checkpoint_recovers_bounded_times_then_fails_cleanly() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let (fx, task_id) = setup_quest_fixture(&state).await?;
        let (base, server) = spawn_router(runner_router(state.clone(), fx.owner)).await?;
        let client = reqwest::Client::new();
        let auth = format!("Runner {}", fx.runner_token);
        let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());

        let max_recoveries = loka_shared::runners::MAX_CHECKPOINT_RECOVERIES as usize;
        for attempt in 0..=max_recoveries {
            let claimed_resp = client
                .post(format!("{base}/runners/{}/claim", fx.runner_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&json!({ "kinds": ["task", "followup"] }))
                .send()
                .await?;
            assert_eq!(claimed_resp.status(), StatusCode::OK, "attempt {attempt} should be claimable");
            let job: loka_shared::runners::RunnerJob = claimed_resp.json().await?;
            if attempt > 0 {
                assert_eq!(job.kind, "followup");
                assert_eq!(job.cli_session_id.as_deref(), Some("cli-crash-recovery-9"));
                assert!(job.resume);
                assert!(!job.fork);
            }

            let cp = loka_shared::runners::RunCheckpoint {
                cli_session_id: Some("cli-crash-recovery-9".into()),
                workspace_key: fx.workspace.clone(),
                last_tool_seq: (attempt as u64 + 1) * 3,
                git_head: Some("cafebabe12345678".into()),
                partial_output: Some(format!("progress on attempt {attempt}")),
                interrupted: false,
            };
            let hb = client
                .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&loka_shared::runners::LeaseBeat {
                    steer: false,
                    delivered: Vec::new(),
                    checkpoint: Some(cp),
                })
                .send()
                .await?;
            assert_eq!(hb.status(), StatusCode::OK);

            sqlx::query("UPDATE world_runners SET last_seen_at = NOW() WHERE id = $1")
                .bind(fx.runner_id)
                .execute(state.db.pool())
                .await?;
            sqlx::query("UPDATE runner_leases SET expires_at = NOW() - INTERVAL '120 seconds' WHERE id = $1")
                .bind(job.lease_id)
                .execute(state.db.pool())
                .await?;
            let expired = state.runners.expire_stale().await?;
            assert!(expired.contains(&job.run_id));
            coordinator.handle_expired(&expired).await?;

            let saved_cli: Option<String> = sqlx::query_scalar(
                "SELECT cli_session_id FROM agent_sessions WHERE id = $1",
            )
            .bind(fx.session_id)
            .fetch_one(state.db.pool())
            .await?;
            assert_eq!(saved_cli.as_deref(), Some("cli-crash-recovery-9"));
        }

        let queued_after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND status = 'queued'",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(queued_after, 0, "crash loop must stop after MAX_CHECKPOINT_RECOVERIES");

        let recovery_runs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND retry_cause = $2",
        )
        .bind(fx.session_id)
        .bind(loka_shared::runners::CHECKPOINT_RECOVERY_CAUSE)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(recovery_runs, loka_shared::runners::MAX_CHECKPOINT_RECOVERIES);

        let task_status: String = sqlx::query_scalar("SELECT status FROM agent_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(state.db.pool())
            .await?;
        assert_eq!(task_status, "failed");

        let failed_events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM world_events WHERE session_id = $1 AND type = 'run.failed'",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(failed_events, 1, "exhausted recovery must emit run.failed exactly once");

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn repeated_update_pauses_resume_without_limit_and_completed_run_resets_recovery_budget() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let (fx, task_id) = setup_quest_fixture(&state).await?;
        let (base, server) = spawn_router(runner_router(state.clone(), fx.owner)).await?;
        let client = reqwest::Client::new();
        let auth = format!("Runner {}", fx.runner_token);
        let coordinator = RunnerCoordinator::new(state.db.clone(), state.world.clone());

        for update_round in 0..3 {
            let claimed_resp = client
                .post(format!("{base}/runners/{}/claim", fx.runner_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&json!({ "kinds": ["task", "followup"] }))
                .send()
                .await?;
            assert_eq!(claimed_resp.status(), StatusCode::OK, "update round {update_round} must claim");
            let job: loka_shared::runners::RunnerJob = claimed_resp.json().await?;
            if update_round > 0 {
                assert_eq!(job.kind, "followup");
                assert_eq!(job.cli_session_id.as_deref(), Some("cli-update-chain"));
                assert!(job.resume);
                assert!(!job.fork);
            }

            let cp = loka_shared::runners::RunCheckpoint {
                cli_session_id: Some("cli-update-chain".into()),
                workspace_key: fx.workspace.clone(),
                last_tool_seq: update_round + 1,
                git_head: Some("1122334455667788".into()),
                partial_output: Some(format!("paused for update {update_round}")),
                interrupted: true,
            };
            let completion = RunnerCompletion {
                output: format!("paused for update {update_round}"),
                session_id: Some("cli-update-chain".into()),
                cost_usd: 0.0,
                exit_code: 1,
                usage: RunnerUsage::default(),
                error: Some(loka_shared::run_causes::UPDATE_PAUSE.into()),
                workspace_key: fx.workspace.clone(),
                pr_url: None,
                pr_number: None,
                publish_pr_state: None,
                checked_pr_url: None,
                publish_pr_checked_at: None,
                checkpoint: Some(cp.encode()?),
                steered: Vec::new(),
                retryable: true,
                work_summary: None,
                context_sent: None,
                published_head: None,
                transcript_span: None,
            verify_result: None,
            compaction: None,
            };
            let done = client
                .post(format!("{base}/runners/leases/{}/complete", job.lease_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&completion)
                .send()
                .await?;
            assert_eq!(done.status(), StatusCode::NO_CONTENT);
        }

        let (update_retries, cp_retries): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE retry_cause = 'update'),
                    COUNT(*) FILTER (WHERE retry_cause = $2)
             FROM session_runs WHERE session_id = $1",
        )
        .bind(fx.session_id)
        .bind(loka_shared::runners::CHECKPOINT_RECOVERY_CAUSE)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(update_retries, 3, "three consecutive update pauses must all resume");
        assert_eq!(cp_retries, 0, "update pauses must not consume checkpoint_recovery budget");

        let failed_events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM world_events WHERE session_id = $1 AND type = 'run.failed'",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(failed_events, 0);

        let after_updates = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["task", "followup"] }))
            .send()
            .await?;
        assert_eq!(after_updates.status(), StatusCode::OK);
        let job: loka_shared::runners::RunnerJob = after_updates.json().await?;
        assert_eq!(job.cli_session_id.as_deref(), Some("cli-update-chain"));

        let cp = loka_shared::runners::RunCheckpoint {
            cli_session_id: Some("cli-update-chain".into()),
            workspace_key: fx.workspace.clone(),
            last_tool_seq: 10,
            git_head: Some("abcdef0123456789".into()),
            partial_output: Some("before first crash".into()),
            interrupted: false,
        };
        let hb = client
            .post(format!("{base}/runners/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&loka_shared::runners::LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: Some(cp),
            })
            .send()
            .await?;
        assert_eq!(hb.status(), StatusCode::OK);
        sqlx::query("UPDATE world_runners SET last_seen_at = NOW() WHERE id = $1")
            .bind(fx.runner_id)
            .execute(state.db.pool())
            .await?;
        sqlx::query("UPDATE runner_leases SET expires_at = NOW() - INTERVAL '120 seconds' WHERE id = $1")
            .bind(job.lease_id)
            .execute(state.db.pool())
            .await?;
        let expired = state.runners.expire_stale().await?;
        coordinator.handle_expired(&expired).await?;

        let recovered_resp = client
            .post(format!("{base}/runners/{}/claim", fx.runner_id))
            .header(axum::http::header::AUTHORIZATION, &auth)
            .json(&json!({ "kinds": ["task", "followup"] }))
            .send()
            .await?;
        assert_eq!(recovered_resp.status(), StatusCode::OK);
        let recovered_job: loka_shared::runners::RunnerJob = recovered_resp.json().await?;
        assert_eq!(recovered_job.cli_session_id.as_deref(), Some("cli-update-chain"));

        sqlx::query("UPDATE runner_leases SET status = 'completed', finished_at = NOW() WHERE id = $1")
            .bind(recovered_job.lease_id)
            .execute(state.db.pool())
            .await?;
        sqlx::query("UPDATE session_runs SET status = 'completed', output = 'step done', finished_at = NOW() WHERE id = $1")
            .bind(recovered_job.run_id)
            .execute(state.db.pool())
            .await?;

        let later = state
            .world
            .create_run(loka_shared::world::NewRun {
                session_id: fx.session_id,
                agent_id: fx.agent_id,
                task_id: Some(task_id),
                kind: "followup",
                prompt: "Continue later work",
                request: None,
                fork_from: None,
                status: "queued",
                timeout_secs: 600,
            })
            .await?;
        assert!(later.id != recovered_job.run_id);

        let max_recoveries = loka_shared::runners::MAX_CHECKPOINT_RECOVERIES as usize;
        for attempt in 0..max_recoveries {
            let next_claim = client
                .post(format!("{base}/runners/{}/claim", fx.runner_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&json!({ "kinds": ["followup"] }))
                .send()
                .await?;
            assert_eq!(next_claim.status(), StatusCode::OK, "post-completion crash {attempt} must recover");
            let later_job: loka_shared::runners::RunnerJob = next_claim.json().await?;
            let hb = client
                .post(format!("{base}/runners/leases/{}/heartbeat", later_job.lease_id))
                .header(axum::http::header::AUTHORIZATION, &auth)
                .json(&loka_shared::runners::LeaseBeat {
                    steer: false,
                    delivered: Vec::new(),
                    checkpoint: Some(loka_shared::runners::RunCheckpoint {
                        cli_session_id: Some("cli-update-chain".into()),
                        workspace_key: fx.workspace.clone(),
                        last_tool_seq: 20 + attempt as u64,
                        git_head: Some("abcdef0123456789".into()),
                        partial_output: None,
                        interrupted: false,
                    }),
                })
                .send()
                .await?;
            assert_eq!(hb.status(), StatusCode::OK);
            sqlx::query("UPDATE world_runners SET last_seen_at = NOW() WHERE id = $1")
                .bind(fx.runner_id)
                .execute(state.db.pool())
                .await?;
            sqlx::query("UPDATE runner_leases SET expires_at = NOW() - INTERVAL '120 seconds' WHERE id = $1")
                .bind(later_job.lease_id)
                .execute(state.db.pool())
                .await?;
            let expired = state.runners.expire_stale().await?;
            coordinator.handle_expired(&expired).await?;
        }

        let queued_now: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND status = 'queued'",
        )
        .bind(fx.session_id)
        .fetch_one(state.db.pool())
        .await?;
        assert_eq!(queued_now, 1, "completed run must reset consecutive recovery budget so full MAX_CHECKPOINT_RECOVERIES apply again");

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn t3_pair_repair_retry_revoke_virtual_bridge_and_org_isolation() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let tag = Uuid::new_v4().simple().to_string();
        let org_a: Uuid = sqlx::query_scalar(
            "INSERT INTO orgs (slug, name) VALUES ($1, 'T3 Org A') RETURNING id",
        )
        .bind(format!("t3a-{}", &tag[..10]))
        .fetch_one(state.db.pool())
        .await?;
        let org_b: Uuid = sqlx::query_scalar(
            "INSERT INTO orgs (slug, name) VALUES ($1, 'T3 Org B') RETURNING id",
        )
        .bind(format!("t3b-{}", &tag[..10]))
        .fetch_one(state.db.pool())
        .await?;

        let owner_a: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'OwnerA', 'write', $2) RETURNING id",
        )
        .bind(format!("t3-own-a-{tag}@example.test"))
        .bind(org_a)
        .fetch_one(state.db.pool())
        .await?;
        let member_a: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'MemberA', 'write', $2) RETURNING id",
        )
        .bind(format!("t3-mem-a-{tag}@example.test"))
        .bind(org_a)
        .fetch_one(state.db.pool())
        .await?;
        let owner_b: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'OwnerB', 'write', $2) RETURNING id",
        )
        .bind(format!("t3-own-b-{tag}@example.test"))
        .bind(org_b)
        .fetch_one(state.db.pool())
        .await?;

        sqlx::query(
            "INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner'), ($1, $3, 'member'), ($4, $5, 'owner')",
        )
        .bind(org_a)
        .bind(owner_a)
        .bind(member_a)
        .bind(org_b)
        .bind(owner_b)
        .execute(state.db.pool())
        .await?;

        let bridge = state
            .runners
            .register(
                owner_a,
                &CreateRunner {
                    name: format!("Mac-Bridge-{tag}"),
                    platform: "macos".into(),
                },
            )
            .await?;
        state
            .runners
            .heartbeat(bridge.runner.id, &serde_json::json!({ "platform": "macos" }))
            .await?;

        let (rpc_conn, mut rpc_rx) = state.runner_rpc.register_runner(bridge.runner.id);
        let rpc_hub = std::sync::Arc::clone(&state.runner_rpc);
        let bridge_id = bridge.runner.id;
        let seen_rpcs: std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_rpcs_task = std::sync::Arc::clone(&seen_rpcs);
        let rpc_responder = tokio::spawn(async move {
            while let Some(frame_text) = rpc_rx.recv().await {
                let frame: serde_json::Value = serde_json::from_str(&frame_text).unwrap();
                let id = frame["id"].as_u64().unwrap();
                let cmd = frame["cmd"].as_str().unwrap().to_string();
                let args = frame["args"].clone();
                seen_rpcs_task.lock().unwrap().push((cmd.clone(), args));
                let ok = match cmd.as_str() {
                    RPC_CMD_T3_PAIR => serde_json::json!({
                        "environment_id": "env-remote-1",
                        "label": "Remote GPU Box",
                        "server_version": "0.9.1",
                        "capabilities": {
                            "backends": { "claude": true, "codex": true },
                            "access_token": "MUST-NOT-PERSIST-TOKEN",
                            "dpop_pkcs8_b64": "MUST-NOT-PERSIST-KEY"
                        },
                        "projects": [{ "id": "proj-1", "name": "world", "path": "/srv/world" }]
                    }),
                    RPC_CMD_T3_REPAIR => serde_json::json!({
                        "environment_id": "env-remote-2",
                        "label": "Remote GPU Box",
                        "server_version": "0.9.2",
                        "capabilities": { "backends": { "claude": true } },
                        "projects": [{ "id": "proj-1", "name": "world", "path": "/srv/world" }]
                    }),
                    RPC_CMD_T3_RETRY => serde_json::json!({ "retried": true }),
                    RPC_CMD_T3_UNPAIR => serde_json::json!({ "unpaired": true }),
                    _ => serde_json::json!({}),
                };
                let reply = serde_json::json!({ "id": id, "ok": ok }).to_string();
                rpc_hub.on_runner_frame(bridge_id, rpc_conn, &reply);
            }
        });

        let viewer_owner_a = loka_shared::access::Viewer {
            user: owner_a,
            role: loka_shared::access::Role::Write,
            org: Some(org_a),
            org_role: Some(loka_shared::orgs::OrgRole::Owner),
            instance_admin: false,
        };
        let viewer_member_a = loka_shared::access::Viewer {
            user: member_a,
            role: loka_shared::access::Role::Write,
            org: Some(org_a),
            org_role: Some(loka_shared::orgs::OrgRole::Member),
            instance_admin: false,
        };
        let viewer_owner_b = loka_shared::access::Viewer {
            user: owner_b,
            role: loka_shared::access::Role::Write,
            org: Some(org_b),
            org_role: Some(loka_shared::orgs::OrgRole::Owner),
            instance_admin: false,
        };
        let forbidden = t3_pair(
            State(state.clone()),
            axum::Extension(UserId(member_a)),
            axum::Extension(viewer_member_a),
            Json(T3PairRequest {
                bridge_runner_id: bridge.runner.id,
                pairing_url: Some("https://gpu.tailnet.ts.net/pair?code=pair-secret-code".into()),
                pairing_code: None,
                name: None,
            }),
        )
        .await;
        assert_eq!(forbidden.unwrap_err().0, StatusCode::FORBIDDEN);

        let (status, Json(paired)) = t3_pair(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Json(T3PairRequest {
                bridge_runner_id: bridge.runner.id,
                pairing_url: Some(
                    "t3 pair --tailscale -> https://gpu.tailnet.ts.net/pair?code=pair-secret-code"
                        .into(),
                ),
                pairing_code: None,
                name: None,
            }),
        )
        .await
        .expect("org owner pair must succeed");
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(paired.platform, PLATFORM_T3CODE);
        assert_eq!(paired.org_id, Some(org_a));
        assert_eq!(paired.bridge_runner_id, Some(bridge.runner.id));
        assert_eq!(paired.remote_url.as_deref(), Some("https://gpu.tailnet.ts.net"));
        assert_eq!(paired.remote_environment_id.as_deref(), Some("env-remote-1"));
        assert_eq!(paired.status, "online");
        assert!(paired.capabilities.get("access_token").is_none());
        assert!(paired.capabilities.get("dpop_pkcs8_b64").is_none());

        let cross_repair = t3_repair(
            State(state.clone()),
            axum::Extension(UserId(owner_b)),
            axum::Extension(viewer_owner_b.clone()),
            Path(paired.id),
            Json(T3RepairRequest {
                pairing_url: None,
                pairing_code: Some("other-code".into()),
                bridge_runner_id: None,
            }),
        )
        .await;
        assert_eq!(cross_repair.unwrap_err().0, StatusCode::NOT_FOUND);

        let cross_retry = t3_retry(
            State(state.clone()),
            axum::Extension(UserId(owner_b)),
            axum::Extension(viewer_owner_b.clone()),
            Path(paired.id),
        )
        .await;
        assert_eq!(cross_retry.unwrap_err().0, StatusCode::NOT_FOUND);

        let app = axum::Router::new()
            .route("/runner/{id}/t3/devices", axum::routing::get(t3_bridged_devices))
            .route("/runner/{id}/t3/{device}/heartbeat", post(t3_virtual_heartbeat))
            .route("/runner/{id}/t3/{device}/poll", post(t3_virtual_poll))
            .route("/leases/{lease_id}/heartbeat", post(lease_heartbeat))
            .route("/leases/{lease_id}/live", post(live))
            .route("/leases/{lease_id}/complete", post(complete))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let client = reqwest::Client::new();
        let base = format!("http://{addr}");
        let bridge_auth = format!("Runner {}", bridge.token);

        let list_res = client
            .get(format!("{base}/runner/{}/t3/devices", bridge.runner.id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .send()
            .await?;
        assert_eq!(list_res.status(), StatusCode::OK);
        let devices: Vec<T3BridgedDevice> = list_res.json().await?;
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, paired.id);

        let hb_offline = client
            .post(format!(
                "{base}/runner/{}/t3/{}/heartbeat",
                bridge.runner.id, paired.id
            ))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&T3VirtualHeartbeat {
                online: false,
                error_code: Some("auth_expired".into()),
                error_message: Some("30-day session expired".into()),
                capabilities: serde_json::json!({}),
                projects: Vec::new(),
                remote_environment_id: None,
                leases: Vec::new(),
            })
            .send()
            .await?;
        assert_eq!(hb_offline.status(), StatusCode::OK);
        let offline_view = state.runners.get_live_in(paired.id, org_a).await?.unwrap();
        assert_eq!(offline_view.status, "offline");
        assert_eq!(offline_view.capabilities["t3_status"], serde_json::json!("needs_repair"));
        assert_eq!(offline_view.capabilities["t3_error_code"], serde_json::json!("auth_expired"));

        let Json(repaired) = t3_repair(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
            Json(T3RepairRequest {
                pairing_url: None,
                pairing_code: Some("repair-secret-code".into()),
                bridge_runner_id: None,
            }),
        )
        .await
        .expect("re-pair must succeed and preserve device id");
        assert_eq!(repaired.id, paired.id);
        assert_eq!(repaired.status, "online");
        assert_eq!(repaired.remote_environment_id.as_deref(), Some("env-remote-2"));
        assert!(repaired.capabilities.get("t3_error").is_none());

        let Json(retried) = t3_retry(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
        )
        .await
        .expect("retry must succeed");
        assert_eq!(retried["ok"], serde_json::json!(true));

        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, 'T3Agent', 'claude', 'sonnet', $2, $3, $4) RETURNING id",
        )
        .bind(format!("t3-agent-{tag}"))
        .bind(owner_a)
        .bind(org_a)
        .bind(paired.id)
        .fetch_one(state.db.pool())
        .await?;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, status, backend, model, working_dir, runner_id)
             VALUES ($1, 'direct', 'active', 'claude', 'sonnet', 'world', $2) RETURNING id",
        )
        .bind(agent_id)
        .bind(paired.id)
        .fetch_one(state.db.pool())
        .await?;
        let run = state
            .world
            .create_run(loka_shared::world::NewRun {
                session_id,
                agent_id,
                task_id: None,
                kind: "direct",
                prompt: "Hello over bridged T3",
                request: None,
                fork_from: None,
                status: "queued",
                timeout_secs: 300,
            })
            .await?;

        let poll_res = client
            .post(format!(
                "{base}/runner/{}/t3/{}/poll",
                bridge.runner.id, paired.id
            ))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&serde_json::json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(poll_res.status(), StatusCode::OK);
        let polled: RunnerPolled = poll_res.json().await?;
        let job = polled.job.expect("virtual poll must claim queued run");
        assert_eq!(job.run_id, run.id);
        assert_eq!(job.runner_id, paired.id);

        let lease_hb = client
            .post(format!("{base}/leases/{}/heartbeat", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&LeaseBeat {
                steer: false,
                delivered: Vec::new(),
                checkpoint: None,
            })
            .send()
            .await?;
        assert_eq!(lease_hb.status(), StatusCode::OK);

        let done_res = client
            .post(format!("{base}/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&RunnerCompletion {
                output: "Done via T3".into(),
                session_id: Some("t3-thread-1".into()),
                cost_usd: 0.01,
                exit_code: 0,
                usage: loka_shared::runners::RunnerUsage::default(),
                error: None,
                workspace_key: "world".into(),
                pr_url: None,
                pr_number: None,
                publish_pr_state: None,
                checked_pr_url: None,
                publish_pr_checked_at: None,
                checkpoint: None,
                steered: Vec::new(),
                retryable: false,
                work_summary: None,
                context_sent: None,
                published_head: None,
                transcript_span: None,
                verify_result: None,
                compaction: None,
            })
            .send()
            .await?;
        assert_eq!(done_res.status(), StatusCode::NO_CONTENT);

        let in_use = revoke(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
        )
        .await;
        assert_eq!(in_use.unwrap_err().0, StatusCode::CONFLICT);

        sqlx::query("UPDATE agent_profiles SET runner_id = NULL WHERE id = $1")
            .bind(agent_id)
            .execute(state.db.pool())
            .await?;

        let revoke_status = revoke(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a),
            Path(paired.id),
        )
        .await
        .expect("revoke must succeed");
        assert_eq!(revoke_status, StatusCode::NO_CONTENT);

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if seen_rpcs
                .lock()
                .unwrap()
                .iter()
                .any(|(c, _)| c == RPC_CMD_T3_UNPAIR)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let rpcs = seen_rpcs.lock().unwrap().clone();
        let cmds: Vec<&str> = rpcs.iter().map(|(c, _)| c.as_str()).collect();
        assert!(cmds.contains(&RPC_CMD_T3_PAIR));
        assert!(cmds.contains(&RPC_CMD_T3_REPAIR));
        assert!(cmds.contains(&RPC_CMD_T3_RETRY));
        assert!(cmds.contains(&RPC_CMD_T3_UNPAIR));

        let raw_caps: String = sqlx::query_scalar(
            "SELECT capabilities::text FROM world_runners WHERE id = $1",
        )
        .bind(paired.id)
        .fetch_one(state.db.pool())
        .await?;
        assert!(!raw_caps.contains("MUST-NOT-PERSIST"));
        assert!(!raw_caps.contains("pair-secret-code"));
        assert!(!raw_caps.contains("repair-secret-code"));


        rpc_responder.abort();
        server.abort();
        Ok(())
    }
    #[tokio::test]
    async fn t3_runtime_requests_remote_folders_thread_diff_and_org_isolation() -> anyhow::Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let state = test_state(&url).await?;
        let tag = Uuid::new_v4().simple().to_string();
        let org_a: Uuid = sqlx::query_scalar(
            "INSERT INTO orgs (slug, name) VALUES ($1, 'T3P3 Org A') RETURNING id",
        )
        .bind(format!("t3p3a-{}", &tag[..10]))
        .fetch_one(state.db.pool())
        .await?;
        let org_b: Uuid = sqlx::query_scalar(
            "INSERT INTO orgs (slug, name) VALUES ($1, 'T3P3 Org B') RETURNING id",
        )
        .bind(format!("t3p3b-{}", &tag[..10]))
        .fetch_one(state.db.pool())
        .await?;

        let owner_a: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'OwnerA', 'write', $2) RETURNING id",
        )
        .bind(format!("t3p3-own-a-{tag}@example.test"))
        .bind(org_a)
        .fetch_one(state.db.pool())
        .await?;
        let member_a: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'MemberA', 'write', $2) RETURNING id",
        )
        .bind(format!("t3p3-mem-a-{tag}@example.test"))
        .bind(org_a)
        .fetch_one(state.db.pool())
        .await?;
        let owner_b: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'OwnerB', 'write', $2) RETURNING id",
        )
        .bind(format!("t3p3-own-b-{tag}@example.test"))
        .bind(org_b)
        .fetch_one(state.db.pool())
        .await?;

        sqlx::query(
            "INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner'), ($1, $3, 'member'), ($4, $5, 'owner')",
        )
        .bind(org_a)
        .bind(owner_a)
        .bind(member_a)
        .bind(org_b)
        .bind(owner_b)
        .execute(state.db.pool())
        .await?;

        let bridge = state
            .runners
            .register(
                owner_a,
                &CreateRunner {
                    name: format!("Mac-Bridge-P3-{tag}"),
                    platform: "macos".into(),
                },
            )
            .await?;
        state
            .runners
            .heartbeat(bridge.runner.id, &serde_json::json!({ "platform": "macos" }))
            .await?;

        let (rpc_conn, mut rpc_rx) = state.runner_rpc.register_runner(bridge.runner.id);
        let rpc_hub = std::sync::Arc::clone(&state.runner_rpc);
        let bridge_id = bridge.runner.id;
        let seen_rpcs: std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_rpcs_task = std::sync::Arc::clone(&seen_rpcs);
        let rpc_responder = tokio::spawn(async move {
            while let Some(frame_text) = rpc_rx.recv().await {
                let frame: serde_json::Value = serde_json::from_str(&frame_text).unwrap();
                let id = frame["id"].as_u64().unwrap();
                let cmd = frame["cmd"].as_str().unwrap().to_string();
                let args = frame["args"].clone();
                seen_rpcs_task.lock().unwrap().push((cmd.clone(), args));
                let ok = match cmd.as_str() {
                    RPC_CMD_T3_PAIR => serde_json::json!({
                        "environment_id": "env-p3-1",
                        "label": "Remote GPU Box",
                        "server_version": "0.19.0",
                        "capabilities": { "backends": { "claude": true } },
                        "projects": [{ "id": "proj-1", "name": "world", "cwd": "/srv/world" }]
                    }),
                    RPC_CMD_T3_PROJECTS_LIST => serde_json::json!({
                        "projects": [{ "id": "proj-1", "name": "world", "cwd": "/srv/world" }]
                    }),
                    RPC_CMD_T3_PROJECTS_LIST_ENTRIES => serde_json::json!({
                        "project_id": "proj-1",
                        "cwd": "/srv/world",
                        "path": "",
                        "entries": [
                            { "path": "src", "name": "src", "kind": "dir" },
                            { "path": "Cargo.toml", "name": "Cargo.toml", "kind": "file", "size": 512 }
                        ],
                        "truncated": false
                    }),
                    RPC_CMD_T3_THREAD_DIFF => serde_json::json!({
                        "thread_id": "t3-thread-99",
                        "diff": "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1,2 @@\n pub fn a() {}\n+pub fn b() {}\n",
                        "files": [{ "path": "src/lib.rs", "status": "modified", "additions": 1, "deletions": 0 }],
                        "truncated": false
                    }),
                    RPC_CMD_T3_RUNTIME_REQUEST_RESPOND => serde_json::json!({
                        "ok": true,
                        "already_resolved": false
                    }),
                    _ => serde_json::json!({}),
                };
                let reply = serde_json::json!({ "id": id, "ok": ok }).to_string();
                rpc_hub.on_runner_frame(bridge_id, rpc_conn, &reply);
            }
        });

        let viewer_owner_a = loka_shared::access::Viewer {
            user: owner_a,
            role: loka_shared::access::Role::Write,
            org: Some(org_a),
            org_role: Some(loka_shared::orgs::OrgRole::Owner),
            instance_admin: false,
        };
        let viewer_member_a = loka_shared::access::Viewer {
            user: member_a,
            role: loka_shared::access::Role::Write,
            org: Some(org_a),
            org_role: Some(loka_shared::orgs::OrgRole::Member),
            instance_admin: false,
        };
        let viewer_owner_b = loka_shared::access::Viewer {
            user: owner_b,
            role: loka_shared::access::Role::Write,
            org: Some(org_b),
            org_role: Some(loka_shared::orgs::OrgRole::Owner),
            instance_admin: false,
        };

        let (_, Json(paired)) = t3_pair(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Json(T3PairRequest {
                pairing_url: Some("https://devbox.tailnet.ts.net".into()),
                pairing_code: Some("pair-p3-code".into()),
                bridge_runner_id: bridge.runner.id,
                name: Some("DevBox P3".into()),
            }),
        )
        .await
        .expect("t3_pair must succeed");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, 'T3P3Agent', 'claude', 'sonnet', $2, $3, $4) RETURNING id",
        )
        .bind(format!("t3p3-agent-{tag}"))
        .bind(owner_a)
        .bind(org_a)
        .bind(paired.id)
        .fetch_one(state.db.pool())
        .await?;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, status, backend, model, working_dir, runner_id)
             VALUES ($1, 'direct', 'active', 'claude', 'sonnet', 'world', $2) RETURNING id",
        )
        .bind(agent_id)
        .bind(paired.id)
        .fetch_one(state.db.pool())
        .await?;
        let _run = state
            .world
            .create_run(loka_shared::world::NewRun {
                session_id,
                agent_id,
                task_id: None,
                kind: "direct",
                prompt: "Run checks",
                request: None,
                fork_from: None,
                status: "queued",
                timeout_secs: 300,
            })
            .await?;

        let app = axum::Router::new()
            .route("/runner/{runner_id}/t3/{device_id}/poll", axum::routing::post(t3_virtual_poll))
            .route("/leases/{lease_id}/runtime-request", axum::routing::post(runtime_request))
            .route("/leases/{lease_id}/runtime-request/clear", axum::routing::post(clear_runtime_requests))
            .route("/leases/{lease_id}/complete", axum::routing::post(complete))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();
        let bridge_auth = format!("Runner {}", bridge.token);

        let poll_res = client
            .post(format!("{base}/runner/{}/t3/{}/poll", bridge.runner.id, paired.id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&serde_json::json!({ "kinds": ["direct"] }))
            .send()
            .await?;
        assert_eq!(poll_res.status(), StatusCode::OK);
        let polled: RunnerPolled = poll_res.json().await?;
        let job = polled.job.expect("virtual poll must claim queued run");

        let report_payload = T3RuntimeRequestReport {
            request_id: "req-db-1".into(),
            kind: "command_execution".into(),
            thread_id: "t3-thread-99".into(),
            run_id: Some("t3-run-1".into()),
            title: Some("Run command".into()),
            detail: Some("Run unit tests".into()),
            command: Some("cargo test".into()),
            path: None,
            diff: None,
            choices: Vec::new(),
            questions: Vec::new(),
        };
        let rr1 = client
            .post(format!("{base}/leases/{}/runtime-request", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&report_payload)
            .send()
            .await?;
        assert_eq!(rr1.status(), StatusCode::OK);
        let rr1_body: serde_json::Value = rr1.json().await?;
        assert_eq!(rr1_body["already_exists"], serde_json::json!(false));
        let card_id_1 = rr1_body["message_id"].as_str().unwrap().to_string();

        let rr1_dup = client
            .post(format!("{base}/leases/{}/runtime-request", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&report_payload)
            .send()
            .await?;
        assert_eq!(rr1_dup.status(), StatusCode::OK);
        let rr1_dup_body: serde_json::Value = rr1_dup.json().await?;
        assert_eq!(rr1_dup_body["already_exists"], serde_json::json!(true));
        assert_eq!(rr1_dup_body["message_id"].as_str().unwrap(), card_id_1);

        for (bad_user, bad_viewer) in [(owner_b, &viewer_owner_b), (member_a, &viewer_member_a)] {
            assert_eq!(
                t3_projects_list(
                    State(state.clone()),
                    axum::Extension(UserId(bad_user)),
                    axum::Extension(bad_viewer.clone()),
                    Path(paired.id),
                )
                .await
                .unwrap_err()
                .0,
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                t3_projects_list_entries(
                    State(state.clone()),
                    axum::Extension(UserId(bad_user)),
                    axum::Extension(bad_viewer.clone()),
                    Path(paired.id),
                    Query(T3ProjectEntriesQuery {
                        project_id: Some("proj-1".into()),
                        cwd: None,
                        path: None,
                    }),
                )
                .await
                .unwrap_err()
                .0,
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                t3_thread_diff(
                    State(state.clone()),
                    axum::Extension(UserId(bad_user)),
                    axum::Extension(bad_viewer.clone()),
                    Path((paired.id, "t3-thread-99".to_string())),
                    Query(T3DiffQuery {
                        turn_id: None,
                        from_turn_count: None,
                        to_turn_count: None,
                    }),
                )
                .await
                .unwrap_err()
                .0,
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                t3_respond_runtime_request(
                    State(state.clone()),
                    axum::Extension(UserId(bad_user)),
                    axum::Extension(bad_viewer.clone()),
                    Path(paired.id),
                    Json(T3RespondRuntimeRequestBody {
                        request_id: "req-db-1".into(),
                        kind: Some("command_execution".into()),
                        thread_id: Some("t3-thread-99".into()),
                        run_id: None,
                        decision: Some("accept".into()),
                        response: None,
                        answers: None,
                    }),
                )
                .await
                .unwrap_err()
                .0,
                StatusCode::NOT_FOUND
            );
        }

        assert_eq!(
            t3_projects_list_entries(
                State(state.clone()),
                axum::Extension(UserId(owner_a)),
                axum::Extension(viewer_owner_a.clone()),
                Path(paired.id),
                Query(T3ProjectEntriesQuery {
                    project_id: Some("proj-1".into()),
                    cwd: None,
                    path: Some("../etc".into()),
                }),
            )
            .await
            .unwrap_err()
            .0,
            StatusCode::BAD_REQUEST
        );

        let Json(projects) = t3_projects_list(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
        )
        .await
        .expect("owner must list T3 projects");
        assert_eq!(projects.projects.len(), 1);
        assert_eq!(projects.projects[0].id, "proj-1");

        let Json(entries) = t3_projects_list_entries(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
            Query(T3ProjectEntriesQuery {
                project_id: Some("proj-1".into()),
                cwd: None,
                path: None,
            }),
        )
        .await
        .expect("owner must list T3 project entries");
        assert_eq!(entries.entries.len(), 2);

        let Json(resp1) = t3_respond_runtime_request(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
            Json(T3RespondRuntimeRequestBody {
                request_id: "req-db-1".into(),
                kind: Some("command_execution".into()),
                thread_id: Some("t3-thread-99".into()),
                run_id: None,
                decision: Some("accept".into()),
                response: None,
                answers: None,
            }),
        )
        .await
        .expect("owner must respond to T3 runtime request");
        assert!(resp1.ok);
        assert!(!resp1.already_resolved);

        let Json(resp1_dup) = t3_respond_runtime_request(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(paired.id),
            Json(T3RespondRuntimeRequestBody {
                request_id: "req-db-1".into(),
                kind: Some("command_execution".into()),
                thread_id: Some("t3-thread-99".into()),
                run_id: None,
                decision: Some("accept".into()),
                response: None,
                answers: None,
            }),
        )
        .await
        .expect("duplicate response must be idempotent");
        assert!(resp1_dup.ok);
        assert!(resp1_dup.already_resolved);

        let rr2 = client
            .post(format!("{base}/leases/{}/runtime-request", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&T3RuntimeRequestReport {
                request_id: "req-db-2".into(),
                kind: "file_change".into(),
                thread_id: "t3-thread-99".into(),
                run_id: Some("t3-run-1".into()),
                title: None,
                detail: None,
                command: None,
                path: Some("src/lib.rs".into()),
                diff: None,
                choices: Vec::new(),
                questions: Vec::new(),
            })
            .send()
            .await?;
        assert_eq!(rr2.status(), StatusCode::OK);

        let clr = client
            .post(format!("{base}/leases/{}/runtime-request/clear", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&T3RuntimeRequestClear {
                request_ids: vec!["req-db-2".into()],
                reason: Some("aborted".into()),
            })
            .send()
            .await?;
        assert_eq!(clr.status(), StatusCode::OK);
        let clr_body: serde_json::Value = clr.json().await?;
        assert_eq!(clr_body["cleared"], serde_json::json!(1));

        let done_res = client
            .post(format!("{base}/leases/{}/complete", job.lease_id))
            .header(axum::http::header::AUTHORIZATION, &bridge_auth)
            .json(&RunnerCompletion {
                output: "All green".into(),
                session_id: Some("t3-thread-99".into()),
                cost_usd: 0.01,
                exit_code: 0,
                usage: loka_shared::runners::RunnerUsage::default(),
                error: None,
                workspace_key: "world".into(),
                pr_url: None,
                pr_number: None,
                publish_pr_state: None,
                checked_pr_url: None,
                publish_pr_checked_at: None,
                checkpoint: None,
                steered: Vec::new(),
                retryable: false,
                work_summary: None,
                context_sent: None,
                published_head: None,
                transcript_span: None,
                verify_result: None,
                compaction: None,
            })
            .send()
            .await?;
        assert_eq!(done_res.status(), StatusCode::NO_CONTENT);

        let Json(sdiff) = t3_session_diff(
            State(state.clone()),
            axum::Extension(UserId(owner_a)),
            axum::Extension(viewer_owner_a.clone()),
            Path(session_id),
            Query(T3DiffQuery {
                turn_id: None,
                from_turn_count: None,
                to_turn_count: None,
            }),
        )
        .await
        .expect("owner must fetch session T3 diff");
        assert!(sdiff.diff.contains("diff --git a/src/lib.rs b/src/lib.rs"));

        let cross_org_sdiff = t3_session_diff(
            State(state.clone()),
            axum::Extension(UserId(owner_b)),
            axum::Extension(viewer_owner_b.clone()),
            Path(session_id),
            Query(T3DiffQuery {
                turn_id: None,
                from_turn_count: None,
                to_turn_count: None,
            }),
        )
        .await;
        assert_eq!(cross_org_sdiff.unwrap_err().0, StatusCode::NOT_FOUND);

        let rpcs = seen_rpcs.lock().unwrap().clone();
        let respond_calls = rpcs
            .iter()
            .filter(|(c, _)| c == RPC_CMD_T3_RUNTIME_REQUEST_RESPOND)
            .count();
        assert_eq!(respond_calls, 1, "idempotent duplicate must not send a second RPC");
        assert!(rpcs.iter().any(|(c, _)| c == RPC_CMD_T3_PROJECTS_LIST));
        assert!(rpcs.iter().any(|(c, _)| c == RPC_CMD_T3_PROJECTS_LIST_ENTRIES));
        assert!(rpcs.iter().any(|(c, _)| c == RPC_CMD_T3_THREAD_DIFF));

        rpc_responder.abort();
        server.abort();
        Ok(())
    }
}
