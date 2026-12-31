use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use loka_shared::world::{ChatInputAnchor, WorldStore, INPUT_RESOLUTION_AUTO_RESOLVED};
use serde::Deserialize;
use serde_json::{json, Value};
use tracing::debug;
use uuid::Uuid;

const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(300);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_SNAPSHOT_ANCHORS: i64 = 25;
const MAX_CONTEXT_MESSAGES: i64 = 6;
const MAX_BURST_CHARS: usize = 600;
const MAX_BURST_MESSAGES: usize = 5;

const WATERFALL: &[(&str, &str)] = &[
    ("gemini", "gemini-2.5-flash-lite"),
    ("anthropic", "claude-haiku-4-5-20251001"),
    ("openai", "gpt-4.1-nano"),
    ("openrouter", "google/gemini-2.5-flash-lite"),
];

const SYSTEM_PROMPT: &str = "You classify which open agent input prompts a user's reply has already answered or settled. \
Return strict JSON only: {\"resolved_ids\":[\"<id>\"]}. \
Include an anchor id ONLY when the user's message clearly answers, approves, rejects, dismisses, or supersedes that specific prompt. \
When uncertain or when a prompt is for a different topic, omit its id. Never invent ids.";

#[derive(Debug, Clone)]
pub struct ProviderEndpoints {
    pub gemini: String,
    pub anthropic: String,
    pub openai: String,
    pub openrouter: String,
}

