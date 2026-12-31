use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use chrono::Utc;
use loka_shared::{
    access::Viewer,
    connections::{
        build_google_auth_url, exchange_google_code, fetch_google_account,
        google_oauth_config, google_oauth_configured, sanitize_return_to,
        UpsertOAuthConnection,
    },
    connectors::{self, AuthMode},
    environment, feed_intake,
    feeds::{self, NewFeed},
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::AppState;

type ApiError = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, message: &str) -> ApiError {
    (status, Json(json!({ "error": message })))
}

fn failed(err: anyhow::Error) -> ApiError {
    refuse(StatusCode::BAD_REQUEST, &loka_shared::cli_errors::chain(&err))
}

fn org_of(viewer: &Viewer) -> Result<Uuid, ApiError> {
    viewer
        .org
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "Select an organization first."))
}

fn append_query(base: &str, key: &str, value: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{}={}", urlencoding::encode(key), urlencoding::encode(value))
}

pub async fn list(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let connections = state
        .world
        .list_connections(viewer.user, org)
        .await
        .map_err(failed)?;
    Ok(Json(json!({
        "catalog": connectors::CONNECTORS,
        "connections": connections,
        "oauth_configured": {
            "google": google_oauth_configured(),
        },
    })))
}

#[derive(Deserialize, Default)]
pub struct StartConnection {
    return_to: Option<String>,
    agent_id: Option<Uuid>,
    #[serde(default)]
    use_api_key: bool,
    #[serde(default)]
    equip_agent_ids: Vec<Uuid>,
}

pub async fn start(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(provider_raw): Path<String>,
    body: Option<Json<StartConnection>>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let body = body.map(|j| j.0).unwrap_or_default();
    let Some(connector) = connectors::find_connector(&provider_raw) else {
        return Err(refuse(StatusCode::NOT_FOUND, "Unknown integration provider."));
    };
    let provider = connector.provider;

    if connector.auth_mode == AuthMode::ServerOauth {
        let Some(cfg) = google_oauth_config() else {
            return Ok(Json(json!({
                "mode": "fallback",
                "provider": provider,
                "reason": "Google OAuth client credentials are not configured on this server.",
                "fallback_hint": connector.fallback_hint,
                "mcp_definition": connectors::workspace_mcp_fallback_definition(),
            })));
        };
        if !environment::configured() {
            return Err(refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "Server secret encryption is not configured, so OAuth tokens cannot be stored safely.",
            ));
        }
        let target_agent = match body.agent_id {
            Some(id) => {
                let agent = state.world.get_agent(id).await.map_err(failed)?;
                agent
                    .filter(|a| a.owner_user_id == Some(viewer.user) && a.org_id == Some(org))
                    .map(|a| a.id)
            }
            None => None,
        };
        let (oauth_state, challenge) = state
            .world
            .create_oauth_state(viewer.user, org, provider, body.return_to.as_deref(), target_agent)
            .await
            .map_err(failed)?;
        let auth_url = build_google_auth_url(&cfg, provider, &oauth_state, &challenge).map_err(failed)?;
        return Ok(Json(json!({
            "mode": "oauth",
            "provider": provider,
            "auth_url": auth_url,
        })));
    }

    let Some(definition) = connectors::mcp_definition(provider, body.use_api_key) else {
        return Err(refuse(StatusCode::BAD_REQUEST, "Could not build MCP configuration for this provider."));
    };
    let base_name = connector.mcp_server_name.unwrap_or(provider);
    let server = match state
        .world
        .upsert_mcp_server(base_name, &definition, "agent", Some(viewer.user), Some(org))
        .await
    {
        Ok(entry) => entry,
        Err(_) => {
            let suffix = &viewer.user.simple().to_string()[..8];
            let scoped_name = format!("{base_name}-{suffix}");
            state
                .world
                .upsert_mcp_server(&scoped_name, &definition, "agent", Some(viewer.user), Some(org))
                .await
                .map_err(failed)?
        }
    };

    let mut targets = body.equip_agent_ids;
    if let Some(id) = body.agent_id {
        if !targets.contains(&id) {
            targets.push(id);
        }
    }
    if targets.is_empty() {
        if let Some(main_id) = state.world.main_agent_in(viewer.user, org).await.map_err(failed)? {
            targets.push(main_id);
        }
    }

    let mut equipped = Vec::new();
    for agent_id in targets {
        if let Some(agent) = state.world.get_agent(agent_id).await.map_err(failed)? {
            if agent.owner_user_id == Some(viewer.user) && agent.org_id == Some(org) {
                state.world.attach_mcp_server(agent.id, server.id, true).await.map_err(failed)?;
                equipped.push(agent.id);
            }
        }
    }

    let has_api_key = if body.use_api_key {
        if let Some(env_name) = connector.api_key_env {
            state
                .world
                .environment_value(viewer.user, org, env_name)
                .await
                .ok()
                .flatten()
                .is_some()
        } else {
            false
        }
    } else {
        false
    };
    let (conn_state, label) = if body.use_api_key && has_api_key {
        ("connected", "API key")
    } else if body.use_api_key {
        ("pending", "Waiting for API key")
    } else {
        ("pending", "Finish sign-in on first use")
    };
    let mut connection = state
        .world
        .record_mcp_connection(viewer.user, org, provider, label, conn_state)
        .await
        .map_err(failed)?;
    for agent_id in &equipped {
        connection = state
            .world
            .set_connection_agent_grant(viewer.user, org, connection.id, *agent_id, Some("write"))
            .await
            .map_err(failed)?;
    }

    Ok(Json(json!({
        "mode": if body.use_api_key { "api_key" } else { "mcp_oauth" },
        "provider": provider,
        "server_name": server.name,
        "equipped_agent_ids": equipped,
        "connection": connection,
    })))
}

