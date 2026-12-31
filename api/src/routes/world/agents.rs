#[allow(unused_imports)]
use super::*;

#[derive(Serialize)]
pub struct AgentDetail {
    #[serde(flatten)]
    agent: AgentView,
    main_session: Option<AgentSession>,
    schedules: Vec<AgentSchedule>,
}

pub async fn list_agents(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
) -> Result<Json<Vec<AgentView>>, StatusCode> {
    let agents: Vec<WorldAgent> = state
        .world
        .list_agents_in(viewer.org)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|agent| access::can_see(&viewer, agent))
        .collect();
    let ids: Vec<Uuid> = agents.iter().map(|a| a.id).collect();
    let (costs, switches) = tokio::try_join!(state.world.agent_costs(&ids), state.runners.in_place_switches(&ids)).map_err(internal)?;
    let mut switches: std::collections::HashMap<Uuid, Value> =
        switches.into_iter().map(|(id, cli, model)| (id, json!({ "cli": cli, "model": model }))).collect();
    Ok(Json(
        agents
            .into_iter()
            .map(|agent| {
                let (cost_usd, tokens, measured_input_tokens, measured_cached_input_tokens) = costs.get(&agent.id).copied().unwrap_or((0.0, 0, None, None));
                let pending_switch = switches.remove(&agent.id);
                AgentView { agent, cost_usd, tokens, measured_input_tokens, measured_cached_input_tokens, pending_switch }
            })
            .collect(),
    ))
}

pub async fn get_agent(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<AgentDetail>, StatusCode> {
    let (agent, main_session, schedules, cost, switch) = tokio::try_join!(
        load(&state, id),
        async { state.world.main_session(id).await.map_err(internal) },
        async { state.world.list_agent_schedules(id).await.map_err(internal) },
        async { state.world.agent_cost(id).await.map_err(internal) },
        async { state.runners.in_place_switch(id).await.map_err(internal) },
    )?;
    Ok(Json(AgentDetail { agent: agent_view(agent, cost, switch), main_session, schedules }))
}

#[derive(Deserialize)]
pub struct AgentEffortsQuery {
    cli: Option<String>,
    model: Option<String>,
}

pub async fn agent_efforts(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<AgentEffortsQuery>,
) -> Result<Json<Value>, StatusCode> {
    let agent = load(&state, id).await?;
    let capabilities = state.runners.agent_capabilities(&agent).await.map_err(internal)?;
    let catalog = state.world.effort_catalog_for(agent.id, capabilities.as_ref()).await.map_err(internal)?;
    let cli = query.cli.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&agent.cli);
    let model = query.model.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&agent.model);
    let levels = loka_shared::effort::available_efforts(cli, model, &catalog);
    Ok(Json(json!({
        "cli": cli,
        "model": model,
        "reasoning_effort": agent.reasoning_effort,
        "levels": levels,
    })))
}

#[derive(Deserialize)]
pub struct CreateAgent {
    name: String,
    persona: Option<String>,
    cli: Option<String>,
    model: Option<String>,
    avatar_emoji: Option<String>,
    look: Option<Value>,
    gear: Option<Value>,
    visibility: Option<String>,
    tags: Option<Vec<String>>,
    expertise: Option<String>,
    reasoning_effort: Option<Value>,
    powers: Option<Vec<String>>,
    revoked_powers: Option<Vec<String>>,
}

pub async fn create_agent(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Json(body): Json<CreateAgent>,
) -> axum::response::Response {
    if body.cli.as_deref() == Some(loka_shared::backends::OPENCODE) {
        match opencode_offered(&state, user.0).await {
            Err(status) => return status.into_response(),
            Ok(false) => return opencode_disabled().into_response(),
            Ok(true) => {}
        }
    }
    insert_agent(state, user, body).await.into_response()
}

