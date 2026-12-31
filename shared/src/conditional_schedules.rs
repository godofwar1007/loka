use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use regex_lite::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::environment;
use crate::feeds::public_ip;
use crate::redaction::Redactor;
use crate::script_schedules::{output_hash, ScriptResult, ScriptSpec, MAX_OUTPUT_BYTES};
use crate::world::{AgentSchedule, NewEvent, WorldStore};

pub const CHECK_RUN_KIND: &str = "check";
pub const KIND_SCRIPT: &str = "script";
pub const KIND_HTTP: &str = "http";
pub const KIND_TOOL: &str = "tool";
pub const SHARED_DEVICE: &str = "Conditional schedules only run on your own device or cloud worker, not a shared device.";

pub const DEFAULT_HTTP_TIMEOUT_SECS: u64 = 30;
pub const MIN_HTTP_TIMEOUT_SECS: u64 = 5;
pub const MAX_HTTP_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 60;
pub const MIN_TOOL_TIMEOUT_SECS: u64 = 5;
pub const MAX_TOOL_TIMEOUT_SECS: u64 = 180;
pub const MAX_HTTP_BODY_BYTES: usize = 65_536;
pub const MAX_HTTP_URL_CHARS: usize = 2048;
pub const MAX_HTTP_HEADERS: usize = 32;
pub const MAX_CONDITION_DEPTH: usize = 8;
pub const MAX_CONDITION_NODES: usize = 32;
pub const MAX_REGEX_CHARS: usize = 512;
pub const MAX_REGEX_SIZE_BYTES: usize = 65_536;
pub const MAX_SUMMARY_CHARS: usize = 400;
pub const MAX_COOLDOWN_MINUTES: i32 = 10_080;
pub const MIN_WAIT_INTERVAL_SECS: i32 = 30;
pub const MAX_WAIT_INTERVAL_SECS: i32 = 3600;
pub const DEFAULT_WAIT_INTERVAL_SECS: i32 = 120;
pub const MIN_WAIT_MAX_MINUTES: i32 = 1;
pub const DEFAULT_WAIT_MAX_MINUTES: i32 = 120;
pub const MAX_WAIT_MAX_MINUTES: i32 = 1440;
pub const MAX_WAIT_REASON_CHARS: usize = 240;
pub const MAX_WAIT_SNIPPET_CHARS: usize = 2000;
pub const WAIT_STATE_WAITING: &str = "waiting";

fn default_http_method() -> String {
    "GET".to_string()
}

fn default_http_timeout() -> u64 {
    DEFAULT_HTTP_TIMEOUT_SECS
}

fn default_tool_timeout() -> u64 {
    DEFAULT_TOOL_TIMEOUT_SECS
}

fn default_true() -> bool {
    true
}

fn default_empty_object() -> Value {
    json!({})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    #[default]
    OnTransition,
    EveryMatch,
}

