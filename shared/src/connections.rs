use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use ring::{
    digest,
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::connectors::{self, is_google_provider};
use crate::environment;
use crate::loka_env;
use crate::world::WorldStore;

pub(crate) const ACCESS_TOKEN_AAD: &str = "connection-access-token";
pub(crate) const REFRESH_TOKEN_AAD: &str = "connection-refresh-token";
const PKCE_VERIFIER_AAD: &str = "oauth-pkce-verifier";
const OAUTH_STATE_TTL_SECS: i64 = 600;
const REFRESH_LEAD_SECS: i64 = 300;
const INLINE_REFRESH_LEAD_SECS: i64 = 120;
const REFRESH_BATCH_LIMIT: i64 = 25;
const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";

#[derive(Debug, Clone)]
pub struct GoogleOAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

pub fn app_origin() -> String {
    std::env::var("WORLD_APP_URL")
        .ok()
        .or_else(|| loka_env::var("APP_URL"))
        .or_else(|| std::env::var("NEXTAUTH_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://localhost:3000".to_string())
}

pub fn google_oauth_config() -> Option<GoogleOAuthConfig> {
    let client_id = loka_env::var("GOOGLE_OAUTH_CLIENT_ID")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let client_secret = loka_env::var("GOOGLE_OAUTH_CLIENT_SECRET")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let redirect_uri = loka_env::var("GOOGLE_OAUTH_REDIRECT_URI")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/api/world/connections/oauth/callback", app_origin()));
    Some(GoogleOAuthConfig { client_id, client_secret, redirect_uri })
}

pub fn google_oauth_configured() -> bool {
    google_oauth_config().is_some() && environment::configured()
}

pub fn sanitize_return_to(raw: Option<&str>) -> String {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "/app".to_string();
    };
    if raw.len() > 256
        || !raw.starts_with('/')
        || raw.starts_with("//")
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control())
    {
        return "/app".to_string();
    }
    raw.to_string()
}

