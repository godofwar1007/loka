#[allow(unused_imports)]
use super::*;

pub async fn list_sessions(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<AgentSession>>, StatusCode> {
    Ok(Json(state.world.list_sessions(id).await.map_err(internal)?))
}

pub async fn list_runs(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<Limit>,
) -> Result<Json<Vec<SessionRun>>, StatusCode> {
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    Ok(Json(state.world.list_runs(id, limit).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct UsageDays {
    days: Option<i32>,
}

pub async fn agent_usage(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<UsageDays>,
) -> Result<Json<loka_shared::world::AgentUsage>, StatusCode> {
    let days = q.days.unwrap_or(14).clamp(1, 90);
    Ok(Json(state.world.agent_usage(id, days).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct LedgerQuery {
    days: Option<i32>,
    agent: Option<Uuid>,
    frontier_only: Option<bool>,
}

pub async fn usage_ledgers(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<LedgerQuery>,
) -> Result<Json<loka_shared::ledgers::LedgerSummary>, StatusCode> {
    let days = q.days.unwrap_or(14).clamp(1, 90);
    Ok(Json(state.world.ledger_summary(user.0, viewer.org(), q.agent, days).await.map_err(internal)?))
}

pub async fn usage_ledgers_ab(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<LedgerQuery>,
) -> Result<Json<loka_shared::ledgers::ScaffoldComparison>, StatusCode> {
    let days = q.days.unwrap_or(14).clamp(1, 90);
    let frontier_only = q.frontier_only.unwrap_or(true);
    Ok(Json(
        state
            .world
            .scaffold_comparison(user.0, viewer.org(), q.agent, days, frontier_only)
            .await
            .map_err(internal)?,
    ))
}

#[derive(Deserialize)]
pub struct AskAside {
    question: String,
    #[serde(default)]
    spoken: bool,
    #[serde(default)]
    cli: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
}

pub async fn ask_aside(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Json(body): Json<AskAside>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    let question = body.question.trim();
    if question.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let choice = loka_shared::world::AsideChoice::parse(body.cli.as_deref(), body.model.as_deref())
        .and_then(|choice| choice.with_effort(body.effort.as_deref()))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let agent = load(&state, id).await?;
    if choice.cli.as_deref() == Some(loka_shared::backends::OPENCODE) && agent.cli != loka_shared::backends::OPENCODE && !opencode_allowed_for(&state, &agent).await? {
        return Err(StatusCode::BAD_REQUEST);
    }
    let name = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(internal)?
        .unwrap_or_else(|| "someone".to_string());
    let run = state
        .world
        .start_aside(id, question, json!({ "kind": "user", "user_id": user.0, "name": name, "spoken": body.spoken }), &choice)
        .await
        .map_err(|e| {
            warn!(error = %e, "aside refused");
            StatusCode::CONFLICT
        })?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "session_id": run.session_id, "run_id": run.id }))))
}

#[derive(Deserialize)]
pub struct StartDirect {
    #[serde(default)]
    folder_id: Option<Uuid>,
    #[serde(default)]
    folder_name: Option<String>,
    #[serde(default)]
    runner_id: Option<Uuid>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    remote_path: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    cli: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

pub(super) fn direct_problem(status: StatusCode, message: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message })))
}

