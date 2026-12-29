use serde_json::Value;

pub const OPENCODE: &str = "opencode";
pub const ENABLE_OPENCODE_ENV: &str = "WORLD_ENABLE_OPENCODE";
pub const OMP_CHAT_THINKING_ENV: &str = "WORLD_OMP_CHAT_THINKING";
pub const OMP_THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
pub const EFFORT_ORDER: &[&str] = OMP_THINKING_LEVELS;
pub const AGENT_REASONING_EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max"];
pub const REASONING_EFFORT_ERROR: &str = "reasoning_effort must be minimal, low, medium, high, xhigh, max, or default";
pub const DEFAULT_OMP_CHAT_THINKING: &str = "low";
pub const AGENT_CLIS: [&str; 5] = ["claude", "codex", "cursor", OPENCODE, "omp"];
pub const OPENCODE_DISABLED: &str =
    "OpenCode is disabled on this device. Switch the agent to another CLI, or have a device admin set WORLD_ENABLE_OPENCODE=1 and restart the runner.";

pub fn opencode_enabled() -> bool {
    flag_on(std::env::var(ENABLE_OPENCODE_ENV).ok().as_deref())
}

fn flag_on(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

pub fn cost_per_run(cli: &str) -> bool {
    matches!(cli, "omp" | OPENCODE)
}

pub fn tokens_only(cli: &str) -> bool {
    matches!(cli, "cursor" | "codex")
}

pub fn is_agent_cli(cli: &str) -> bool {
    AGENT_CLIS.contains(&cli)
}

pub fn enabled_here(cli: &str) -> bool {
    cli != OPENCODE || opencode_enabled()
}

pub fn agent_clis_here() -> Vec<&'static str> {
    AGENT_CLIS.into_iter().filter(|c| enabled_here(c)).collect()
}

pub fn cli_list_here() -> String {
    let clis = agent_clis_here();
    match clis.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => clis.join(""),
    }
}

pub fn runner_offers_opencode(capabilities: &Value) -> bool {
    capabilities.get("backends").and_then(|b| b.get(OPENCODE)).and_then(Value::as_bool) == Some(true)
}

pub fn allowed_on(cli: &str, runner_capabilities: Option<&Value>) -> bool {
    if cli != OPENCODE {
        return true;
    }
    match runner_capabilities {
        Some(caps) => runner_offers_opencode(caps),
        None => opencode_enabled(),
    }
}

pub fn omp_chat_thinking_from(value: Option<&str>) -> Option<String> {
    let Some(raw) = value else {
        return Some(DEFAULT_OMP_CHAT_THINKING.to_string());
    };
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || matches!(trimmed.as_str(), "default" | "inherit") {
        return None;
    }
    if OMP_THINKING_LEVELS.contains(&trimmed.as_str()) {
        Some(trimmed)
    } else {
        Some(DEFAULT_OMP_CHAT_THINKING.to_string())
    }
}

pub fn omp_chat_thinking() -> Option<String> {
    omp_chat_thinking_from(std::env::var(OMP_CHAT_THINKING_ENV).ok().as_deref())
}

fn gemini_supports_minimal(short: &str) -> bool {
    if short.starts_with("gemini-3.7-") || short.starts_with("gemini-3.8-") || short.starts_with("gemini-4-") {
        return false;
    }
    short.contains("flash") || short.contains("lite")
}

fn omp_model_efforts(model: &str) -> &'static [&'static str] {
    let lower = model.trim().to_ascii_lowercase();
    let short = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let is_google_vertex_or_gemini = lower.contains("google-vertex/")
        || lower.contains("vertex")
        || short.starts_with("gemini");
    if is_google_vertex_or_gemini {
        if gemini_supports_minimal(short) {
            return &["minimal", "low", "medium", "high"];
        }
        return &["low", "medium", "high"];
    }
    if short.starts_with("claude") {
        return &["low", "medium", "high", "xhigh", "max"];
    }
    OMP_THINKING_LEVELS
}

pub fn supported_efforts(cli: &str, model: &str) -> &'static [&'static str] {
    match cli {
        "claude" => &["low", "medium", "high", "xhigh", "max"],
        "codex" => &["minimal", "low", "medium", "high", "xhigh"],
        "omp" => omp_model_efforts(model),
        _ => &[],
    }
}

fn effort_rank(level: &str) -> Option<usize> {
    EFFORT_ORDER.iter().position(|candidate| *candidate == level)
}