pub async fn opencode_offered(state: &AppState, user: Uuid) -> Result<bool, StatusCode> {
    if loka_shared::backends::opencode_enabled() {
        return Ok(true);
    }
    let runners = state.runners.list(user).await.map_err(internal)?;
    Ok(runners.iter().any(|r| loka_shared::backends::runner_offers_opencode(&r.capabilities)))
}

pub(super) fn opencode_disabled() -> (StatusCode, Json<Value>) {
    reject(StatusCode::BAD_REQUEST, "opencode_disabled", Some(loka_shared::backends::OPENCODE_DISABLED))
}

pub(super) async fn insert_agent(state: AppState, user: UserId, body: CreateAgent) -> Result<(StatusCode, Json<AgentView>), StatusCode> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let viewer = crate::access::viewer_for(&state, user.0).await?;
    let visibility = body.visibility.as_deref().unwrap_or("private");
    if !matches!(visibility, "public" | "private") {
        return Err(StatusCode::BAD_REQUEST);
    }
    let base = slugify(name);
    let mut slug = base.clone();
    let mut n = 2;
    while state.world.slug_taken(viewer.org, &slug).await.map_err(internal)? {
        slug = format!("{base}-{n}");
        n += 1;
    }
    let cli = body.cli.as_deref().unwrap_or(state.config.default_cli());
    if !loka_shared::backends::is_agent_cli(cli) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let model = body
        .model
        .as_deref()
        .unwrap_or(match cli {
            "codex" => "gpt-5.4",
            "omp" => "fal/kimi-k3",
            _ => "sonnet",
        });
    let mut catalog = loka_shared::effort::EffortCatalog::default();
    for runner in state.runners.list_in(user.0, viewer.org()).await.unwrap_or_default() {
        catalog.merge_capabilities(&runner.capabilities);
    }
    let reasoning_effort = match loka_shared::effort::parse_agent_reasoning_effort_with_catalog(
        body.reasoning_effort.as_ref(),
        cli,
        model,
        &catalog,
    ) {
        Ok(parsed) => parsed,
        Err(_) => return Err(StatusCode::BAD_REQUEST),
    };
    let revoked_powers = match (body.revoked_powers.as_ref(), body.powers.as_ref()) {
        (Some(revoked), _) => {
            if revoked.iter().any(|p| !loka_shared::powers::is_power(p.trim())) {
                return Err(StatusCode::BAD_REQUEST);
            }
            Some(loka_shared::powers::normalize(revoked))
        }
        (None, Some(granted)) => {
            if granted.iter().any(|p| !loka_shared::powers::is_power(p.trim())) {
                return Err(StatusCode::BAD_REQUEST);
            }
            Some(loka_shared::powers::revoked_except(granted))
        }
        (None, None) => None,
    };
    let agent = state
        .world
        .create_agent(NewAgent {
            slug: &slug,
            name,
            avatar_emoji: body.avatar_emoji.as_deref().unwrap_or("🦊"),
            cli,
            model,
            persona: body.persona.as_deref(),
            role: "worker",
            look: body.look.unwrap_or_else(|| json!({})),
            gear: body.gear.unwrap_or_else(|| json!({})),
            visibility,
            owner_user_id: Some(user.0),
            org_id: viewer.org,
            revoked_powers,
        })
        .await
        .map_err(internal)?;
    if let Some(Some(level)) = reasoning_effort {
        state
            .world
            .update_agent(
                agent.id,
                &AgentUpdate { reasoning_effort: Some(Value::String(level)), ..Default::default() },
            )
            .await
            .map_err(internal)?;
    }
    let tags = loka_shared::expertise::merge_tags(&[], &body.tags.unwrap_or_default());
    if !tags.is_empty() || body.expertise.as_deref().is_some_and(|e| !e.trim().is_empty()) {
        state
            .world
            .set_expertise(agent.id, &tags, body.expertise.as_deref().map(str::trim).filter(|e| !e.is_empty()))
            .await
            .map_err(internal)?;
    }
    let agent = state.world.get_agent(agent.id).await.map_err(internal)?.unwrap_or(agent);
    state
        .world
        .emit(
            NewEvent::new("agent.created")
                .agent(agent.id)
                .actor(Some(user.0))
                .payload(json!({ "name": agent.name, "slug": agent.slug })),
            None,
        )
        .await
        .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(view(&state, agent).await?)))
}

