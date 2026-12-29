use axum::{
    extract::{Path, State},
    http::{header::CACHE_CONTROL, StatusCode},
    Extension, Json,
};
use std::collections::HashSet;

use loka_shared::environment::{self, EnvironmentEntry, InvalidEnvironmentGrant, SharedKey, WantedKeys};
use loka_shared::providers::{self, Provider, PROVIDERS};
use serde::{Deserialize, Serialize};
use tracing::{error, warn};
use uuid::Uuid;

use crate::{auth::UserId, AppState};
use loka_shared::access::Viewer;

#[derive(Serialize)]
pub struct EnvironmentResponse {
    configured: bool,
    entries: Vec<EnvironmentEntry>,
    variants: Vec<loka_shared::key_environments::Variant>,
    choices: Vec<loka_shared::key_environments::Choice>,
    wanted: Vec<WantedKeys>,
    providers: Vec<ProviderStatus>,
}

#[derive(Serialize)]
pub struct ProviderStatus {
    #[serde(flatten)]
    provider: Provider,
    status: &'static str,
}

#[derive(Deserialize)]
pub struct CheckProvider {
    value: Option<String>,
    #[serde(default)]
    live: bool,
}

#[derive(Serialize)]
pub struct CheckResult {
    problem: Option<String>,
    live: &'static str,
    detail: Option<String>,
}

#[derive(Deserialize)]
pub struct SaveEnvironment {
    value: String,
}

#[derive(Deserialize)]
pub struct ImportItem {
    name: String,
    value: String,
}

#[derive(Deserialize)]
pub struct ImportEnvironment {
    items: Vec<ImportItem>,
}

#[derive(Serialize)]
pub struct ImportedEnvironment {
    saved: Vec<String>,
    rejected: Vec<String>,
}

pub const MAX_IMPORT_ITEMS: usize = 500;
pub const MAX_IMPORT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub struct SetEnvironmentAgents {
    agent_ids: Vec<Uuid>,
}

fn internal(error: anyhow::Error) -> StatusCode {
    error!(%error, "environment route failed");
    StatusCode::INTERNAL_SERVER_ERROR
}

pub async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
) -> Result<
    (
        [(axum::http::HeaderName, &'static str); 1],
        Json<EnvironmentResponse>,
    ),
    StatusCode,
> {
    let org = viewer.org();
    let entries = state
        .world
        .list_environment(user.0, org)
        .await
        .map_err(internal)?;
    let wanted = state.world.wanted_keys(user.0, org).await.map_err(internal)?;
    let providers = provider_statuses(&state, user.0, org).await.map_err(internal)?;
    let variants = state.world.list_environment_variants(user.0, org).await.map_err(internal)?;
    let choices = state.world.list_environment_choices(user.0, org).await.map_err(internal)?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(EnvironmentResponse {
            configured: environment::configured(),
            entries,
            variants,
            choices,
            wanted,
            providers,
        }),
    ))
}

pub async fn provider_statuses(state: &AppState, user: Uuid, org: Uuid) -> anyhow::Result<Vec<ProviderStatus>> {
    let own: HashSet<String> = state.world.own_provider_names(user, org).await?.into_iter().collect();
    let mut shared: HashSet<String> = providers::server_key_names().into_iter().map(str::to_string).collect();
    if providers::share_server_keys() {
        for runner in state.runners.list_in(user, org).await.unwrap_or_default() {
            let advertised = runner.capabilities.get("provider_keys").and_then(serde_json::Value::as_array);
            shared.extend(advertised.into_iter().flatten().filter_map(|name| name.as_str().map(str::to_string)));
        }
    }
    Ok(PROVIDERS
        .iter()
        .map(|provider| ProviderStatus {
            provider: *provider,
            status: if own.contains(provider.env) {
                "own"
            } else if shared.contains(provider.env) {
                "shared"
            } else {
                "missing"
            },
        })
        .collect())
}