impl NotifyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            NotifyMode::OnTransition => "on_transition",
            NotifyMode::EveryMatch => "every_match",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "on_transition" | "transition" => Ok(NotifyMode::OnTransition),
            "every_match" | "always" => Ok(NotifyMode::EveryMatch),
            other => bail!("unknown notify_mode {other}; use on_transition or every_match"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalState {
    #[default]
    Ok,
    Triggered,
    Error,
}

impl SignalState {
    pub fn as_str(self) -> &'static str {
        match self {
            SignalState::Ok => "ok",
            SignalState::Triggered => "triggered",
            SignalState::Error => "error",
        }
    }

    pub fn parse_lossy(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("triggered") => SignalState::Triggered,
            Some("error") => SignalState::Error,
            _ => SignalState::Ok,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpSpec {
    pub url: String,
    #[serde(default = "default_http_method")]
    pub method: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default = "default_http_timeout")]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl HttpSpec {
    pub fn validated(
        url: &str,
        method: Option<&str>,
        headers: BTreeMap<String, String>,
        body: Option<&str>,
        timeout_secs: Option<u64>,
        label: Option<&str>,
        cloud_only: bool,
    ) -> Result<Self> {
        let url = url.trim();
        if url.is_empty() || url.len() > MAX_HTTP_URL_CHARS {
            bail!("http schedule requires a URL up to {MAX_HTTP_URL_CHARS} characters");
        }
        let parsed = check_http_url(url, !cloud_only)?;
        let method = method
            .map(|m| m.trim().to_ascii_uppercase())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(default_http_method);
        if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") {
            bail!("http method must be GET, POST, PUT, PATCH, DELETE or HEAD");
        }
        if headers.len() > MAX_HTTP_HEADERS {
            bail!("http schedule allows at most {MAX_HTTP_HEADERS} headers");
        }
        let mut clean_headers = BTreeMap::new();
        for (name, value) in headers {
            let name = name.trim();
            if name.is_empty() || name.len() > 128 {
                bail!("http header name is invalid");
            }
            reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow!("invalid http header name {name}"))?;
            if value.contains('\r') || value.contains('\n') || value.contains('\0') {
                bail!("http header value for {name} cannot contain line breaks or NUL bytes");
            }
            if value.len() > 4096 {
                bail!("http header value for {name} is too long");
            }
            let _ = secret_refs_in_text(&value)?;
            clean_headers.insert(name.to_string(), value);
        }
        let body = match body {
            Some(text) if text.len() > MAX_HTTP_BODY_BYTES => {
                bail!("http request body must be at most {MAX_HTTP_BODY_BYTES} bytes");
            }
            Some(text) => Some(text.to_string()),
            None => None,
        };
        let timeout_secs = match timeout_secs {
            None => DEFAULT_HTTP_TIMEOUT_SECS,
            Some(secs) if (MIN_HTTP_TIMEOUT_SECS..=MAX_HTTP_TIMEOUT_SECS).contains(&secs) => secs,
            Some(_) => bail!("timeout_secs must be between {MIN_HTTP_TIMEOUT_SECS} and {MAX_HTTP_TIMEOUT_SECS}"),
        };
        let label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        Ok(Self {
            url: parsed.to_string(),
            method,
            headers: clean_headers,
            body,
            timeout_secs,
            label,
        })
    }

    pub fn secret_names(&self) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for value in self.headers.values() {
            names.extend(secret_refs_in_text(value)?);
        }
        Ok(names)
    }

    pub fn display_label(&self) -> String {
        if let Some(label) = self.label.as_deref().filter(|l| !l.is_empty()) {
            return label.to_string();
        }
        let short_url: String = self.url.chars().take(60).collect();
        format!("{} {short_url}", self.method)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub tool_name: String,
    #[serde(default = "default_empty_object")]
    pub tool_args: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server: Option<String>,
    #[serde(default = "default_tool_timeout")]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl ToolSpec {
    pub fn validated(
        tool_name: &str,
        tool_args: Option<Value>,
        mcp_server: Option<&str>,
        timeout_secs: Option<u64>,
        label: Option<&str>,
    ) -> Result<Self> {
        let tool_name = tool_name.trim();
        if tool_name.is_empty() || tool_name.len() > 200 {
            bail!("tool schedule requires a tool_name up to 200 characters");
        }
        if tool_name.chars().any(|c| c.is_control() || c.is_whitespace()) {
            bail!("tool_name cannot contain whitespace or control characters");
        }
        let tool_args = match tool_args {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => {
                if serde_json::to_string(&v)?.len() > MAX_HTTP_BODY_BYTES {
                    bail!("tool_args is too large");
                }
                v
            }
            Some(_) => bail!("tool_args must be a JSON object"),
        };
        let mcp_server = mcp_server
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.len() > 120 || s.chars().any(|c| c.is_control()) {
                    bail!("mcp_server name is invalid");
                }
                Ok(s.to_string())
            })
            .transpose()?;
        let timeout_secs = match timeout_secs {
            None => DEFAULT_TOOL_TIMEOUT_SECS,
            Some(secs) if (MIN_TOOL_TIMEOUT_SECS..=MAX_TOOL_TIMEOUT_SECS).contains(&secs) => secs,
            Some(_) => bail!("timeout_secs must be between {MIN_TOOL_TIMEOUT_SECS} and {MAX_TOOL_TIMEOUT_SECS}"),
        };
        let label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        Ok(Self {
            tool_name: tool_name.to_string(),
            tool_args,
            mcp_server,
            timeout_secs,
            label,
        })
    }

    pub fn display_label(&self) -> String {
        if let Some(label) = self.label.as_deref().filter(|l| !l.is_empty()) {
            return label.to_string();
        }
        match self.mcp_server.as_deref() {
            Some(server) if server != "world" => format!("{server}:{}", self.tool_name),
            _ => self.tool_name.clone(),
        }
    }

    pub fn is_world_tool(&self) -> bool {
        self.mcp_server.as_deref().is_none_or(|s| s == "world")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum CheckConfig {
    Http(HttpSpec),
    Tool(ToolSpec),
}

impl CheckConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            CheckConfig::Http(_) => KIND_HTTP,
            CheckConfig::Tool(_) => KIND_TOOL,
        }
    }

    pub fn timeout_secs(&self) -> u64 {
        match self {
            CheckConfig::Http(spec) => spec.timeout_secs,
            CheckConfig::Tool(spec) => spec.timeout_secs,
        }
    }

    pub fn display_label(&self) -> String {
        match self {
            CheckConfig::Http(spec) => spec.display_label(),
            CheckConfig::Tool(spec) => spec.display_label(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonOp {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    NotContains,
    Exists,
    Empty,
    NonEmpty,
    Matches,
    StartsWith,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    #[serde(alias = "output_diff")]
    OnChange,
    NonEmpty,
    StartsWith {
        value: String,
        #[serde(default)]
        case_insensitive: bool,
        #[serde(default = "default_true")]
        trim: bool,
    },
    Contains {
        value: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    Regex {
        pattern: String,
        #[serde(default)]
        case_insensitive: bool,
    },
    #[serde(alias = "json_predicate")]
    Json {
        path: String,
        op: JsonOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    StatusCode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        op: Option<CompareOp>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u16>,
    },
    NonZeroExit,
    ExitCode {
        #[serde(default)]
        value: i32,
    },
    All {
        conditions: Vec<Condition>,
    },
    Any {
        conditions: Vec<Condition>,
    },
    Not {
        condition: Box<Condition>,
    },
}

impl Condition {
    pub fn validate(&self) -> Result<()> {
        let mut nodes = 0usize;
        self.validate_node(0, &mut nodes)
    }

    fn validate_node(&self, depth: usize, nodes: &mut usize) -> Result<()> {
        if depth > MAX_CONDITION_DEPTH {
            bail!("condition nesting depth exceeds {MAX_CONDITION_DEPTH}");
        }
        *nodes += 1;
        if *nodes > MAX_CONDITION_NODES {
            bail!("condition has more than {MAX_CONDITION_NODES} predicates");
        }
        match self {
            Condition::OnChange | Condition::NonEmpty | Condition::NonZeroExit | Condition::ExitCode { .. } => Ok(()),
            Condition::StartsWith { value, .. } | Condition::Contains { value, .. } => {
                if value.is_empty() || value.len() > 512 {
                    bail!("text condition value must be 1 to 512 bytes");
                }
                Ok(())
            }
            Condition::Regex { pattern, case_insensitive } => {
                compile_regex(pattern, *case_insensitive)?;
                Ok(())
            }
            Condition::Json { path, op, value } => {
                let segments = parse_json_path(path)?;
                if segments.is_empty() {
                    bail!("json condition path is empty");
                }
                match op {
                    JsonOp::Exists | JsonOp::Empty | JsonOp::NonEmpty => Ok(()),
                    JsonOp::Matches => {
                        let pat = value
                            .as_ref()
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("json matches operator requires a string regex value"))?;
                        compile_regex(pat, false)?;
                        Ok(())
                    }
                    JsonOp::Eq
                    | JsonOp::Ne
                    | JsonOp::Gt
                    | JsonOp::Gte
                    | JsonOp::Lt
                    | JsonOp::Lte
                    | JsonOp::Contains
                    | JsonOp::NotContains
                    | JsonOp::StartsWith => {
                        if value.is_none() {
                            bail!("json operator {op:?} requires a comparison value");
                        }
                        Ok(())
                    }
                }
            }
            Condition::StatusCode { op, value, min, max } => {
                if value.is_none() && min.is_none() && max.is_none() {
                    bail!("status_code condition requires value or min/max range");
                }
                if value.is_some() && (min.is_some() || max.is_some()) {
                    bail!("status_code condition takes either value or min/max, not both");
                }
                if let (Some(lo), Some(hi)) = (min, max) {
                    if lo > hi {
                        bail!("status_code min cannot be greater than max");
                    }
                }
                if op.is_some() && value.is_none() {
                    bail!("status_code op requires value");
                }
                Ok(())
            }
            Condition::All { conditions } | Condition::Any { conditions } => {
                if conditions.is_empty() {
                    bail!("all/any combinator must include at least one condition");
                }
                for child in conditions {
                    child.validate_node(depth + 1, nodes)?;
                }
                Ok(())
            }
            Condition::Not { condition } => condition.validate_node(depth + 1, nodes),
        }
    }

    pub fn default_for(kind: &str) -> Self {
        match kind {
            KIND_HTTP => Condition::Any {
                conditions: vec![
                    Condition::StatusCode { op: Some(CompareOp::Gte), value: Some(400), min: None, max: None },
                    Condition::OnChange,
                ],
            },
            KIND_TOOL => Condition::OnChange,
            _ => Condition::Any {
                conditions: vec![Condition::NonZeroExit, Condition::OnChange],
            },
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Condition::OnChange => "output changes".into(),
            Condition::NonEmpty => "output is non-empty".into(),
            Condition::StartsWith { value, .. } => format!("starts with \"{value}\""),
            Condition::Contains { value, .. } => format!("contains \"{value}\""),
            Condition::Regex { pattern, .. } => format!("matches /{pattern}/"),
            Condition::Json { path, op, value } => {
                let op_label = match op {
                    JsonOp::Eq => "=",
                    JsonOp::Ne => "!=",
                    JsonOp::Gt => ">",
                    JsonOp::Gte => ">=",
                    JsonOp::Lt => "<",
                    JsonOp::Lte => "<=",
                    JsonOp::Contains => "contains",
                    JsonOp::NotContains => "does not contain",
                    JsonOp::Exists => "exists",
                    JsonOp::Empty => "is empty",
                    JsonOp::NonEmpty => "is non-empty",
                    JsonOp::Matches => "matches",
                    JsonOp::StartsWith => "starts with",
                };
                match value {
                    Some(v) => format!("{path} {op_label} {v}"),
                    None => format!("{path} {op_label}"),
                }
            }
            Condition::StatusCode { op, value, min, max } => {
                if let Some(code) = value {
                    let sym = match op.unwrap_or(CompareOp::Eq) {
                        CompareOp::Eq => "=",
                        CompareOp::Ne => "!=",
                        CompareOp::Gt => ">",
                        CompareOp::Gte => ">=",
                        CompareOp::Lt => "<",
                        CompareOp::Lte => "<=",
                    };
                    format!("HTTP status {sym} {code}")
                } else {
                    format!("HTTP status {}..={}", min.unwrap_or(100), max.unwrap_or(599))
                }
            }
            Condition::NonZeroExit => "exit code != 0".into(),
            Condition::ExitCode { value } => format!("exit code == {value}"),
            Condition::All { conditions } => conditions.iter().map(Condition::summary).collect::<Vec<_>>().join(" AND "),
            Condition::Any { conditions } => conditions.iter().map(Condition::summary).collect::<Vec<_>>().join(" OR "),
            Condition::Not { condition } => format!("NOT ({})", condition.summary()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOutcome {
    pub ok: bool,
    pub output: String,
    pub output_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default)]
    pub terminal: bool,
}

impl CheckOutcome {
    pub fn ok(output: String, status_code: Option<u16>, exit_code: Option<i32>, truncated: bool) -> Self {
        let output_hash = output_hash(&output);
        Self {
            ok: true,
            output,
            output_hash,
            status_code,
            exit_code,
            timed_out: false,
            truncated,
            error: None,
            data: None,
            terminal: false,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            output: String::new(),
            output_hash: output_hash(""),
            status_code: None,
            exit_code: None,
            timed_out: false,
            truncated: false,
            error: Some(message.into()),
            data: None,
            terminal: false,
        }
    }

    pub fn from_script(result: &ScriptResult) -> Self {
        Self {
            ok: !result.timed_out && result.error.is_none(),
            output: result.output.clone(),
            output_hash: result.output_hash.clone(),
            status_code: None,
            exit_code: Some(result.exit_code),
            timed_out: result.timed_out,
            truncated: result.truncated,
            error: result.error.clone(),
            data: None,
            terminal: result.terminal,
        }
    }
    pub fn from_output(raw: &str) -> Option<Self> {
        serde_json::from_str(raw).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckJob {
    pub schedule_id: Uuid,
    pub kind: String,
    pub config: CheckConfig,
    #[serde(default)]
    pub is_cloud: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resolved_headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_definition: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redact_secrets: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionAction {
    Silent,
    Triggered,
    Recovered,
    Failed,
}

impl TransitionAction {
    pub fn wakes_agent(self) -> bool {
        !matches!(self, TransitionAction::Silent)
    }

    pub fn event(self) -> &'static str {
        match self {
            TransitionAction::Silent => "schedule.checked",
            TransitionAction::Triggered => "schedule.triggered",
            TransitionAction::Recovered => "schedule.recovered",
            TransitionAction::Failed => "schedule.failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionResult {
    pub next_state: SignalState,
    pub action: TransitionAction,
    pub matched: bool,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct TransitionInput<'a> {
    pub previous_state: SignalState,
    pub previous_hash: Option<&'a str>,
    pub last_signal_at: Option<DateTime<Utc>>,
    pub condition: &'a Condition,
    pub notify_mode: NotifyMode,
    pub notify_recovery: bool,
    pub cooldown_minutes: Option<i32>,
    pub now: DateTime<Utc>,
    pub outcome: &'a CheckOutcome,
}

pub fn cooldown_elapsed(last_signal_at: Option<DateTime<Utc>>, cooldown_minutes: Option<i32>, now: DateTime<Utc>) -> bool {
    let Some(minutes) = cooldown_minutes else {
        return false;
    };
    match last_signal_at {
        None => true,
        Some(at) => now.signed_duration_since(at) >= Duration::minutes(i64::from(minutes)),
    }
}

pub fn evaluate_transition(input: &TransitionInput<'_>) -> TransitionResult {
    let outcome = input.outcome;
    let is_exec_error = !outcome.ok || outcome.timed_out || outcome.error.is_some();
    if is_exec_error {
        let summary = compact_summary(
            outcome.error.as_deref().unwrap_or(&outcome.output),
            outcome.status_code,
            outcome.exit_code,
            true,
        );
        let wake = match input.notify_mode {
            NotifyMode::EveryMatch => {
                input.cooldown_minutes.is_none()
                    || cooldown_elapsed(input.last_signal_at, input.cooldown_minutes, input.now)
            }
            NotifyMode::OnTransition => {
                input.previous_state != SignalState::Error
                    || cooldown_elapsed(input.last_signal_at, input.cooldown_minutes, input.now)
            }
        };
        return TransitionResult {
            next_state: SignalState::Error,
            action: if wake { TransitionAction::Failed } else { TransitionAction::Silent },
            matched: false,
            summary,
        };
    }

    let matched = evaluate_condition(input.condition, outcome, input.previous_hash);
    settle_match(input, matched)
}

pub fn settle_match(input: &TransitionInput<'_>, matched: bool) -> TransitionResult {
    let outcome = input.outcome;
    let summary = compact_summary(&outcome.output, outcome.status_code, outcome.exit_code, false);

    if matched {
        let wake = match input.notify_mode {
            NotifyMode::EveryMatch => {
                input.cooldown_minutes.is_none()
                    || cooldown_elapsed(input.last_signal_at, input.cooldown_minutes, input.now)
            }
            NotifyMode::OnTransition => {
                input.previous_state != SignalState::Triggered
                    || cooldown_elapsed(input.last_signal_at, input.cooldown_minutes, input.now)
            }
        };
        TransitionResult {
            next_state: SignalState::Triggered,
            action: if wake { TransitionAction::Triggered } else { TransitionAction::Silent },
            matched: true,
            summary,
        }
    } else {
        let recovered = input.notify_recovery
            && matches!(input.previous_state, SignalState::Triggered | SignalState::Error);
        TransitionResult {
            next_state: SignalState::Ok,
            action: if recovered { TransitionAction::Recovered } else { TransitionAction::Silent },
            matched: false,
            summary,
        }
    }
}

pub fn evaluate_condition(condition: &Condition, outcome: &CheckOutcome, previous_hash: Option<&str>) -> bool {
    match condition {
        Condition::OnChange => match previous_hash {
            None => false,
            Some(prev) => prev != outcome.output_hash,
        },
        Condition::NonEmpty => is_non_empty_output(&outcome.output),
        Condition::StartsWith { value, case_insensitive, trim } => {
            let text = if *trim { outcome.output.trim_start() } else { outcome.output.as_str() };
            if *case_insensitive {
                text.to_ascii_lowercase().starts_with(&value.to_ascii_lowercase())
            } else {
                text.starts_with(value.as_str())
            }
        }
        Condition::Contains { value, case_insensitive } => {
            if *case_insensitive {
                outcome.output.to_ascii_lowercase().contains(&value.to_ascii_lowercase())
            } else {
                outcome.output.contains(value.as_str())
            }
        }
        Condition::Regex { pattern, case_insensitive } => {
            compile_regex(pattern, *case_insensitive).is_ok_and(|re| re.is_match(&outcome.output))
        }
        Condition::Json { path, op, value } => {
            let parsed = match &outcome.data {
                Some(data) => std::borrow::Cow::Borrowed(data),
                None => match serde_json::from_str::<Value>(outcome.output.trim()) {
                    Ok(parsed) => std::borrow::Cow::Owned(parsed),
                    Err(_) => return matches!(op, JsonOp::Empty),
                },
            };
            let Ok(segments) = parse_json_path(path) else {
                return false;
            };
            let extracted = extract_json_values(&parsed, &segments);
            evaluate_json_op(&extracted, *op, value.as_ref())
        }
        Condition::StatusCode { op, value, min, max } => {
            let Some(code) = outcome.status_code else {
                return false;
            };
            if let Some(target) = value {
                compare_u16(code, op.unwrap_or(CompareOp::Eq), *target)
            } else {
                let lo = min.unwrap_or(100);
                let hi = max.unwrap_or(599);
                code >= lo && code <= hi
            }
        }
        Condition::NonZeroExit => outcome.exit_code.is_some_and(|code| code != 0),
        Condition::ExitCode { value } => outcome.exit_code == Some(*value),
        Condition::All { conditions } => conditions.iter().all(|c| evaluate_condition(c, outcome, previous_hash)),
        Condition::Any { conditions } => conditions.iter().any(|c| evaluate_condition(c, outcome, previous_hash)),
        Condition::Not { condition } => !evaluate_condition(condition, outcome, previous_hash),
    }
}

fn is_non_empty_output(output: &str) -> bool {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
        return !json_value_empty(&parsed);
    }
    true
}

fn json_value_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

fn compare_u16(left: u16, op: CompareOp, right: u16) -> bool {
    match op {
        CompareOp::Eq => left == right,
        CompareOp::Ne => left != right,
        CompareOp::Gt => left > right,
        CompareOp::Gte => left >= right,
        CompareOp::Lt => left < right,
        CompareOp::Lte => left <= right,
    }
}

fn compile_regex(pattern: &str, case_insensitive: bool) -> Result<regex_lite::Regex> {
    if pattern.is_empty() || pattern.len() > MAX_REGEX_CHARS {
        bail!("regex pattern must be 1 to {MAX_REGEX_CHARS} bytes");
    }
    RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .size_limit(MAX_REGEX_SIZE_BYTES)
        .build()
        .map_err(|e| anyhow!("invalid regex: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathSegment {
    Field(String),
    Index(usize),
    Wildcard,
    Length,
}

fn parse_json_path(raw: &str) -> Result<Vec<PathSegment>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 256 {
        bail!("json path must be 1 to 256 characters");
    }
    let rest = raw.strip_prefix("$.").or_else(|| raw.strip_prefix('$')).unwrap_or(raw);
    if rest.is_empty() {
        return Ok(vec![]);
    }
    let bytes = rest.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                i += 1;
            }
            b'[' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                if i >= bytes.len() {
                    bail!("unclosed '[' in json path {raw}");
                }
                let inside = rest[start..i].trim();
                i += 1;
                if inside == "*" {
                    out.push(PathSegment::Wildcard);
                } else if let Ok(idx) = inside.parse::<usize>() {
                    out.push(PathSegment::Index(idx));
                } else {
                    let unquoted = inside
                        .strip_prefix('\'')
                        .and_then(|s| s.strip_suffix('\''))
                        .or_else(|| inside.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                        .ok_or_else(|| anyhow!("invalid bracket segment [{inside}] in json path"))?;
                    if unquoted.is_empty() {
                        bail!("empty bracket field in json path");
                    }
                    out.push(PathSegment::Field(unquoted.to_string()));
                }
            }
            _ => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                let token = rest[start..i].trim();
                if token.is_empty() {
                    bail!("empty segment in json path {raw}");
                }
                if token == "*" {
                    out.push(PathSegment::Wildcard);
                } else if token == "length" {
                    out.push(PathSegment::Length);
                } else {
                    out.push(PathSegment::Field(token.to_string()));
                }
            }
        }
    }
    Ok(out)
}

fn extract_json_values(root: &Value, segments: &[PathSegment]) -> Vec<Value> {
    let mut current: Vec<Value> = vec![root.clone()];
    for seg in segments {
        let mut next = Vec::new();
        for val in current {
            match seg {
                PathSegment::Field(name) => {
                    if let Some(child) = val.as_object().and_then(|m| m.get(name)) {
                        next.push(child.clone());
                    }
                }
                PathSegment::Index(idx) => {
                    if let Some(child) = val.as_array().and_then(|a| a.get(*idx)) {
                        next.push(child.clone());
                    }
                }
                PathSegment::Wildcard => match val {
                    Value::Array(items) => next.extend(items),
                    Value::Object(map) => next.extend(map.into_values()),
                    _ => {}
                },
                PathSegment::Length => {
                    if let Some(child) = val.as_object().and_then(|m| m.get("length")) {
                        next.push(child.clone());
                    } else {
                        match val {
                            Value::Array(a) => next.push(json!(a.len())),
                            Value::Object(m) => next.push(json!(m.len())),
                            Value::String(s) => next.push(json!(s.chars().count())),
                            _ => {}
                        }
                    }
                }
            }
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    current
}

fn evaluate_json_op(values: &[Value], op: JsonOp, expected: Option<&Value>) -> bool {
    match op {
        JsonOp::Exists => values.iter().any(|v| !v.is_null()),
        JsonOp::Empty => values.is_empty() || values.iter().all(json_value_empty),
        JsonOp::NonEmpty => values.iter().any(|v| !json_value_empty(v)),
        JsonOp::Eq => expected.is_some_and(|exp| values.iter().any(|v| json_eq(v, exp))),
        JsonOp::Ne => expected.is_some_and(|exp| values.iter().any(|v| !json_eq(v, exp))),
        JsonOp::Gt => expected.and_then(json_num).is_some_and(|exp| values.iter().any(|v| json_num(v).is_some_and(|n| n > exp))),
        JsonOp::Gte => expected.and_then(json_num).is_some_and(|exp| values.iter().any(|v| json_num(v).is_some_and(|n| n >= exp))),
        JsonOp::Lt => expected.and_then(json_num).is_some_and(|exp| values.iter().any(|v| json_num(v).is_some_and(|n| n < exp))),
        JsonOp::Lte => expected.and_then(json_num).is_some_and(|exp| values.iter().any(|v| json_num(v).is_some_and(|n| n <= exp))),
        JsonOp::Contains => expected.is_some_and(|exp| values.iter().any(|v| json_contains(v, exp))),
        JsonOp::NotContains => expected.is_some_and(|exp| !values.is_empty() && values.iter().all(|v| !json_contains(v, exp))),
        JsonOp::Matches => expected
            .and_then(Value::as_str)
            .and_then(|pat| compile_regex(pat, false).ok())
            .is_some_and(|re| values.iter().any(|v| json_as_text(v).is_some_and(|t| re.is_match(&t)))),
        JsonOp::StartsWith => expected
            .and_then(Value::as_str)
            .is_some_and(|prefix| values.iter().any(|v| json_as_text(v).is_some_and(|t| t.trim_start().starts_with(prefix)))),
    }
}

fn json_num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

fn json_eq(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return (na - nb).abs() < f64::EPSILON;
    }
    false
}

fn json_as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_contains(val: &Value, expected: &Value) -> bool {
    match (val, expected) {
        (Value::String(hay), Value::String(needle)) => hay.contains(needle.as_str()),
        (Value::Array(items), needle) => items.iter().any(|item| json_eq(item, needle)),
        (Value::Object(map), Value::String(key)) => map.contains_key(key),
        _ => false,
    }
}

pub fn is_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4.is_link_local();
            }
            let seg = v6.segments();
            (seg[0] & 0xffc0) == 0xfe80 || (seg[0] == 0xfd00 && seg[1..4] == [0x0ec2, 0, 0])
        }
    }
}

pub fn host_is_cloud_safe(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => public_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => public_ip(IpAddr::V6(ip)),
        Some(url::Host::Domain(d)) => {
            let lower = d.to_ascii_lowercase();
            let clean = lower.trim_end_matches('.');
            !matches!(clean, "localhost" | "metadata.google.internal" | "metadata")
                && !clean.ends_with(".localhost")
                && !clean.ends_with(".internal")
                && !clean.ends_with(".local")
                && !clean.ends_with(".home.arpa")
        }
        None => false,
    }
}

pub fn host_is_device_safe(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => !is_metadata_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !is_metadata_ip(IpAddr::V6(ip)),
        Some(url::Host::Domain(d)) => {
            let lower = d.to_ascii_lowercase();
            let clean = lower.trim_end_matches('.');
            !matches!(clean, "metadata.google.internal" | "metadata")
        }
        None => false,
    }
}