pub async fn update_agent(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Json(body): Json<AgentUpdate>,
) -> axum::response::Response {
    if let Err(response) = opencode_update_allowed(&state, user.0, id, &body).await {
        return *response;
    }
    match invalid_cli_switch(&state, id, &body).await {
        Err(status) => status.into_response(),
        Ok(Some(message)) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_cli_switch", "message": message }))).into_response()
        }
        Ok(None) => apply_agent_update(state, user, id, body).await.into_response(),
    }
}

pub(crate) async fn opencode_update_allowed(
    state: &AppState,
    user: Uuid,
    id: Uuid,
    body: &AgentUpdate,
) -> Result<(), Box<axum::response::Response>> {
    use loka_shared::backends::OPENCODE;
    let reviewer_cli = body
        .reviewer
        .as_ref()
        .filter(|v| !v.is_null())
        .and_then(loka_shared::world::ReviewerChoice::from_value)
        .and_then(|c| c.cli);
    if reviewer_cli.as_deref() == Some(OPENCODE) && !opencode_offered(state, user).await.map_err(|e| Box::new(e.into_response()))? {
        return Err(Box::new(opencode_disabled().into_response()));
    }
    if body.cli.as_deref() != Some(OPENCODE) {
        return Ok(());
    }
    let agent = load(state, id).await.map_err(|e| Box::new(e.into_response()))?;
    if agent.cli == OPENCODE || opencode_allowed_for(state, &agent).await.map_err(|e| Box::new(e.into_response()))? {
        Ok(())
    } else {
        Err(Box::new(opencode_disabled().into_response()))
    }
}

pub(crate) async fn opencode_allowed_for(state: &AppState, agent: &WorldAgent) -> Result<bool, StatusCode> {
    let runner = match agent.owner_user_id {
        Some(owner) => state.runners.agent_runner(owner, agent.id).await.map_err(internal)?,
        None => None,
    };
    Ok(loka_shared::backends::allowed_on(loka_shared::backends::OPENCODE, runner.as_ref().map(|r| &r.capabilities)))
}

pub(crate) async fn invalid_cli_switch(state: &AppState, id: Uuid, body: &AgentUpdate) -> Result<Option<String>, StatusCode> {
    if body.cli.is_some() || body.model.is_some() {
        if let Some(place) = state.runners.move_queued_elsewhere(id).await.map_err(internal)? {
            return Ok(Some(format!("A move to {place} is queued; cancel it or change the CLI there")));
        }
    }
    let Some(cli) = body.cli.as_deref() else {
        return Ok(None);
    };
    if !state.runners.backend_change_requires_handoff(id, cli).await.map_err(internal)? {
        return Ok(None);
    }
    let agent = load(state, id).await?;
    let Some(owner) = agent.owner_user_id else {
        return Ok(Some("This agent has no owner, so its CLI cannot be switched".into()));
    };
    let Some(runner) = state.runners.agent_runner(owner, id).await.map_err(internal)? else {
        return Ok(Some("This agent has no device to switch its CLI on".into()));
    };
    if runner.capabilities.get("backends").and_then(|b| b.get(cli)).and_then(Value::as_bool) == Some(false) {
        return Ok(Some(format!("{} does not have the {cli} CLI installed", runner.name)));
    }
    let model = body.model.as_deref().unwrap_or(&agent.model).trim();
    if model.is_empty() || model.chars().count() > 200 {
        return Ok(Some("Model must be between 1 and 200 characters".into()));
    }
    Ok(None)
}

pub(super) fn reject(status: StatusCode, key: &str, message: Option<&str>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": key, "message": message.unwrap_or(key) })))
}

