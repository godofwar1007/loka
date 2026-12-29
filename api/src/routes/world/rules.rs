#[allow(unused_imports)]
use super::*;

pub async fn list_rules(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
) -> Result<Json<Vec<WorldRule>>, StatusCode> {
    Ok(Json(state.world.list_rules(user.0, viewer.org).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct CreateRule {
    body: String,
    scope: Option<String>,
    global: Option<bool>,
    #[serde(default)]
    agent_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    team_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    github_repos: Option<Vec<String>>,
    #[serde(default)]
    task_kinds: Option<Vec<String>>,
    #[serde(default)]
    domain: Option<String>,
}

pub(super) fn valid_scope(scope: &str) -> bool {
    matches!(scope, "all" | "talk" | "work" | "allow" | "care")
}

pub(super) fn rule_body(scope: &str, body: &str) -> Option<String> {
    let body = body.trim();
    match scope {
        "care" => loka_shared::care::Care::parse(body).map(|care| care.as_str().to_string()),
        _ => (!body.is_empty()).then(|| body.to_string()),
    }
}

pub const CARE_VALUES: &str = "How careful takes careful, balanced or fun.";

pub async fn create_rule(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<CreateRule>,
) -> Result<(StatusCode, Json<WorldRule>), (StatusCode, Json<Value>)> {
    let refuse = |status: StatusCode, error: &str| (status, Json(json!({ "error": error })));
    let failed = |error: anyhow::Error| (internal(error), Json(json!({})));
    let scope = body.scope.as_deref().unwrap_or("all");
    if !valid_scope(scope) {
        return Err(refuse(StatusCode::BAD_REQUEST, "A rule needs some text and a known scope."));
    }
    let Some(text) = rule_body(scope, &body.body) else {
        return Err(refuse(StatusCode::BAD_REQUEST, if scope == "care" { CARE_VALUES } else { "A rule needs some text and a known scope." }));
    };
    if body.global.unwrap_or(false) && role != Role::Admin {
        return Err(refuse(StatusCode::FORBIDDEN, "Only admins can add rules for everyone."));
    }
    if let Some(Err(error)) = body.github_repos.as_deref().map(loka_shared::pr_actions::clean_rule_repos) {
        return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    if let Some(Err(error)) = body.task_kinds.as_deref().map(loka_shared::world::clean_task_kinds) {
        return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    let clean_domain = match loka_shared::world::clean_rule_domain(body.domain.as_deref()) {
        Ok(domain) => domain,
        Err(error) => return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string())),
    };
    let org = viewer.org();
    let owner = if body.global.unwrap_or(false) { None } else { Some(user.0) };
    let admin = owner.is_none();
    let untargeted = clean_domain.is_none()
        && [
            body.agent_ids.as_ref().map(Vec::len),
            body.team_ids.as_ref().map(Vec::len),
            body.github_repos.as_ref().map(Vec::len),
            body.task_kinds.as_ref().map(Vec::len),
        ]
        .iter()
        .all(|n| n.unwrap_or(0) == 0);
    if scope == "care" && untargeted && owner.is_some() {
        if let Some(existing) = state.world.untargeted_care_rule(user.0, Some(org)).await.map_err(failed)? {
            let updated = state.world.update_rule(existing.id, user.0, org, false, None, Some(&text), Some(true)).await.map_err(failed)?.unwrap_or(existing);
            return Ok((StatusCode::OK, Json(updated)));
        }
    }
    let mut rule = state.world.create_rule(owner, Some(org), scope, &text).await.map_err(failed)?;
    if body.agent_ids.is_some() || body.team_ids.is_some() {
        match state
            .world
            .set_rule_targets(rule.id, user.0, org, admin, body.agent_ids.as_deref(), body.team_ids.as_deref())
            .await
            .map_err(failed)?
        {
            RuleTargets::Saved(saved) => rule = *saved,
            RuleTargets::Missing => return Err(refuse(StatusCode::NOT_FOUND, "That rule is gone.")),
            RuleTargets::Refused(why) => {
                state.world.delete_rule(rule.id, user.0, org, admin).await.map_err(failed)?;
                return Err(refuse(StatusCode::BAD_REQUEST, &why));
            }
        }
    }
    if let Some(repos) = body.github_repos.as_deref() {
        if let Some(saved) = state.world.set_rule_repos(rule.id, user.0, org, admin, repos).await.map_err(failed)? {
            rule = saved;
        }
    }
    if let Some(kinds) = body.task_kinds.as_deref() {
        if let Some(saved) = state.world.set_rule_task_kinds(rule.id, user.0, org, admin, kinds).await.map_err(failed)? {
            rule = saved;
        }
    }
    if let Some(domain) = clean_domain.as_deref() {
        if let Some(saved) = state.world.set_rule_domain(rule.id, user.0, org, admin, Some(domain)).await.map_err(failed)? {
            rule = saved;
        }
    }
    Ok((StatusCode::CREATED, Json(rule)))
}

pub(super) fn deserialize_optional_nullable_string<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
pub struct UpdateRule {
    body: Option<String>,
    scope: Option<String>,
    enabled: Option<bool>,
    github_repos: Option<Vec<String>>,
    #[serde(default)]
    agent_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    team_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    task_kinds: Option<Vec<String>>,
    #[serde(default)]
    model: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_optional_nullable_string")]
    domain: Option<Option<String>>,
}

pub async fn update_rule(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateRule>,
) -> Result<Json<WorldRule>, (StatusCode, Json<Value>)> {
    let refuse = |status: StatusCode, error: &str| (status, Json(json!({ "error": error })));
    let failed = |error: anyhow::Error| (internal(error), Json(json!({})));
    if body.scope.as_deref().is_some_and(|s| !valid_scope(s)) || body.body.as_deref().is_some_and(|b| b.trim().is_empty()) {
        return Err(refuse(StatusCode::BAD_REQUEST, "A rule needs some text and a known scope."));
    }
    let existing = state.world.list_rules(user.0, viewer.org).await.map_err(failed)?.into_iter().find(|r| r.id == id);
    let scope_after = body.scope.clone().or_else(|| existing.as_ref().map(|r| r.scope.clone())).unwrap_or_default();
    let text = match (&body.body, scope_after.as_str()) {
        (Some(text), scope) => Some(rule_body(scope, text).ok_or_else(|| refuse(StatusCode::BAD_REQUEST, CARE_VALUES))?),
        (None, "care") if existing.as_ref().is_some_and(|r| r.scope != "care") => return Err(refuse(StatusCode::BAD_REQUEST, CARE_VALUES)),
        _ => None,
    };
    if let Some(Err(error)) = body.github_repos.as_deref().map(loka_shared::pr_actions::clean_rule_repos) {
        return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    if let Some(Err(error)) = body.task_kinds.as_deref().map(loka_shared::world::clean_task_kinds) {
        return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    let clean_domain = match &body.domain {
        None => None,
        Some(raw) => match loka_shared::world::clean_rule_domain(raw.as_deref()) {
            Ok(domain) => Some(domain),
            Err(error) => return Err(refuse(StatusCode::BAD_REQUEST, &error.to_string())),
        },
    };
    let pin = match body.model.as_ref().map(loka_shared::variety::rule_model).transpose() {
        Ok(pin) => pin,
        Err(error) => return Err(refuse(StatusCode::BAD_REQUEST, &error)),
    };
    let org = viewer.org();
    let admin = role == Role::Admin;
    let rule = state
        .world
        .update_rule(id, user.0, org, admin, body.scope.as_deref(), text.as_deref(), body.enabled)
        .await
        .map_err(failed)?
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "That rule is gone."))?;
    let rule = match pin {
        Some(pin) => state
            .world
            .set_rule_model(rule.id, user.0, org, admin, pin.as_ref())
            .await
            .map_err(failed)?
            .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "Approved actions cannot pin a model."))?,
        None => rule,
    };
    let rule = if body.agent_ids.is_some() || body.team_ids.is_some() {
        match state
            .world
            .set_rule_targets(rule.id, user.0, org, admin, body.agent_ids.as_deref(), body.team_ids.as_deref())
            .await
            .map_err(failed)?
        {
            RuleTargets::Saved(saved) => *saved,
            RuleTargets::Missing => return Err(refuse(StatusCode::NOT_FOUND, "That rule is gone.")),
            RuleTargets::Refused(why) => return Err(refuse(StatusCode::BAD_REQUEST, &why)),
        }
    } else {
        rule
    };
    let rule = match body.github_repos.as_deref() {
        Some(repos) => state
            .world
            .set_rule_repos(rule.id, user.0, org, admin, repos)
            .await
            .map_err(failed)?
            .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "That rule is gone."))?,
        None => rule,
    };
    let rule = match body.task_kinds.as_deref() {
        Some(kinds) => state
            .world
            .set_rule_task_kinds(rule.id, user.0, org, admin, kinds)
            .await
            .map_err(failed)?
            .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "That rule is gone."))?,
        None => rule,
    };
    let rule = match clean_domain {
        Some(domain) => state
            .world
            .set_rule_domain(rule.id, user.0, org, admin, domain.as_deref())
            .await
            .map_err(failed)?
            .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "That rule is gone."))?,
        None => rule,
    };
    Ok(Json(rule))
}

pub async fn delete_rule(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    match state.world.delete_rule(id, user.0, viewer.org(), role == Role::Admin).await.map_err(internal)? {
        0 => Err(StatusCode::NOT_FOUND),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}