pub fn check_http_url(raw: &str, allow_private: bool) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| anyhow!("{raw:?} is not a valid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("only http or https URLs are allowed");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("URLs with embedded credentials are not allowed; use headers with ${{secret:KEY}}");
    }
    if allow_private {
        if !host_is_device_safe(&url) {
            bail!("cloud metadata addresses are blocked");
        }
    } else if !host_is_cloud_safe(&url) {
        bail!("cloud HTTP checks cannot reach loopback, private, link-local or internal addresses");
    }
    Ok(url)
}

pub fn secret_refs_in_text(mut text: &str) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    while let Some(start) = text.find("${secret:") {
        let rest = &text[start + 9..];
        let end = rest
            .find('}')
            .ok_or_else(|| anyhow!("unclosed ${{secret:...}} reference"))?;
        let name = &rest[..end];
        if !environment::valid_name(name) {
            bail!("invalid secret key name {name}");
        }
        names.insert(name.to_string());
        text = &rest[end + 1..];
    }
    Ok(names)
}

pub fn resolve_headers(
    headers: &BTreeMap<String, String>,
    environment: &BTreeMap<String, String>,
) -> Result<(BTreeMap<String, String>, Vec<String>)> {
    let mut resolved = BTreeMap::new();
    let mut secrets = Vec::new();
    for (key, template) in headers {
        let mut out = String::with_capacity(template.len());
        let mut rest = template.as_str();
        while let Some(start) = rest.find("${secret:") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 9..];
            let end = after
                .find('}')
                .ok_or_else(|| anyhow!("unclosed ${{secret:...}} reference in header {key}"))?;
            let name = &after[..end];
            if !environment::valid_name(name) {
                bail!("invalid secret key name {name} in header {key}");
            }
            let val = environment
                .get(name)
                .ok_or_else(|| anyhow!("secret key {name} is not granted to this agent"))?;
            if val.contains('\r') || val.contains('\n') || val.contains('\0') {
                bail!("secret key {name} contains invalid header characters");
            }
            out.push_str(val);
            if !val.is_empty() {
                secrets.push(val.clone());
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        resolved.insert(key.clone(), out);
    }
    Ok((resolved, secrets))
}

pub fn redact_text(text: &str, secrets: &[String]) -> String {
    if secrets.is_empty() {
        return text.to_string();
    }
    Redactor::new(secrets.to_vec()).redact(text)
}

pub fn compact_summary(text: &str, status_code: Option<u16>, exit_code: Option<i32>, is_error: bool) -> String {
    let flat = crate::outside::one_line(text, MAX_SUMMARY_CHARS);
    let prefix = match (status_code, exit_code) {
        (Some(code), _) => format!("HTTP {code}"),
        (None, Some(code)) if code != 0 || is_error => format!("exit {code}"),
        _ => String::new(),
    };
    match (prefix.is_empty(), flat.is_empty()) {
        (true, true) => if is_error { "check failed".into() } else { "ok".into() },
        (true, false) => flat,
        (false, true) => prefix,
        (false, false) => {
            let combined = format!("{prefix}: {flat}");
            combined.chars().take(MAX_SUMMARY_CHARS).collect()
        }
    }
}

pub fn parse_condition(raw: Option<&Value>) -> Result<Option<Condition>> {
    let Some(val) = raw.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let cond: Condition = serde_json::from_value(val.clone())
        .map_err(|e| anyhow!("invalid condition: {e}"))?;
    cond.validate()?;
    Ok(Some(cond))
}

pub fn effective_condition(schedule: &AgentSchedule) -> Condition {
    schedule
        .condition
        .as_ref()
        .and_then(|v| serde_json::from_value::<Condition>(v.clone()).ok())
        .unwrap_or_else(|| Condition::default_for(&schedule.kind))
}

pub fn validate_cooldown(cooldown_minutes: Option<i32>) -> Result<Option<i32>> {
    match cooldown_minutes {
        None => Ok(None),
        Some(m) if (1..=MAX_COOLDOWN_MINUTES).contains(&m) => Ok(Some(m)),
        Some(_) => bail!("cooldown_minutes must be between 1 and {MAX_COOLDOWN_MINUTES}"),
    }
}

pub fn truncate_output(text: &str) -> (String, bool) {
    if text.len() <= MAX_OUTPUT_BYTES {
        return (text.to_string(), false);
    }
    let mut end = MAX_OUTPUT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

pub fn schedule_uses_cloud_ssrf(runner_platform: Option<&str>) -> bool {
    runner_platform != Some("macos")
}

pub fn check_tool_approval(approval_mode: &str, spec: &ToolSpec) -> Result<()> {
    if approval_mode == "read_only" && !spec.is_world_tool() {
        bail!("read_only agents cannot schedule external MCP server tools unattended; switch approval mode or use a read-only Loka tool, HTTP or script check");
    }
    Ok(())
}

pub struct NewConditionalSchedule<'a> {
    pub user_id: Uuid,
    pub agent_id: Uuid,
    pub name: &'a str,
    pub prompt: &'a str,
    pub cron_expression: Option<&'a str>,
    pub run_at: Option<DateTime<Utc>>,
    pub kind: &'a str,
    pub script: Option<&'a ScriptSpec>,
    pub check_config: Option<&'a CheckConfig>,
    pub condition: Option<&'a Condition>,
    pub notify_mode: NotifyMode,
    pub notify_recovery: bool,
    pub cooldown_minutes: Option<i32>,
}

pub struct ConditionalSchedulePatch<'a> {
    pub prompt: Option<&'a str>,
    pub cron_expression: Option<&'a str>,
    pub condition: Option<Option<&'a Condition>>,
    pub notify_mode: Option<NotifyMode>,
    pub notify_recovery: Option<bool>,
    pub cooldown_minutes: Option<Option<i32>>,
    pub check_config: Option<&'a CheckConfig>,
    pub script: Option<&'a ScriptSpec>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestWaitView {
    pub id: Uuid,
    pub task_id: Uuid,
    pub session_id: Uuid,
    pub reason: String,
    pub kind: String,
    pub interval_secs: i32,
    pub checks_run: i32,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_signal_state: String,
    pub last_signal_summary: Option<String>,
    pub condition_summary: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct QuestWaitRow {
    id: Uuid,
    task_id: Uuid,
    session_id: Uuid,
    reason: String,
    kind: String,
    interval_secs: i32,
    checks_run: i32,
    last_checked_at: Option<DateTime<Utc>>,
    last_signal_state: String,
    last_signal_summary: Option<String>,
    condition: Option<Value>,
    expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

impl From<QuestWaitRow> for QuestWaitView {
    fn from(row: QuestWaitRow) -> Self {
        let condition_summary = row
            .condition
            .as_ref()
            .and_then(|raw| serde_json::from_value::<Condition>(raw.clone()).ok())
            .unwrap_or_else(|| Condition::default_for(&row.kind))
            .summary();
        Self {
            id: row.id,
            task_id: row.task_id,
            session_id: row.session_id,
            reason: row.reason,
            kind: row.kind,
            interval_secs: row.interval_secs,
            checks_run: row.checks_run,
            last_checked_at: row.last_checked_at,
            last_signal_state: row.last_signal_state,
            last_signal_summary: row.last_signal_summary,
            condition_summary,
            expires_at: row.expires_at,
            created_at: row.created_at,
        }
    }
}

pub struct NewQuestWait<'a> {
    pub user_id: Uuid,
    pub agent_id: Uuid,
    pub task_id: Uuid,
    pub session_id: Uuid,
    pub source_run_id: Option<Uuid>,
    pub reason: &'a str,
    pub interval_secs: i32,
    pub max_wait_minutes: i32,
    pub kind: &'a str,
    pub script: Option<&'a ScriptSpec>,
    pub check_config: Option<&'a CheckConfig>,
    pub condition: &'a Condition,
}

type SessionRoleRow = (String, String, Option<Uuid>, Option<i16>, Option<Value>);
type CancelledWaitRow = (Uuid, Uuid, Option<Uuid>, Option<Uuid>, Option<String>);

pub fn format_wait_duration(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        return format!("{secs}s");
    }
    let mins = secs / 60;
    let rem = secs % 60;
    if mins < 60 {
        if rem == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {rem}s")
        }
    } else {
        let hours = mins / 60;
        let rem_mins = mins % 60;
        if rem_mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rem_mins}m")
        }
    }
}

pub fn format_wait_line(wait: &QuestWaitView) -> String {
    let checked = match wait.last_checked_at {
        Some(at) => format!("last checked {}", at.format("%H:%M UTC")),
        None => "first check pending".to_string(),
    };
    format!(
        "waiting on \"{}\" (0 AI turns, {} {}, {}, expires {})",
        wait.reason,
        wait.checks_run,
        if wait.checks_run == 1 { "check" } else { "checks" },
        checked,
        wait.expires_at.format("%H:%M UTC"),
    )
}

fn clip_snippet(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push_str("... [truncated]");
    out
}