#[derive(Deserialize)]
pub struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

pub async fn oauth_callback(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<OAuthCallbackQuery>,
) -> Response {
    let fallback_redirect = |err_msg: &str| {
        Redirect::to(&append_query("/app", "connect_error", err_msg)).into_response()
    };
    if let Some(error) = query.error.as_deref().filter(|e| !e.is_empty()) {
        return fallback_redirect(error);
    }
    let (Some(code), Some(oauth_state)) = (
        query.code.as_deref().filter(|s| !s.is_empty()),
        query.state.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return fallback_redirect("Missing authorization code or state.");
    };
    let Some(org) = viewer.org else {
        return fallback_redirect("Select an organization before connecting.");
    };
    let Some(cfg) = google_oauth_config() else {
        return fallback_redirect("Google OAuth is not configured on this server.");
    };
    let consumed = match state
        .world
        .consume_oauth_state(oauth_state, viewer.user, org)
        .await
    {
        Ok(c) => c,
        Err(err) => return fallback_redirect(&loka_shared::cli_errors::chain(&err)),
    };
    let return_to = sanitize_return_to(Some(&consumed.return_to));
    let tokens = match exchange_google_code(&cfg, code, &consumed.pkce_verifier).await {
        Ok(t) => t,
        Err(err) => {
            return Redirect::to(&append_query(&return_to, "connect_error", &loka_shared::cli_errors::chain(&err)))
                .into_response();
        }
    };
    let (email, name) = fetch_google_account(&tokens.access_token).await;
    let label = name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| email.clone())
        .unwrap_or_else(|| "Google account".to_string());
    let scopes: Vec<String> = tokens
        .scope
        .as_deref()
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| {
            connectors::find_connector(&consumed.provider)
                .map(|c| c.scopes.iter().map(|s| s.to_string()).collect())
                .unwrap_or_default()
        });
    let expires_at = tokens
        .expires_in
        .map(|secs| Utc::now() + chrono::Duration::seconds(secs));
    let conn = match state
        .world
        .upsert_oauth_connection(UpsertOAuthConnection {
            user_id: viewer.user,
            org_id: org,
            provider: &consumed.provider,
            external_account_email: email.as_deref(),
            external_account_label: &label,
            access_token: &tokens.access_token,
            refresh_token: tokens.refresh_token.as_deref(),
            scopes: &scopes,
            expires_at,
        })
        .await
    {
        Ok(c) => c,
        Err(err) => {
            return Redirect::to(&append_query(&return_to, "connect_error", &loka_shared::cli_errors::chain(&err)))
                .into_response();
        }
    };

    if conn.agents.is_empty() {
        let default_agent = match consumed.agent_id {
            Some(id) => Some(id),
            None => state.world.main_agent_in(viewer.user, org).await.ok().flatten(),
        };
        if let Some(agent_id) = default_agent {
            let _ = state
                .world
                .set_connection_agent_grant(viewer.user, org, conn.id, agent_id, Some("read"))
                .await;
        }
    }

    Redirect::to(&append_query(&return_to, "connected", &consumed.provider)).into_response()
}