impl Default for ProviderEndpoints {
    fn default() -> Self {
        Self {
            gemini: "https://generativelanguage.googleapis.com".to_string(),
            anthropic: "https://api.anthropic.com".to_string(),
            openai: "https://api.openai.com".to_string(),
            openrouter: "https://openrouter.ai".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSpec {
    Disabled,
    Override { provider: String, model: String },
    Waterfall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedModel {
    provider: String,
    model: String,
    api_key: String,
}

struct PendingBurst {
    generation: u64,
    messages: Vec<String>,
}

pub struct InputResolver {
    pending: Arc<Mutex<HashMap<(Uuid, Uuid), PendingBurst>>>,
    http: reqwest::Client,
    debounce: Duration,
    timeout: Duration,
    endpoints: ProviderEndpoints,
    override_model: Option<ModelSpec>,
    override_key: Option<String>,
}

impl InputResolver {
    pub fn global() -> &'static Self {
        static INSTANCE: LazyLock<InputResolver> = LazyLock::new(|| {
            InputResolver::new(DEFAULT_DEBOUNCE, DEFAULT_TIMEOUT, ProviderEndpoints::default())
        });
        &INSTANCE
    }

    pub fn new(debounce: Duration, timeout: Duration, endpoints: ProviderEndpoints) -> Self {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            http,
            debounce,
            timeout,
            endpoints,
            override_model: None,
            override_key: None,
        }
    }

    #[cfg(test)]
    pub fn with_override(mut self, model: ModelSpec, api_key: Option<String>) -> Self {
        self.override_model = Some(model);
        self.override_key = api_key;
        self
    }

    pub fn schedule(&self, store: WorldStore, agent_id: Uuid, viewer: Uuid, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let spec = self.model_spec();
        if matches!(spec, ModelSpec::Disabled) {
            return;
        }
        let key = (agent_id, viewer);
        let should_spawn = {
            let Ok(mut map) = self.pending.lock() else {
                return;
            };
            let entry = map.entry(key).or_insert_with(|| PendingBurst {
                generation: 0,
                messages: Vec::new(),
            });
            entry.generation += 1;
            entry.messages.push(trimmed.chars().take(MAX_BURST_CHARS).collect());
            if entry.messages.len() > MAX_BURST_MESSAGES {
                let excess = entry.messages.len() - MAX_BURST_MESSAGES;
                entry.messages.drain(..excess);
            }
            entry.generation == 1
        };
        if !should_spawn {
            return;
        }
        let pending = Arc::clone(&self.pending);
        let http = self.http.clone();
        let debounce = self.debounce;
        let timeout = self.timeout;
        let endpoints = self.endpoints.clone();
        let override_key = self.override_key.clone();
        tokio::spawn(async move {
            let burst_text = loop {
                let seen_gen = {
                    let Ok(map) = pending.lock() else {
                        return;
                    };
                    match map.get(&key) {
                        Some(entry) => entry.generation,
                        None => return,
                    }
                };
                tokio::time::sleep(debounce).await;
                let Ok(mut map) = pending.lock() else {
                    return;
                };
                match map.get(&key) {
                    Some(entry) if entry.generation != seen_gen => continue,
                    Some(_) => {
                        if let Some(done) = map.remove(&key) {
                            break coalesce_burst(&done.messages);
                        }
                        return;
                    }
                    None => return,
                }
            };
            if burst_text.is_empty() {
                return;
            }
            if let Err(err) = run_resolution(
                &store,
                &http,
                &endpoints,
                timeout,
                &spec,
                override_key.as_deref(),
                agent_id,
                viewer,
                &burst_text,
            )
            .await
            {
                debug!(error = %err, agent_id = %agent_id, "async input resolver skipped");
            }
        });
    }

    fn model_spec(&self) -> ModelSpec {
        if let Some(spec) = &self.override_model {
            return spec.clone();
        }
        parse_model_spec(loka_shared::loka_env::var("INPUT_RESOLVER_MODEL").as_deref())
    }
}

pub fn schedule(store: WorldStore, agent_id: Uuid, viewer: Uuid, text: &str) {
    InputResolver::global().schedule(store, agent_id, viewer, text);
}

pub fn parse_model_spec(raw: Option<&str>) -> ModelSpec {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return ModelSpec::Waterfall;
    };
    let lower = raw.to_ascii_lowercase();
    if matches!(lower.as_str(), "off" | "none" | "false" | "disabled" | "0") {
        return ModelSpec::Disabled;
    }
    if let Some((provider, model)) = raw.split_once(':') {
        let p = provider.trim().to_ascii_lowercase();
        let m = model.trim();
        if matches!(p.as_str(), "gemini" | "anthropic" | "openai" | "openrouter") && !m.is_empty() {
            return ModelSpec::Override { provider: p, model: m.to_string() };
        }
    }
    let inferred = if lower.starts_with("gemini") {
        "gemini"
    } else if lower.starts_with("claude") {
        "anthropic"
    } else if lower.contains('/') {
        "openrouter"
    } else if lower.starts_with("gpt") || lower.starts_with("o1") || lower.starts_with("o3") || lower.starts_with("o4") {
        "openai"
    } else {
        return ModelSpec::Waterfall;
    };
    ModelSpec::Override { provider: inferred.to_string(), model: raw.to_string() }
}

fn coalesce_burst(messages: &[String]) -> String {
    let joined = messages.join("\n");
    joined.chars().take(MAX_BURST_CHARS).collect()
}

fn provider_env_name(provider: &str) -> Option<&'static str> {
    match provider {
        "gemini" => Some("GEMINI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "openai" => Some("OPENAI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        _ => None,
    }
}

async fn pick_model(
    store: &WorldStore,
    key_owner: Uuid,
    org: Uuid,
    spec: &ModelSpec,
    override_key: Option<&str>,
) -> Option<ResolvedModel> {
    match spec {
        ModelSpec::Disabled => None,
        ModelSpec::Override { provider, model } => {
            let api_key = match override_key {
                Some(k) if !k.trim().is_empty() => k.trim().to_string(),
                _ => {
                    let env_name = provider_env_name(provider)?;
                    store.provider_key(key_owner, org, env_name).await.ok().flatten()?
                }
            };
            Some(ResolvedModel { provider: provider.clone(), model: model.clone(), api_key })
        }
        ModelSpec::Waterfall => {
            for (provider, model) in WATERFALL {
                if let Some(k) = override_key.filter(|k| !k.trim().is_empty()) {
                    return Some(ResolvedModel {
                        provider: (*provider).to_string(),
                        model: (*model).to_string(),
                        api_key: k.trim().to_string(),
                    });
                }
                let Some(env_name) = provider_env_name(provider) else {
                    continue;
                };
                if let Ok(Some(api_key)) = store.provider_key(key_owner, org, env_name).await {
                    if !api_key.trim().is_empty() {
                        return Some(ResolvedModel {
                            provider: (*provider).to_string(),
                            model: (*model).to_string(),
                            api_key,
                        });
                    }
                }
            }
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_resolution(
    store: &WorldStore,
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    timeout: Duration,
    spec: &ModelSpec,
    override_key: Option<&str>,
    agent_id: Uuid,
    viewer: Uuid,
    user_reply: &str,
) -> anyhow::Result<Vec<Uuid>> {
    if !store.has_open_input_anchors(agent_id).await? {
        return Ok(Vec::new());
    }
    let anchors = store.list_open_input_anchors(agent_id, viewer, MAX_SNAPSHOT_ANCHORS).await?;
    if anchors.is_empty() {
        return Ok(Vec::new());
    }
    let agent = store.get_agent(agent_id).await?;
    let key_owner = agent.as_ref().and_then(|a| a.owner_user_id).unwrap_or(viewer);
    let org = agent.as_ref().and_then(|a| a.org_id).unwrap_or(loka_shared::orgs::DEFAULT_ORG);
    let Some(chosen) = pick_model(store, key_owner, org, spec, override_key).await else {
        return Ok(Vec::new());
    };
    let context = store
        .recent_conversation_context(agent_id, viewer, MAX_CONTEXT_MESSAGES)
        .await
        .unwrap_or_default();
    let (user_prompt, allowlist) = build_prompt(&anchors, &context, user_reply);
    let raw_text = tokio::time::timeout(timeout, call_provider(http, endpoints, &chosen, &user_prompt))
        .await
        .map_err(|_| anyhow::anyhow!("input resolver timed out"))??;
    let resolved_ids = parse_resolved_ids(&raw_text, &allowlist);
    if resolved_ids.is_empty() {
        return Ok(Vec::new());
    }
    let settled = store
        .auto_resolve_referenced_inputs(agent_id, viewer, &resolved_ids, INPUT_RESOLUTION_AUTO_RESOLVED)
        .await?;
    Ok(settled.into_iter().map(|m| m.id).collect())
}

fn short_anchor_id(id: Uuid) -> String {
    id.simple().to_string()[..8].to_string()
}

fn build_prompt(
    anchors: &[ChatInputAnchor],
    context: &[(String, String)],
    user_reply: &str,
) -> (String, HashMap<String, Uuid>) {
    let mut allowlist: HashMap<String, Uuid> = HashMap::new();
    let mut lines = Vec::new();
    lines.push("Open input prompts waiting for the user:".to_string());
    for anchor in anchors {
        let short = short_anchor_id(anchor.id);
        allowlist.insert(short.clone(), anchor.id);
        allowlist.insert(anchor.id.to_string(), anchor.id);
        allowlist.insert(anchor.id.simple().to_string(), anchor.id);
        let tag = anchor.input_tag.as_deref().unwrap_or("ask");
        let label = anchor.input_label.trim();
        let excerpt: String = anchor.excerpt.trim().chars().take(220).collect();
        lines.push(format!("- id={short} tag={tag} label=\"{label}\" text=\"{excerpt}\""));
    }
    if !context.is_empty() {
        lines.push(String::new());
        lines.push("Recent conversation:".to_string());
        for (author, body) in context {
            let trimmed: String = body.trim().chars().take(220).collect();
            lines.push(format!("{author}: {trimmed}"));
        }
    }
    lines.push(String::new());
    lines.push(format!("Latest user reply:\n{user_reply}"));
    lines.push(String::new());
    lines.push("Respond with JSON: {\"resolved_ids\": [...]}".to_string());
    (lines.join("\n"), allowlist)
}

#[derive(Deserialize)]
struct ResolverOutput {
    #[serde(default)]
    resolved_ids: Vec<String>,
}

pub fn parse_resolved_ids(raw: &str, allowlist: &HashMap<String, Uuid>) -> Vec<Uuid> {
    let cleaned = strip_json_fences(raw);
    let parsed: ResolverOutput = match serde_json::from_str(cleaned) {
        Ok(out) => out,
        Err(_) => {
            let Some(start) = cleaned.find('{') else {
                return Vec::new();
            };
            let Some(end) = cleaned.rfind('}') else {
                return Vec::new();
            };
            match serde_json::from_str(&cleaned[start..=end]) {
                Ok(out) => out,
                Err(_) => return Vec::new(),
            }
        }
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for token in parsed.resolved_ids {
        let key = token
            .trim()
            .strip_prefix("msg:")
            .unwrap_or(token.trim())
            .to_ascii_lowercase();
        if let Some(&id) = allowlist.get(&key) {
            if seen.insert(id) {
                out.push(id);
            }
        }
    }
    out
}

fn strip_json_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed);
    stripped.trim().strip_suffix("```").unwrap_or(stripped).trim()
}

async fn call_provider(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    chosen: &ResolvedModel,
    user_prompt: &str,
) -> anyhow::Result<String> {
    match chosen.provider.as_str() {
        "gemini" => {
            let url = format!(
                "{}/v1beta/models/{}:generateContent?key={}",
                endpoints.gemini.trim_end_matches('/'),
                urlencoding::encode(&chosen.model),
                urlencoding::encode(&chosen.api_key),
            );
            let body = json!({
                "system_instruction": { "parts": [{ "text": SYSTEM_PROMPT }] },
                "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
                "generationConfig": {
                    "temperature": 0.0,
                    "maxOutputTokens": 128,
                    "responseMimeType": "application/json"
                }
            });
            let resp: Value = http.post(&url).json(&body).send().await?.error_for_status()?.json().await?;
            Ok(resp
                .pointer("/candidates/0/content/parts/0/text")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_string())
        }
        "anthropic" => {
            let url = format!("{}/v1/messages", endpoints.anthropic.trim_end_matches('/'));
            let body = json!({
                "model": chosen.model,
                "max_tokens": 128,
                "temperature": 0.0,
                "system": SYSTEM_PROMPT,
                "messages": [{ "role": "user", "content": user_prompt }]
            });
            let resp: Value = http
                .post(&url)
                .header("x-api-key", &chosen.api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            Ok(resp
                .pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_string())
        }
        "openai" | "openrouter" => {
            let base = if chosen.provider == "openai" {
                &endpoints.openai
            } else {
                &endpoints.openrouter
            };
            let url = format!("{}/v1/chat/completions", base.trim_end_matches('/'));
            let body = json!({
                "model": chosen.model,
                "temperature": 0.0,
                "max_tokens": 128,
                "response_format": { "type": "json_object" },
                "messages": [
                    { "role": "system", "content": SYSTEM_PROMPT },
                    { "role": "user", "content": user_prompt }
                ]
            });
            let resp: Value = http
                .post(&url)
                .bearer_auth(&chosen.api_key)
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            Ok(resp
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_string())
        }
        other => anyhow::bail!("unsupported input resolver provider: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use axum::{routing::post, Json, Router};
    use tokio::net::TcpListener;

    #[test]
    fn parses_model_overrides_and_disabled() {
        assert_eq!(parse_model_spec(None), ModelSpec::Waterfall);
        assert_eq!(parse_model_spec(Some("")), ModelSpec::Waterfall);
        assert_eq!(parse_model_spec(Some("off")), ModelSpec::Disabled);
        assert_eq!(parse_model_spec(Some("NONE")), ModelSpec::Disabled);
        assert_eq!(
            parse_model_spec(Some("anthropic:claude-haiku-4-5-20251001")),
            ModelSpec::Override {
                provider: "anthropic".to_string(),
                model: "claude-haiku-4-5-20251001".to_string(),
            }
        );
        assert_eq!(
            parse_model_spec(Some("gemini-2.5-flash-lite")),
            ModelSpec::Override {
                provider: "gemini".to_string(),
                model: "gemini-2.5-flash-lite".to_string(),
            }
        );
        assert_eq!(
            parse_model_spec(Some("gpt-4.1-nano")),
            ModelSpec::Override {
                provider: "openai".to_string(),
                model: "gpt-4.1-nano".to_string(),
            }
        );
        assert_eq!(
            parse_model_spec(Some("google/gemini-2.5-flash-lite")),
            ModelSpec::Override {
                provider: "openrouter".to_string(),
                model: "google/gemini-2.5-flash-lite".to_string(),
            }
        );
    }

    #[test]
    fn parse_resolved_ids_enforces_strict_allowlist() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let mut allowlist = HashMap::new();
        allowlist.insert(short_anchor_id(a), a);
        allowlist.insert(a.to_string(), a);
        allowlist.insert(short_anchor_id(b), b);

        let raw = format!(
            "```json\n{{\"resolved_ids\":[\"{}\", \"deadbeef\", \"{}\", \"msg:{}\"]}}\n```",
            short_anchor_id(a),
            Uuid::new_v4(),
            short_anchor_id(a),
        );
        let ids = parse_resolved_ids(&raw, &allowlist);
        assert_eq!(ids, vec![a]);
        assert!(parse_resolved_ids("not json at all", &allowlist).is_empty());
    }

    #[tokio::test]
    async fn mock_http_debounce_and_allowlist_resolution() -> anyhow::Result<()> {
        let Some(db) = loka_shared::test_db::connect_isolated_db_with_max(4).await? else {
            return Ok(());
        };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, world_role) VALUES ($1, 'admin') RETURNING id",
        )
        .bind(format!("resolver-{tag}@test.dev"))
        .fetch_one(&pool)
        .await?;
        let agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Res', 'claude', 'haiku', $2) RETURNING id",
        )
        .bind(format!("res-{tag}"))
        .bind(owner)
        .fetch_one(&pool)
        .await?;

        let anchor_a = store
            .insert_message(loka_shared::world::NewMessage {
                agent_id: agent,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent),
                session_id: None,
                run_id: None,
                body: "Should we enable feature X?",
                meta: json!({}),
            })
            .await?;
        let anchor_b = store
            .insert_message(loka_shared::world::NewMessage {
                agent_id: agent,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent),
                session_id: None,
                run_id: None,
                body: "Pick a color for the banner.",
                meta: json!({}),
            })
            .await?;
        store
            .mark_message_needs_input(agent, Some(anchor_a.id), "Feature X", Some("decision"))
            .await?;
        store
            .mark_message_needs_input(agent, Some(anchor_b.id), "Banner color", Some("ask"))
            .await?;
        store
            .emit(
                loka_shared::world::NewEvent::new("attention.requested")
                    .agent(agent)
                    .payload(json!({ "message_id": anchor_a.id, "question": "Should we enable feature X?" })),
                None,
            )
            .await?;

        let hits = Arc::new(AtomicUsize::new(0));
        let seen_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let target_short = short_anchor_id(anchor_a.id);
        let hits_c = Arc::clone(&hits);
        let bodies_c = Arc::clone(&seen_bodies);

        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(payload): Json<Value>| {
                let hits = Arc::clone(&hits_c);
                let bodies = Arc::clone(&bodies_c);
                let target_short = target_short.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    if let Some(content) = payload.pointer("/messages/1/content").and_then(Value::as_str) {
                        bodies.lock().unwrap().push(content.to_string());
                    }
                    let reply = json!({
                        "resolved_ids": [target_short, "00000000"]
                    })
                    .to_string();
                    Json(json!({
                        "choices": [{ "message": { "content": reply } }]
                    }))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let endpoints = ProviderEndpoints {
            openai: format!("http://{addr}"),
            ..ProviderEndpoints::default()
        };
        let resolver = InputResolver::new(Duration::from_millis(80), Duration::from_secs(2), endpoints)
            .with_override(
                ModelSpec::Override {
                    provider: "openai".to_string(),
                    model: "gpt-4.1-nano".to_string(),
                },
                Some("test-key".to_string()),
            );

        resolver.schedule(store.clone(), agent, owner, "yes");
        tokio::time::sleep(Duration::from_millis(20)).await;
        resolver.schedule(store.clone(), agent, owner, "enable feature X");
        tokio::time::sleep(Duration::from_millis(20)).await;
        resolver.schedule(store.clone(), agent, owner, "please ship it");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let res: Option<String> = sqlx::query_scalar(
                "SELECT input_resolution FROM agent_messages WHERE id = $1",
            )
            .bind(anchor_a.id)
            .fetch_one(&pool)
            .await?;
            if res.as_deref() == Some(INPUT_RESOLUTION_AUTO_RESOLVED) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for auto_resolved");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert_eq!(hits.load(Ordering::SeqCst), 1, "burst should coalesce into 1 HTTP call");
        let captured = seen_bodies.lock().unwrap().join("\n");
        assert!(captured.contains("enable feature X") && captured.contains("please ship it"));

        let b_res: Option<String> = sqlx::query_scalar(
            "SELECT input_resolution FROM agent_messages WHERE id = $1",
        )
        .bind(anchor_b.id)
        .fetch_one(&pool)
        .await?;
        assert!(b_res.is_none(), "unrelated anchor B must remain open");

        let open_ask_a: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM world_notifications WHERE user_id = $1 AND kind = 'ask' AND message_id = $2 AND cleared_at IS NULL",
        )
        .bind(owner)
        .bind(anchor_a.id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(open_ask_a, 0, "matching ask notification must be cleared");

        let sync_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM world_events WHERE type = 'notifications.sync' AND actor_user_id = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await?;
        assert!(sync_events >= 1, "notifications.sync must be emitted");

        server.abort();
        Ok(())
    }
}