pub async fn check_provider(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<String>,
    Json(body): Json<CheckProvider>,
) -> Result<Json<CheckResult>, StatusCode> {
    let provider = providers::by_id(&id).ok_or(StatusCode::NOT_FOUND)?;
    let value = match body.value.map(|value| value.trim().to_string()).filter(|value| !value.is_empty()) {
        Some(value) => value,
        None => state
            .world
            .environment_value(user.0, viewer.org(), provider.env)
            .await
            .map_err(internal)?
            .ok_or(StatusCode::NOT_FOUND)?,
    };
    let problem = providers::format_problem(provider, &value);
    if !body.live || !provider.testable {
        return Ok(Json(CheckResult { problem, live: "skipped", detail: None }));
    }
    let (live, detail) = match providers::live_check(provider, &value).await {
        Ok(()) => ("ok", None),
        Err(detail) => ("failed", Some(detail)),
    };
    Ok(Json(CheckResult { problem, live, detail }))
}

pub async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
    Json(body): Json<SaveEnvironment>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) || !environment::valid_value(&body.value) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !environment::configured() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    state
        .world
        .save_environment(user.0, viewer.org(), &name, &body.value)
        .await
        .map_err(internal)?;
    state.world.release_key_pauses(user.0, None, Some(&name)).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn import(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<ImportEnvironment>,
) -> Result<Json<ImportedEnvironment>, StatusCode> {
    if body.items.is_empty() || body.items.len() > MAX_IMPORT_ITEMS {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !environment::configured() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let (entries, rejected) = import_entries(body.items);
    if entries.is_empty() {
        return Ok(Json(ImportedEnvironment { saved: Vec::new(), rejected }));
    }
    state.world.save_environment_many(user.0, viewer.org(), &entries).await.map_err(internal)?;
    for (name, _) in &entries {
        if let Err(error) = state.world.release_key_pauses(user.0, None, Some(name)).await {
            warn!(%error, key = %name, "imported key saved, but releasing key pauses failed");
        }
    }
    let saved = entries.into_iter().map(|(name, _)| name).collect();
    Ok(Json(ImportedEnvironment { saved, rejected }))
}

fn import_entries(items: Vec<ImportItem>) -> (Vec<(String, String)>, Vec<String>) {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();
    for item in items {
        if !environment::valid_name(&item.name) || !environment::valid_value(&item.value) {
            let shown: String = item.name.chars().take(128).collect();
            if !rejected.contains(&shown) {
                rejected.push(shown);
            }
            continue;
        }
        entries.retain(|(name, _)| name != &item.name);
        entries.push((item.name, item.value));
    }
    (entries, rejected)
}

pub async fn set_agents(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
    Json(body): Json<SetEnvironmentAgents>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state
        .world
        .set_environment_agents(user.0, viewer.org(), &name, &body.agent_ids)
        .await
    {
        Ok(true) => {
            state.world.release_key_pauses(user.0, None, Some(&name)).await.map_err(internal)?;
            Ok(StatusCode::NO_CONTENT)
        }
        Ok(false) => Err(StatusCode::NOT_FOUND),
        Err(error) if error.is::<InvalidEnvironmentGrant>() => Err(StatusCode::BAD_REQUEST),
        Err(error) => Err(internal(error)),
    }
}

pub async fn delete_entry(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state
        .world
        .delete_environment(user.0, viewer.org(), &name)
        .await
        .map_err(internal)?
    {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(StatusCode::NOT_FOUND),
    }
}

pub async fn dismiss_wanted(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path((agent_id, name)): Path<(Uuid, String)>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state.world.dismiss_wanted_key(user.0, viewer.org(), agent_id, &name).await.map_err(internal)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(StatusCode::NOT_FOUND),
    }
}

#[derive(Serialize)]
pub struct SharedKeysResponse {
    configured: bool,
    keys: Vec<SharedKey>,
}

#[derive(Deserialize)]
pub struct SaveSharedKey {
    value: Option<String>,
    note: Option<String>,
}