pub async fn disconnect(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let Some((provider, tokens)) = state
        .world
        .disconnect_connection(viewer.user, org, id)
        .await
        .map_err(failed)?
    else {
        return Err(refuse(StatusCode::NOT_FOUND, "Connection not found."));
    };
    if let Some(base_name) = connectors::find_connector(&provider).and_then(|c| c.mcp_server_name) {
        state
            .world
            .detach_provider_mcp_servers(viewer.user, org, base_name)
            .await
            .map_err(failed)?;
    }
    loka_shared::connections::spawn_google_token_revocation(tokens);
    Ok(Json(json!({ "ok": true, "provider": provider })))
}

pub async fn confirm(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let Some(updated) = state
        .world
        .confirm_connection(viewer.user, org, id, Some("MCP OAuth"))
        .await
        .map_err(failed)?
    else {
        return Err(refuse(StatusCode::NOT_FOUND, "Connection not found."));
    };
    Ok(Json(json!(updated)))
}

#[derive(Deserialize)]
pub struct SetAgentGrant {
    level: Option<String>,
}

pub async fn set_agent_grant(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path((id, agent_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<SetAgentGrant>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let updated = state
        .world
        .set_connection_agent_grant(viewer.user, org, id, agent_id, body.level.as_deref())
        .await
        .map_err(failed)?;
    if let Some(base_name) = connectors::find_connector(&updated.provider).and_then(|c| c.mcp_server_name) {
        let attach = body
            .level
            .as_deref()
            .map(str::trim)
            .is_some_and(|l| !l.is_empty() && l != "none" && l != "off");
        state
            .world
            .sync_agent_provider_mcp_server(viewer.user, org, agent_id, base_name, attach)
            .await
            .map_err(failed)?;
    }
    Ok(Json(json!(updated)))
}

#[derive(Deserialize, Default)]
pub struct CreateLinearWebhook {
    agent_id: Option<Uuid>,
    name: Option<String>,
}

pub async fn create_linear_webhook(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    body: Option<Json<CreateLinearWebhook>>,
) -> Result<Json<Value>, ApiError> {
    let org = org_of(&viewer)?;
    let body = body.map(|j| j.0).unwrap_or_default();
    let agent_id = match body.agent_id {
        Some(id) => id,
        None => state
            .world
            .main_agent_in(viewer.user, org)
            .await
            .map_err(failed)?
            .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "No agent found to attach the Linear webhook."))?,
    };
    let Some(agent) = state.world.get_agent(agent_id).await.map_err(failed)? else {
        return Err(refuse(StatusCode::NOT_FOUND, "That agent is gone."));
    };
    if agent.owner_user_id != Some(viewer.user) || agent.org_id != Some(org) {
        return Err(refuse(StatusCode::FORBIDDEN, "You can only attach webhooks to your own agents."));
    }
    let preset = feed_intake::for_source("linear");
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Linear");
    let feed = state
        .world
        .create_feed(NewFeed {
            agent_id: agent.id,
            owner_user_id: Some(viewer.user),
            created_by_agent: None,
            kind: "webhook",
            name,
            url: None,
            format: preset.format,
            filter: None,
            poll_secs: feeds::DEFAULT_POLL_SECS,
            seen: Vec::new(),
            primed: true,
            allowed_ips: Vec::new(),
            by_address: false,
            intake: preset.intake,
        })
        .await
        .map_err(failed)?;
    let secret = state
        .world
        .reveal_feed_secret(feed.id)
        .await
        .map_err(failed)?
        .ok_or_else(|| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Webhook created, but its secret could not be shown."))?;
    let fresh = state.world.get_feed(feed.id).await.map_err(failed)?.unwrap_or(feed);
    Ok(Json(json!({
        "feed": fresh.view(),
        "webhook_url": fresh.webhook_url(),
        "secret": secret,
        "setup": preset.sender_setup,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_query_params_cleanly() {
        assert_eq!(append_query("/app", "connected", "gmail"), "/app?connected=gmail");
        assert_eq!(append_query("/app?tab=1", "connected", "google_calendar"), "/app?tab=1&connected=google_calendar");
    }
}