pub(crate) async fn apply_agent_update(
    state: AppState,
    user: UserId,
    id: Uuid,
    mut body: AgentUpdate,
) -> Result<Json<AgentView>, (StatusCode, Json<Value>)> {
    if let Some(reviewer) = body.reviewer.as_mut().filter(|v| !v.is_null()) {
        *reviewer = loka_shared::world::ReviewerChoice::from_value(reviewer)
            .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "invalid_reviewer", None))?
            .to_value();
    }
    if body.cli.as_deref().is_some_and(|c| !loka_shared::backends::is_agent_cli(c))
        || body.visibility.as_deref().is_some_and(|v| !matches!(v, "public" | "private"))
        || body.name.as_deref().is_some_and(|n| n.trim().is_empty())
        || body.revoked_powers.as_ref().is_some_and(|p| p.iter().any(|n| !loka_shared::powers::is_power(n.trim())))
        || body.approval_mode.as_deref().is_some_and(|m| !loka_shared::world::APPROVAL_MODES.contains(&m.trim()))
        || !body.budget_valid()
    {
        return Err(reject(StatusCode::BAD_REQUEST, "invalid_update", None));
    }
    if body.quest_context.as_deref().is_some_and(|c| loka_shared::context::QuestContext::parse(c).is_err()) {
        return Err(reject(StatusCode::BAD_REQUEST, "invalid_quest_context", Some(loka_shared::context::QUEST_CONTEXT_ERROR)));
    }
    if body.asking.as_deref().is_some_and(|a| loka_shared::quest_questions::Asking::parse(a).is_err()) {
        return Err(reject(StatusCode::BAD_REQUEST, "invalid_asking", Some(loka_shared::quest_questions::ASKING_ERROR)));
    }
    if let Some(Err(error)) = body.crew_variants.as_deref().map(|v| loka_shared::quest_questions::clean_crew_variants(v, None)) {
        return Err(reject(StatusCode::BAD_REQUEST, "invalid_crew_variants", Some(&error)));
    }
    if body.handle.as_deref().is_some_and(|h| loka_shared::world::normalize_handle(h).is_none()) {
        return Err(reject(StatusCode::BAD_REQUEST, "invalid_handle", Some("Handles use lowercase letters, digits and dashes")));
    }
    let before = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    let target_cli = body.cli.as_deref().unwrap_or(&before.cli);
    let target_model = body.model.as_deref().unwrap_or(&before.model);
    let capabilities = state.runners.agent_capabilities(&before).await.map_err(|e| reject(internal(e), "internal", None))?;
    let effort_catalog = state
        .world
        .effort_catalog_for(id, capabilities.as_ref())
        .await
        .map_err(|e| reject(internal(e), "internal", None))?;
    if let Some(parsed) = loka_shared::effort::parse_agent_reasoning_effort_with_catalog(
        body.reasoning_effort.as_ref(),
        target_cli,
        target_model,
        &effort_catalog,
    )
    .map_err(|error| reject(StatusCode::BAD_REQUEST, "invalid_reasoning_effort", Some(&error)))?
    {
        body.reasoning_effort = Some(parsed.map(Value::String).unwrap_or(Value::Null));
    }
    let mut switch = None;
    if let Some(cli) = body.cli.clone() {
        if state
            .runners
            .backend_change_requires_handoff(id, &cli)
            .await
            .map_err(|e| reject(internal(e), "internal", None))?
        {
            let model = body.model.take().unwrap_or_else(|| before.model.clone());
            body.cli = None;
            switch = Some((cli, model));
        }
    }
    let pending_effort = if switch.is_some() { body.reasoning_effort.take() } else { None };
    if switch.is_none() && (body.cli.is_some() || body.model.is_some()) {
        state.runners.drop_in_place_move(id).await.map_err(|e| reject(internal(e), "internal", None))?;
    }
    let mut agent = state
        .world
        .update_agent(id, &body)
        .await
        .map_err(|e| reject(internal(e), "internal", None))?
        .ok_or_else(|| reject(StatusCode::NOT_FOUND, "not_found", None))?;
    if let Some((cli, model)) = switch {
        let owner = before.owner_user_id.ok_or_else(|| reject(StatusCode::CONFLICT, "no_owner", None))?;
        let runner = state
            .runners
            .agent_runner(owner, id)
            .await
            .map_err(|e| reject(internal(e), "internal", None))?
            .ok_or_else(|| reject(StatusCode::CONFLICT, "no_runner", None))?;
        let by = state.world.user_display_name(user.0).await.map_err(|e| reject(internal(e), "internal", None))?;
        let intro = format!("{} switched you to {cli} {model}.", by.as_deref().unwrap_or("Your owner"));
        let summary = state.world.handoff_memory(id, &intro).await.map_err(|e| reject(internal(e), "internal", None))?;
        let target = AgentMove { runner_id: Some(runner.id), cli, model, summary, by, reasoning_effort: pending_effort };
        match state.runners.move_agent(owner, id, &target, false).await {
            Ok(_) => {}
            Err(HandoffRunnerError::Busy) => state.runners.queue_move(id, &target).await.map_err(|e| reject(internal(e), "internal", None))?,
            Err(HandoffRunnerError::InvalidRequest(message)) => return Err(reject(StatusCode::BAD_REQUEST, "invalid_request", Some(message))),
            Err(HandoffRunnerError::AgentNotFound | HandoffRunnerError::RunnerNotFound) => return Err(reject(StatusCode::NOT_FOUND, "not_found", None)),
            Err(HandoffRunnerError::Internal(error)) => return Err(reject(internal(error), "internal", None)),
        }
        agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    }
    let renamed = match body.handle.take() {
        Some(raw) => match state.world.rename_handle(id, &raw).await {
            Ok(HandleRename::Unchanged) => None,
            Ok(renamed @ HandleRename::Renamed { .. }) => Some(renamed),
            Err(RenameHandleError::Invalid) => {
                return Err(reject(StatusCode::BAD_REQUEST, "invalid_handle", Some("Handles use lowercase letters, digits and dashes")))
            }
            Err(e @ RenameHandleError::Taken(_)) => return Err(reject(StatusCode::CONFLICT, "handle_taken", Some(&e.to_string()))),
            Err(RenameHandleError::NotFound) => return Err(reject(StatusCode::NOT_FOUND, "not_found", None)),
            Err(RenameHandleError::Internal(e)) => return Err(reject(internal(e), "internal", None)),
        },
        None => None,
    };
    if renamed.is_some() {
        agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    }
    let delete_days = match &body.delete_after_days {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => match v.as_i64().map(|d| d as i32).filter(|d| loka_shared::archive::delete_days_valid(*d)) {
            Some(d) => Some(Some(d)),
            None => return Err(reject(StatusCode::BAD_REQUEST, "invalid_request", Some("Auto delete must be between 1 and 3650 days, or off"))),
        },
    };
    let archive = match body.archived {
        Some(true) => true,
        Some(false) => false,
        None => agent.archived_at.is_some() && delete_days.is_some(),
    };
    if archive && agent.is_main {
        return Err(reject(StatusCode::CONFLICT, "main_agent", Some("A main agent cannot be archived. Make another agent main first")));
    }
    if archive && (agent.archived_at.is_none() || delete_days.is_some()) {
        let delete_at = state.world.archive_agent(id, delete_days.flatten()).await.map_err(|e| reject(internal(e), "internal", None))?;
        state
            .world
            .emit(
                NewEvent::new("agent.archived")
                    .agent(id)
                    .actor(Some(user.0))
                    .payload(json!({ "name": agent.name, "delete_at": delete_at })),
                None,
            )
            .await
            .map_err(|e| reject(internal(e), "internal", None))?;
        agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    } else if body.archived == Some(false) && state.world.unarchive_agent(id).await.map_err(|e| reject(internal(e), "internal", None))? {
        state
            .world
            .emit(NewEvent::new("agent.unarchived").agent(id).actor(Some(user.0)).payload(json!({ "name": agent.name })), None)
            .await
            .map_err(|e| reject(internal(e), "internal", None))?;
        agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    }
    if body.paused == Some(false) && agent.archived_at.is_some() {
        return Err(reject(StatusCode::CONFLICT, "archived", Some("This agent is archived. Restore it to let it work again")));
    }
    if let Some(paused) = body.paused {
        let by = state.world.user_display_name(user.0).await.map_err(|e| reject(internal(e), "internal", None))?;
        let reason = paused.then(|| format!("Paused by {}", by.as_deref().unwrap_or("its owner")));
        if state.world.set_paused(id, reason.as_deref()).await.map_err(|e| reject(internal(e), "internal", None))? {
            state
                .world
                .emit(
                    NewEvent::new(if paused { "agent.paused" } else { "agent.resumed" })
                        .agent(id)
                        .actor(Some(user.0))
                        .payload(json!({ "name": agent.name, "reason": reason })),
                    None,
                )
                .await
                .map_err(|e| reject(internal(e), "internal", None))?;
            agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
        }
    }
    if body.changes_budget()
        && !state.world.release_budget_pauses(Some(id)).await.map_err(|e| reject(internal(e), "internal", None))?.is_empty()
    {
        agent = load(&state, id).await.map_err(|status| reject(status, "internal", None))?;
    }
    let mut payload = json!({
        "name": agent.name,
        "cli": agent.cli,
        "model": agent.model,
        "handle": agent.slug,
        "previous": { "cli": before.cli, "model": before.model },
    });
    if let Some(HandleRename::Renamed { from, .. }) = renamed {
        payload["previous_handle"] = json!(from);
    }
    state
        .world
        .emit(
            NewEvent::new("agent.updated").agent(id).actor(Some(user.0)).payload(payload),
            None,
        )
        .await
        .map_err(|e| reject(internal(e), "internal", None))?;
    Ok(Json(view(&state, agent).await.map_err(|status| reject(status, "internal", None))?))
}