pub fn build_quest_wait_resume_prompt(
    reason: &str,
    condition_summary: &str,
    matched: bool,
    elapsed_secs: i64,
    checks_run: i32,
    outcome: Option<&CheckOutcome>,
) -> (String, Value) {
    build_quest_wait_resume_prompt_with_last(
        reason,
        condition_summary,
        matched,
        elapsed_secs,
        checks_run,
        outcome,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_quest_wait_resume_prompt_with_last(
    reason: &str,
    condition_summary: &str,
    matched: bool,
    elapsed_secs: i64,
    checks_run: i32,
    outcome: Option<&CheckOutcome>,
    last_signal_state: Option<&str>,
    last_signal_summary: Option<&str>,
) -> (String, Value) {
    let failed = !matched
        && outcome.is_some_and(|o| !o.ok && !o.timed_out && (o.terminal || is_terminal_setup_error(o.error.as_deref())));
    let status = if matched {
        "matched"
    } else if failed {
        "failed"
    } else {
        "timed_out"
    };
    let elapsed = format_wait_duration(elapsed_secs);
    let snippet = outcome.map(|o| clip_snippet(&o.output, MAX_WAIT_SNIPPET_CHARS)).filter(|s| !s.is_empty());
    let error = outcome.and_then(|o| o.error.as_deref()).map(|e| clip_snippet(e, 500)).filter(|s| !s.is_empty());
    let exit_code = outcome.and_then(|o| o.exit_code);
    let status_code = outcome.and_then(|o| o.status_code);
    let last_state = last_signal_state.map(str::trim).filter(|s| !s.is_empty());
    let last_summary = last_signal_summary
        .map(|s| clip_snippet(s, MAX_WAIT_SNIPPET_CHARS))
        .filter(|s| !s.is_empty());
    let payload = json!({
        "status": status,
        "matched": matched,
        "timed_out": !matched && !failed,
        "failed": failed,
        "reason": reason,
        "condition": condition_summary,
        "elapsed_secs": elapsed_secs,
        "elapsed": elapsed,
        "checks_run": checks_run,
        "exit_code": exit_code,
        "status_code": status_code,
        "output_snippet": snippet,
        "error": error,
        "last_signal_state": last_state,
        "last_summary": last_summary,
    });
    let header = if matched {
        format!("[condition met: {reason}]")
    } else if failed {
        format!("[condition wait failed: {reason}]")
    } else {
        format!("[condition wait timed out: {reason}]")
    };
    let mut lines = vec![
        header,
        format!(
            "Status: {status} | Elapsed: {elapsed} | Checks run: {checks_run} (0 AI turns) | Condition: {condition_summary}"
        ),
    ];
    if let Some(code) = status_code {
        lines.push(format!("HTTP status: {code}"));
    }
    if let Some(code) = exit_code {
        lines.push(format!("Exit code: {code}"));
    }
    if let Some(err) = &error {
        lines.push(format!("Last check error: {err}"));
    }
    if let Some(out) = snippet {
        lines.push(format!("Latest output:\n{out}"));
    } else if let Some(code) = exit_code.filter(|&c| c != 0) {
        if error.is_none() {
            lines.push(format!("Last check exited with code {code} and produced no stdout/stderr output."));
        }
    } else if outcome.is_none() {
        if let Some(state) = last_state {
            lines.push(format!("Last check state: {state}"));
        }
        if let Some(summary) = last_summary {
            lines.push(format!("Last check summary: {summary}"));
        } else if checks_run == 0 {
            lines.push("No checks completed before the wait timed out (runner may have been offline or busy).".to_string());
        }
    }
    if matched {
        lines.push("The condition you waited for is now met. Continue the quest and end with the report block when finished (or call wait_for_condition again if you need another wait).".to_string());
    } else if failed {
        lines.push("The condition wait stopped because the check could not start. Fix the command or working directory and decide whether to continue, wait again with wait_for_condition, or finish and report status done or blocked.".to_string());
    } else {
        lines.push("The condition wait reached its time limit before matching. Inspect the current state, decide whether to continue, wait again with wait_for_condition, or finish and report status done or blocked.".to_string());
    }
    (lines.join("\n"), payload)
}

fn is_terminal_setup_error(error: Option<&str>) -> bool {
    let Some(err) = error else {
        return false;
    };
    err.contains("working directory ")
        || err.contains("workspace root")
        || err.contains("Loka blocked this command")
        || err.contains("sandbox unavailable")
        || err.contains(crate::script_schedules::SHARED_DEVICE)
}

fn is_terminal_quest_wait_failure(schedule: &AgentSchedule, outcome: &CheckOutcome) -> bool {
    !outcome.ok
        && !outcome.timed_out
        && (outcome.terminal || (schedule.is_script() && is_terminal_setup_error(outcome.error.as_deref())))
}

impl WorldStore {
    pub async fn agent_is_cloud_http(&self, runner_id: Option<Uuid>) -> Result<bool> {
        let Some(rid) = runner_id else {
            return Ok(true);
        };
        let platform: Option<String> = sqlx::query_scalar("SELECT platform FROM world_runners WHERE id = $1")
            .bind(rid)
            .fetch_optional(self.pool())
            .await?;
        Ok(schedule_uses_cloud_ssrf(platform.as_deref()))
    }

    pub async fn create_conditional_schedule(&self, input: NewConditionalSchedule<'_>) -> Result<AgentSchedule> {
        if input.cron_expression.is_none() && input.run_at.is_none() {
            bail!("conditional schedule needs cron_expression or run_at");
        }
        let cooldown = validate_cooldown(input.cooldown_minutes)?;
        if let Some(cond) = input.condition {
            cond.validate()?;
        }
        let (script_json, config_json) = match input.kind {
            KIND_SCRIPT => {
                let spec = input.script.ok_or_else(|| anyhow!("script schedule needs command spec"))?;
                (Some(serde_json::to_value(spec)?), None)
            }
            KIND_HTTP | KIND_TOOL => {
                let cfg = input.check_config.ok_or_else(|| anyhow!("{0} schedule needs check_config", input.kind))?;
                if cfg.kind() != input.kind {
                    bail!("check_config source does not match schedule kind {}", input.kind);
                }
                (None, Some(serde_json::to_value(cfg)?))
            }
            other => bail!("unsupported conditional schedule kind {other}"),
        };
        let cond_json = input.condition.map(serde_json::to_value).transpose()?;
        let prompt = if input.prompt.trim().is_empty() {
            format!("Conditional schedule \"{}\" triggered.", input.name.trim())
        } else {
            input.prompt.trim().to_string()
        };
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "INSERT INTO schedules (
               user_id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled,
               kind, script, check_config, condition, notify_mode, notify_recovery, cooldown_minutes
             )
             VALUES ($1, $2, $3, $4, $5, $6, $6, TRUE, $7, $8, $9, $10, $11, $12, $13)
             RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                       action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                       check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                       last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered",
        )
        .bind(input.user_id)
        .bind(input.agent_id)
        .bind(input.name.trim())
        .bind(&prompt)
        .bind(input.cron_expression)
        .bind(input.run_at)
        .bind(input.kind)
        .bind(script_json)
        .bind(config_json)
        .bind(cond_json)
        .bind(input.notify_mode.as_str())
        .bind(input.notify_recovery)
        .bind(cooldown)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn update_conditional_schedule(
        &self,
        agent_id: Uuid,
        id: Uuid,
        patch: ConditionalSchedulePatch<'_>,
    ) -> Result<bool> {
        let mut tx = self.pool().begin().await?;
        let existing = sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules
             WHERE id = $2 AND agent_id = $1 AND kind <> 'action' AND target_session_id IS NULL
             FOR UPDATE",
        )
        .bind(agent_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(existing) = existing else {
            return Ok(false);
        };
        let next_condition = match patch.condition {
            None => existing.condition.clone(),
            Some(None) => None,
            Some(Some(cond)) => {
                cond.validate()?;
                Some(serde_json::to_value(cond)?)
            }
        };
        let next_cooldown = match patch.cooldown_minutes {
            None => existing.cooldown_minutes,
            Some(val) => validate_cooldown(val)?,
        };
        let next_script = match patch.script {
            Some(spec) if existing.kind == KIND_SCRIPT => Some(serde_json::to_value(spec)?),
            Some(_) => bail!("cannot set script spec on a {} schedule", existing.kind),
            None => existing.script.clone(),
        };
        let next_config = match patch.check_config {
            Some(cfg) if cfg.kind() == existing.kind => Some(serde_json::to_value(cfg)?),
            Some(cfg) => bail!("cannot set {} check_config on a {} schedule", cfg.kind(), existing.kind),
            None => existing.check_config.clone(),
        };
        let next_notify_mode = patch
            .notify_mode
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| existing.notify_mode.clone());
        let next_notify_recovery = patch.notify_recovery.unwrap_or(existing.notify_recovery);
        let done = sqlx::query(
            "UPDATE schedules
             SET prompt = COALESCE($3, prompt),
                 cron_expression = CASE WHEN $4::TEXT IS NULL THEN cron_expression ELSE $4 END,
                 run_at = CASE WHEN $4::TEXT IS NULL THEN run_at ELSE NULL END,
                 next_run_at = CASE WHEN $4::TEXT IS NULL THEN next_run_at ELSE NULL END,
                 condition = $5,
                 notify_mode = $6,
                 notify_recovery = $7,
                 cooldown_minutes = $8,
                 script = $9,
                 check_config = $10
             WHERE id = $2 AND agent_id = $1",
        )
        .bind(agent_id)
        .bind(id)
        .bind(patch.prompt)
        .bind(patch.cron_expression)
        .bind(next_condition)
        .bind(next_notify_mode)
        .bind(next_notify_recovery)
        .bind(next_cooldown)
        .bind(next_script)
        .bind(next_config)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn queue_conditional_schedule(&self, schedule: &AgentSchedule) -> Result<Option<Uuid>> {
        let mut tx = self.pool().begin().await?;
        let row = sqlx::query_as::<_, (Uuid, String, Value, Option<Uuid>)>(
            "SELECT agent_id, kind, check_config, task_id FROM schedules
             WHERE id = $1 AND kind IN ('http', 'tool') AND enabled = TRUE AND run_id IS NULL AND check_config IS NOT NULL
               AND (target_session_id IS NULL OR (wait_state = 'waiting' AND (expires_at IS NULL OR expires_at > NOW())))
             FOR UPDATE",
        )
        .bind(schedule.id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((agent_id, kind, raw_config, task_id)) = row else {
            return Ok(None);
        };
        let cfg: CheckConfig = serde_json::from_value(raw_config)?;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, status, working_dir)
             VALUES ($1, 'check', 'check', 'check', 'active', 'agents/' || $1::text)
             RETURNING id",
        )
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
        let label = cfg.display_label();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, activity)
             VALUES ($1, $2, $3, 'check', 'queued', $4, $5, $6)
             RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .bind(format!("{kind}: {label}"))
        .bind(cfg.timeout_secs() as i32)
        .bind(format!("Checking {kind}: {label}"))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE schedules SET run_id = $2 WHERE id = $1")
            .bind(schedule.id)
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(run_id))
    }

    pub async fn conditional_schedule_of_run(&self, run_id: Uuid) -> Result<Option<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules WHERE run_id = $1 AND kind IN ('script', 'http', 'tool')",
        )
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn settle_conditional_schedule(
        &self,
        run_id: Uuid,
        outcome: &CheckOutcome,
    ) -> Result<Option<TransitionResult>> {
        let mut tx = self.pool().begin().await?;
        let schedule = sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules
             WHERE run_id = $1 AND kind IN ('script', 'http', 'tool')
             FOR UPDATE",
        )
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(schedule) = schedule else {
            sqlx::query(
                "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
                 WHERE id = (SELECT session_id FROM session_runs WHERE id = $1) AND role IN ('script', 'check')",
            )
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(None);
        };
        let condition = match schedule.condition.as_ref() {
            Some(raw) => serde_json::from_value::<Condition>(raw.clone()).unwrap_or_else(|_| Condition::default_for(&schedule.kind)),
            None => Condition::default_for(&schedule.kind),
        };
        if schedule.target_session_id.is_some() {
            let res = settle_quest_wait_in(&mut tx, &schedule, &condition, outcome, run_id, Utc::now()).await?;
            tx.commit().await?;
            return Ok(res);
        }
        let notify_mode = NotifyMode::parse(&schedule.notify_mode).unwrap_or_default();
        let prev_state = SignalState::parse_lossy(Some(&schedule.last_signal_state));
        let now = Utc::now();
        let result = evaluate_transition(&TransitionInput {
            previous_state: prev_state,
            previous_hash: schedule.last_output_hash.as_deref(),
            last_signal_at: schedule.last_signal_at,
            condition: &condition,
            notify_mode,
            notify_recovery: schedule.notify_recovery,
            cooldown_minutes: schedule.cooldown_minutes,
            now,
            outcome,
        });
        let unchanged_hash = outcome.ok
            && schedule.last_output_hash.as_deref() == Some(outcome.output_hash.as_str());
        let next_hash = if outcome.ok {
            Some(outcome.output_hash.as_str())
        } else {
            schedule.last_output_hash.as_deref()
        };
        let wakes_delta = if result.action.wakes_agent() { 1 } else { 0 };
        let next_signal_at = if result.action.wakes_agent() {
            Some(now)
        } else {
            schedule.last_signal_at
        };
        sqlx::query(
            "UPDATE schedules
             SET run_id = NULL,
                 last_output_hash = $2,
                 consecutive_unchanged = CASE WHEN $3 THEN consecutive_unchanged + 1 ELSE 0 END,
                 last_checked_at = $4,
                 last_signal_state = $5,
                 last_signal_at = $6,
                 last_signal_summary = $7,
                 checks_run = checks_run + 1,
                 wakes_triggered = wakes_triggered + $8
             WHERE id = $1",
        )
        .bind(schedule.id)
        .bind(next_hash)
        .bind(unchanged_hash)
        .bind(now)
        .bind(result.next_state.as_str())
        .bind(next_signal_at)
        .bind(&result.summary)
        .bind(wakes_delta)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
             WHERE id = (SELECT session_id FROM session_runs WHERE id = $1) AND role IN ('script', 'check')",
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await?;

        let source_label = match schedule.kind.as_str() {
            KIND_SCRIPT => schedule
                .script
                .as_ref()
                .and_then(|v| serde_json::from_value::<ScriptSpec>(v.clone()).ok())
                .map(|s| s.display_label())
                .unwrap_or_else(|| schedule.name.clone()),
            _ => schedule
                .check_config
                .as_ref()
                .and_then(|v| serde_json::from_value::<CheckConfig>(v.clone()).ok())
                .map(|c| c.display_label())
                .unwrap_or_else(|| schedule.name.clone()),
        };

        let mut payload = json!({
            "schedule_id": schedule.id,
            "name": schedule.name,
            "kind": schedule.kind,
            "label": source_label,
            "prompt": schedule.prompt,
            "condition": condition.summary(),
            "signal_state": result.next_state.as_str(),
            "previous_state": prev_state.as_str(),
            "matched": result.matched,
            "summary": result.summary,
            "status_code": outcome.status_code,
            "exit_code": outcome.exit_code,
            "timed_out": outcome.timed_out,
            "truncated": outcome.truncated,
            "output_hash": outcome.output_hash,
            "checks_run": schedule.checks_run + 1,
            "wakes_triggered": schedule.wakes_triggered + wakes_delta,
        });
        if result.action.wakes_agent() {
            payload["output"] = json!(outcome.output);
            if let Some(err) = &outcome.error {
                payload["error"] = json!(err);
            }
        } else {
            payload["quiet"] = json!(true);
        }
        let event_name = result.action.event();
        let event = NewEvent::new(event_name)
            .agent(schedule.agent_id)
            .run(run_id)
            .payload(payload);
        let wake = result.action.wakes_agent().then_some((schedule.agent_id, event_name));
        crate::world::emit_in(&mut tx, &event, wake).await?;
        tx.commit().await?;
        Ok(Some(result))
    }

    pub async fn create_quest_wait(&self, input: NewQuestWait<'_>) -> Result<AgentSchedule> {
        let reason = input.reason.trim();
        if reason.is_empty() || reason.chars().count() > MAX_WAIT_REASON_CHARS {
            bail!("reason must be 1 to {MAX_WAIT_REASON_CHARS} characters");
        }
        if !(MIN_WAIT_INTERVAL_SECS..=MAX_WAIT_INTERVAL_SECS).contains(&input.interval_secs) {
            bail!("wait interval must be between {MIN_WAIT_INTERVAL_SECS} and {MAX_WAIT_INTERVAL_SECS} seconds");
        }
        if !(MIN_WAIT_MAX_MINUTES..=MAX_WAIT_MAX_MINUTES).contains(&input.max_wait_minutes) {
            bail!("max_wait_minutes must be between {MIN_WAIT_MAX_MINUTES} and {MAX_WAIT_MAX_MINUTES}");
        }
        input.condition.validate()?;
        let (script_json, config_json) = match input.kind {
            KIND_SCRIPT => {
                let spec = input.script.ok_or_else(|| anyhow!("script wait requires check_command"))?;
                (Some(serde_json::to_value(spec)?), None)
            }
            KIND_HTTP => {
                let cfg = input.check_config.ok_or_else(|| anyhow!("http wait requires check_http"))?;
                if cfg.kind() != KIND_HTTP {
                    bail!("check_http config mismatch");
                }
                (None, Some(serde_json::to_value(cfg)?))
            }
            other => bail!("quest waits support script or http checks, not {other}"),
        };
        let cond_json = serde_json::to_value(input.condition)?;
        let mut tx = self.pool().begin().await?;
        let task_status: Option<(String, Option<Uuid>)> = sqlx::query_as(
            "SELECT status, assigned_agent_id FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(input.task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((status, assigned)) = task_status else {
            bail!("quest not found");
        };
        if matches!(status.as_str(), "done" | "cancelled") {
            bail!("cannot wait on a closed quest");
        }
        if assigned.is_some() && assigned != Some(input.agent_id) {
            bail!("this quest is assigned to another agent");
        }
        let session_row: Option<SessionRoleRow> = sqlx::query_as(
            "SELECT role, status, task_id, attempt, asked_by FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(input.session_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((role, sess_status, sess_task, attempt, asked_by)) = session_row else {
            bail!("quest session not found");
        };
        if role != "task" || sess_task != Some(input.task_id) || sess_status == "archived" {
            bail!("wait_for_condition is only available in an active quest task session");
        }
        if attempt.is_some() || crate::quests::is_best_of_prework(asked_by.as_ref()) {
            bail!("wait_for_condition is not available inside multi-attempt quest sessions");
        }
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM schedules WHERE target_session_id = $1 AND wait_state = 'waiting' LIMIT 1",
        )
        .bind(input.session_id)
        .fetch_optional(&mut *tx)
        .await?;
        if existing.is_some() {
            bail!("a condition wait is already active for this quest session; end your turn now without a report block so Loka can pause and watch it");
        }
        let now = Utc::now();
        let expires_at = now + Duration::minutes(i64::from(input.max_wait_minutes));
        let next_run_at = (now + Duration::seconds(i64::from(input.interval_secs))).min(expires_at);
        let short_name: String = reason.chars().take(80).collect();
        let name = format!("Wait: {short_name}");
        let schedule = sqlx::query_as::<_, AgentSchedule>(
            "INSERT INTO schedules (
               user_id, agent_id, name, prompt, next_run_at, enabled, kind, task_id, expires_at,
               script, check_config, condition, notify_mode, notify_recovery,
               target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state
             )
             VALUES ($1, $2, $3, $4, $5, TRUE, $6, $7, $8, $9, $10, $11, 'on_transition', FALSE, $12, $13, $14, TRUE, 'waiting')
             RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                       action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                       check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                       last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                       target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at",
        )
        .bind(input.user_id)
        .bind(input.agent_id)
        .bind(&name)
        .bind(reason)
        .bind(next_run_at)
        .bind(input.kind)
        .bind(input.task_id)
        .bind(expires_at)
        .bind(script_json)
        .bind(config_json)
        .bind(cond_json)
        .bind(input.session_id)
        .bind(reason)
        .bind(input.interval_secs)
        .fetch_one(&mut *tx)
        .await?;
        let paused_secs = crate::persistent_reasoning::pause_persistent_deadline_in(&mut tx, input.task_id, now).await?;
        if let Some(secs) = paused_secs {
            let deadline_event = NewEvent::new("deadline.updated")
                .agent(input.agent_id)
                .session(input.session_id)
                .task(Some(input.task_id))
                .payload(json!({
                    "task_id": input.task_id,
                    "deadline_at": Value::Null,
                    "paused_remaining_secs": secs,
                    "reason": "wait_for_condition",
                    "quiet": true,
                }));
            crate::world::emit_in(&mut tx, &deadline_event, None).await?;
        }
        let mut event = NewEvent::new("quest.waiting")
            .agent(input.agent_id)
            .session(input.session_id)
            .task(Some(input.task_id))
            .payload(json!({
                "schedule_id": schedule.id,
                "task_id": input.task_id,
                "session_id": input.session_id,
                "reason": reason,
                "kind": input.kind,
                "condition": input.condition.summary(),
                "interval_secs": input.interval_secs,
                "expires_at": expires_at,
                "quiet": true,
            }));
        if let Some(run_id) = input.source_run_id {
            event = event.run(run_id);
        }
        crate::world::emit_in(&mut tx, &event, None).await?;
        tx.commit().await?;
        Ok(schedule)
    }

    pub async fn active_quest_wait_for_session(&self, session_id: Uuid) -> Result<Option<QuestWaitView>> {
        let row = sqlx::query_as::<_, QuestWaitRow>(
            "SELECT id, task_id, target_session_id AS session_id, wait_reason AS reason, kind,
                    wait_interval_secs AS interval_secs, checks_run, last_checked_at,
                    last_signal_state, last_signal_summary, condition, expires_at, created_at
             FROM schedules
             WHERE target_session_id = $1 AND wait_state = 'waiting' AND enabled = TRUE
             LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(QuestWaitView::from))
    }

    pub async fn active_quest_wait_for_task(&self, task_id: Uuid) -> Result<Option<QuestWaitView>> {
        let row = sqlx::query_as::<_, QuestWaitRow>(
            "SELECT id, task_id, target_session_id AS session_id, wait_reason AS reason, kind,
                    wait_interval_secs AS interval_secs, checks_run, last_checked_at,
                    last_signal_state, last_signal_summary, condition, expires_at, created_at
             FROM schedules
             WHERE task_id = $1 AND target_session_id IS NOT NULL AND wait_state = 'waiting' AND enabled = TRUE
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(QuestWaitView::from))
    }

    pub async fn active_quest_waits_for_tasks(&self, task_ids: &[Uuid]) -> Result<HashMap<Uuid, QuestWaitView>> {
        if task_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query_as::<_, QuestWaitRow>(
            "SELECT DISTINCT ON (task_id)
                    id, task_id, target_session_id AS session_id, wait_reason AS reason, kind,
                    wait_interval_secs AS interval_secs, checks_run, last_checked_at,
                    last_signal_state, last_signal_summary, condition, expires_at, created_at
             FROM schedules
             WHERE task_id = ANY($1) AND target_session_id IS NOT NULL AND wait_state = 'waiting' AND enabled = TRUE
             ORDER BY task_id, created_at DESC",
        )
        .bind(task_ids)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(QuestWaitView::from).map(|w| (w.task_id, w)).collect())
    }

    pub async fn active_quest_waits_for_sessions(&self, session_ids: &[Uuid]) -> Result<HashMap<Uuid, QuestWaitView>> {
        if session_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query_as::<_, QuestWaitRow>(
            "SELECT id, task_id, target_session_id AS session_id, wait_reason AS reason, kind,
                    wait_interval_secs AS interval_secs, checks_run, last_checked_at,
                    last_signal_state, last_signal_summary, condition, expires_at, created_at
             FROM schedules
             WHERE target_session_id = ANY($1) AND wait_state = 'waiting' AND enabled = TRUE",
        )
        .bind(session_ids)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(QuestWaitView::from).map(|w| (w.session_id, w)).collect())
    }

    pub async fn run_yielded_to_wait(
        &self,
        session_id: Uuid,
        run_id: Uuid,
        run_created_at: DateTime<Utc>,
    ) -> Result<bool> {
        if self.active_quest_wait_for_session(session_id).await?.is_some() {
            return Ok(true);
        }
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM world_events
               WHERE run_id = $1 AND type = 'quest.waiting'
             ) AND EXISTS (
               SELECT 1 FROM session_runs
               WHERE session_id = $2 AND kind = 'followup'
                 AND status IN ('queued', 'running') AND created_at > $3
             )",
        )
        .bind(run_id)
        .bind(session_id)
        .bind(run_created_at)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn expire_due_quest_waits(&self, runner: bool) -> Result<usize> {
        let mut tx = self.pool().begin().await?;
        let due = sqlx::query_as::<_, AgentSchedule>(
            "SELECT s.id, s.agent_id, s.name, s.prompt, s.cron_expression, s.run_at, s.next_run_at, s.enabled, s.kind, s.task_id, s.expires_at,
                    s.action, s.on_event, s.fired, s.outcome, s.run_id, s.script, s.last_output_hash, s.consecutive_unchanged,
                    s.check_config, s.condition, s.notify_mode, s.notify_recovery, s.cooldown_minutes,
                    s.last_checked_at, s.last_signal_state, s.last_signal_at, s.last_signal_summary, s.checks_run, s.wakes_triggered,
                    s.target_session_id, s.wait_reason, s.wait_interval_secs, s.one_shot, s.wait_state, s.created_at
             FROM schedules s
             JOIN agent_profiles a ON a.id = s.agent_id
             WHERE s.target_session_id IS NOT NULL
               AND s.wait_state = 'waiting'
               AND s.enabled = TRUE
               AND s.expires_at <= NOW()
               AND (a.runner_id IS NOT NULL) = $1
             FOR UPDATE OF s SKIP LOCKED",
        )
        .bind(runner)
        .fetch_all(&mut *tx)
        .await?;
        let now = Utc::now();
        let mut count = 0usize;
        for schedule in &due {
            if let Some(check_run_id) = schedule.run_id {
                cancel_wait_check_run_in(&mut tx, check_run_id, "Condition wait timed out").await?;
            }
            let condition = match schedule.condition.as_ref() {
                Some(raw) => serde_json::from_value::<Condition>(raw.clone()).unwrap_or_else(|_| Condition::default_for(&schedule.kind)),
                None => Condition::default_for(&schedule.kind),
            };
            if fire_quest_wait_resume_in(&mut tx, schedule, &condition, false, None, now).await? {
                count += 1;
            }
        }
        tx.commit().await?;
        Ok(count)
    }

    pub async fn cancel_quest_wait_by_task(&self, task_id: Uuid, by: &str) -> Result<bool> {
        let mut tx = self.pool().begin().await?;
        let reason = format!("Wait cancelled by {by}");
        let n = cancel_quest_waits_in(&mut tx, task_id, None, &reason).await?;
        tx.commit().await?;
        Ok(n > 0)
    }
}