pub async fn list_shared(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
) -> Result<([(axum::http::HeaderName, &'static str); 1], Json<SharedKeysResponse>), StatusCode> {
    let keys = state.world.list_shared_keys(viewer.org()).await.map_err(internal)?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(SharedKeysResponse { configured: environment::configured(), keys })))
}

pub async fn save_shared(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
    Json(body): Json<SaveSharedKey>,
) -> Result<StatusCode, StatusCode> {
    let value = body.value.filter(|v| !v.is_empty());
    let note = body.note.map(|n| n.trim().to_string());
    if !environment::valid_name(&name) || value.as_deref().is_some_and(|v| !environment::valid_value(v) || environment::is_vault_reference(v)) || note.as_deref().is_some_and(|n| n.chars().count() > 500) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !environment::configured() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    match state.world.save_shared_key(viewer.org(), user.0, &name, value.as_deref(), note.as_deref()).await.map_err(internal)? {
        true => {
            Ok(StatusCode::NO_CONTENT)
        }
        false => Err(StatusCode::NOT_FOUND),
    }
}

pub async fn set_shared_agents(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(name): Path<String>,
    Json(body): Json<SetEnvironmentAgents>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state.world.set_shared_key_agents(viewer.org(), &name, &body.agent_ids).await {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(StatusCode::NOT_FOUND),
        Err(error) if error.is::<InvalidEnvironmentGrant>() => Err(StatusCode::BAD_REQUEST),
        Err(error) => Err(internal(error)),
    }
}

pub async fn delete_shared(State(state): State<AppState>, Extension(viewer): Extension<Viewer>, Path(name): Path<String>) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state.world.delete_shared_key(viewer.org(), &name).await.map_err(internal)? {
        true => {
            Ok(StatusCode::NO_CONTENT)
        }
        false => Err(StatusCode::NOT_FOUND),
    }
}

pub async fn save_variant(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path((name, label)): Path<(String, String)>,
    Json(body): Json<SaveEnvironment>,
) -> Result<StatusCode, StatusCode> {
    let label = loka_shared::key_environments::normalize_environment(&label);
    if !environment::valid_name(&name) || !loka_shared::key_environments::valid_environment(&label) || !environment::valid_value(&body.value) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !environment::configured() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    match state.world.save_environment_variant(user.0, viewer.org(), &name, &label, &body.value).await {
        Ok(true) => {
            state.world.release_key_pauses(user.0, None, Some(&name)).await.map_err(internal)?;
            Ok(StatusCode::NO_CONTENT)
        }
        Ok(false) => Err(StatusCode::NOT_FOUND),
        Err(error) if error.to_string().starts_with("a key can have at most") => Err(StatusCode::CONFLICT),
        Err(error) => Err(internal(error)),
    }
}

pub async fn delete_variant(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path((name, label)): Path<(String, String)>,
) -> Result<StatusCode, StatusCode> {
    if !environment::valid_name(&name) || !loka_shared::key_environments::valid_environment(&label) {
        return Err(StatusCode::BAD_REQUEST);
    }
    match state.world.delete_environment_variant(user.0, viewer.org(), &name, &label).await.map_err(internal)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(StatusCode::NOT_FOUND),
    }
}

#[derive(Deserialize)]
pub struct ChooseEnvironment {
    agent_id: Uuid,
    name: Option<String>,
    environment: String,
    hours: Option<i64>,
}

pub async fn choose(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<ChooseEnvironment>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use loka_shared::key_environments::ChoiceError;
    let name = body.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    match state.world.choose_environment(user.0, viewer.org(), body.agent_id, name, &body.environment, body.hours, "person").await.map_err(internal)? {
        Ok(names) => {
            for key in &names {
                state.world.release_key_pauses(user.0, Some(body.agent_id), Some(key)).await.map_err(internal)?;
            }
            Ok(Json(serde_json::json!({ "keys": names })))
        }
        Err(ChoiceError::NotYourAgent) => Err(StatusCode::FORBIDDEN),
        Err(ChoiceError::NoSuchEnvironment) => Err(StatusCode::NOT_FOUND),
        Err(ChoiceError::BadRequest) => Err(StatusCode::BAD_REQUEST),
    }
}