pub fn generate_pkce_verifier() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("could not generate PKCE verifier"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn pkce_challenge_s256(verifier: &str) -> String {
    let hash = digest::digest(&digest::SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

fn state_signing_payload(user_id: Uuid, org_id: Uuid, provider: &str, nonce: &str) -> String {
    format!("loka-oauth-state:v1:{user_id}:{org_id}:{provider}:{nonce}")
}

pub fn sign_oauth_state_with_key(
    key: &[u8; 32],
    user_id: Uuid,
    org_id: Uuid,
    provider: &str,
) -> Result<String> {
    let mut random = [0u8; 24];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow!("could not generate OAuth state"))?;
    let nonce = URL_SAFE_NO_PAD.encode(random);
    let mac_key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let payload = state_signing_payload(user_id, org_id, provider, &nonce);
    let tag = hmac::sign(&mac_key, payload.as_bytes());
    Ok(format!("{nonce}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref())))
}

pub fn verify_oauth_state_with_key(
    key: &[u8; 32],
    state: &str,
    user_id: Uuid,
    org_id: Uuid,
    provider: &str,
) -> bool {
    let Some((nonce, tag_b64)) = state.split_once('.') else {
        return false;
    };
    if nonce.len() < 16 || nonce.len() > 64 || tag_b64.is_empty() {
        return false;
    }
    let Ok(tag) = URL_SAFE_NO_PAD.decode(tag_b64) else {
        return false;
    };
    let mac_key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let payload = state_signing_payload(user_id, org_id, provider, nonce);
    hmac::verify(&mac_key, payload.as_bytes(), &tag).is_ok()
}

pub fn hash_state(state: &str) -> Vec<u8> {
    digest::digest(&digest::SHA256, state.as_bytes()).as_ref().to_vec()
}

pub fn build_google_auth_url(
    config: &GoogleOAuthConfig,
    provider: &str,
    state: &str,
    code_challenge: &str,
) -> Result<String> {
    let connector = connectors::find_connector(provider)
        .ok_or_else(|| anyhow!("unknown provider {provider}"))?;
    if !is_google_provider(connector.provider) {
        bail!("{} does not use Google OAuth", connector.provider);
    }
    let scope = connector.scopes.join(" ");
    let params = [
        ("client_id", config.client_id.as_str()),
        ("redirect_uri", config.redirect_uri.as_str()),
        ("response_type", "code"),
        ("scope", scope.as_str()),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("include_granted_scopes", "true"),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
    ];
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    Ok(format!("{GOOGLE_AUTH_URL}?{query}"))
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ConnectionAgentGrant {
    pub agent_id: Uuid,
    pub level: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionView {
    pub id: Uuid,
    pub provider: String,
    pub external_account_email: Option<String>,
    pub external_account_label: String,
    pub scopes: Vec<String>,
    pub state: String,
    pub last_error: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub agents: Vec<ConnectionAgentGrant>,
}

#[derive(Debug, Clone, FromRow)]
struct ConnectionRow {
    id: Uuid,
    provider: String,
    external_account_email: Option<String>,
    external_account_label: String,
    access_token_ciphertext: Option<Vec<u8>>,
    access_token_nonce: Option<Vec<u8>>,
    refresh_token_ciphertext: Option<Vec<u8>>,
    refresh_token_nonce: Option<Vec<u8>>,
    scopes: Vec<String>,
    state: String,
    last_error: Option<String>,
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow)]
struct GrantRow {
    connection_id: Uuid,
    agent_id: Uuid,
    level: String,
}

#[derive(Debug, Clone)]
pub struct ConsumedOAuthState {
    pub user_id: Uuid,
    pub org_id: Uuid,
    pub provider: String,
    pub pkce_verifier: String,
    pub return_to: String,
    pub agent_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AgentConnectionAccess {
    pub connection_id: Uuid,
    pub provider: String,
    pub level: String,
    pub access_token: String,
    pub external_account_email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpsertOAuthConnection<'a> {
    pub user_id: Uuid,
    pub org_id: Uuid,
    pub provider: &'a str,
    pub external_account_email: Option<&'a str>,
    pub external_account_label: &'a str,
    pub access_token: &'a str,
    pub refresh_token: Option<&'a str>,
    pub scopes: &'a [String],
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct GoogleTokenResponse {
    pub access_token: String,
    pub expires_in: Option<i64>,
    pub refresh_token: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GoogleErrorResponse {
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GoogleUserInfo {
    email: Option<String>,
    name: Option<String>,
}

fn oauth_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| anyhow!("could not build OAuth HTTP client: {e}"))
}

pub async fn exchange_google_code(
    config: &GoogleOAuthConfig,
    code: &str,
    pkce_verifier: &str,
) -> Result<GoogleTokenResponse> {
    let client = oauth_http_client()?;
    let body = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", config.client_id.as_str()),
        ("client_secret", config.client_secret.as_str()),
        ("redirect_uri", config.redirect_uri.as_str()),
        ("code_verifier", pkce_verifier),
    ]
    .iter()
    .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
    .collect::<Vec<_>>()
    .join("&");
    let resp = client
        .post(GOOGLE_TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| anyhow!("Google token exchange request failed: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = serde_json::from_str::<GoogleErrorResponse>(&text)
            .ok()
            .and_then(|e| e.error_description.or(e.error))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        bail!("Google sign-in could not finish: {detail}");
    }
    serde_json::from_str(&text).map_err(|e| anyhow!("Google token response was unreadable: {e}"))
}

pub async fn fetch_google_account(access_token: &str) -> (Option<String>, Option<String>) {
    let Ok(client) = oauth_http_client() else {
        return (None, None);
    };
    let Ok(resp) = client
        .get(GOOGLE_USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
    else {
        return (None, None);
    };
    if !resp.status().is_success() {
        return (None, None);
    }
    let Ok(text) = resp.text().await else {
        return (None, None);
    };
    match serde_json::from_str::<GoogleUserInfo>(&text) {
        Ok(info) => (info.email, info.name),
        Err(_) => (None, None),
    }
}

enum RefreshOutcome {
    Refreshed(GoogleTokenResponse),
    NeedsReauth(String),
    Transient(String),
}

async fn refresh_google_token(config: &GoogleOAuthConfig, refresh_token: &str) -> RefreshOutcome {
    let client = match oauth_http_client() {
        Ok(c) => c,
        Err(e) => return RefreshOutcome::Transient(e.to_string()),
    };
    let body = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", config.client_id.as_str()),
        ("client_secret", config.client_secret.as_str()),
    ]
    .iter()
    .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
    .collect::<Vec<_>>()
    .join("&");
    let resp = match client
        .post(GOOGLE_TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return RefreshOutcome::Transient(e.to_string()),
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if status.is_success() {
        return match serde_json::from_str::<GoogleTokenResponse>(&text) {
            Ok(tok) => RefreshOutcome::Refreshed(tok),
            Err(e) => RefreshOutcome::Transient(format!("unreadable refresh response: {e}")),
        };
    }
    let err = serde_json::from_str::<GoogleErrorResponse>(&text).ok();
    let code = err.as_ref().and_then(|e| e.error.as_deref()).unwrap_or("");
    let desc = err
        .as_ref()
        .and_then(|e| e.error_description.as_deref())
        .unwrap_or("sign-in expired");
    if matches!(code, "invalid_grant" | "unauthorized_client" | "invalid_client")
        || status.as_u16() == 400
        || status.as_u16() == 401
    {
        RefreshOutcome::NeedsReauth(format!("Google access expired ({desc}). Reconnect to restore access."))
    } else {
        RefreshOutcome::Transient(format!("Google refresh failed with HTTP {}", status.as_u16()))
    }
}

pub async fn revoke_google_token(token: &str) {
    let Ok(client) = oauth_http_client() else {
        return;
    };
    let body = format!("token={}", urlencoding::encode(token));
    let _ = client
        .post(GOOGLE_REVOKE_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await;
}

pub fn spawn_google_token_revocation(tokens: Vec<String>) {
    if tokens.is_empty() {
        return;
    }
    tokio::spawn(async move {
        for token in tokens {
            revoke_google_token(&token).await;
        }
    });
}

fn encrypt_secret(aad_owner: Uuid, aad_name: &str, plaintext: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let key = environment::master_key()
        .map_err(|_| anyhow!("WORLD_SECRETS_KEY must be configured to store OAuth tokens encrypted"))?;
    environment::encrypt(key, aad_owner, aad_name, plaintext.as_bytes())
}

fn decrypt_secret(aad_owner: Uuid, aad_name: &str, ct: &[u8], nonce: &[u8]) -> Result<String> {
    let plain = environment::open(aad_owner, aad_name, ct, nonce)?;
    String::from_utf8(plain).map_err(|_| anyhow!("stored OAuth token was not valid UTF-8"))
}

impl WorldStore {
    pub(crate) async fn delete_org_connections_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        org_id: Uuid,
    ) -> Result<Vec<String>> {
        #[derive(FromRow)]
        struct TokenRow {
            id: Uuid,
            access_token_ciphertext: Option<Vec<u8>>,
            access_token_nonce: Option<Vec<u8>>,
            refresh_token_ciphertext: Option<Vec<u8>>,
            refresh_token_nonce: Option<Vec<u8>>,
        }
        let rows: Vec<TokenRow> = sqlx::query_as(
            "DELETE FROM world_connections
             WHERE org_id = $1 AND provider IN ('google_calendar', 'gmail')
             RETURNING id, access_token_ciphertext, access_token_nonce, refresh_token_ciphertext, refresh_token_nonce",
        )
        .bind(org_id)
        .fetch_all(&mut **tx)
        .await?;
        sqlx::query("DELETE FROM world_connections WHERE org_id = $1")
            .bind(org_id)
            .execute(&mut **tx)
            .await?;
        sqlx::query("DELETE FROM world_oauth_states WHERE org_id = $1")
            .bind(org_id)
            .execute(&mut **tx)
            .await?;
        let mut tokens = Vec::new();
        if environment::configured() {
            for row in rows {
                if let (Some(ct), Some(n)) = (&row.refresh_token_ciphertext, &row.refresh_token_nonce) {
                    if let Ok(tok) = decrypt_secret(row.id, REFRESH_TOKEN_AAD, ct, n) {
                        tokens.push(tok);
                    }
                }
                if let (Some(ct), Some(n)) = (&row.access_token_ciphertext, &row.access_token_nonce) {
                    if let Ok(tok) = decrypt_secret(row.id, ACCESS_TOKEN_AAD, ct, n) {
                        tokens.push(tok);
                    }
                }
            }
        }
        Ok(tokens)
    }

    pub async fn list_connections(&self, user_id: Uuid, org_id: Uuid) -> Result<Vec<ConnectionView>> {
        let rows: Vec<ConnectionRow> = sqlx::query_as(
            "SELECT id, user_id, org_id, provider, external_account_email, external_account_label,
                    NULL::bytea AS access_token_ciphertext, NULL::bytea AS access_token_nonce,
                    NULL::bytea AS refresh_token_ciphertext, NULL::bytea AS refresh_token_nonce,
                    scopes, state, last_error, expires_at, created_at, updated_at
             FROM world_connections
             WHERE user_id = $1 AND org_id = $2
             ORDER BY created_at ASC",
        )
        .bind(user_id)
        .bind(org_id)
        .fetch_all(self.pool())
        .await?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        let grants: Vec<GrantRow> = if ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as(
                "SELECT connection_id, agent_id, level
                 FROM world_connection_agents
                 WHERE connection_id = ANY($1)
                 ORDER BY created_at ASC",
            )
            .bind(&ids)
            .fetch_all(self.pool())
            .await?
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let agents = grants
                    .iter()
                    .filter(|g| g.connection_id == r.id)
                    .map(|g| ConnectionAgentGrant { agent_id: g.agent_id, level: g.level.clone() })
                    .collect();
                ConnectionView {
                    id: r.id,
                    provider: r.provider,
                    external_account_email: r.external_account_email,
                    external_account_label: r.external_account_label,
                    scopes: r.scopes,
                    state: r.state,
                    last_error: r.last_error,
                    expires_at: r.expires_at,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                    agents,
                }
            })
            .collect())
    }

    pub async fn get_connection_by_provider(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        provider: &str,
    ) -> Result<Option<ConnectionView>> {
        let Some(canonical) = connectors::canonical_provider(provider) else {
            return Ok(None);
        };
        Ok(self
            .list_connections(user_id, org_id)
            .await?
            .into_iter()
            .find(|c| c.provider == canonical))
    }

    pub async fn create_oauth_state(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        provider: &str,
        return_to: Option<&str>,
        agent_id: Option<Uuid>,
    ) -> Result<(String, String)> {
        let canonical = connectors::canonical_provider(provider)
            .ok_or_else(|| anyhow!("unknown integration provider {provider}"))?;
        let key = environment::master_key()
            .map_err(|_| anyhow!("WORLD_SECRETS_KEY must be configured for OAuth state signing"))?;
        let state = sign_oauth_state_with_key(key, user_id, org_id, canonical)?;
        let verifier = generate_pkce_verifier()?;
        let challenge = pkce_challenge_s256(&verifier);
        let (ct, nonce) = encrypt_secret(user_id, PKCE_VERIFIER_AAD, &verifier)?;
        let state_hash = hash_state(&state);
        let safe_return = sanitize_return_to(return_to);
        let expires_at = Utc::now() + chrono::Duration::seconds(OAUTH_STATE_TTL_SECS);
        sqlx::query("DELETE FROM world_oauth_states WHERE expires_at <= NOW()")
            .execute(self.pool())
            .await?;
        sqlx::query(
            "INSERT INTO world_oauth_states (state_hash, user_id, org_id, provider, pkce_verifier_ciphertext, pkce_verifier_nonce, return_to, agent_id, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(&state_hash)
        .bind(user_id)
        .bind(org_id)
        .bind(canonical)
        .bind(&ct)
        .bind(&nonce)
        .bind(&safe_return)
        .bind(agent_id)
        .bind(expires_at)
        .execute(self.pool())
        .await?;
        Ok((state, challenge))
    }

    pub async fn consume_oauth_state(
        &self,
        state: &str,
        user_id: Uuid,
        org_id: Uuid,
    ) -> Result<ConsumedOAuthState> {
        let key = environment::master_key()
            .map_err(|_| anyhow!("WORLD_SECRETS_KEY must be configured to verify OAuth state"))?;
        let state_hash = hash_state(state);
        #[derive(FromRow)]
        struct StateRow {
            user_id: Uuid,
            org_id: Uuid,
            provider: String,
            pkce_verifier_ciphertext: Vec<u8>,
            pkce_verifier_nonce: Vec<u8>,
            return_to: String,
            agent_id: Option<Uuid>,
        }
        let row: Option<StateRow> = sqlx::query_as(
            "DELETE FROM world_oauth_states
             WHERE state_hash = $1 AND user_id = $2 AND org_id = $3 AND expires_at > NOW()
             RETURNING user_id, org_id, provider, pkce_verifier_ciphertext, pkce_verifier_nonce, return_to, agent_id",
        )
        .bind(&state_hash)
        .bind(user_id)
        .bind(org_id)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            bail!("OAuth sign-in state was expired, already used, or belonged to another account");
        };
        if !verify_oauth_state_with_key(key, state, row.user_id, row.org_id, &row.provider) {
            bail!("OAuth sign-in state signature did not match");
        }
        let pkce_verifier = decrypt_secret(
            row.user_id,
            PKCE_VERIFIER_AAD,
            &row.pkce_verifier_ciphertext,
            &row.pkce_verifier_nonce,
        )?;
        Ok(ConsumedOAuthState {
            user_id: row.user_id,
            org_id: row.org_id,
            provider: row.provider,
            pkce_verifier,
            return_to: sanitize_return_to(Some(&row.return_to)),
            agent_id: row.agent_id,
        })
    }

    pub async fn upsert_oauth_connection(&self, input: UpsertOAuthConnection<'_>) -> Result<ConnectionView> {
        let canonical = connectors::canonical_provider(input.provider)
            .ok_or_else(|| anyhow!("unknown integration provider {}", input.provider))?;
        let existing_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM world_connections WHERE user_id = $1 AND org_id = $2 AND provider = $3",
        )
        .bind(input.user_id)
        .bind(input.org_id)
        .bind(canonical)
        .fetch_optional(self.pool())
        .await?;
        let conn_id = existing_id.unwrap_or_else(Uuid::new_v4);
        let (access_ct, access_nonce) = encrypt_secret(conn_id, ACCESS_TOKEN_AAD, input.access_token)?;
        let refresh_sealed = match input.refresh_token.filter(|s| !s.is_empty()) {
            Some(tok) => Some(encrypt_secret(conn_id, REFRESH_TOKEN_AAD, tok)?),
            None => None,
        };
        if existing_id.is_some() {
            sqlx::query(
                "UPDATE world_connections
                 SET external_account_email = COALESCE($2, external_account_email),
                     external_account_label = CASE WHEN $3 <> '' THEN $3 ELSE external_account_label END,
                     access_token_ciphertext = $4,
                     access_token_nonce = $5,
                     refresh_token_ciphertext = COALESCE($6, refresh_token_ciphertext),
                     refresh_token_nonce = COALESCE($7, refresh_token_nonce),
                     scopes = $8,
                     state = 'connected',
                     last_error = NULL,
                     expires_at = $9,
                     updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(conn_id)
            .bind(input.external_account_email)
            .bind(input.external_account_label)
            .bind(&access_ct)
            .bind(&access_nonce)
            .bind(refresh_sealed.as_ref().map(|(ct, _)| ct.as_slice()))
            .bind(refresh_sealed.as_ref().map(|(_, n)| n.as_slice()))
            .bind(input.scopes)
            .bind(input.expires_at)
            .execute(self.pool())
            .await?;
        } else {
            sqlx::query(
                "INSERT INTO world_connections (
                    id, user_id, org_id, provider, external_account_email, external_account_label,
                    access_token_ciphertext, access_token_nonce, refresh_token_ciphertext, refresh_token_nonce,
                    scopes, state, expires_at
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'connected', $12)",
            )
            .bind(conn_id)
            .bind(input.user_id)
            .bind(input.org_id)
            .bind(canonical)
            .bind(input.external_account_email)
            .bind(input.external_account_label)
            .bind(&access_ct)
            .bind(&access_nonce)
            .bind(refresh_sealed.as_ref().map(|(ct, _)| ct.as_slice()))
            .bind(refresh_sealed.as_ref().map(|(_, n)| n.as_slice()))
            .bind(input.scopes)
            .bind(input.expires_at)
            .execute(self.pool())
            .await?;
        }
        self.get_connection_by_provider(input.user_id, input.org_id, canonical)
            .await?
            .ok_or_else(|| anyhow!("connection disappeared after save"))
    }

    pub async fn record_mcp_connection(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        provider: &str,
        label: &str,
        state: &str,
    ) -> Result<ConnectionView> {
        let canonical = connectors::canonical_provider(provider)
            .ok_or_else(|| anyhow!("unknown integration provider {provider}"))?;
        let state = match state {
            "pending" | "connected" => state,
            other => bail!("invalid connection state {other}"),
        };
        let scopes: Vec<String> = connectors::find_connector(canonical)
            .map(|c| c.scopes.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();
        sqlx::query(
            "INSERT INTO world_connections (user_id, org_id, provider, external_account_label, scopes, state)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (user_id, org_id, provider) DO UPDATE
             SET external_account_label = EXCLUDED.external_account_label,
                 scopes = EXCLUDED.scopes,
                 state = EXCLUDED.state,
                 last_error = NULL,
                 updated_at = NOW()",
        )
        .bind(user_id)
        .bind(org_id)
        .bind(canonical)
        .bind(label)
        .bind(&scopes)
        .bind(state)
        .execute(self.pool())
        .await?;
        self.get_connection_by_provider(user_id, org_id, canonical)
            .await?
            .ok_or_else(|| anyhow!("connection disappeared after save"))
    }

    pub async fn confirm_connection(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        connection_id: Uuid,
        label: Option<&str>,
    ) -> Result<Option<ConnectionView>> {
        let provider: Option<String> = sqlx::query_scalar(
            "UPDATE world_connections
             SET state = 'connected',
                 external_account_label = COALESCE($4, external_account_label),
                 last_error = NULL,
                 updated_at = NOW()
             WHERE id = $1 AND user_id = $2 AND org_id = $3
             RETURNING provider",
        )
        .bind(connection_id)
        .bind(user_id)
        .bind(org_id)
        .bind(label)
        .fetch_optional(self.pool())
        .await?;
        match provider {
            Some(p) => self.get_connection_by_provider(user_id, org_id, &p).await,
            None => Ok(None),
        }
    }

    pub async fn detach_provider_mcp_servers(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        base_name: &str,
    ) -> Result<u64> {
        let mut tx = self.pool().begin().await?;
        let removed = Self::detach_provider_mcp_servers_tx(&mut tx, user_id, org_id, base_name).await?;
        tx.commit().await?;
        Ok(removed)
    }

    pub(crate) async fn detach_provider_mcp_servers_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        user_id: Uuid,
        org_id: Uuid,
        base_name: &str,
    ) -> Result<u64> {
        let suffix = &user_id.simple().to_string()[..8];
        let scoped_name = format!("{base_name}-{suffix}");
        let server_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM world_mcp_servers
             WHERE org_id = $1 AND (name = $2 OR name = $3)",
        )
        .bind(org_id)
        .bind(base_name)
        .bind(&scoped_name)
        .fetch_all(&mut **tx)
        .await?;
        if server_ids.is_empty() {
            return Ok(0);
        }
        let detached = sqlx::query(
            "DELETE FROM agent_mcp_servers
             WHERE server_id = ANY($1)
               AND agent_id IN (SELECT id FROM agent_profiles WHERE owner_user_id = $2 AND org_id = $3)",
        )
        .bind(&server_ids)
        .bind(user_id)
        .bind(org_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        sqlx::query(
            "DELETE FROM world_mcp_servers m
             WHERE m.id = ANY($1)
               AND m.created_by = $2
               AND NOT EXISTS (SELECT 1 FROM agent_mcp_servers a WHERE a.server_id = m.id)",
        )
        .bind(&server_ids)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
        Ok(detached)
    }

    pub async fn sync_agent_provider_mcp_server(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        agent_id: Uuid,
        base_name: &str,
        attach: bool,
    ) -> Result<()> {
        let suffix = &user_id.simple().to_string()[..8];
        let scoped_name = format!("{base_name}-{suffix}");
        let server_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM world_mcp_servers
             WHERE org_id = $1 AND (name = $2 OR name = $3)
             ORDER BY (created_by = $4) DESC, created_at ASC",
        )
        .bind(org_id)
        .bind(base_name)
        .bind(&scoped_name)
        .bind(user_id)
        .fetch_all(self.pool())
        .await?;
        if attach {
            if let Some(server_id) = server_ids.first() {
                self.attach_mcp_server(agent_id, *server_id, true).await?;
            }
        } else {
            for server_id in server_ids {
                self.attach_mcp_server(agent_id, server_id, false).await?;
            }
        }
        Ok(())
    }

    pub async fn disconnect_connection(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        connection_id: Uuid,
    ) -> Result<Option<(String, Vec<String>)>> {
        let row: Option<ConnectionRow> = sqlx::query_as(
            "DELETE FROM world_connections
             WHERE id = $1 AND user_id = $2 AND org_id = $3
             RETURNING id, user_id, org_id, provider, external_account_email, external_account_label,
                       access_token_ciphertext, access_token_nonce, refresh_token_ciphertext, refresh_token_nonce,
                       scopes, state, last_error, expires_at, created_at, updated_at",
        )
        .bind(connection_id)
        .bind(user_id)
        .bind(org_id)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut tokens_to_revoke = Vec::new();
        if is_google_provider(&row.provider) {
            if let (Some(ct), Some(n)) = (&row.refresh_token_ciphertext, &row.refresh_token_nonce) {
                if let Ok(tok) = decrypt_secret(row.id, REFRESH_TOKEN_AAD, ct, n) {
                    tokens_to_revoke.push(tok);
                }
            }
            if let (Some(ct), Some(n)) = (&row.access_token_ciphertext, &row.access_token_nonce) {
                if let Ok(tok) = decrypt_secret(row.id, ACCESS_TOKEN_AAD, ct, n) {
                    tokens_to_revoke.push(tok);
                }
            }
        }
        Ok(Some((row.provider, tokens_to_revoke)))
    }

    pub async fn set_connection_agent_grant(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        connection_id: Uuid,
        agent_id: Uuid,
        level: Option<&str>,
    ) -> Result<ConnectionView> {
        let provider: Option<String> = sqlx::query_scalar(
            "SELECT provider FROM world_connections WHERE id = $1 AND user_id = $2 AND org_id = $3",
        )
        .bind(connection_id)
        .bind(user_id)
        .bind(org_id)
        .fetch_optional(self.pool())
        .await?;
        let Some(provider) = provider else {
            bail!("connection not found");
        };
        let owns_agent: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agent_profiles WHERE id = $1 AND owner_user_id = $2 AND org_id = $3)",
        )
        .bind(agent_id)
        .bind(user_id)
        .bind(org_id)
        .fetch_one(self.pool())
        .await?;
        if !owns_agent {
            bail!("that agent does not belong to you in this organization");
        }
        match level.map(str::trim).filter(|s| !s.is_empty() && *s != "none" && *s != "off") {
            None => {
                sqlx::query("DELETE FROM world_connection_agents WHERE connection_id = $1 AND agent_id = $2")
                    .bind(connection_id)
                    .bind(agent_id)
                    .execute(self.pool())
                    .await?;
            }
            Some(level) => {
                if !connectors::valid_access_level(&provider, level) {
                    bail!("access level '{level}' is not supported for {provider}");
                }
                sqlx::query(
                    "INSERT INTO world_connection_agents (connection_id, agent_id, level)
                     VALUES ($1, $2, $3)
                     ON CONFLICT (connection_id, agent_id) DO UPDATE
                     SET level = EXCLUDED.level, updated_at = NOW()",
                )
                .bind(connection_id)
                .bind(agent_id)
                .bind(level)
                .execute(self.pool())
                .await?;
            }
        }
        self.get_connection_by_provider(user_id, org_id, &provider)
            .await?
            .ok_or_else(|| anyhow!("connection not found"))
    }

    pub async fn agent_connection_access(
        &self,
        agent_id: Uuid,
        provider: &str,
    ) -> Result<AgentConnectionAccess> {
        let canonical = connectors::canonical_provider(provider)
            .ok_or_else(|| anyhow!("unknown provider {provider}"))?;
        #[derive(FromRow)]
        struct AccessRow {
            id: Uuid,
            provider: String,
            state: String,
            last_error: Option<String>,
            external_account_email: Option<String>,
            access_token_ciphertext: Option<Vec<u8>>,
            access_token_nonce: Option<Vec<u8>>,
            refresh_token_ciphertext: Option<Vec<u8>>,
            refresh_token_nonce: Option<Vec<u8>>,
            expires_at: Option<DateTime<Utc>>,
            level: String,
        }
        let row: Option<AccessRow> = sqlx::query_as(
            "SELECT c.id, c.provider, c.state, c.last_error, c.external_account_email,
                    c.access_token_ciphertext, c.access_token_nonce,
                    c.refresh_token_ciphertext, c.refresh_token_nonce,
                    c.expires_at, g.level
             FROM world_connection_agents g
             JOIN world_connections c ON c.id = g.connection_id
             JOIN agent_profiles a ON a.id = g.agent_id
             WHERE g.agent_id = $1
               AND c.provider = $2
               AND c.user_id = a.owner_user_id
               AND c.org_id = a.org_id",
        )
        .bind(agent_id)
        .bind(canonical)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            let label = connectors::find_connector(canonical).map(|c| c.name).unwrap_or(canonical);
            bail!("{label} is not connected or not granted to this agent. Put connect:{canonical} alone on a line so your person can connect it in one click.");
        };
        if row.state != "connected" {
            let detail = row.last_error.as_deref().unwrap_or("needs reconnection");
            bail!("{} is not active ({detail}). Put connect:{canonical} alone on a line so your person can reconnect.", row.provider);
        }
        let needs_refresh = row
            .expires_at
            .is_some_and(|exp| exp <= Utc::now() + chrono::Duration::seconds(INLINE_REFRESH_LEAD_SECS));
        if needs_refresh && is_google_provider(&row.provider) {
            if let (Some(ct), Some(n)) = (&row.refresh_token_ciphertext, &row.refresh_token_nonce) {
                if let Some(config) = google_oauth_config() {
                    let refresh_token = decrypt_secret(row.id, REFRESH_TOKEN_AAD, ct, n)?;
                    match refresh_google_token(&config, &refresh_token).await {
                        RefreshOutcome::Refreshed(tok) => {
                            let new_exp = tok.expires_in.map(|s| Utc::now() + chrono::Duration::seconds(s));
                            self.save_refreshed_tokens(row.id, &tok.access_token, tok.refresh_token.as_deref(), new_exp)
                                .await?;
                            return Ok(AgentConnectionAccess {
                                connection_id: row.id,
                                provider: row.provider,
                                level: row.level,
                                access_token: tok.access_token,
                                external_account_email: row.external_account_email,
                            });
                        }
                        RefreshOutcome::NeedsReauth(msg) => {
                            let _ = self.mark_connection_needs_reauth(row.id, &msg).await;
                            bail!("{msg} Put connect:{canonical} alone on a line so your person can reconnect.");
                        }
                        RefreshOutcome::Transient(msg) => {
                            tracing::warn!(connection = %row.id, error = %msg, "inline Google token refresh failed transiently");
                        }
                    }
                }
            }
        }
        let (Some(ct), Some(nonce)) = (&row.access_token_ciphertext, &row.access_token_nonce) else {
            bail!("{} has no active OAuth token stored. Put connect:{canonical} alone on a line to reconnect.", row.provider);
        };
        let access_token = decrypt_secret(row.id, ACCESS_TOKEN_AAD, ct, nonce)?;
        Ok(AgentConnectionAccess {
            connection_id: row.id,
            provider: row.provider,
            level: row.level,
            access_token,
            external_account_email: row.external_account_email,
        })
    }

    async fn save_refreshed_tokens(
        &self,
        connection_id: Uuid,
        access_token: &str,
        refresh_token: Option<&str>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let (access_ct, access_nonce) = encrypt_secret(connection_id, ACCESS_TOKEN_AAD, access_token)?;
        let refresh_sealed = match refresh_token.filter(|s| !s.is_empty()) {
            Some(tok) => Some(encrypt_secret(connection_id, REFRESH_TOKEN_AAD, tok)?),
            None => None,
        };
        sqlx::query(
            "UPDATE world_connections
             SET access_token_ciphertext = $2,
                 access_token_nonce = $3,
                 refresh_token_ciphertext = COALESCE($4, refresh_token_ciphertext),
                 refresh_token_nonce = COALESCE($5, refresh_token_nonce),
                 expires_at = $6,
                 state = 'connected',
                 last_error = NULL,
                 updated_at = NOW()
             WHERE id = $1",
        )
        .bind(connection_id)
        .bind(&access_ct)
        .bind(&access_nonce)
        .bind(refresh_sealed.as_ref().map(|(ct, _)| ct.as_slice()))
        .bind(refresh_sealed.as_ref().map(|(_, n)| n.as_slice()))
        .bind(expires_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn mark_connection_needs_reauth(&self, connection_id: Uuid, reason: &str) -> Result<()> {
        sqlx::query(
            "UPDATE world_connections
             SET state = 'needs_reauth', last_error = $2, updated_at = NOW()
             WHERE id = $1",
        )
        .bind(connection_id)
        .bind(reason)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn refresh_due_connections(&self) -> Result<usize> {
        let Some(config) = google_oauth_config() else {
            return Ok(0);
        };
        if !environment::configured() {
            return Ok(0);
        }
        let _ = sqlx::query("DELETE FROM world_oauth_states WHERE expires_at <= NOW()")
            .execute(self.pool())
            .await;
        #[derive(FromRow)]
        struct DueRow {
            id: Uuid,
            refresh_token_ciphertext: Vec<u8>,
            refresh_token_nonce: Vec<u8>,
        }
        let cutoff = Utc::now() + chrono::Duration::seconds(REFRESH_LEAD_SECS);
        let rows: Vec<DueRow> = sqlx::query_as(
            "SELECT c.id, c.refresh_token_ciphertext, c.refresh_token_nonce
             FROM world_connections c
             WHERE c.state = 'connected'
               AND c.provider IN ('google_calendar', 'gmail')
               AND c.refresh_token_ciphertext IS NOT NULL
               AND c.refresh_token_nonce IS NOT NULL
               AND c.expires_at IS NOT NULL
               AND c.expires_at <= $1
               AND EXISTS (SELECT 1 FROM org_members m WHERE m.org_id = c.org_id AND m.user_id = c.user_id)
             ORDER BY c.expires_at ASC
             LIMIT $2",
        )
        .bind(cutoff)
        .bind(REFRESH_BATCH_LIMIT)
        .fetch_all(self.pool())
        .await?;
        let mut refreshed = 0usize;
        for row in rows {
            let Ok(refresh_token) = decrypt_secret(
                row.id,
                REFRESH_TOKEN_AAD,
                &row.refresh_token_ciphertext,
                &row.refresh_token_nonce,
            ) else {
                let _ = self
                    .mark_connection_needs_reauth(row.id, "Stored OAuth token could not be decrypted. Reconnect to restore access.")
                    .await;
                continue;
            };
            match refresh_google_token(&config, &refresh_token).await {
                RefreshOutcome::Refreshed(tok) => {
                    let new_exp = tok.expires_in.map(|s| Utc::now() + chrono::Duration::seconds(s));
                    if let Err(err) = self
                        .save_refreshed_tokens(row.id, &tok.access_token, tok.refresh_token.as_deref(), new_exp)
                        .await
                    {
                        tracing::warn!(connection = %row.id, error = %err, "could not store refreshed Google token");
                    } else {
                        refreshed += 1;
                    }
                }
                RefreshOutcome::NeedsReauth(msg) => {
                    let _ = self.mark_connection_needs_reauth(row.id, &msg).await;
                }
                RefreshOutcome::Transient(msg) => {
                    tracing::warn!(connection = %row.id, error = %msg, "transient Google token refresh error");
                }
            }
        }
        Ok(refreshed)
    }

}

pub async fn refresh_loop(store: WorldStore, wake: Arc<Notify>) {
    const INTERVAL: Duration = Duration::from_secs(120);
    loop {
        if let Err(err) = store.refresh_due_connections().await {
            tracing::warn!(error = %err, "OAuth connection refresh sweep failed");
        }
        tokio::select! {
            _ = tokio::time::sleep(INTERVAL) => {}
            _ = wake.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(pkce_challenge_s256(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let generated = generate_pkce_verifier().unwrap();
        assert!(generated.len() >= 43);
        assert_ne!(generated, generate_pkce_verifier().unwrap());
    }

    #[test]
    fn oauth_state_binds_user_org_and_provider() {
        let key = [42u8; 32];
        let other_key = [99u8; 32];
        let user = Uuid::new_v4();
        let other_user = Uuid::new_v4();
        let org = Uuid::new_v4();
        let other_org = Uuid::new_v4();
        let state = sign_oauth_state_with_key(&key, user, org, "google_calendar").unwrap();

        assert!(verify_oauth_state_with_key(&key, &state, user, org, "google_calendar"));
        assert!(!verify_oauth_state_with_key(&key, &state, other_user, org, "google_calendar"));
        assert!(!verify_oauth_state_with_key(&key, &state, user, other_org, "google_calendar"));
        assert!(!verify_oauth_state_with_key(&key, &state, user, org, "gmail"));
        assert!(!verify_oauth_state_with_key(&other_key, &state, user, org, "google_calendar"));
        assert!(!verify_oauth_state_with_key(&key, "tampered.state", user, org, "google_calendar"));
    }

    #[test]
    fn encrypts_and_rotates_connection_tokens_with_distinct_aad() {
        let old_key = [11u8; 32];
        let new_key = [22u8; 32];
        let conn_id = Uuid::new_v4();
        let other_conn = Uuid::new_v4();

        let (access_ct, access_nonce) = environment::encrypt(&old_key, conn_id, ACCESS_TOKEN_AAD, b"ya29.access").unwrap();
        let (refresh_ct, refresh_nonce) = environment::encrypt(&old_key, conn_id, REFRESH_TOKEN_AAD, b"1//refresh").unwrap();

        let opened = environment::open_with_keys_for_test(&new_key, &[old_key], conn_id, ACCESS_TOKEN_AAD, &access_ct, &access_nonce);
        assert_eq!(opened, Some((b"ya29.access".to_vec(), true)));

        assert!(environment::open_with_keys_for_test(&new_key, &[old_key], conn_id, REFRESH_TOKEN_AAD, &access_ct, &access_nonce).is_none());
        assert!(environment::open_with_keys_for_test(&new_key, &[old_key], other_conn, ACCESS_TOKEN_AAD, &access_ct, &access_nonce).is_none());

        let (rotated_ct, rotated_nonce) = environment::encrypt(&new_key, conn_id, REFRESH_TOKEN_AAD, b"1//refresh").unwrap();
        let rotated = environment::open_with_keys_for_test(&new_key, &[old_key], conn_id, REFRESH_TOKEN_AAD, &rotated_ct, &rotated_nonce);
        assert_eq!(rotated, Some((b"1//refresh".to_vec(), false)));
        let _ = (refresh_ct, refresh_nonce);
    }

    #[test]
    fn sanitizes_return_to_against_open_redirects() {
        assert_eq!(sanitize_return_to(Some("/app?tab=1")), "/app?tab=1");
        assert_eq!(sanitize_return_to(None), "/app");
        assert_eq!(sanitize_return_to(Some("https://evil.example")), "/app");
        assert_eq!(sanitize_return_to(Some("//evil.example/path")), "/app");
        assert_eq!(sanitize_return_to(Some("/app\r\nSet-Cookie: bad=1")), "/app");
    }

    #[test]
    fn builds_google_auth_url_with_pkce_and_scopes() {
        let cfg = GoogleOAuthConfig {
            client_id: "cid-123".into(),
            client_secret: "sec-456".into(),
            redirect_uri: "https://loka.example/api/world/connections/oauth/callback".into(),
        };
        let url = build_google_auth_url(&cfg, "google-calendar", "st.sig", "ch_123").unwrap();
        assert!(url.starts_with(GOOGLE_AUTH_URL));
        assert!(url.contains("code_challenge=ch_123"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("calendar.readonly"));
        assert!(build_google_auth_url(&cfg, "linear", "st.sig", "ch_123").is_err());
    }

    #[tokio::test]
    async fn connections_lifecycle_rotation_and_cleanup_in_db() -> Result<()> {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(5).await? else {
            return Ok(());
        };
        environment::initialize_for_tests();
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());

        let tag = Uuid::new_v4().simple().to_string();
        let admin_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let other_user_id = Uuid::new_v4();
        for (uid, role_admin, prefix) in [
            (admin_id, true, "admin"),
            (user_id, false, "user"),
            (other_user_id, false, "other"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, email, name, instance_admin) VALUES ($1, $2, $3, $4)",
            )
            .bind(uid)
            .bind(format!("{prefix}-{tag}@example.test"))
            .bind(format!("{prefix}-{tag}"))
            .bind(role_admin)
            .execute(&pool)
            .await?;
        }

        let org_a = Uuid::new_v4();
        let org_b = Uuid::new_v4();
        let slug_a = format!("org-a-{}", &tag[..8]);
        let slug_b = format!("org-b-{}", &tag[..8]);
        for (oid, slug, name) in [(org_a, &slug_a, "Org A"), (org_b, &slug_b, "Org B")] {
            sqlx::query("INSERT INTO orgs (id, slug, name) VALUES ($1, $2, $3)")
                .bind(oid)
                .bind(slug)
                .bind(name)
                .execute(&pool)
                .await?;
        }
        for (oid, uid, role) in [
            (org_a, admin_id, "owner"),
            (org_a, user_id, "member"),
            (org_a, other_user_id, "member"),
            (org_b, admin_id, "owner"),
            (org_b, user_id, "member"),
        ] {
            sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, $3)")
                .bind(oid)
                .bind(uid)
                .bind(role)
                .execute(&pool)
                .await?;
        }

        let agent_a = Uuid::new_v4();
        let agent_b = Uuid::new_v4();
        let other_agent = Uuid::new_v4();
        for (aid, uid, oid, slug) in [
            (agent_a, user_id, org_a, format!("a-{}", &tag[..8])),
            (agent_b, user_id, org_b, format!("b-{}", &tag[..8])),
            (other_agent, other_user_id, org_a, format!("o-{}", &tag[..8])),
        ] {
            sqlx::query(
                "INSERT INTO agent_profiles (id, slug, name, cli, model, owner_user_id, org_id, status)
                 VALUES ($1, $2, $2, 'claude', 'sonnet', $3, $4, 'idle')",
            )
            .bind(aid)
            .bind(&slug)
            .bind(uid)
            .bind(oid)
            .execute(&pool)
            .await?;
        }

        let (oauth_state, challenge) = store
            .create_oauth_state(user_id, org_a, "google_calendar", Some("/app"), Some(agent_a))
            .await?;
        assert!(store.consume_oauth_state(&oauth_state, other_user_id, org_a).await.is_err());
        assert!(store.consume_oauth_state(&oauth_state, user_id, org_b).await.is_err());
        let consumed = store.consume_oauth_state(&oauth_state, user_id, org_a).await?;
        assert_eq!(pkce_challenge_s256(&consumed.pkce_verifier), challenge);
        assert_eq!(consumed.agent_id, Some(agent_a));
        assert!(store.consume_oauth_state(&oauth_state, user_id, org_a).await.is_err());

        let future = Utc::now() + chrono::Duration::hours(1);
        let gcal = store
            .upsert_oauth_connection(UpsertOAuthConnection {
                user_id,
                org_id: org_a,
                provider: "google_calendar",
                external_account_email: Some("calendar-user@example.test"),
                external_account_label: "Calendar User",
                access_token: "ya29.initial-token",
                refresh_token: Some("1//initial-refresh"),
                scopes: &["https://www.googleapis.com/auth/calendar.readonly".to_string()],
                expires_at: Some(future),
            })
            .await?;
        assert!(store.set_connection_agent_grant(user_id, org_a, gcal.id, other_agent, Some("read")).await.is_err());
        let granted = store
            .set_connection_agent_grant(user_id, org_a, gcal.id, agent_a, Some("read"))
            .await?;
        assert_eq!(granted.agents.len(), 1);

        let access = store.agent_connection_access(agent_a, "google_calendar").await?;
        assert_eq!(access.access_token, "ya29.initial-token");
        assert_eq!(access.level, "read");

        let current_key = *environment::master_key()?;
        let next_key = [77u8; 32];
        let rotated = store.rotate_environment_key_with(&next_key, &[current_key]).await?;
        assert!(rotated.rotated >= 2);
        let rotated_back = store.rotate_environment_key_with(&current_key, &[next_key]).await?;
        assert!(rotated_back.rotated >= 2);
        let access_after = store.agent_connection_access(agent_a, "google_calendar").await?;
        assert_eq!(access_after.access_token, "ya29.initial-token");

        let hits = store.search(user_id, crate::access::Role::Write, org_a, "calendar-user", 8).await?;
        assert_eq!(hits.connections.len(), 1);
        assert_eq!(hits.connections[0].provider, "google_calendar");

        let lin_def = connectors::mcp_definition("linear", false).unwrap();
        let lin_srv = store.upsert_mcp_server("linear", &lin_def, "agent", Some(user_id), Some(org_a)).await?;
        store.attach_mcp_server(agent_a, lin_srv.id, true).await?;
        let pending_lin = store.record_mcp_connection(user_id, org_a, "linear", "Finish sign-in on first use", "pending").await?;
        assert_eq!(pending_lin.state, "pending");
        let confirmed_lin = store.confirm_connection(user_id, org_a, pending_lin.id, Some("MCP OAuth")).await?.unwrap();
        assert_eq!(confirmed_lin.state, "connected");

        let (prov, _) = store.disconnect_connection(user_id, org_a, confirmed_lin.id).await?.unwrap();
        assert_eq!(prov, "linear");
        let detached = store.detach_provider_mcp_servers(user_id, org_a, "linear").await?;
        assert_eq!(detached, 1);
        assert!(store.mcp_servers_for(agent_a).await?.is_empty());

        Ok(())
    }
}