async fn cancel_wait_check_run_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    check_run_id: Uuid,
    note: &str,
) -> Result<()> {
    sqlx::query(
        "WITH cancelled AS (
           UPDATE session_runs SET status = 'cancelled', error = $2, finished_at = NOW(), waiting_for = NULL
           WHERE id = $1 AND status = 'queued' AND kind IN ('script', 'check')
           RETURNING session_id
         )
         UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
         WHERE id IN (SELECT session_id FROM cancelled)",
    )
    .bind(check_run_id)
    .bind(note)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn cancel_quest_waits_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    session_id: Option<Uuid>,
    reason: &str,
) -> Result<u64> {
    let rows: Vec<CancelledWaitRow> = sqlx::query_as(
        "DELETE FROM schedules
         WHERE target_session_id IS NOT NULL
           AND task_id = $1
           AND ($2::uuid IS NULL OR target_session_id = $2)
         RETURNING id, agent_id, target_session_id, run_id, wait_reason",
    )
    .bind(task_id)
    .bind(session_id)
    .fetch_all(&mut **tx)
    .await?;
    let count = rows.len() as u64;
    if count > 0 {
        let resumed_deadline = crate::persistent_reasoning::resume_persistent_deadline_in(tx, task_id, Utc::now()).await?;
        if let Some(deadline_at) = resumed_deadline {
            let deadline_event = NewEvent::new("deadline.updated")
                .task(Some(task_id))
                .payload(json!({
                    "task_id": task_id,
                    "deadline_at": deadline_at,
                    "paused_remaining_secs": Value::Null,
                    "reason": "wait_cancelled",
                    "quiet": true,
                }));
            crate::world::emit_in(tx, &deadline_event, None).await?;
        }
    }
    for (schedule_id, agent_id, target_session, check_run_id, wait_reason) in rows {
        if let Some(run_id) = check_run_id {
            cancel_wait_check_run_in(tx, run_id, reason).await?;
        }
        let mut event = NewEvent::new("quest.wait_cancelled")
            .agent(agent_id)
            .task(Some(task_id))
            .payload(json!({
                "schedule_id": schedule_id,
                "task_id": task_id,
                "session_id": target_session,
                "reason": wait_reason,
                "cancelled_reason": reason,
                "quiet": true,
            }));
        if let Some(sid) = target_session {
            event = event.session(sid);
        }
        crate::world::emit_in(tx, &event, None).await?;
    }
    Ok(count)
}

pub(crate) async fn cancel_quest_waits_for_run_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    run_id: Uuid,
    reason: &str,
) -> Result<u64> {
    let target: Option<(Option<Uuid>, Uuid)> = sqlx::query_as(
        "SELECT task_id, session_id FROM session_runs WHERE id = $1",
    )
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let mut cancelled = 0u64;
    if let Some((Some(task_id), session_id)) = target {
        cancelled += cancel_quest_waits_in(tx, task_id, Some(session_id), reason).await?;
    }
    let direct: Vec<CancelledWaitRow> = sqlx::query_as(
        "DELETE FROM schedules
         WHERE target_session_id IS NOT NULL AND run_id = $1
         RETURNING id, agent_id, task_id, target_session_id, wait_reason",
    )
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?;
    cancelled += direct.len() as u64;
    for (schedule_id, agent_id, task_id, target_session, wait_reason) in direct {
        let mut event = NewEvent::new("quest.wait_cancelled")
            .agent(agent_id)
            .task(task_id)
            .payload(json!({
                "schedule_id": schedule_id,
                "task_id": task_id,
                "session_id": target_session,
                "reason": wait_reason,
                "cancelled_reason": reason,
                "quiet": true,
            }));
        if let Some(sid) = target_session {
            event = event.session(sid);
        }
        crate::world::emit_in(tx, &event, None).await?;
    }
    Ok(cancelled)
}