pub fn clamp_effort_against(effort: &str, supported: &[&str]) -> Option<String> {
    let level = effort.trim().to_ascii_lowercase();
    if level.is_empty() || supported.is_empty() {
        return None;
    }
    if supported.iter().any(|candidate| candidate.eq_ignore_ascii_case(&level)) {
        return Some(level);
    }
    let target = effort_rank(&level)?;
    supported
        .iter()
        .filter_map(|candidate| {
            let normalized = candidate.trim().to_ascii_lowercase();
            effort_rank(&normalized).map(|rank| (rank.abs_diff(target), rank, normalized))
        })
        .min_by_key(|(distance, rank, _)| (*distance, *rank))
        .map(|(_, _, normalized)| normalized)
}

pub fn clamp_effort(cli: &str, model: &str, effort: Option<&str>) -> Option<String> {
    clamp_effort_against(effort?, supported_efforts(cli, model))
}
pub fn parse_agent_reasoning_effort(
    raw: Option<&Value>,
    cli: &str,
    model: &str,
) -> std::result::Result<Option<Option<String>>, String> {
    crate::effort::parse_agent_reasoning_effort_with_catalog(raw, cli, model, &crate::effort::EffortCatalog::default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeToolSearch {
    ClaudeGated,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendMeta {
    pub id: &'static str,
    pub default_model: &'static str,
    pub preassigns_session_id: bool,
    pub supports_guest_sessions: bool,
    pub supports_urgent_fast_mode: bool,
    pub uses_omp_chat_thinking: bool,
    pub supports_vertex_keys: bool,
    pub native_tool_search: NativeToolSearch,
}

pub const BACKEND_META: [BackendMeta; 5] = [
    BackendMeta {
        id: "claude",
        default_model: "sonnet",
        preassigns_session_id: true,
        supports_guest_sessions: true,
        supports_urgent_fast_mode: true,
        uses_omp_chat_thinking: false,
        supports_vertex_keys: false,
        native_tool_search: NativeToolSearch::ClaudeGated,
    },
    BackendMeta {
        id: "codex",
        default_model: "gpt-5.4",
        preassigns_session_id: false,
        supports_guest_sessions: false,
        supports_urgent_fast_mode: false,
        uses_omp_chat_thinking: false,
        supports_vertex_keys: false,
        native_tool_search: NativeToolSearch::Always,
    },
    BackendMeta {
        id: "cursor",
        default_model: "sonnet",
        preassigns_session_id: false,
        supports_guest_sessions: false,
        supports_urgent_fast_mode: false,
        uses_omp_chat_thinking: false,
        supports_vertex_keys: false,
        native_tool_search: NativeToolSearch::Never,
    },
    BackendMeta {
        id: OPENCODE,
        default_model: "sonnet",
        preassigns_session_id: false,
        supports_guest_sessions: false,
        supports_urgent_fast_mode: false,
        uses_omp_chat_thinking: false,
        supports_vertex_keys: false,
        native_tool_search: NativeToolSearch::Never,
    },
    BackendMeta {
        id: "omp",
        default_model: "fal/kimi-k3",
        preassigns_session_id: false,
        supports_guest_sessions: false,
        supports_urgent_fast_mode: false,
        uses_omp_chat_thinking: true,
        supports_vertex_keys: true,
        native_tool_search: NativeToolSearch::Never,
    },
];

pub fn meta(cli: &str) -> Option<&'static BackendMeta> {
    BACKEND_META.iter().find(|entry| entry.id == cli)
}

pub fn default_model(cli: &str) -> &'static str {
    meta(cli).map_or("sonnet", |entry| entry.default_model)
}

pub fn preassigns_session_id(cli: &str) -> bool {
    meta(cli).is_some_and(|entry| entry.preassigns_session_id)
}

pub fn supports_guest_sessions(cli: &str) -> bool {
    meta(cli).is_some_and(|entry| entry.supports_guest_sessions)
}

pub fn supports_urgent_fast_mode(cli: &str) -> bool {
    meta(cli).is_some_and(|entry| entry.supports_urgent_fast_mode)
}

pub fn default_chat_effort(cli: &str) -> Option<String> {
    meta(cli)
        .is_some_and(|entry| entry.uses_omp_chat_thinking)
        .then(omp_chat_thinking)
        .flatten()
}

pub fn supports_vertex_keys(cli: &str) -> bool {
    meta(cli).is_some_and(|entry| entry.supports_vertex_keys)
}

pub fn native_tool_search(cli: &str) -> NativeToolSearch {
    meta(cli).map_or(NativeToolSearch::Never, |entry| entry.native_tool_search)
}

pub fn map_t3_driver_to_cli(driver: &str) -> Option<&'static str> {
    match driver.trim().to_ascii_lowercase().as_str() {
        "claude" | "claudeagent" | "claude-agent" | "claude_agent" | "claude-code" | "claude_code" => {
            Some("claude")
        }
        "codex" | "openai-codex" | "openai_codex" => Some("codex"),
        "cursor" | "cursor-agent" | "cursor_agent" => Some("cursor"),
        "opencode" | "open-code" | "open_code" => Some("opencode"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opencode_flag_parsing() {
        assert!(!flag_on(None));
        assert!(!flag_on(Some("")));
        assert!(!flag_on(Some("0")));
        assert!(flag_on(Some("1")));
        assert!(flag_on(Some(" TRUE ")));
    }

    #[test]
    fn runners_must_advertise_opencode() {
        assert!(allowed_on("claude", Some(&json!({}))));
        assert!(!allowed_on(OPENCODE, Some(&json!({}))));
        assert!(!allowed_on(OPENCODE, Some(&json!({"backends": {"opencode": false}}))));
        assert!(allowed_on(OPENCODE, Some(&json!({"backends": {"opencode": true}}))));
    }

    #[test]
    fn omp_chat_thinking_defaults_low_and_respects_override() {
        assert_eq!(omp_chat_thinking_from(None).as_deref(), Some("low"));
        assert_eq!(omp_chat_thinking_from(Some("medium")).as_deref(), Some("medium"));
        assert_eq!(omp_chat_thinking_from(Some(" MINIMAL ")).as_deref(), Some("minimal"));
        assert_eq!(omp_chat_thinking_from(Some("default")), None);
        assert_eq!(omp_chat_thinking_from(Some("inherit")), None);
        assert_eq!(omp_chat_thinking_from(Some("")), None);
        assert_eq!(omp_chat_thinking_from(Some("bogus")).as_deref(), Some("low"));
    }

    #[test]
    fn clamp_effort_normalizes_unsupported_levels_across_clis_and_models() {
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("minimal")).as_deref(), Some("low"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("off")).as_deref(), Some("low"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("xhigh")).as_deref(), Some("high"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("max")).as_deref(), Some("high"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("medium")).as_deref(), Some("medium"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-3-flash", Some("minimal")).as_deref(), Some("minimal"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-3.7-flash", Some("minimal")).as_deref(), Some("low"));
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-3.8-flash", Some("minimal")).as_deref(), Some("low"));
        assert_eq!(clamp_effort("claude", "sonnet", Some("minimal")).as_deref(), Some("low"));
        assert_eq!(clamp_effort("codex", "gpt-5.4", Some("max")).as_deref(), Some("xhigh"));
        assert_eq!(clamp_effort("codex", "gpt-5.4", Some("minimal")).as_deref(), Some("minimal"));
        assert_eq!(clamp_effort("cursor", "sonnet", Some("high")), None);
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", Some("bogus")), None);
        assert_eq!(clamp_effort("omp", "google-vertex/gemini-4-neon", None), None);
    }

    #[test]
    fn parse_agent_reasoning_effort_clamps_clears_and_rejects_invalid() {
        assert_eq!(parse_agent_reasoning_effort(None, "omp", "google-vertex/gemini-4-neon"), Ok(None));
        assert_eq!(parse_agent_reasoning_effort(Some(&Value::Null), "omp", "google-vertex/gemini-4-neon"), Ok(Some(None)));
        assert_eq!(parse_agent_reasoning_effort(Some(&json!("default")), "omp", "google-vertex/gemini-4-neon"), Ok(Some(None)));
        assert_eq!(parse_agent_reasoning_effort(Some(&json!("")), "omp", "google-vertex/gemini-4-neon"), Ok(Some(None)));
        assert_eq!(
            parse_agent_reasoning_effort(Some(&json!("minimal")), "omp", "google-vertex/gemini-4-neon"),
            Ok(Some(Some("low".to_string()))),
        );
        assert_eq!(
            parse_agent_reasoning_effort(Some(&json!("xhigh")), "omp", "google-vertex/gemini-4-neon"),
            Ok(Some(Some("high".to_string()))),
        );
        assert_eq!(
            parse_agent_reasoning_effort(Some(&json!("medium")), "omp", "google-vertex/gemini-4-neon"),
            Ok(Some(Some("medium".to_string()))),
        );
        assert_eq!(
            parse_agent_reasoning_effort(Some(&json!("minimal")), "codex", "gpt-5.4"),
            Ok(Some(Some("minimal".to_string()))),
        );
        assert_eq!(parse_agent_reasoning_effort(Some(&json!("high")), "cursor", "sonnet"), Ok(Some(None)));
        assert!(parse_agent_reasoning_effort(Some(&json!("turbo")), "omp", "google-vertex/gemini-4-neon").is_err());
        assert!(parse_agent_reasoning_effort(Some(&json!(42)), "omp", "google-vertex/gemini-4-neon").is_err());
    }
}