pub async fn start_direct(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(body): Json<StartDirect>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let choice = loka_shared::world::AsideChoice::parse(body.cli.as_deref(), body.model.as_deref())
        .map_err(|e| direct_problem(StatusCode::BAD_REQUEST, &e.to_string()))?;
    let agent = load(&state, id).await.map_err(|s| direct_problem(s, "Agent not found."))?;
    if agent.owner_user_id != Some(user.0) || agent.org_id != Some(viewer.org()) {
        return Err(direct_problem(StatusCode::FORBIDDEN, "Only the agent's owner can work with it in a folder."));
    }
    let wants_opencode = choice.cli.as_deref().unwrap_or(&agent.cli) == loka_shared::backends::OPENCODE;
    if wants_opencode && !opencode_allowed_for(&state, &agent).await.map_err(|s| direct_problem(s, "Could not check OpenCode."))? {
        return Err(direct_problem(StatusCode::BAD_REQUEST, "OpenCode is not enabled for this agent."));
    }
    if let Some(path) = body.remote_path.as_deref() {
        if path.contains('\0') || path.split(['/', '\\']).any(|seg| seg == "..") {
            return Err(direct_problem(StatusCode::BAD_REQUEST, "Invalid remote folder path."));
        }
    }
    let (runner, folder_id, shared_name, project_id, remote_path) = if let Some(runner_id) = body.runner_id {
        let Some(runner) = state
            .runners
            .get_live_in(runner_id, viewer.org())
            .await
            .map_err(|e| direct_problem(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
        else {
            return Err(direct_problem(StatusCode::NOT_FOUND, "Device not found."));
        };
        if runner.owner_user_id != user.0
            || runner.platform != loka_shared::runners::PLATFORM_T3CODE
            || runner.org_id != Some(viewer.org())
        {
            return Err(direct_problem(StatusCode::NOT_FOUND, "T3 Code device not found."));
        }
        let pid = body.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let rpath = body.remote_path.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let key = match (pid.as_deref(), rpath.as_deref()) {
            (Some(p), Some(r)) => format!("{p}:{r}"),
            (Some(p), None) => p.to_string(),
            (None, Some(r)) => r.to_string(),
            (None, None) => {
                return Err(direct_problem(StatusCode::BAD_REQUEST, "Pick a project or folder on that device."));
            }
        };
        let fid = body
            .folder_id
            .unwrap_or_else(|| loka_shared::runners::t3_project_folder_id(runner.id, &key));
        let fallback_name = rpath
            .as_deref()
            .and_then(|p| p.trim_end_matches('/').rsplit('/').next())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        (runner, fid, fallback_name, pid, rpath)
    } else {
        let Some(fid) = body.folder_id else {
            return Err(direct_problem(StatusCode::BAD_REQUEST, "A folder id is required."));
        };
        let found = state
            .runners
            .folder_device_in(user.0, viewer.org(), fid)
            .await
            .map_err(|e| direct_problem(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
        let Some((runner, shared, proj_id, proj_cwd)) = found else {
            return Err(direct_problem(
                StatusCode::CONFLICT,
                "That folder is not shared on any of your devices. Add it again under Folders.",
            ));
        };
        let rpath = body
            .remote_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(proj_cwd);
        let pid = body
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(proj_id);
        (runner, fid, Some(shared), pid, rpath)
    };
    let name = body
        .folder_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or(shared_name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Folder".to_string());
    let who = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(|e| direct_problem(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
        .unwrap_or_else(|| "someone".to_string());
    let mut asked_by = json!({ "kind": "user", "user_id": user.0, "name": who });
    if project_id.is_some() || remote_path.is_some() {
        let mut folder_obj = serde_json::Map::new();
        if let Some(pid) = project_id {
            folder_obj.insert("project_id".into(), json!(pid));
        }
        if let Some(rpath) = remote_path {
            folder_obj.insert("remote_path".into(), json!(rpath));
        }
        asked_by["folder"] = Value::Object(folder_obj);
    }
    let session = state
        .world
        .start_direct(id, folder_id, runner.id, &name, asked_by, &choice)
        .await
        .map_err(|e| direct_problem(StatusCode::CONFLICT, &e.to_string()))?;
    let run_id = match body.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => Some(
            state
                .world
                .start_followup(&session, text, &who, false)
                .await
                .map_err(|e| direct_problem(StatusCode::CONFLICT, &e.to_string()))?
                .id,
        ),
        None => None,
    };
    Ok((StatusCode::CREATED, Json(json!({ "session_id": session.id, "run_id": run_id, "runner": runner.name, "runner_id": runner.id }))))
}

#[derive(Deserialize)]
pub struct SessionsQuery {
    id: Option<Uuid>,
    agent_id: Option<Uuid>,
    limit: Option<i64>,
}

pub async fn list_session_briefs(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Query(q): Query<SessionsQuery>,
) -> Result<Json<Vec<SessionBrief>>, StatusCode> {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let viewer = crate::access::viewer_for(&state, user.0).await?;
    let _ = role;
    let agents = state.world.list_agents_in(viewer.org).await.map_err(internal)?;
    let usable: Vec<Uuid> = agents.iter().filter(|a| access::can_use(&viewer, a)).map(|a| a.id).collect();
    let managed: Vec<Uuid> = agents.iter().filter(|a| access::can_manage(&viewer, a)).map(|a| a.id).collect();
    let scope = loka_shared::world::SessionScope { usable: &usable, managed: &managed };
    let rows = state.world.session_briefs_within(q.agent_id, q.id, Some(scope), limit).await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .filter(|s| usable.contains(&s.agent_id) && (managed.contains(&s.agent_id) || !loka_shared::guests::CHAT_SESSIONS.contains(&s.role.as_str())))
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct RunsQuery {
    pub before: Option<DateTime<Utc>>,
    pub limit: Option<i64>,
    #[serde(default)]
    pub light: bool,
}

pub async fn session_runs(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Vec<SessionRunView>>, StatusCode> {
    let limit = q.limit.unwrap_or(60).clamp(1, 500);
    Ok(Json(state.world.list_runs_page(id, q.before, limit, q.light).await.map_err(internal)?))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_access_allowed(
    viewer: &Viewer,
    agent_org_id: Option<Uuid>,
    agent_owner_id: Option<Uuid>,
    run_kind: &str,
    has_task: bool,
    has_explicit_room_grant: bool,
    session_asker: Option<Uuid>,
) -> bool {
    if viewer.org.is_none() || agent_org_id != viewer.org {
        return false;
    }
    if agent_owner_id == Some(viewer.user) {
        return true;
    }
    if has_task {
        return has_explicit_room_grant;
    }
    match run_kind {
        "aside" => session_asker == Some(viewer.user),
        _ => false,
    }
}

pub(super) async fn ensure_run_access(state: &AppState, viewer: &Viewer, run_id: Uuid) -> Result<(), StatusCode> {
    let run = state.world.get_run(run_id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let agent = state.world.get_agent(run.agent_id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let has_explicit_room_grant = match run.task_id {
        Some(task_id) if agent.owner_user_id != Some(viewer.user) => {
            let canonical = state.world.room_of(task_id).await.map_err(internal)?;
            if state.world.room_owner(canonical).await.map_err(internal)? == Some(viewer.user) {
                true
            } else {
                let non_admin = Viewer {
                    role: viewer.role.min(Role::Write),
                    org_role: None,
                    instance_admin: false,
                    ..viewer.clone()
                };
                state.world.open_rooms(&[canonical], &non_admin).await.map_err(internal)?.contains(&canonical)
            }
        }
        _ => false,
    };
    let session_asker = if run.kind == "aside" && agent.owner_user_id != Some(viewer.user) {
        state
            .world
            .get_session(run.session_id)
            .await
            .map_err(internal)?
            .and_then(|session| loka_shared::quick::asker(&session))
    } else {
        None
    };
    if !run_access_allowed(
        viewer,
        agent.org_id,
        agent.owner_user_id,
        &run.kind,
        run.task_id.is_some(),
        has_explicit_room_grant,
        session_asker,
    ) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

pub async fn run_text(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    ensure_run_access(&state, &viewer, id).await?;
    let (prompt, output) = state.world.run_text(id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({ "id": id, "prompt": prompt, "output": output })))
}

#[derive(Deserialize)]
pub struct RunEventsQuery {
    after: Option<i64>,
}

pub async fn tidy_agent(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    load(&state, id).await?;
    let removed = state.world.tidy_failed_turns(Some(id), 0).await.map_err(internal)?;
    Ok(Json(json!({ "removed": removed })))
}

pub async fn reset_context(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    let agent = load(&state, id).await?;
    if agent.owner_user_id != Some(user.0) {
        return Err(StatusCode::FORBIDDEN);
    }
    let queued = state
        .world
        .request_context_reset(agent.id, json!({ "origin": "api" }))
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "queued": queued })))
}

pub async fn agent_context(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<loka_shared::context::ContextView>, StatusCode> {
    let agent = load(&state, id).await?;
    Ok(Json(state.world.context_view(&agent).await.map_err(internal)?))
}

pub async fn update_context(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Json(body): Json<Value>,
) -> Result<Json<loka_shared::context::ContextView>, (StatusCode, Json<Value>)> {
    use loka_shared::context::AutoUpdate;
    let fail = |status: StatusCode| (status, Json(json!({ "error": status.canonical_reason() })));
    let agent = load(&state, id).await.map_err(fail)?;
    match state.world.update_auto_context(&agent, user.0, &body).await.map_err(|e| fail(internal(e)))? {
        AutoUpdate::NotOwner => Err(fail(StatusCode::FORBIDDEN)),
        AutoUpdate::Invalid(reason) => Err((StatusCode::BAD_REQUEST, Json(json!({ "error": reason })))),
        AutoUpdate::Saved { view, .. } => Ok(Json(view)),
    }
}

pub async fn compact_context(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    use loka_shared::context::{CompactRequest, NO_COMPACT};
    let agent = load(&state, id).await?;
    if agent.owner_user_id != Some(user.0) {
        return Err(StatusCode::FORBIDDEN);
    }
    let request = state
        .world
        .request_compact(&agent, json!({ "origin": "api" }))
        .await
        .map_err(internal)?;
    let reply = match request {
        CompactRequest::Queued => (StatusCode::ACCEPTED, Json(json!({ "queued": true }))),
        CompactRequest::AlreadyPending => (StatusCode::OK, Json(json!({ "queued": false, "pending": true }))),
        CompactRequest::Refused(reason) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({ "queued": false, "unsupported": reason == NO_COMPACT, "reason": reason })),
            ));
        }
    };
    let _ = state.world.announce_context(agent.id).await;
    Ok(reply)
}

pub async fn reset_agent_context(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    let agent = load(&state, id).await?;
    if agent.owner_user_id != Some(user.0) {
        return Err(StatusCode::FORBIDDEN);
    }
    if agent.paused_reason.is_some() {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({ "queued": false, "reason": loka_shared::context::PAUSED })),
        ));
    }
    let queued = state
        .world
        .request_context_reset(agent.id, json!({ "origin": "api" }))
        .await
        .map_err(internal)?;
    if queued {
        let _ = state.world.announce_context(agent.id).await;
    }
    let status = if queued { StatusCode::ACCEPTED } else { StatusCode::OK };
    Ok((status, Json(json!({ "queued": queued, "pending": !queued }))))
}

pub async fn run_events(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Query(q): Query<RunEventsQuery>,
) -> Result<Json<Vec<RunEvent>>, StatusCode> {
    ensure_run_access(&state, &viewer, id).await?;
    Ok(Json(state.world.run_events_after(id, q.after, 2000).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct RunTranscriptQuery {
    cursor: Option<String>,
    limit: Option<usize>,
    thinking: Option<String>,
}

pub(super) fn parse_thinking_flag(raw: Option<&str>) -> bool {
    !matches!(raw.map(str::trim), Some("0" | "false" | "FALSE" | "no" | "off"))
}

pub(super) fn transcript_owner_user_allowed(
    user: Uuid,
    agent_owner_user_id: Option<Uuid>,
    runner_owner_user_id: Option<Uuid>,
) -> bool {
    agent_owner_user_id == Some(user) && runner_owner_user_id == Some(user)
}

#[cfg(test)]
pub(super) fn transcript_owner_allowed(
    viewer: &Viewer,
    agent_owner_user_id: Option<Uuid>,
    runner_owner_user_id: Option<Uuid>,
) -> bool {
    transcript_owner_user_allowed(viewer.user, agent_owner_user_id, runner_owner_user_id)
}

pub(super) fn transcript_http_response(
    status: StatusCode,
    body: impl IntoResponse,
) -> axum::response::Response {
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(super) fn redact_transcript_layer2(
    response: &mut loka_shared::transcripts::TranscriptResponse,
    secrets: &std::collections::BTreeMap<String, String>,
) {
    let redactor = loka_shared::redaction::Redactor::new(
        secrets
            .values()
            .filter(|value| !loka_shared::redaction::is_identifier(value)),
    );
    response.redact(&redactor);
}

pub(crate) enum RunTranscriptError {
    NotFound,
    Forbidden,
    Timeout,
    Busy,
    BadGateway,
    Internal(anyhow::Error),
}

pub(crate) async fn fetch_run_transcript(
    state: &AppState,
    viewer_user_id: Uuid,
    run_id: Uuid,
    cursor: Option<String>,
    limit: usize,
    include_thinking: bool,
) -> std::result::Result<loka_shared::transcripts::TranscriptResponse, RunTranscriptError> {
    use loka_shared::transcripts::{
        valid_cli_session_id, ReadTranscriptRequest, TranscriptResponse, TranscriptState,
        MAX_TRANSCRIPT_LIMIT, RPC_CMD_READ_TRANSCRIPT,
    };
    let target = state
        .world
        .run_transcript_target(run_id)
        .await
        .map_err(RunTranscriptError::Internal)?
        .ok_or(RunTranscriptError::NotFound)?;
    if !transcript_owner_user_allowed(
        viewer_user_id,
        target.agent_owner_user_id,
        target.runner_owner_user_id,
    ) {
        return Err(RunTranscriptError::Forbidden);
    }
    let device = target.device();
    let Some(runner_id) = target.runner_id else {
        return Ok(TranscriptResponse::empty(TranscriptState::Missing, device));
    };
    if target.runner_status.as_deref() == Some("revoked") {
        return Ok(TranscriptResponse::empty(TranscriptState::Offline, device));
    }
    if !matches!(target.cli_backend.as_str(), "claude" | "codex" | "omp" | "cursor") {
        return Ok(TranscriptResponse::empty(TranscriptState::Unsupported, device));
    }
    let Some(cli_session_id) = target.cli_session_id.as_deref().filter(|sid| valid_cli_session_id(sid)) else {
        return Ok(TranscriptResponse::empty(TranscriptState::Missing, device));
    };
    if !state.runner_rpc.online(runner_id).await {
        return Ok(TranscriptResponse::empty(TranscriptState::Offline, device));
    }
    let rpc_req = ReadTranscriptRequest {
        cli_backend: target.cli_backend.clone(),
        cli_session_id: cli_session_id.to_string(),
        span: target.parsed_span(),
        started_at: target.started_at,
        finished_at: target.finished_at,
        cursor,
        limit: limit.clamp(1, MAX_TRANSCRIPT_LIMIT),
        include_thinking,
    };
    let args = serde_json::to_value(&rpc_req)
        .map_err(|err| RunTranscriptError::Internal(err.into()))?;
    let raw = match state
        .runner_rpc
        .call(runner_id, RPC_CMD_READ_TRANSCRIPT, args, crate::runner_rpc::DEFAULT_RPC_TIMEOUT)
        .await
    {
        Ok(value) => value,
        Err(crate::runner_rpc::RpcError::Offline) => {
            return Ok(TranscriptResponse::empty(TranscriptState::Offline, device));
        }
        Err(crate::runner_rpc::RpcError::Timeout) => return Err(RunTranscriptError::Timeout),
        Err(crate::runner_rpc::RpcError::Busy) => return Err(RunTranscriptError::Busy),
        Err(crate::runner_rpc::RpcError::Remote(_)) => return Err(RunTranscriptError::BadGateway),
    };
    let mut response = serde_json::from_value::<TranscriptResponse>(raw)
        .map_err(|_| RunTranscriptError::BadGateway)?;
    response.device = device;
    let secrets = state
        .world
        .secrets_for_agent(target.agent_id)
        .await
        .map_err(RunTranscriptError::Internal)?;
    redact_transcript_layer2(&mut response, &secrets);
    Ok(response)
}

pub(super) struct ApiTranscriptFetcher {
    state: AppState,
}

impl loka_agent::mcp::TranscriptFetcher for ApiTranscriptFetcher {
    fn fetch(
        &self,
        request: loka_agent::mcp::TranscriptFetchRequest,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = std::result::Result<
                        loka_shared::transcripts::TranscriptResponse,
                        loka_agent::mcp::TranscriptFetchError,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            fetch_run_transcript(
                &self.state,
                request.viewer_user_id,
                request.run_id,
                request.cursor,
                request.limit,
                request.include_thinking,
            )
            .await
            .map_err(|err| match err {
                RunTranscriptError::NotFound => loka_agent::mcp::TranscriptFetchError::NotFound,
                RunTranscriptError::Forbidden => loka_agent::mcp::TranscriptFetchError::Forbidden,
                RunTranscriptError::Timeout => {
                    loka_agent::mcp::TranscriptFetchError::Unavailable("device timed out".into())
                }
                RunTranscriptError::Busy => {
                    loka_agent::mcp::TranscriptFetchError::Unavailable("device is busy".into())
                }
                RunTranscriptError::BadGateway => {
                    loka_agent::mcp::TranscriptFetchError::Unavailable("device returned an error".into())
                }
                RunTranscriptError::Internal(_) => {
                    loka_agent::mcp::TranscriptFetchError::Unavailable("transcript service error".into())
                }
            })
        })
    }
}

pub(crate) fn transcript_fetcher(state: AppState) -> Arc<dyn loka_agent::mcp::TranscriptFetcher> {
    Arc::new(ApiTranscriptFetcher { state })
}

pub async fn run_transcript(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Query(q): Query<RunTranscriptQuery>,
) -> axum::response::Response {
    let limit = q
        .limit
        .unwrap_or(loka_shared::transcripts::DEFAULT_TRANSCRIPT_LIMIT)
        .clamp(1, loka_shared::transcripts::MAX_TRANSCRIPT_LIMIT);
    match fetch_run_transcript(
        &state,
        viewer.user,
        id,
        q.cursor,
        limit,
        parse_thinking_flag(q.thinking.as_deref()),
    )
    .await
    {
        Ok(response) => transcript_http_response(StatusCode::OK, Json(response)),
        Err(RunTranscriptError::NotFound) => transcript_http_response(StatusCode::NOT_FOUND, StatusCode::NOT_FOUND),
        Err(RunTranscriptError::Forbidden) => transcript_http_response(StatusCode::FORBIDDEN, StatusCode::FORBIDDEN),
        Err(RunTranscriptError::Timeout) => {
            transcript_http_response(StatusCode::GATEWAY_TIMEOUT, StatusCode::GATEWAY_TIMEOUT)
        }
        Err(RunTranscriptError::Busy) => {
            transcript_http_response(StatusCode::SERVICE_UNAVAILABLE, StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(RunTranscriptError::BadGateway) => {
            transcript_http_response(StatusCode::BAD_GATEWAY, StatusCode::BAD_GATEWAY)
        }
        Err(RunTranscriptError::Internal(err)) => {
            let status = internal(err);
            transcript_http_response(status, status)
        }
    }
}

#[derive(Deserialize)]
pub struct StopRun {
    #[serde(default)]
    mode: Option<String>,
}

pub async fn stop_run(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Json(body): Json<StopRun>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    let run = state.world.get_run(id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let stepping = body.mode.as_deref() == Some("step");
    let withdraw_only = body.mode.as_deref() == Some("withdraw");
    if (run.kind == "turn" && (stepping || withdraw_only))
        || (withdraw_only && run.status != "queued")
        || (stepping && run.status != "running")
        || (!withdraw_only && !stepping && !matches!(run.status.as_str(), "queued" | "running"))
    {
        return Err(StatusCode::CONFLICT);
    }
    let name = state.world.user_display_name(user.0).await.map_err(internal)?.unwrap_or_else(|| "someone".into());
    let coordinator = loka_agent::runner_server::RunnerCoordinator::new(state.db.clone(), state.world.clone());
    if withdraw_only {
        let withdrawn = coordinator.withdraw_queued_run(id, &name).await.map_err(internal)?;
        if !withdrawn {
            return Err(StatusCode::CONFLICT);
        }
        return Ok((StatusCode::ACCEPTED, Json(json!({ "mode": "withdraw", "withdrawn": true }))));
    }
    if stepping {
        let text = "I pressed Stop on the step you were running. Do not run it again the same way; carry on with the rest of the task, and tell me if you are blocked.";
        let followup = state.world.request_step_stop(id, &name, text).await.map_err(|e| {
            warn!(error = %e, "stop step refused");
            StatusCode::CONFLICT
        })?;
        return Ok((StatusCode::ACCEPTED, Json(json!({ "mode": "step", "followup": followup }))));
    }
    let was_queued = run.status == "queued";
    let stopped = coordinator.stop_run(id, &name).await.map_err(internal)?;
    if !stopped {
        return Err(StatusCode::CONFLICT);
    }
    let mode = if was_queued { "withdraw" } else { "run" };
    Ok((StatusCode::ACCEPTED, Json(json!({ "mode": mode, "withdrawn": was_queued }))))
}

#[derive(Default, Deserialize)]
pub struct StopReply {
    #[serde(default)]
    run_id: Option<Uuid>,
    #[serde(default)]
    session_id: Option<Uuid>,
}

pub async fn stop_reply(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(agent_id): Path<Uuid>,
    Json(body): Json<StopReply>,
) -> axum::response::Response {
    let session = match body.session_id {
        Some(id) => state.world.get_session(id).await.map(|found| {
            found.filter(|s| {
                let asker = s.asked_by.as_ref().and_then(|by| by.get("user_id")).and_then(Value::as_str);
                s.agent_id == agent_id && s.role == loka_shared::quick::ROLE && asker == Some(user.0.to_string().as_str())
            })
        }),
        None => state.world.main_session(agent_id).await,
    };
    let session = match session {
        Ok(Some(session)) => session,
        Ok(None) if body.session_id.is_some() => return StatusCode::NOT_FOUND.into_response(),
        Ok(None) => return Json(json!({ "stopped": false })).into_response(),
        Err(error) => return internal(error).into_response(),
    };
    let stopping = async {
        let Some(id) = state.world.live_reply(session.id).await?.filter(|id| body.run_id.is_none_or(|asked| asked == *id)) else {
            return Ok(Some(None));
        };
        let Some(run) = state.world.get_run(id).await? else {
            return Ok(Some(None));
        };
        if !loka_agent::runner_server::RunnerCoordinator::stoppable_reply(&run) {
            return Ok(None);
        }
        let name = state.world.user_display_name(user.0).await?.unwrap_or_else(|| "someone".into());
        let coordinator = loka_agent::runner_server::RunnerCoordinator::new(state.db.clone(), state.world.clone());
        anyhow::Ok(Some(coordinator.stop_reply(&run, &name).await?))
    };
    match stopping.await {
        Ok(Some(message)) => Json(json!({ "stopped": message.is_some(), "message": message })).into_response(),
        Ok(None) => (StatusCode::CONFLICT, Json(json!({ "error": "They are tidying their memory, which cannot be stopped partway." }))).into_response(),
        Err(error) => internal(error).into_response(),
    }
}

pub async fn retry_run(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
) -> axum::response::Response {
    match state.world.retry_run(id, user.0).await {
        Ok(retried) => {
            (StatusCode::ACCEPTED, Json(retried)).into_response()
        }
        Err(RetryRunError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(RetryRunError::Conflict(message)) => {
            warn!(run = %id, reason = %message, "retry refused");
            (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response()
        }
        Err(RetryRunError::Database(error)) => internal(error.into()).into_response(),
        Err(RetryRunError::Internal(error)) => internal(error).into_response(),
    }
}

#[derive(Deserialize)]
pub struct FollowUp {
    text: String,
    #[serde(default)]
    interrupt: bool,
}

pub async fn session_followup(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Json(body): Json<FollowUp>,
) -> axum::response::Response {
    if body.text.trim().is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let session = match state.world.get_session(id).await {
        Ok(Some(session)) => session,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal(error).into_response(),
    };
    let name = match state.world.user_display_name(user.0).await {
        Ok(name) => name.unwrap_or_else(|| "someone".into()),
        Err(error) => return internal(error).into_response(),
    };
    match state.world.start_followup(&session, body.text.trim(), &name, body.interrupt).await {
        Ok(run) => (StatusCode::ACCEPTED, Json(run)).into_response(),
        Err(error) => refusal(error, "follow-up"),
    }
}

pub(super) fn refusal(error: anyhow::Error, what: &str) -> axum::response::Response {
    if error.downcast_ref::<sqlx::Error>().is_some() {
        return internal(error).into_response();
    }
    warn!(error = %error, "{what} refused");
    (StatusCode::CONFLICT, Json(json!({ "error": error.to_string() }))).into_response()
}

#[derive(Deserialize)]
pub struct ReviewRequest {
    reviewer_agent_id: Option<Uuid>,
    reviewer_cli: Option<String>,
    reviewer_model: Option<String>,
    focus: Option<String>,
}

pub async fn session_review(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<ReviewRequest>,
) -> Result<axum::response::Response, StatusCode> {
    let session = state.world.get_session(id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let reviewer = match body.reviewer_agent_id {
        Some(r) => Some(load(&state, r).await?),
        None => None,
    };
    let choice = match body.reviewer_model.as_deref().filter(|m| !m.trim().is_empty()) {
        Some(model) => Some(
            loka_shared::world::ReviewerChoice::new(body.reviewer_cli.as_deref(), model)
                .map_err(|_| StatusCode::BAD_REQUEST)?,
        ),
        None => None,
    };
    if choice.as_ref().and_then(|c| c.cli.as_deref()) == Some(loka_shared::backends::OPENCODE) {
        let agent = load(&state, session.agent_id).await?;
        if !opencode_allowed_for(&state, &agent).await? {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    match state
        .world
        .request_review(&session, reviewer.as_ref(), choice.as_ref(), body.focus.as_deref(), session.agent_id)
        .await
    {
        Ok(run) => Ok((StatusCode::ACCEPTED, Json(run)).into_response()),
        Err(error) => Ok(refusal(error, "review")),
    }
}