async fn settle_quest_wait_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schedule: &AgentSchedule,
    condition: &Condition,
    outcome: &CheckOutcome,
    run_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<TransitionResult>> {
    sqlx::query(
        "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
         WHERE id = (SELECT session_id FROM session_runs WHERE id = $1) AND role IN ('script', 'check')",
    )
    .bind(run_id)
    .execute(&mut **tx)
    .await?;

    if schedule.wait_state.as_deref() != Some(WAIT_STATE_WAITING) || !schedule.enabled {
        sqlx::query("UPDATE schedules SET run_id = NULL WHERE id = $1")
            .bind(schedule.id)
            .execute(&mut **tx)
            .await?;
        return Ok(None);
    }

    let matched = outcome.ok && evaluate_condition(condition, outcome, schedule.last_output_hash.as_deref());
    let expired = schedule.expires_at.is_some_and(|exp| exp <= now);
    let terminal_failure = is_terminal_quest_wait_failure(schedule, outcome);
    let summary = compact_summary(
        outcome.error.as_deref().unwrap_or(&outcome.output),
        outcome.status_code,
        outcome.exit_code,
        !outcome.ok,
    );

    if !matched && !expired && !terminal_failure {
        let next_hash = if outcome.ok {
            Some(outcome.output_hash.as_str())
        } else {
            schedule.last_output_hash.as_deref()
        };
        let signal_state = if outcome.ok { SignalState::Ok } else { SignalState::Error };
        let interval = schedule.wait_interval_secs.unwrap_or(DEFAULT_WAIT_INTERVAL_SECS);
        let next_run_at = match schedule.expires_at {
            Some(exp) => (now + Duration::seconds(i64::from(interval))).min(exp),
            None => now + Duration::seconds(i64::from(interval)),
        };
        sqlx::query(
            "UPDATE schedules
             SET run_id = NULL,
                 last_output_hash = $2,
                 last_checked_at = $3,
                 last_signal_state = $4,
                 last_signal_summary = $5,
                 checks_run = checks_run + 1,
                 next_run_at = COALESCE(next_run_at, $6)
             WHERE id = $1",
        )
        .bind(schedule.id)
        .bind(next_hash)
        .bind(now)
        .bind(signal_state.as_str())
        .bind(&summary)
        .bind(next_run_at)
        .execute(&mut **tx)
        .await?;
        let mut event = NewEvent::new("quest.wait_checked")
            .agent(schedule.agent_id)
            .run(run_id)
            .task(schedule.task_id)
            .payload(json!({
                "schedule_id": schedule.id,
                "task_id": schedule.task_id,
                "session_id": schedule.target_session_id,
                "reason": schedule.wait_reason,
                "checks_run": schedule.checks_run + 1,
                "last_checked_at": now,
                "signal_state": signal_state.as_str(),
                "summary": summary,
                "quiet": true,
            }));
        if let Some(sid) = schedule.target_session_id {
            event = event.session(sid);
        }
        crate::world::emit_in(tx, &event, None).await?;
        return Ok(Some(TransitionResult {
            matched: false,
            next_state: signal_state,
            action: TransitionAction::Silent,
            summary,
        }));
    }

    let resumed = fire_quest_wait_resume_in(tx, schedule, condition, matched, Some(outcome), now).await?;
    if !resumed {
        return Ok(None);
    }
    Ok(Some(TransitionResult {
        matched,
        next_state: if matched { SignalState::Triggered } else { SignalState::Error },
        action: if terminal_failure && !matched {
            TransitionAction::Failed
        } else {
            TransitionAction::Triggered
        },
        summary,
    }))
}