#[derive(Deserialize)]
pub struct NewCommandRule {
    agent_id: Option<Uuid>,
    kind: String,
    rule: String,
}

pub async fn list_command_rules(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let rules = state.world.list_command_rules(user.0, viewer.org()).await.map_err(internal)?;
    Ok(Json(serde_json::json!({ "rules": rules })))
}

pub async fn add_command_rule(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<NewCommandRule>,
) -> Result<axum::response::Response, StatusCode> {
    use axum::response::IntoResponse;
    use loka_shared::command_rules::RuleError;
    match state.world.add_command_rule(user.0, viewer.org(), body.agent_id, &body.kind, &body.rule, "person").await.map_err(internal)? {
        Ok(rule) => Ok(Json(rule).into_response()),
        Err(RuleError::NotYourAgent) => Err(StatusCode::FORBIDDEN),
        Err(error) => Ok((StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": error.to_string() }))).into_response()),
    }
}

pub async fn delete_command_rule(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    match state.world.remove_command_rule(user.0, viewer.org(), id).await.map_err(internal)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(StatusCode::NOT_FOUND),
    }
}

#[derive(Deserialize)]
pub struct NewHostPermission {
    command: Option<String>,
    folder: Option<String>,
    #[serde(default)]
    agent_ids: Vec<Uuid>,
    #[serde(default)]
    team_ids: Vec<Uuid>,
    #[serde(default)]
    github_repos: Vec<String>,
}

pub async fn list_host_permissions(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<loka_shared::access::Viewer>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let grants = state.world.host_grants(user.0, Some(viewer.org())).await.map_err(internal)?;
    Ok(Json(serde_json::json!({ "permissions": grants })))
}

pub async fn add_host_permission(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<loka_shared::access::Viewer>,
    Json(body): Json<NewHostPermission>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let refuse = |error: String| (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": error }))).into_response();
    let (kind, words, path) = match (body.command.as_deref().map(str::trim).filter(|c| !c.is_empty()), body.folder.as_deref().map(str::trim).filter(|f| !f.is_empty())) {
        (Some(command), None) => match loka_shared::host_grants::similar_words(command) {
            Ok(words) => ("command", words, None),
            Err(error) => return refuse(error.to_string()),
        },
        (None, Some(folder)) => ("path", Vec::new(), Some(folder.to_string())),
        _ => return refuse("Give a command or a folder.".into()),
    };
    let added = state
        .world
        .add_host_grant(loka_shared::host_grants::NewHostGrant {
            owner: user.0,
            org: Some(viewer.org()),
            kind,
            words,
            path,
            agents: body.agent_ids,
            teams: body.team_ids,
            repos: body.github_repos,
            task: None,
            once: false,
            note: "",
            created_by: "person",
        })
        .await;
    match added {
        Ok(grant) => Json(grant).into_response(),
        Err(error) => refuse(error.to_string()),
    }
}

pub async fn delete_host_permission(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    match state.world.remove_host_grant(user.0, viewer.org(), id).await.map_err(internal)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(StatusCode::NOT_FOUND),
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    fn item(name: &str, value: &str) -> ImportItem {
        ImportItem { name: name.into(), value: value.into() }
    }

    #[test]
    fn import_keeps_the_last_value_and_names_only_rejects() {
        let (entries, rejected) = import_entries(vec![
            item("A_KEY", "one"),
            item("lower", "secret-1"),
            item("B_KEY", "two"),
            item("A_KEY", "three"),
            item("LOKA_TOKEN", "secret-2"),
            item("EMPTY", ""),
        ]);
        assert_eq!(entries, vec![("B_KEY".to_string(), "two".to_string()), ("A_KEY".to_string(), "three".to_string())]);
        assert_eq!(rejected, vec!["lower".to_string(), "LOKA_TOKEN".to_string(), "EMPTY".to_string()]);
    }
}
