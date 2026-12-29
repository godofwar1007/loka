#[allow(unused_imports)]
use super::*;

pub async fn list_mcp_servers(State(state): State<AppState>, Extension(viewer): Extension<Viewer>) -> Result<Json<Vec<McpServerEntry>>, StatusCode> {
    Ok(Json(
        state.world.list_mcp_servers(viewer.org).await.map_err(internal)?.into_iter().map(McpServerEntry::masked).collect(),
    ))
}

#[derive(Deserialize)]
pub struct InstallMcp {
    name: String,
    definition: Value,
    global: Option<bool>,
    agent_id: Option<Uuid>,
}

async fn verify_manageable_agent(state: &AppState, viewer: &Viewer, agent_id: Uuid) -> Result<(), StatusCode> {
    let agent = state.world.get_agent(agent_id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    if !loka_shared::access::can_manage(viewer, &agent) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}
pub async fn install_mcp_server(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<InstallMcp>,
) -> Result<(StatusCode, Json<McpServerEntry>), StatusCode> {
    let name = body.name.trim();
    if name.is_empty() || name == "world" || loka_shared::environment::validate_mcp_transport(&body.definition).is_err() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if let Some(agent_id) = body.agent_id {
        verify_manageable_agent(&state, &viewer, agent_id).await?;
    }
    let secret_names = secret_reference_names(&body.definition).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !secret_names.is_empty() {
        if body.global.unwrap_or(false) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let agent_id = body.agent_id.ok_or(StatusCode::BAD_REQUEST)?;
        let agent = load(&state, agent_id).await?;
        if agent.owner_user_id != Some(user.0) || agent.org_id != viewer.org {
            return Err(StatusCode::BAD_REQUEST);
        }
        let granted = state
            .world
            .environment_names_for_agent(agent_id)
            .await
            .map_err(internal)?;
        if !secret_names.iter().all(|name| granted.contains(name)) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    let scope = if body.global.unwrap_or(false) { "global" } else { "agent" };
    let entry = state
        .world
        .upsert_mcp_server(name, &body.definition, scope, Some(user.0), viewer.org)
        .await
        .map_err(internal)?;
    if let Some(agent_id) = body.agent_id {
        state.world.attach_mcp_server(agent_id, entry.id, true).await.map_err(internal)?;
    }
    Ok((StatusCode::CREATED, Json(entry.masked())))
}

pub async fn delete_mcp_server(State(state): State<AppState>, Extension(viewer): Extension<Viewer>, Path(id): Path<Uuid>) -> Result<StatusCode, StatusCode> {
    match state.world.delete_mcp_server(id, viewer.org).await.map_err(internal)? {
        0 => Err(StatusCode::NOT_FOUND),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

pub async fn list_skills(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
) -> Result<Json<Vec<SkillEntry>>, StatusCode> {
    let org = crate::access::viewer_for(&state, user.0).await?.org;
    Ok(Json(state.world.visible_skills(Some(user.0), role == Role::Admin, org).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct InstallSkill {
    name: Option<String>,
    description: Option<String>,
    body: Option<String>,
    source_url: Option<String>,
    global: Option<bool>,
    agent_id: Option<Uuid>,
}

pub async fn install_skill(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<InstallSkill>,
) -> Result<(StatusCode, Json<SkillEntry>), StatusCode> {
    let (front_name, front_desc, text) = match (&body.body, &body.source_url) {
        (Some(b), _) => loka_shared::world::parse_skill_markdown(b),
        (None, Some(url)) => loka_shared::world::fetch_skill(url).await.map_err(|e| {
            warn!(error = %e, "skill fetch failed");
            StatusCode::BAD_GATEWAY
        })?,
        (None, None) => return Err(StatusCode::BAD_REQUEST),
    };
    let name = body.name.or(front_name).unwrap_or_default();
    let name = name.trim();
    if name.is_empty() || text.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if let Some(agent_id) = body.agent_id {
        verify_manageable_agent(&state, &viewer, agent_id).await?;
    }
    let description = body.description.or(front_desc).unwrap_or_default();
    let scope = if body.global.unwrap_or(false) { "global" } else { "agent" };
    let entry = state
        .world
        .upsert_skill(name, &description, &text, body.source_url.as_deref(), scope, Some(user.0), viewer.org)
        .await
        .map_err(internal)?;
    if let Some(agent_id) = body.agent_id {
        state.world.attach_skill(agent_id, entry.id, true).await.map_err(internal)?;
    }
    Ok((StatusCode::CREATED, Json(entry)))
}

pub async fn delete_skill(State(state): State<AppState>, Extension(viewer): Extension<Viewer>, Path(id): Path<Uuid>) -> Result<StatusCode, StatusCode> {
    match state.world.delete_skill(id, viewer.org).await.map_err(internal)? {
        0 => Err(StatusCode::NOT_FOUND),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

pub async fn attach_mcp(
    State(state): State<AppState>,
    Extension(role): Extension<Role>,
    Path((id, server_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, StatusCode> {
    let agent = state.world.get_agent(id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let usable = state.world.mcp_server_usable_by(server_id, agent.owner_user_id, agent.org_id).await.map_err(internal)?;
    let in_org = state.world.list_mcp_servers(agent.org_id).await.map_err(internal)?.iter().any(|m| m.id == server_id);
    if !(usable || (role == Role::Admin && in_org)) {
        return Err(StatusCode::FORBIDDEN);
    }
    state.world.attach_mcp_server(id, server_id, true).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn detach_mcp(
    State(state): State<AppState>,
    Path((id, server_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, StatusCode> {
    state.world.attach_mcp_server(id, server_id, false).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn attach_skill(
    State(state): State<AppState>,
    Extension(role): Extension<Role>,
    Path((id, skill_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, StatusCode> {
    let agent = state.world.get_agent(id).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let pool = state.world.visible_skills(agent.owner_user_id, role == Role::Admin, agent.org_id).await.map_err(internal)?;
    if !pool.iter().any(|skill| skill.id == skill_id && !skill.name.ends_with("-notes")) {
        return Err(StatusCode::FORBIDDEN);
    }
    state.world.attach_skill(id, skill_id, true).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn detach_skill(
    State(state): State<AppState>,
    Path((id, skill_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, StatusCode> {
    state.world.attach_skill(id, skill_id, false).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct Kit {
    mcp_servers: Vec<McpServerEntry>,
    skills: Vec<SkillEntry>,
}

pub async fn agent_kit(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<Json<Kit>, StatusCode> {
    Ok(Json(Kit {
        mcp_servers: state
            .world
            .mcp_servers_for(id)
            .await
            .map_err(internal)?
            .into_iter()
            .map(McpServerEntry::masked)
            .collect(),
        skills: state.world.skills_for(id).await.map_err(internal)?,
    }))
}
#[derive(Deserialize)]
pub struct CatalogQuery {
    q: Option<String>,
    category: Option<String>,
    kind: Option<String>,
}

pub async fn list_kit_catalog(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Extension(role): Extension<Role>,
    Query(query): Query<CatalogQuery>,
) -> Result<Json<Vec<loka_shared::kit_catalog::CatalogItemView>>, StatusCode> {
    let category = match query.category.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) => Some(loka_shared::kit_catalog::CatalogCategory::parse(raw).ok_or(StatusCode::BAD_REQUEST)?),
        None => None,
    };
    let kind = match query.kind.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) => Some(loka_shared::kit_catalog::CatalogItemKind::parse(raw).ok_or(StatusCode::BAD_REQUEST)?),
        None => None,
    };
    let items = state
        .world
        .kit_catalog_for(Some(user.0), viewer.org, role == Role::Admin, query.q.as_deref(), category, kind)
        .await
        .map_err(internal)?;
    Ok(Json(items))
}

#[derive(Deserialize, Default)]
pub struct InstallCatalogBody {
    agent_id: Option<Uuid>,
    global: Option<bool>,
}

pub async fn install_kit_catalog_item(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Extension(role): Extension<Role>,
    Path(slug): Path<String>,
    body: Option<Json<InstallCatalogBody>>,
) -> Result<Json<loka_shared::kit_catalog::CatalogInstallResponse>, StatusCode> {
    if loka_shared::kit_catalog::find(&slug).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let body = body.map(|Json(b)| b).unwrap_or_default();
    if let Some(agent_id) = body.agent_id {
        verify_manageable_agent(&state, &viewer, agent_id).await?;
    }
    let res = state
        .world
        .install_catalog_item(user.0, viewer.org, role == Role::Admin, &slug, body.agent_id, body.global.unwrap_or(false), true)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(res))
}