pub(super) async fn make_main(state: &AppState, user: Uuid, agent: &WorldAgent) -> Result<(), StatusCode> {
    state.world.set_main_agent(user, agent.id).await.map_err(internal)?;
    if !state.world.has_subscriptions(agent.id).await.map_err(internal)? {
        state.world.subscribe(agent.id, loka_shared::world::DEFAULT_MAIN_SUBSCRIPTIONS).await.map_err(internal)?;
    }
    state
        .world
        .emit(
            NewEvent::new("agent.main_changed")
                .agent(agent.id)
                .actor(Some(user))
                .payload(json!({ "name": agent.name, "user_id": user })),
            None,
        )
        .await
        .map_err(internal)?;
    Ok(())
}

#[derive(Deserialize, Default)]
pub struct EnsureAssistant {
    name: Option<String>,
    persona: Option<String>,
    cli: Option<String>,
    model: Option<String>,
}

pub async fn ensure_assistant(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    body: Option<Json<EnsureAssistant>>,
) -> Result<Json<AgentView>, StatusCode> {
    if let Some(existing) = state.world.main_agent_for(user.0).await.map_err(internal)? {
        return Ok(Json(view(&state, existing).await?));
    }
    let viewer = crate::access::viewer_for(&state, user.0).await?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let name = body.name.as_deref().unwrap_or("Priya");
    let base = slugify(name);
    let mut slug = base.clone();
    let mut n = 2;
    while state.world.slug_taken(viewer.org, &slug).await.map_err(internal)? {
        slug = format!("{base}-{n}");
        n += 1;
    }
    let (default_cli, default_model) = state.config.default_backend();
    let cli = body.cli.as_deref().unwrap_or(default_cli);
    let model = body
        .model
        .as_deref()
        .or_else(|| state.config.backends.get(cli).and_then(|backend| backend.default_model.as_deref()))
        .unwrap_or_else(|| if cli == default_cli { default_model } else { loka_shared::starter_team::default_model_for(cli) });
    let persona = body.persona.as_deref().unwrap_or(
        "A sharp, warm peacock who runs Loka from the town hall. Organised, quick to spot what matters, never fussy. Knows everyone and keeps the big picture.",
    );
    let agent = state
        .world
        .create_agent(NewAgent {
            slug: &slug,
            name,
            avatar_emoji: "🦚",
            cli,
            model,
            persona: Some(persona),
            role: "worker",
            look: json!({ "species": "peacock", "archetype": "town keeper", "palette": ["teal", "gold"], "accessories": ["clipboard"] }),
            gear: json!({ "quest": "a lantern and a rolled-up map" }),
            visibility: "private",
            owner_user_id: Some(user.0),
            org_id: viewer.org,
            revoked_powers: Some(Vec::new()),
        })
        .await
        .map_err(internal)?;
    state
        .world
        .emit(
            NewEvent::new("agent.created")
                .agent(agent.id)
                .actor(Some(user.0))
                .payload(json!({ "name": agent.name, "slug": agent.slug, "main": true })),
            None,
        )
        .await
        .map_err(internal)?;
    make_main(&state, user.0, &agent).await?;
    let agent = load(&state, agent.id).await?;
    Ok(Json(view(&state, agent).await?))
}