async fn fire_quest_wait_resume_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schedule: &AgentSchedule,
    condition: &Condition,
    matched: bool,
    outcome: Option<&CheckOutcome>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let deleted = sqlx::query(
        "DELETE FROM schedules WHERE id = $1 AND wait_state = 'waiting'",
    )
    .bind(schedule.id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if deleted == 0 {
        return Ok(false);
    }
    let (Some(task_id), Some(session_id)) = (schedule.task_id, schedule.target_session_id) else {
        return Ok(false);
    };
    let task_open = sqlx::query_scalar::<_, bool>(
        "SELECT status NOT IN ('done', 'cancelled') FROM agent_tasks WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false);
    let session_open = sqlx::query_scalar::<_, bool>(
        "SELECT status <> 'archived' FROM agent_sessions WHERE id = $1 FOR UPDATE",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false);
    if !task_open || !session_open {
        return Ok(false);
    }
    let checks_run = schedule.checks_run + if outcome.is_some() { 1 } else { 0 };
    let elapsed_secs = schedule
        .created_at
        .map(|created| (now - created).num_seconds().max(0))
        .unwrap_or(0);
    let reason = schedule.wait_reason.as_deref().unwrap_or(&schedule.name);
    let (prompt, wake_payload) = build_quest_wait_resume_prompt_with_last(
        reason,
        &condition.summary(),
        matched,
        elapsed_secs,
        checks_run,
        outcome,
        Some(schedule.last_signal_state.as_str()),
        schedule.last_signal_summary.as_deref(),
    );
    let wait_status = wake_payload.get("status").and_then(Value::as_str).unwrap_or(if matched { "matched" } else { "timed_out" });
    let activity = if matched {
        format!("Condition met: {reason}")
    } else if wait_status == "failed" {
        format!("Wait failed: {reason}")
    } else {
        format!("Wait timed out: {reason}")
    };
    let request = json!({
        "from": "Loka",
        "text": activity,
        "wait": wake_payload,
    });
    sqlx::query("UPDATE agent_sessions SET status = 'active', updated_at = NOW() WHERE id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
    let resumed_deadline = crate::persistent_reasoning::resume_persistent_deadline_in(tx, task_id, now).await?;
    if let Some(deadline_at) = resumed_deadline {
        let deadline_event = NewEvent::new("deadline.updated")
            .agent(schedule.agent_id)
            .session(session_id)
            .task(Some(task_id))
            .payload(json!({
                "task_id": task_id,
                "deadline_at": deadline_at,
                "paused_remaining_secs": Value::Null,
                "reason": "wait_resumed",
                "quiet": true,
            }));
        crate::world::emit_in(tx, &deadline_event, None).await?;
    }
    let resume_run_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, activity, request)
         VALUES ($1, $2, $3, 'followup', 'queued', $4, $5, $6, $7)
         RETURNING id",
    )
    .bind(session_id)
    .bind(schedule.agent_id)
    .bind(task_id)
    .bind(&prompt)
    .bind(crate::world::default_task_timeout_secs())
    .bind(&activity)
    .bind(&request)
    .fetch_one(&mut **tx)
    .await?;
    let event = NewEvent::new("quest.wait_resumed")
        .agent(schedule.agent_id)
        .session(session_id)
        .run(resume_run_id)
        .task(Some(task_id))
        .payload(json!({
            "schedule_id": schedule.id,
            "task_id": task_id,
            "session_id": session_id,
            "run_id": resume_run_id,
            "status": wait_status,
            "matched": matched,
            "reason": reason,
            "checks_run": checks_run,
            "elapsed_secs": elapsed_secs,
            "quiet": true,
        }));
    crate::world::emit_in(tx, &event, None).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_cover_every_predicate_and_combinator() {
        let prev = output_hash("old");
        let text_out = CheckOutcome::ok("  FAIL: canary 2 unhealthy\n".into(), Some(200), Some(0), false);

        assert!(evaluate_condition(
            &Condition::StartsWith { value: "FAIL".into(), case_insensitive: false, trim: true },
            &text_out,
            Some(&prev),
        ));
        assert!(!evaluate_condition(
            &Condition::StartsWith { value: "FAIL".into(), case_insensitive: false, trim: false },
            &text_out,
            Some(&prev),
        ));
        assert!(evaluate_condition(
            &Condition::StartsWith { value: "fail".into(), case_insensitive: true, trim: true },
            &text_out,
            Some(&prev),
        ));
        assert!(evaluate_condition(
            &Condition::Contains { value: "canary 2".into(), case_insensitive: false },
            &text_out,
            Some(&prev),
        ));
        assert!(evaluate_condition(
            &Condition::Contains { value: "UNHEALTHY".into(), case_insensitive: true },
            &text_out,
            Some(&prev),
        ));
        assert!(evaluate_condition(&Condition::NonEmpty, &text_out, Some(&prev)));
        assert!(!evaluate_condition(&Condition::NonEmpty, &CheckOutcome::ok("   \n".into(), None, None, false), None));
        assert!(!evaluate_condition(&Condition::NonEmpty, &CheckOutcome::ok("[]".into(), None, None, false), None));
        assert!(!evaluate_condition(&Condition::OnChange, &text_out, None));
        assert!(evaluate_condition(&Condition::OnChange, &text_out, Some(&prev)));
        assert!(!evaluate_condition(&Condition::OnChange, &text_out, Some(&text_out.output_hash)));
        assert!(evaluate_condition(
            &Condition::Regex { pattern: r"canary\s+\d+\s+unhealthy".into(), case_insensitive: false },
            &text_out,
            None,
        ));
        assert!(evaluate_condition(
            &Condition::StatusCode { op: Some(CompareOp::Eq), value: Some(200), min: None, max: None },
            &text_out,
            None,
        ));
        assert!(evaluate_condition(
            &Condition::StatusCode { op: None, value: None, min: Some(200), max: Some(299) },
            &text_out,
            None,
        ));
        assert!(!evaluate_condition(&Condition::NonZeroExit, &text_out, None));
        let failed_exit = CheckOutcome::ok("err".into(), None, Some(2), false);
        assert!(evaluate_condition(&Condition::NonZeroExit, &failed_exit, None));

        let json_out = CheckOutcome::ok(
            r#"{"status":"degraded","error_rate":0.15,"items":[{"name":"a","state":"ok"},{"name":"b","state":"failing"}],"tags":["prod","canary"]}"#.into(),
            Some(503),
            None,
            false,
        );
        assert!(evaluate_condition(&Condition::Json { path: "$.status".into(), op: JsonOp::Eq, value: Some(json!("degraded")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.status".into(), op: JsonOp::Ne, value: Some(json!("ok")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.error_rate".into(), op: JsonOp::Gt, value: Some(json!(0.1)) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.error_rate".into(), op: JsonOp::Gte, value: Some(json!(0.15)) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.error_rate".into(), op: JsonOp::Lt, value: Some(json!(0.2)) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.error_rate".into(), op: JsonOp::Lte, value: Some(json!(0.15)) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.items.length".into(), op: JsonOp::Eq, value: Some(json!(2)) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.items[*].state".into(), op: JsonOp::Eq, value: Some(json!("failing")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.tags".into(), op: JsonOp::Contains, value: Some(json!("canary")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.tags".into(), op: JsonOp::NotContains, value: Some(json!("staging")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.status".into(), op: JsonOp::Exists, value: None }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.missing".into(), op: JsonOp::Empty, value: None }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.items".into(), op: JsonOp::NonEmpty, value: None }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.status".into(), op: JsonOp::Matches, value: Some(json!("^deg")) }, &json_out, None));
        assert!(evaluate_condition(&Condition::Json { path: "$.status".into(), op: JsonOp::StartsWith, value: Some(json!("deg")) }, &json_out, None));

        let combo = Condition::All {
            conditions: vec![
                Condition::Any {
                    conditions: vec![
                        Condition::StatusCode { op: Some(CompareOp::Gte), value: Some(500), min: None, max: None },
                        Condition::Json { path: "$.items[*].state".into(), op: JsonOp::Eq, value: Some(json!("failing")) },
                    ],
                },
                Condition::Not {
                    condition: Box::new(Condition::Json { path: "$.status".into(), op: JsonOp::Eq, value: Some(json!("maintenance")) }),
                },
            ],
        };
        assert!(combo.validate().is_ok());
        assert!(evaluate_condition(&combo, &json_out, None));
    }

    #[test]
    fn canary_starts_with_fail_lifecycle_transitions_cooldown_and_recovery() {
        let cond = Condition::StartsWith {
            value: "FAIL".into(),
            case_insensitive: false,
            trim: true,
        };
        let t0 = Utc::now();

        let ok1 = CheckOutcome::ok("OK: all canaries green".into(), None, None, false);
        let r1 = evaluate_transition(&TransitionInput {
            previous_state: SignalState::Ok,
            previous_hash: None,
            last_signal_at: None,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: t0,
            outcome: &ok1,
        });
        assert_eq!(r1.next_state, SignalState::Ok);
        assert_eq!(r1.action, TransitionAction::Silent);
        assert!(!r1.action.wakes_agent());

        let fail1 = CheckOutcome::ok("FAIL: canary 2 unhealthy".into(), None, None, false);
        let r2 = evaluate_transition(&TransitionInput {
            previous_state: r1.next_state,
            previous_hash: Some(&ok1.output_hash),
            last_signal_at: None,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: t0 + Duration::minutes(10),
            outcome: &fail1,
        });
        assert_eq!(r2.next_state, SignalState::Triggered);
        assert_eq!(r2.action, TransitionAction::Triggered);
        assert!(r2.action.wakes_agent());
        let signal_at = Some(t0 + Duration::minutes(10));

        let fail2 = CheckOutcome::ok("FAIL: canary 2 still unhealthy".into(), None, None, false);
        let r3 = evaluate_transition(&TransitionInput {
            previous_state: r2.next_state,
            previous_hash: Some(&fail1.output_hash),
            last_signal_at: signal_at,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: t0 + Duration::minutes(30),
            outcome: &fail2,
        });
        assert_eq!(r3.next_state, SignalState::Triggered);
        assert_eq!(r3.action, TransitionAction::Silent);
        assert!(!r3.action.wakes_agent());

        let r4 = evaluate_transition(&TransitionInput {
            previous_state: r3.next_state,
            previous_hash: Some(&fail2.output_hash),
            last_signal_at: signal_at,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: t0 + Duration::minutes(75),
            outcome: &fail2,
        });
        assert_eq!(r4.next_state, SignalState::Triggered);
        assert_eq!(r4.action, TransitionAction::Triggered);
        assert!(r4.action.wakes_agent());

        let ok2 = CheckOutcome::ok("OK: all canaries green".into(), None, None, false);
        let r5 = evaluate_transition(&TransitionInput {
            previous_state: r4.next_state,
            previous_hash: Some(&fail2.output_hash),
            last_signal_at: Some(t0 + Duration::minutes(75)),
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: t0 + Duration::minutes(85),
            outcome: &ok2,
        });
        assert_eq!(r5.next_state, SignalState::Ok);
        assert_eq!(r5.action, TransitionAction::Recovered);
        assert!(r5.action.wakes_agent());

        let r6 = evaluate_transition(&TransitionInput {
            previous_state: SignalState::Triggered,
            previous_hash: Some(&fail2.output_hash),
            last_signal_at: Some(t0 + Duration::minutes(75)),
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: false,
            cooldown_minutes: Some(60),
            now: t0 + Duration::minutes(85),
            outcome: &ok2,
        });
        assert_eq!(r6.next_state, SignalState::Ok);
        assert_eq!(r6.action, TransitionAction::Silent);
    }

    #[test]
    fn ssrf_blocks_private_loopback_metadata_and_redacts_secrets() {
        for bad in [
            "http://127.0.0.1:8080/health",
            "http://localhost/status",
            "http://api.localhost/status",
            "http://10.0.0.5/metrics",
            "http://172.16.0.1/metrics",
            "http://192.168.1.10/status",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/health",
            "http://[::ffff:127.0.0.1]/health",
            "http://[fd00:ec2::254]/latest",
            "http://service.internal/health",
            "http://metadata.google.internal/computeMetadata/v1/",
            "file:///etc/passwd",
            "https://user:pass@example.com/api",
        ] {
            assert!(check_http_url(bad, false).is_err(), "{bad} must be blocked on cloud");
        }
        assert!(check_http_url("https://api.example.com/health", false).is_ok());
        assert!(check_http_url("http://127.0.0.1:3000/health", true).is_ok());
        assert!(check_http_url("http://192.168.1.10/status", true).is_ok());
        assert!(check_http_url("http://169.254.169.254/latest/meta-data/", true).is_err());
        assert!(check_http_url("http://metadata.google.internal/", true).is_err());

        let mut headers = BTreeMap::new();
        headers.insert("Authorization".into(), "Bearer ${secret:API_TOKEN}".into());
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".into(), "super-secret-token-999".into());
        let (resolved, secrets) = resolve_headers(&headers, &env).unwrap();
        assert_eq!(resolved.get("Authorization").map(String::as_str), Some("Bearer super-secret-token-999"));
        assert_eq!(secrets, vec!["super-secret-token-999".to_string()]);
        let leaked = "failed calling api with super-secret-token-999";
        let safe = redact_text(leaked, &secrets);
        assert!(!safe.contains("super-secret-token-999"));
        assert!(safe.contains("[REDACTED]"));

        assert!(resolve_headers(&headers, &BTreeMap::new()).is_err());
    }

    #[test]
    fn device_vs_cloud_ssrf_policy_follows_runner_platform() {
        assert!(schedule_uses_cloud_ssrf(None));
        assert!(schedule_uses_cloud_ssrf(Some("linux")));
        assert!(!schedule_uses_cloud_ssrf(Some("macos")));
        let private_url = "http://127.0.0.1:8080/health";
        assert!(HttpSpec::validated(private_url, None, BTreeMap::new(), None, None, None, schedule_uses_cloud_ssrf(None)).is_err());
        assert!(HttpSpec::validated(private_url, None, BTreeMap::new(), None, None, None, schedule_uses_cloud_ssrf(Some("linux"))).is_err());
        assert!(HttpSpec::validated(private_url, None, BTreeMap::new(), None, None, None, schedule_uses_cloud_ssrf(Some("macos"))).is_ok());
    }

    #[test]
    fn tool_approval_blocks_external_mcp_on_read_only_agents() {
        let mcp_spec = ToolSpec::validated("slack_post", None, Some("slack"), None, None).unwrap();
        let world_spec = ToolSpec::validated("list_tasks", None, None, None, None).unwrap();
        assert!(check_tool_approval("read_only", &mcp_spec).is_err());
        assert!(check_tool_approval("read_only", &world_spec).is_ok());
        assert!(check_tool_approval("auto", &mcp_spec).is_ok());
        assert!(check_tool_approval("full", &mcp_spec).is_ok());
    }

    #[test]
    fn check_config_serializes_with_source_tag() {
        let http = CheckConfig::Http(HttpSpec::validated("https://api.example.com/health", Some("GET"), BTreeMap::new(), None, Some(15), None, true).unwrap());
        let http_json = serde_json::to_value(&http).unwrap();
        assert_eq!(http_json["source"], json!("http"));
        assert_eq!(http_json["url"], json!("https://api.example.com/health"));

        let tool = CheckConfig::Tool(ToolSpec::validated("canary_status", Some(json!({"env": "prod"})), Some("fal2d2"), Some(30), None).unwrap());
        let tool_json = serde_json::to_value(&tool).unwrap();
        assert_eq!(tool_json["source"], json!("tool"));
        assert_eq!(tool_json["mcp_server"], json!("fal2d2"));
        assert_eq!(tool_json["tool_name"], json!("canary_status"));
    }
    #[test]
    fn condition_validation_rejects_malformed_and_deep_trees() {
        assert!(Condition::All { conditions: vec![] }.validate().is_err());
        assert!(Condition::Regex { pattern: "[unclosed".into(), case_insensitive: false }.validate().is_err());
        assert!(Condition::StartsWith { value: "".into(), case_insensitive: false, trim: true }.validate().is_err());
        assert!(Condition::Json { path: "$.x".into(), op: JsonOp::Eq, value: None }.validate().is_err());
        assert!(Condition::StatusCode { op: None, value: None, min: Some(500), max: Some(400) }.validate().is_err());
        let mut deep = Condition::NonEmpty;
        for _ in 0..10 {
            deep = Condition::Not { condition: Box::new(deep) };
        }
        assert!(deep.validate().is_err());
    }

    #[test]
    fn exit_code_and_condition_aliases_work() {
        let ok_zero = CheckOutcome::ok("drained".into(), None, Some(0), false);
        let exit_one = CheckOutcome::ok("still draining".into(), None, Some(1), false);
        let cond_zero: Condition = serde_json::from_value(json!({"type": "exit_code", "value": 0})).unwrap();
        assert!(evaluate_condition(&cond_zero, &ok_zero, None));
        assert!(!evaluate_condition(&cond_zero, &exit_one, None));
        assert_eq!(cond_zero.summary(), "exit code == 0");

        let diff: Condition = serde_json::from_value(json!({"type": "output_diff"})).unwrap();
        assert_eq!(diff, Condition::OnChange);
        let jp: Condition = serde_json::from_value(json!({"type": "json_predicate", "path": "$.state", "op": "eq", "value": "READY"})).unwrap();
        assert!(matches!(jp, Condition::Json { .. }));
    }

    #[test]
    fn quest_wait_resume_prompt_covers_match_and_timeout() {
        let outcome = CheckOutcome::ok("node ready: 0 allocs remaining\n".into(), None, Some(0), false);
        let (prompt, meta) = build_quest_wait_resume_prompt(
            "Waiting for host drain",
            "exit code == 0",
            true,
            185,
            4,
            Some(&outcome),
        );
        assert!(prompt.contains("[condition met: Waiting for host drain]"), "{prompt}");
        assert!(prompt.contains("Status: matched"), "{prompt}");
        assert!(prompt.contains("3m 5s"), "{prompt}");
        assert!(prompt.contains("Checks run: 4"), "{prompt}");
        assert!(prompt.contains("0 allocs remaining"), "{prompt}");
        assert_eq!(meta["matched"], json!(true));
        assert_eq!(meta["checks_run"], json!(4));

        let (timeout_prompt, timeout_meta) = build_quest_wait_resume_prompt(
            "Waiting for CodeBuild",
            "contains \"SUCCEEDED\"",
            false,
            7200,
            60,
            None,
        );
        assert!(timeout_prompt.contains("[condition wait timed out: Waiting for CodeBuild]"), "{timeout_prompt}");
        assert!(timeout_prompt.contains("Status: timed_out"), "{timeout_prompt}");
        assert!(timeout_prompt.contains("2h"), "{timeout_prompt}");
        assert_eq!(timeout_meta["matched"], json!(false));
        assert_eq!(timeout_meta["status"], json!("timed_out"));
    }

    #[test]
    fn quest_wait_view_serializes_every_client_field_including_condition_summary() {
        let now = Utc::now();
        let row = QuestWaitRow {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            reason: "Waiting for host drain".into(),
            kind: KIND_SCRIPT.into(),
            interval_secs: 120,
            checks_run: 3,
            last_checked_at: Some(now),
            last_signal_state: "ok".into(),
            last_signal_summary: Some("still draining".into()),
            condition: Some(json!({ "type": "exit_code", "value": 0 })),
            expires_at: now + chrono::Duration::minutes(30),
            created_at: now,
        };
        let view = QuestWaitView::from(row);
        assert_eq!(view.condition_summary, "exit code == 0");
        let encoded = serde_json::to_value(&view).unwrap();
        for key in [
            "id",
            "task_id",
            "session_id",
            "reason",
            "kind",
            "interval_secs",
            "checks_run",
            "last_checked_at",
            "last_signal_state",
            "last_signal_summary",
            "condition_summary",
            "expires_at",
            "created_at",
        ] {
            assert!(encoded.get(key).is_some(), "missing serialized QuestWaitView key {key}");
        }
        assert_eq!(encoded["condition_summary"], json!("exit code == 0"));
    }

    #[tokio::test]
    async fn quest_wait_single_fire_timeout_and_auto_cleanup() {
        let Some(pool) = crate::test_db::connect_with_max(4).await.unwrap() else {
            return;
        };
        let store = WorldStore::new(pool.clone());
        let user_id = Uuid::new_v4();
        let org_id = Uuid::new_v4();
        let agent_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let slug = format!("wait-agent-{}", &agent_id.to_string()[..8]);

        sqlx::query("INSERT INTO orgs (id, name, slug) VALUES ($1, 'Wait Test Org', $2)")
            .bind(org_id)
            .bind(format!("wait-org-{}", &org_id.to_string()[..8]))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, email, name, world_role) VALUES ($1, $2, 'Wait Owner', 'admin')")
            .bind(user_id)
            .bind(format!("wait-{}@example.test", &user_id.to_string()[..8]))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
            .bind(org_id)
            .bind(user_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO agent_profiles (id, slug, name, owner_user_id, org_id, cli, model) VALUES ($1, $2, 'Waiter', $3, $4, 'claude', 'sonnet')")
            .bind(agent_id)
            .bind(&slug)
            .bind(user_id)
            .bind(org_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO agent_tasks (id, title, status, assigned_agent_id, user_id, org_id) VALUES ($1, 'Wait lifecycle quest', 'in_progress', $2, $3, $4)")
            .bind(task_id)
            .bind(agent_id)
            .bind(user_id)
            .bind(org_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO agent_sessions (id, agent_id, role, backend, model, task_id, status, cli_session_id) VALUES ($1, $2, 'task', 'claude', 'sonnet', $3, 'active', 'cli-wait-1')")
            .bind(session_id)
            .bind(agent_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let source_run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt) VALUES ($1, $2, $3, 'task', 'running', 'initial work') RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let source_created: DateTime<Utc> = sqlx::query_scalar("SELECT created_at FROM session_runs WHERE id = $1")
            .bind(source_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();

        let script = ScriptSpec::validated("echo checking", None, Some(30), Some("drain")).unwrap();
        let cond = Condition::Contains { value: "DRAINED".into(), case_insensitive: false };
        let wait = store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: Some(source_run_id),
                reason: "Waiting for host drain",
                interval_secs: 60,
                max_wait_minutes: 30,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();
        assert!(store.run_yielded_to_wait(session_id, source_run_id, source_created).await.unwrap());
        let view = store.active_quest_wait_for_task(task_id).await.unwrap().expect("active wait view");
        assert_eq!(view.reason, "Waiting for host drain");
        assert_eq!(view.condition_summary, "contains \"DRAINED\"");
        assert_eq!(view.checks_run, 0);

        sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1")
            .bind(source_run_id)
            .execute(&pool)
            .await
            .unwrap();

        let waiting_agent = store.get_agent(agent_id).await.unwrap().expect("agent while waiting");
        let waiting_jobs = waiting_agent.jobs.as_array().expect("jobs array while waiting");
        assert_eq!(waiting_jobs.len(), 1, "active wait_for_condition quest stays visible in agent.jobs");
        assert_eq!(waiting_jobs[0]["task_id"], json!(task_id));
        assert_eq!(waiting_jobs[0]["activity"], json!("Waiting: Waiting for host drain"));
        let miss = CheckOutcome::ok("still draining".into(), None, Some(0), false);
        let miss_run = store.queue_script_schedule(&wait).await.unwrap().expect("first check run queued");
        let miss_dir: Option<String> = sqlx::query_scalar(
            "SELECT s.working_dir FROM session_runs r JOIN agent_sessions s ON s.id = r.session_id WHERE r.id = $1",
        )
        .bind(miss_run)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(miss_dir.as_deref(), Some(format!("agents/{agent_id}").as_str()));
        let settled_miss = store.settle_conditional_schedule(miss_run, &miss).await.unwrap().unwrap();
        assert!(!settled_miss.matched);
        assert_eq!(store.active_quest_wait_for_task(task_id).await.unwrap().unwrap().checks_run, 1);
        let queued_after_miss: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND kind = 'followup'")
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(queued_after_miss, 0);

        let hit = CheckOutcome::ok("host DRAINED cleanly".into(), None, Some(0), false);
        let hit_run = store.queue_script_schedule(&wait).await.unwrap().expect("second check run queued");
        let settled_hit = store.settle_conditional_schedule(hit_run, &hit).await.unwrap().unwrap();
        assert!(settled_hit.matched);
        assert!(store.active_quest_wait_for_task(task_id).await.unwrap().is_none());

        let duplicate = store.settle_conditional_schedule(hit_run, &hit).await.unwrap();
        assert!(duplicate.is_none(), "one-shot wait must strictly single-fire");
        let followups: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, prompt FROM session_runs WHERE session_id = $1 AND kind = 'followup'")
            .bind(session_id)
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(followups.len(), 1);
        assert!(followups[0].1.contains("[condition met:"));
        assert!(followups[0].1.contains("host DRAINED cleanly"));
        assert!(store.run_yielded_to_wait(session_id, source_run_id, source_created).await.unwrap());
        sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1")
            .bind(followups[0].0)
            .execute(&pool)
            .await
            .unwrap();

        let wait2 = store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: None,
                reason: "Waiting for CodeBuild",
                interval_secs: 60,
                max_wait_minutes: 10,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();
        sqlx::query("UPDATE schedules SET expires_at = NOW() - INTERVAL '1 minute' WHERE id = $1")
            .bind(wait2.id)
            .execute(&pool)
            .await
            .unwrap();
        let expired = store.expire_due_quest_waits(false).await.unwrap();
        assert!(expired >= 1);
        assert!(store.active_quest_wait_for_task(task_id).await.unwrap().is_none());
        let timeout_prompt: String = sqlx::query_scalar(
            "SELECT prompt FROM session_runs WHERE session_id = $1 AND kind = 'followup' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(timeout_prompt.contains("[condition wait timed out:"), "{timeout_prompt}");
        sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE session_id = $1 AND status = 'queued'")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();

        store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: None,
                reason: "Waiting for manual steer test",
                interval_secs: 60,
                max_wait_minutes: 30,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();
        let session = store.get_session(session_id).await.unwrap().unwrap();
        store.start_followup(&session, "skip waiting and continue", "Owner", false).await.unwrap();
        assert!(store.active_quest_wait_for_task(task_id).await.unwrap().is_none(), "manual steer must cancel active wait");
        sqlx::query("UPDATE session_runs SET status = 'running' WHERE session_id = $1 AND status = 'queued'")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();
        let running_id: Uuid = sqlx::query_scalar("SELECT id FROM session_runs WHERE session_id = $1 AND status = 'running' LIMIT 1")
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: Some(running_id),
                reason: "Waiting for stop_run test",
                interval_secs: 60,
                max_wait_minutes: 30,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();
        let stopped = store.request_stop(running_id, "Owner").await.unwrap();
        assert!(stopped.is_some());
        assert!(store.active_quest_wait_for_task(task_id).await.unwrap().is_none(), "request_stop must cancel active wait");
    }

    #[test]
    fn wait_timeout_surfaces_last_check_diagnostics_and_silent_exit_note() {
        let (prompt, meta) = build_quest_wait_resume_prompt_with_last(
            "Waiting for fleet check",
            "exit code == 0",
            false,
            6600,
            18,
            None,
            Some("error"),
            Some("exit 1: no matching rows yet"),
        );
        assert!(prompt.contains("Last check state: error"), "{prompt}");
        assert!(prompt.contains("Last check summary: exit 1: no matching rows yet"), "{prompt}");
        assert_eq!(meta["last_signal_state"], "error");
        assert_eq!(meta["last_summary"], "exit 1: no matching rows yet");

        let silent_fail = CheckOutcome::ok(String::new(), None, Some(2), false);
        let (silent_prompt, _) = build_quest_wait_resume_prompt(
            "Waiting for script",
            "exit code == 0",
            false,
            300,
            5,
            Some(&silent_fail),
        );
        assert!(
            silent_prompt.contains("exited with code 2 and produced no stdout/stderr output"),
            "{silent_prompt}"
        );
    }

    #[tokio::test]
    async fn active_quest_wait_preserves_session_and_workspace_across_long_wait() {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(4).await.unwrap() else {
            return;
        };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let runners = crate::runners::RunnerStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, world_role) VALUES ($1, 'write') RETURNING id")
            .bind(format!("wait-preserve-{tag}@example.test"))
            .fetch_one(&pool)
            .await
            .unwrap();
        let org_id = Uuid::new_v4();
        sqlx::query("INSERT INTO orgs (id, name, slug) VALUES ($1, 'Wait Preserve Org', $2)")
            .bind(org_id)
            .bind(format!("wait-preserve-{}", &tag[..8]))
            .execute(&pool)
            .await
            .unwrap();
        let runner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO world_runners (owner_user_id, name, token_hash, status, last_seen_at)
             VALUES ($1, 'mac-preserve', $2, 'online', NOW()) RETURNING id",
        )
        .bind(user_id)
        .bind(tag.as_bytes()[..32].to_vec())
        .fetch_one(&pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, 'Forge Wait', 'omp', 'gemini-4', $2, $3, $4) RETURNING id",
        )
        .bind(format!("forge-wait-{tag}"))
        .bind(user_id)
        .bind(org_id)
        .bind(runner_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agent_tasks (id, title, status, assigned_agent_id, user_id, org_id, updated_at)
             VALUES ($1, 'Long condition wait', 'failed', $2, $3, $4, NOW() - INTERVAL '3 days')",
        )
        .bind(task_id)
        .bind(agent_id)
        .bind(user_id)
        .bind(org_id)
        .execute(&pool)
        .await
        .unwrap();
        let cli_sid = format!("exec-journal-{tag}");
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, task_id, status, cli_session_id, working_dir, runner_id, updated_at)
             VALUES ($1, 'task', 'omp', 'gemini-4', $2, 'active', $3, $4, $5, NOW() - INTERVAL '3 days') RETURNING id",
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(&cli_sid)
        .bind(format!("tasks/{task_id}/repo"))
        .bind(runner_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, created_at, finished_at)
             VALUES ($1, $2, $3, 'task', 'completed', 'initial run', NOW() - INTERVAL '2 days', NOW() - INTERVAL '2 days')",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let script = ScriptSpec::validated("echo waiting", Some(&format!("tasks/{task_id}/repo")), Some(30), None).unwrap();
        let cond = Condition::Contains { value: "READY".into(), case_insensitive: false };
        let wait = store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: None,
                reason: "Waiting 110 minutes for rollout",
                interval_secs: 300,
                max_wait_minutes: 120,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();
        sqlx::query(
            "UPDATE schedules SET last_signal_state = 'error', last_signal_summary = 'exit 1: still draining', checks_run = 12 WHERE id = $1",
        )
        .bind(wait.id)
        .execute(&pool)
        .await
        .unwrap();

        assert!(
            runners.closed_tasks(runner_id, &[task_id], true).await.unwrap().is_empty(),
            "waiting quest must never be treated as closed even under pressure"
        );
        assert!(
            runners.idle_tasks(runner_id, &[task_id]).await.unwrap().is_empty(),
            "waiting quest must never be treated as idle"
        );
        let live = runners.live_cli_sessions(runner_id).await.unwrap();
        assert!(
            live.contains(&cli_sid),
            "waiting quest CLI session journal must remain live across long waits"
        );

        sqlx::query("UPDATE schedules SET expires_at = NOW() - INTERVAL '1 minute' WHERE id = $1")
            .bind(wait.id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(store.expire_due_quest_waits(true).await.unwrap() >= 1);

        let resumed_session = store.get_session(session_id).await.unwrap().unwrap();
        assert_eq!(resumed_session.cli_session_id.as_deref(), Some(cli_sid.as_str()));
        assert_eq!(resumed_session.status, "active");
        let (resumed_sid, prompt): (Uuid, String) = sqlx::query_as(
            "SELECT session_id, prompt FROM session_runs WHERE task_id = $1 AND kind = 'followup' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(resumed_sid, session_id);
        assert!(prompt.contains("Last check state: error"), "{prompt}");
        assert!(prompt.contains("Last check summary: exit 1: still draining"), "{prompt}");
        sqlx::query("UPDATE agent_sessions SET cli_session_id = NULL WHERE id = $1")
            .bind(session_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(runners.has_work(runner_id).await.unwrap(), "resumed wait followup must be visible even without a saved cli_session_id");
        let claimed = runners
            .claim_kinds(runner_id, "mcp-wait-resume-null-cli", &["followup".to_string()])
            .await
            .unwrap()
            .expect("resumed wait followup must be claimed");
        assert_eq!(claimed.session_id, session_id);
        assert_eq!(claimed.kind, "followup");
    }

    #[tokio::test]
    async fn quest_wait_terminates_in_one_wake_when_repo_working_dir_is_missing() {
        let Some(pool) = crate::test_db::connect_with_max(1).await.unwrap() else {
            return;
        };
        let store = WorldStore::new(pool.clone());
        let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("{}@wait-missing-dir.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id)
             VALUES ($1, 'Forge', 'claude', 'sonnet', $2) RETURNING id",
        )
        .bind(format!("f{}", &Uuid::new_v4().simple().to_string()[..10]))
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (user_id, title, description, status, assigned_agent_id, repo)
             VALUES ($1, 'Wait in missing infra dir', 'check rollout', 'in_progress', $2, 'acme/infra') RETURNING id",
        )
        .bind(user_id)
        .bind(agent_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, task_id, role, backend, model, cli_session_id, status, working_dir)
             VALUES ($1, $2, 'task', 'claude', 'sonnet', 'cli-forge-1', 'active', $3) RETURNING id",
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(format!("tasks/{task_id}/infra"))
        .fetch_one(&pool)
        .await
        .unwrap();
        let script = ScriptSpec::validated("echo waiting", Some(&format!("tasks/{task_id}/infra")), Some(30), None).unwrap();
        let cond = Condition::Contains { value: "READY".into(), case_insensitive: false };
        let wait = store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: None,
                reason: "Waiting for infra check",
                interval_secs: 60,
                max_wait_minutes: 120,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();

        let run_timeout = store.queue_script_schedule(&wait).await.unwrap().expect("queued timeout tick");
        let transient_timeout = crate::script_schedules::ScriptResult {
            exit_code: -1,
            output: String::new(),
            output_hash: output_hash(""),
            timed_out: true,
            truncated: false,
            error: Some("script timed out after 30s".into()),
            terminal: false,
        };
        store.settle_script_schedule(run_timeout, &transient_timeout).await.unwrap();
        assert!(
            store.schedule_by_id(wait.id).await.unwrap().is_some(),
            "transient timeout must keep the wait active"
        );

        let run_missing = store.queue_script_schedule(&wait).await.unwrap().expect("queued missing dir tick");
        let missing_dir = crate::script_schedules::ScriptResult::terminal_failure(format!(
            "working directory /runner/workspaces/tasks/{task_id}/infra does not exist"
        ));
        let (_, decision) = store
            .settle_script_schedule(run_missing, &missing_dir)
            .await
            .unwrap()
            .expect("settled terminal failure");
        assert_eq!(decision, crate::script_schedules::ScriptDecision::Failed);
        assert!(
            store.schedule_by_id(wait.id).await.unwrap().is_none(),
            "missing repo working_dir must terminate the wait on the first failure instead of looping every tick"
        );
        let (activity, prompt): (Option<String>, String) = sqlx::query_as(
            "SELECT activity, prompt FROM session_runs WHERE task_id = $1 AND kind = 'followup' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(activity.as_deref(), Some("Wait failed: Waiting for infra check"));
        assert!(prompt.contains("[condition wait failed: Waiting for infra check]"), "{prompt}");
        assert!(prompt.contains("does not exist"), "{prompt}");
    }

    #[tokio::test]
    async fn stopping_or_withdrawing_script_check_preserves_parent_wait_while_cancel_task_removes_it() {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(4).await.unwrap() else { return };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let runners = crate::runners::RunnerStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Ana', 'write') RETURNING id")
            .bind(format!("stop-check-{tag}@example.test"))
            .fetch_one(&pool)
            .await
            .unwrap();
        let reg = runners
            .register(
                user_id,
                &crate::runners::CreateRunner {
                    name: "Stop Check Mac".into(),
                    platform: "macos".into(),
                },
            )
            .await
            .unwrap();
        sqlx::query("UPDATE world_runners SET capabilities = jsonb_set(capabilities, '{script_schedules}', 'true'::jsonb) WHERE id = $1")
            .bind(reg.runner.id)
            .execute(&pool)
            .await
            .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, runner_id)
             VALUES ($1, 'Watcher', 'claude', 'sonnet', $2, $3) RETURNING id",
        )
        .bind(format!("watcher-stop-{tag}"))
        .bind(user_id)
        .bind(reg.runner.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (user_id, title, description, status, assigned_agent_id)
             VALUES ($1, 'Deploy wait', 'poll rollout', 'in_progress', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(agent_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, task_id, role, backend, model, cli_session_id, status, working_dir)
             VALUES ($1, $2, 'task', 'claude', 'sonnet', 'cli-stop-1', 'active', $3) RETURNING id",
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(format!("tasks/{task_id}/repo"))
        .fetch_one(&pool)
        .await
        .unwrap();
        let script = ScriptSpec::validated("echo waiting", None, Some(30), None).unwrap();
        let cond = Condition::Contains { value: "READY".into(), case_insensitive: false };
        let wait = store
            .create_quest_wait(NewQuestWait {
                user_id,
                agent_id,
                task_id,
                session_id,
                source_run_id: None,
                reason: "Waiting for rollout",
                interval_secs: 60,
                max_wait_minutes: 120,
                kind: KIND_SCRIPT,
                script: Some(&script),
                check_config: None,
                condition: &cond,
            })
            .await
            .unwrap();

        let queued_run = store.queue_script_schedule(&wait).await.unwrap().expect("queued first check");
        assert!(store.withdraw_queued(queued_run, "Ana").await.unwrap());
        let after_withdraw = store.schedule_by_id(wait.id).await.unwrap().expect("parent wait must survive withdraw of one script check");
        assert_eq!(after_withdraw.wait_state.as_deref(), Some(WAIT_STATE_WAITING));
        assert!(after_withdraw.run_id.is_none(), "withdrawing check run must clear schedules.run_id");
        let withdrawn_sess_status: String = sqlx::query_scalar(
            "SELECT s.status FROM agent_sessions s JOIN session_runs r ON r.session_id = s.id WHERE r.id = $1",
        )
        .bind(queued_run)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(withdrawn_sess_status, "archived");

        let leased_run = store.queue_script_schedule(&after_withdraw).await.unwrap().expect("queued second check");
        let claimed = runners
            .claim_kinds(reg.runner.id, &format!("mcp-stop-{tag}"), &[KIND_SCRIPT.to_string()])
            .await
            .unwrap()
            .expect("claimed script check");
        assert_eq!(claimed.run_id, leased_run);
        assert_eq!(store.request_stop(leased_run, "Ana").await.unwrap(), Some(true));
        assert!(
            store.schedule_by_id(wait.id).await.unwrap().is_some(),
            "request_stop on script check must not delete parent quest wait"
        );
        assert!(store.stop_runner_run(leased_run, "Stopped by Ana").await.unwrap());
        let after_stop = store.schedule_by_id(wait.id).await.unwrap().expect("parent wait must survive stop_runner_run on one script check");
        assert_eq!(after_stop.wait_state.as_deref(), Some(WAIT_STATE_WAITING));
        assert!(after_stop.run_id.is_none(), "stopping check run must clear schedules.run_id");
        assert!(after_stop.next_run_at.is_some(), "parent wait must stay scheduled for the next check");
        let stopped_sess_status: String = sqlx::query_scalar(
            "SELECT s.status FROM agent_sessions s JOIN session_runs r ON r.session_id = s.id WHERE r.id = $1",
        )
        .bind(leased_run)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stopped_sess_status, "archived");

        let next_run = store.queue_script_schedule(&after_stop).await.unwrap().expect("wait continues polling after check stop");
        assert_ne!(next_run, leased_run);

        store.cancel_task(task_id, "Ana", None).await.unwrap();
        assert!(
            store.schedule_by_id(wait.id).await.unwrap().is_none(),
            "cancel_task must still remove the parent quest wait"
        );
    }
}