pub async fn get_subscriptions(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<String>>, StatusCode> {
    Ok(Json(state.world.subscriptions(id).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct SetSubscriptions {
    event_types: Vec<String>,
}

pub async fn set_subscriptions(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<SetSubscriptions>,
) -> Result<Json<Vec<String>>, StatusCode> {
    load(&state, id).await?;
    let mut wanted = Vec::new();
    for raw in &body.event_types {
        let t = loka_shared::world::normalize_event_type(raw).ok_or(StatusCode::BAD_REQUEST)?;
        if !wanted.contains(&t) {
            wanted.push(t);
        }
    }
    if wanted.len() > loka_shared::world::SUBSCRIPTIONS_MAX {
        return Err(StatusCode::BAD_REQUEST);
    }
    let stale: Vec<String> = state
        .world
        .subscriptions(id)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|t| !wanted.contains(t))
        .collect();
    Ok(Json(state.world.set_subscriptions(id, &wanted, &stale).await.map_err(internal)?))
}

pub async fn delete_agent(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    let agent = load(&state, id).await?;
    if agent.is_main {
        return Err(StatusCode::CONFLICT);
    }
    state.world.delete_agent(id).await.map_err(internal)?;
    state
        .world
        .emit(
            NewEvent::new("agent.removed").actor(Some(user.0)).payload(json!({ "agent_id": id, "name": agent.name })),
            None,
        )
        .await
        .map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct ForkBody {
    name: Option<String>,
}

pub async fn fork_agent(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    body: Option<Json<ForkBody>>,
) -> Result<Json<WorldAgent>, StatusCode> {
    let source = load(&state, id).await?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let name = body
        .name
        .as_deref()
        .map(|n| n.trim().chars().take(60).collect::<String>())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("{} Jr", source.name));
    let base = slugify(&name);
    let mut slug = base.clone();
    let mut n = 2;
    while state.world.slug_taken(source.org_id, &slug).await.map_err(internal)? {
        slug = format!("{base}-{n}");
        n += 1;
    }
    let by = state.world.user_display_name(user.0).await.map_err(internal)?.unwrap_or_else(|| "someone".to_string());
    let fork = state.world.fork_agent(id, user.0, &slug, &name, &by).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let agent = load(&state, fork.agent_id).await?;
    state
        .world
        .emit(
            NewEvent::new("agent.created").agent(agent.id).actor(Some(user.0)).payload(json!({
                "name": agent.name,
                "slug": agent.slug,
                "created_by": by,
                "forked_from": { "id": source.id, "name": source.name },
                "wanted_keys": fork.wanted_keys,
            })),
            None,
        )
        .await
        .map_err(internal)?;
    Ok(Json(agent))
}
