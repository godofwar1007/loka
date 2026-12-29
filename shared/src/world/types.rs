#[allow(unused_imports)]
use super::*;

pub const COMPACT_PROMPT: &str = "/compact";

pub const SESSION_STARTED_LIKE: &str = "Session started: %";

pub fn compact_limit(limit: i64, floor: Option<i64>) -> i64 {
    floor.map_or(limit, |floor| limit.max(floor + limit / 4))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EventWake {
    pub seq: i64,
    pub org: Option<Uuid>,
    pub answered: bool,
    pub sync: bool,
}

impl EventWake {
    pub fn from_payload(payload: &str) -> Self {
        let value = serde_json::from_str::<Value>(payload).unwrap_or(Value::Null);
        let event_type = value.get("type").and_then(Value::as_str);
        EventWake {
            seq: value.get("seq").and_then(Value::as_i64).unwrap_or(0),
            org: value.get("org_id").and_then(Value::as_str).and_then(|org| org.parse().ok()),
            answered: event_type == Some("session.answered"),
            sync: event_type == Some("notifications.sync"),
        }
    }

    pub fn concerns(&self, org: Uuid) -> bool {
        self.org.is_none_or(|own| own == org)
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct WorldAgent {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub avatar_emoji: String,
    pub cli: String,
    pub model: String,
    pub system_prompt_addendum: Option<String>,
    pub persona: Option<String>,
    pub role: String,
    pub look: Value,
    pub gear: Value,
    pub status: String,
    pub status_detail: Option<String>,
    pub owner_user_id: Option<Uuid>,
    pub visibility: String,
    pub paused_reason: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub archived_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default)]
    pub archive_delete_at: Option<DateTime<Utc>>,
    pub tags: Vec<String>,
    pub expertise: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub runner_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default)]
    pub runner_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub revoked_powers: Vec<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub approval_mode: String,
    #[sqlx(default)]
    #[serde(default)]
    pub reviewer: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub daily_budget_usd: Option<f64>,
    #[sqlx(default)]
    #[serde(default)]
    pub daily_token_budget: Option<i64>,
    #[sqlx(default)]
    #[serde(default)]
    pub org_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default = "default_quest_context")]
    pub quest_context: String,
    #[sqlx(default)]
    #[serde(default = "default_asking")]
    pub asking: String,
    #[sqlx(default)]
    #[serde(default)]
    pub crew_variants: Value,
    #[sqlx(default)]
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    pub is_main: bool,
    pub jobs: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentView {
    #[serde(flatten)]
    pub agent: WorldAgent,
    pub cost_usd: f64,
    pub tokens: i64,
    #[serde(rename = "input_tokens")]
    pub measured_input_tokens: Option<i64>,
    #[serde(rename = "cached_input_tokens")]
    pub measured_cached_input_tokens: Option<i64>,
    pub pending_switch: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentJob {
    pub run_id: Uuid,
    pub session_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub kind: String,
    pub status: String,
    pub title: Option<String>,
    pub activity: Option<String>,
    pub waiting: Option<String>,
    pub started_at: DateTime<Utc>,
}

pub(super) fn default_quest_context() -> String {
    crate::context::QuestContext::default().as_str().to_string()
}

pub(super) fn default_asking() -> String {
    crate::quest_questions::Asking::Off.as_str().to_string()
}

impl WorldAgent {
    pub fn has_power(&self, power: &str) -> bool {
        !self.revoked_powers.iter().any(|p| p == power)
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AgentSession {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub role: String,
    pub backend: String,
    pub model: String,
    pub cli_session_id: Option<String>,
    pub parent_session_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub working_dir: Option<String>,
    pub status: String,
    pub usage_baseline: Value,
    pub context_tokens: i64,
    pub review_rounds: i32,
    pub summary: Option<String>,
    pub rules_hash: Option<String>,
    pub asked_by: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub context_sent: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub title: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub rewind: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub review: Option<bool>,
    #[sqlx(default)]
    #[serde(default)]
    pub reviewer: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub plan_state: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub attempt: Option<i16>,
    #[sqlx(default)]
    #[serde(default)]
    pub attempt_state: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AgentSession {
    pub fn planning(&self) -> bool {
        self.plan_state.as_deref() == Some("planning")
    }

    pub fn racing(&self) -> bool {
        self.attempt_state.as_deref() == Some("running")
    }

    pub fn wants_review(&self) -> bool {
        self.review.unwrap_or(true)
    }

    pub fn review_target(&self, agent_default: Option<&Value>) -> (String, String) {
        let choice = self
            .reviewer
            .as_ref()
            .and_then(ReviewerChoice::from_value)
            .or_else(|| agent_default.and_then(ReviewerChoice::from_value));
        match choice {
            Some(c) => (c.cli.unwrap_or_else(|| self.backend.clone()), c.model),
            None => (self.backend.clone(), self.model.clone()),
        }
    }
}

pub const REVIEWER_CLIS: [&str; 5] = ["claude", "codex", "cursor", "opencode", "omp"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewerChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    #[serde(default)]
    pub model: String,
}

impl ReviewerChoice {
    pub fn new(cli: Option<&str>, model: &str) -> std::result::Result<Self, String> {
        let model = model.trim();
        if model.is_empty() {
            return Err("a reviewer needs a model".into());
        }
        if model.starts_with('-') {
            return Err("model names cannot start with a dash".into());
        }
        let cli = cli.map(str::trim).filter(|c| !c.is_empty()).map(str::to_lowercase);
        if let Some(c) = cli.as_deref() {
            if !REVIEWER_CLIS.contains(&c) {
                return Err(format!("unknown reviewer CLI {c}; use one of {}", REVIEWER_CLIS.join(", ")));
            }
        }
        Ok(Self { cli, model: model.to_string() })
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let parsed: Self = serde_json::from_value(value.clone()).ok()?;
        Self::new(parsed.cli.as_deref(), &parsed.model).ok()
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn label(&self) -> String {
        match &self.cli {
            Some(cli) => format!("{cli} {}", self.model),
            None => self.model.clone(),
        }
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;

    #[test]
    fn wakes_name_their_org() {
        let org = Uuid::new_v4();
        let wake = EventWake::from_payload(&json!({ "seq": 7, "type": "x", "org_id": org }).to_string());
        assert_eq!(wake.seq, 7);
        assert!(wake.concerns(org));
        assert!(!wake.concerns(Uuid::new_v4()));
        let legacy = EventWake::from_payload(r#"{"seq": 9, "type": "x"}"#);
        assert_eq!(legacy.seq, 9);
        assert!(legacy.concerns(Uuid::new_v4()));
        assert!(EventWake::from_payload("not json").concerns(org));
    }
}

#[cfg(test)]
mod reviewer_tests {
    use super::*;

    fn session(reviewer: Option<Value>) -> AgentSession {
        serde_json::from_value(json!({
            "id": Uuid::nil(), "agent_id": Uuid::nil(), "role": "task", "backend": "codex", "model": "gpt-5.5",
            "cli_session_id": null, "parent_session_id": null, "task_id": null, "working_dir": null,
            "status": "active", "usage_baseline": {}, "context_tokens": 0, "review_rounds": 0, "summary": null,
            "rules_hash": null, "asked_by": null, "reviewer": reviewer,
            "created_at": Utc::now(), "updated_at": Utc::now()
        }))
        .unwrap()
    }

    #[test]
    fn reviewer_resolution_order() {
        let fable = json!({"cli": "claude", "model": "fable"});
        assert_eq!(session(None).review_target(None), ("codex".into(), "gpt-5.5".into()));
        assert_eq!(session(None).review_target(Some(&fable)), ("claude".into(), "fable".into()));
        assert_eq!(
            session(Some(json!({"model": "gpt-5.5-mini"}))).review_target(Some(&fable)),
            ("codex".into(), "gpt-5.5-mini".into())
        );
        assert_eq!(session(Some(json!({"model": "  "}))).review_target(Some(&fable)), ("claude".into(), "fable".into()));
    }

    #[test]
    fn reviewer_choice_validates() {
        assert!(ReviewerChoice::new(Some("Claude"), "fable").unwrap().cli.as_deref() == Some("claude"));
        assert!(ReviewerChoice::new(Some("gemini"), "x").is_err());
        assert!(ReviewerChoice::new(None, "").is_err());
        assert_eq!(ReviewerChoice::new(None, "opus").unwrap().to_value(), json!({"model": "opus"}));
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SessionRun {
    pub id: Uuid,
    pub session_id: Uuid,
    pub agent_id: Uuid,
    pub task_id: Option<Uuid>,
    pub kind: String,
    pub status: String,
    pub fork_from: Option<Uuid>,
    pub prompt: String,
    pub output: Option<String>,
    pub error: Option<String>,
    pub timeout_secs: i32,
    pub cost_usd: f64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    #[sqlx(default)]
    #[serde(default)]
    pub cache_usage_measured: bool,
    #[sqlx(default)]
    #[serde(default)]
    pub cache_write_input_tokens: Option<i64>,
    pub output_tokens: i64,
    #[sqlx(default)]
    #[serde(default, skip_serializing)]
    pub stable_head_fingerprint: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default)]
    pub request: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_backend: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_span: Option<Value>,
}

pub enum Rewind {
    None,
    Fresh,
    At { from: String, anchor: String },
}

impl Rewind {
    pub fn from(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::None;
        };
        let text = |k: &str| value.get(k).and_then(Value::as_str).map(String::from);
        match (text("from"), text("at").or_else(|| text("drop"))) {
            (Some(from), Some(anchor)) => Self::At { from, anchor },
            _ => Self::Fresh,
        }
    }

    pub fn anchor(&self) -> Option<&str> {
        match self {
            Self::At { anchor, .. } => Some(anchor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Rewound {
    NotFound,
    Busy,
    Unsupported(String),
    Done { deleted: Vec<Uuid>, rewound_session: bool },
}

#[derive(Debug, Clone, Copy)]
pub enum DiskWaitKey {
    Run,
    Session,
    Quest,
}

pub const WAITING_FOR_DISK_NOTE: &str = "waiting for disk space on its device, starts by itself once there is room";

#[derive(Debug, Clone, Serialize)]
pub struct SessionRunView {
    #[serde(flatten)]
    pub run: SessionRun,
    pub retryable: bool,
    pub retry_mode: Option<String>,
    pub steered_into: Option<Uuid>,
    pub interrupt: bool,
    pub waiting_for: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingSteer {
    pub id: Uuid,
    pub text: String,
    pub interrupt: bool,
}

pub const TOOLLESS_BACKENDS: [&str; 2] = ["claude", "omp"];

pub const GUEST_BACKEND: &str = "claude";

pub const GUEST_MODEL: &str = "sonnet";

pub const ROOM_ANSWER_WORKSPACE: &str = "room-answers";

pub fn toolless_aside(asked_by: Option<&Value>) -> bool {
    ["guest", "lean"]
        .iter()
        .any(|flag| asked_by.and_then(|a| a.get(*flag)).and_then(Value::as_bool) == Some(true))
}

pub fn room_answer_aside(asked_by: Option<&Value>) -> bool {
    asked_by.and_then(|asked| asked.get("room_chat")).and_then(Value::as_bool) == Some(true)
}

pub fn room_answer_workspace(session: Uuid) -> String {
    format!("{ROOM_ANSWER_WORKSPACE}/{session}")
}

pub fn room_answer_workspace_key(key: &str) -> bool {
    let mut parts = key.split('/');
    parts.next() == Some(ROOM_ANSWER_WORKSPACE)
        && parts.next().is_some_and(|session| session.parse::<Uuid>().is_ok())
        && parts.next().is_none()
}

pub const FRESH_NOTES_CAP: usize = 6_000;

pub fn with_notes(memory: String, notes: Option<&str>) -> String {
    let Some(notes) = notes.map(str::trim).filter(|notes| !notes.is_empty()) else {
        return memory;
    };
    let mut kept: String = notes.chars().take(FRESH_NOTES_CAP).collect();
    if kept.len() < notes.len() {
        kept.push_str("\n[notes shortened]");
    }
    format!("{memory}\n\nYour notes:\n{kept}")
}

pub fn default_task_timeout_secs() -> i32 {
    std::env::var("WORLD_TASK_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v: &i32| *v > 0)
        .unwrap_or(3600)
}

pub const DIRECT_PREFIX: &str = "folders/";

pub fn direct_key(folder: Uuid) -> String {
    format!("{DIRECT_PREFIX}{folder}")
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsideChoice {
    pub cli: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl AsideChoice {
    pub fn parse(cli: Option<&str>, model: Option<&str>) -> Result<Self> {
        let clean = |value: Option<&str>| value.map(str::trim).filter(|v| !v.is_empty()).map(String::from);
        let (cli, model) = (clean(cli), clean(model));
        if let Some(cli) = &cli {
            if !crate::backends::is_agent_cli(cli) {
                anyhow::bail!("unknown CLI {cli}; use one of {}", crate::backends::AGENT_CLIS.join(", "));
            }
        }
        if let Some(model) = &model {
            if model.len() > 80 || model.starts_with('-') || model.chars().any(char::is_whitespace) {
                anyhow::bail!("that model name is not valid");
            }
        }
        Ok(Self { cli, model, effort: None })
    }

    pub fn with_effort(mut self, effort: Option<&str>) -> Result<Self> {
        let effort = effort.map(str::trim).filter(|v| !v.is_empty());
        if let Some(value) = effort {
            if !matches!(value, "minimal" | "low" | "medium" | "high" | "xhigh" | "max") {
                anyhow::bail!("unknown effort level {value}");
            }
            self.effort = Some(value.to_string());
        }
        Ok(self)
    }
}

pub const FOLLOWUP_ASK: &str =
    "Answer briefly. If you change anything in the quest folder, describe it and end with an updated report block. Loka publishes the work after a done report, so a pull request that is not open yet is never a reason to report blocked.";

pub const REOPENED_ASK: &str = "Answer briefly. This quest ended without being finished and is open again: do what the message asks, then end with the full report block from your task prompt: status done once the work is finished, or blocked with what still stops you. Loka commits and pushes your quest branch after a done report and never opens a pull request, so a pull request that is not open yet is never a reason to report blocked.";

pub const REPORT_NUDGE: &str = "[report missing]\nYour last message ended without the report block, so the Loka cannot tell whether this quest is finished. Do not start over and do not redo finished steps. If you started any command in the background, wait for it to finish and read its output. If the work is not finished, keep going from where you stopped. When it is finished, or you are blocked, end your final message with the report block in exactly this form (an HTML comment holding one JSON object, not a markdown section or a YAML code fence), with status done or blocked and the other fields from the task prompt:\n<!-- report\n{\"status\": \"done\", \"summary\": \"What you did in 2-4 sentences\", \"pr_title\": \"...\", \"commit_message\": \"...\", \"checks\": [{\"check\": \"...\", \"how\": \"...\", \"result\": \"pass\"}], \"milestones_done\": [1, 2]}\nreport -->";

pub const REPORT_NUDGE_LAST: &str = "[report missing]\nThis is the last reminder: your last two messages ended without the report block. Do not run any more commands and do not redo any work. Reply now with only the report block, in exactly this form (an HTML comment holding one JSON object, not a markdown section or a YAML code fence). Say plainly in the summary what is finished and what is not, and use status done only when every check passed, otherwise blocked:\n<!-- report\n{\"status\": \"blocked\", \"summary\": \"What is finished and what is not, in 2-4 sentences\", \"pr_title\": \"...\", \"commit_message\": \"...\", \"checks\": [{\"check\": \"...\", \"how\": \"...\", \"result\": \"pass\"}], \"milestones_done\": [1, 2]}\nreport -->";

pub const REPORT_NUDGE_MARK: &str = "[report missing]";

pub const VERDICT_NUDGE: &str = "[verdict missing]\nYour last message ended without the verdict block, so the author cannot tell whether the work passed. Do not start the review over. If you started any command in the background, wait for it to finish and read its output. Then end your final message with the verdict block in exactly this form (an HTML comment holding one JSON object):\n<!-- verdict\n{\"verdict\": \"approve\" | \"changes\", \"summary\": \"...\", \"findings\": [{\"severity\": \"high|medium|low\", \"path\": \"...\", \"issue\": \"...\"}]}\nverdict -->";

pub const VERDICT_NUDGE_MARK: &str = "[verdict missing]";

pub const REPORT_SUBMITTED_EVENT: &str = "run.report_submitted";

pub const VERDICT_SUBMITTED_EVENT: &str = "run.verdict_submitted";

pub const HARNESS_ISSUE_EVENT: &str = "harness.issue";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nudge {
    Queued(Uuid),
    Open,
    Exhausted,
}

impl Nudge {
    pub fn handled(self) -> bool {
        self != Nudge::Exhausted
    }
}

pub const APPROVAL_MODES: [&str; 3] = ["auto", "full", "read_only"];

pub const DEFAULT_MAIN_SUBSCRIPTIONS: &[&str] = &["task.finished", "run.failed", "run.timed_out", "agent.created"];

pub const SUBSCRIBABLE_EVENTS: [(&str, &str); 19] = [
    ("slack.notification", "Slack DMs, mentions, keyword highlights and thread replies your person gets (from Slack capture on their Mac); to follow every message in one channel or thread instead, subscribe with slack_channel or slack_thread"),
    ("github.", "your person's GitHub notifications (github.review_requested, github.mention, github.comment, github.ci, github.assigned, github.state_change, github.other), read on their Mac while the GitHub feed is on; add repo and number to watch one pull request or issue"),
    ("task.finished", "a quest finished, with its report and PR"),
    ("task.assigned", "a quest was assigned to an agent"),
    ("task.started", "an agent started working on a quest"),
    ("task.merged", "a quest's PR was merged"),
    ("task.pr_closed", "a quest's PR was closed without merging"),
    ("task.cancelled", "a quest was cancelled"),
    ("run.failed", "a task, review or follow-up run failed"),
    ("run.timed_out", "a run hit its time limit"),
    ("review.finished", "an independent review finished"),
    ("agent.created", "a new agent joined the world"),
    ("attention.requested", "an agent asked a person to decide something"),
    ("agent.budget", "an agent used most or all of its daily budget"),
    ("channel.message", "a new post in a chat channel you can see"),
    ("timer.done", "a timer went off"),
    ("feed.item", "new items arrived on a feed one of your person's agents watches (RSS, Atom or webhook alerts)"),
    ("item.created", "a building, decoration, critter, timer or list was made"),
    ("voice.ended", "a live voice call ended"),
];

pub const SUBSCRIPTIONS_MAX: usize = 32;

pub fn normalize_event_type(raw: &str) -> Option<String> {
    let t = raw.trim().to_lowercase();
    let valid = !t.is_empty()
        && t.len() <= 64
        && !t.starts_with('.')
        && !t.contains("..")
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
    valid.then_some(t)
}

pub const SLACK_SETTLE_SECS: i64 = 6;

pub const SLACK_SETTLE_MAX_SECS: i64 = 30;

pub(super) const SETTLING_KINDS: &str = "(starts_with(i.kind, 'slack.') OR starts_with(i.kind, 'github.'))";

pub fn inbox_ready_sql(alias: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM agent_inbox i WHERE i.agent_id = {alias}.id AND i.status = 'pending'
            AND (i.retry_at IS NULL OR i.retry_at <= NOW())
            AND (NOT {SETTLING_KINDS} OR i.created_at < NOW() - make_interval(secs => {SLACK_SETTLE_MAX_SECS})))
          OR NOT EXISTS (SELECT 1 FROM agent_inbox i WHERE i.agent_id = {alias}.id AND i.status = 'pending'
            AND {SETTLING_KINDS} AND i.created_at > NOW() - make_interval(secs => {SLACK_SETTLE_SECS})))"
    )
}

pub fn queue_place_sql(alias: &str) -> String {
    format!("COALESCE({alias}.queue_at, {alias}.created_at)")
}

pub fn urgent_run_sql(alias: &str) -> String {
    format!("EXISTS (SELECT 1 FROM agent_tasks ut WHERE ut.id = {alias}.task_id AND ut.pace = 'urgent')")
}
pub fn queue_priority_sql(alias: &str) -> String {
    format!(
        "CASE {alias}.kind
           WHEN 'publish' THEN 0
           WHEN 'action' THEN 1
           WHEN 'script' THEN 1
           WHEN 'check' THEN 1
           WHEN 'turn' THEN 2
           WHEN 'aside' THEN 2
           WHEN 'direct' THEN 2
           WHEN 'quick' THEN 2
           ELSE 3
         END"
    )
}

pub fn followup_ready_sql(run: &str) -> String {
    format!(
        "({run}.kind <> 'followup' OR NOT EXISTS (
           SELECT 1 FROM session_runs prior
           WHERE prior.session_id = {run}.session_id
             AND prior.kind = 'task'
             AND prior.status = 'queued'
         ))"
    )
}

pub const INTERNAL_CHECK_RUN_KINDS: &[&str] = &[
    crate::script_schedules::KIND,
    crate::conditional_schedules::CHECK_RUN_KIND,
];

pub const INTERNAL_CHECK_RUN_KINDS_SQL: &str = "('script', 'check')";

pub fn is_internal_check_kind(kind: &str) -> bool {
    INTERNAL_CHECK_RUN_KINDS.contains(&kind)
}

pub fn agent_run_kind_sql(alias: &str) -> String {
    if alias.is_empty() {
        format!("kind NOT IN {INTERNAL_CHECK_RUN_KINDS_SQL}")
    } else {
        format!("{alias}.kind NOT IN {INTERNAL_CHECK_RUN_KINDS_SQL}")
    }
}
pub(super) const WRITER_KINDS_SQL: &str = "('task', 'followup', 'publish')";

pub(super) fn shares_folder_sql(held: &str, session: &str) -> String {
    format!(
        "{held}.role = 'task' AND {held}.working_dir = {session}.working_dir AND {held}.runner_id IS NOT DISTINCT FROM {session}.runner_id"
    )
}

pub(crate) fn writes_folder_sql(run: &str, session: &str) -> String {
    format!("({run}.kind IN {WRITER_KINDS_SQL} AND {session}.role = 'task' AND NULLIF(BTRIM({session}.working_dir), '') IS NOT NULL)")
}

pub(super) fn leased_sql(run: &str) -> String {
    format!("EXISTS (SELECT 1 FROM runner_leases held_lease WHERE held_lease.run_id = {run}.id AND held_lease.status IN ('active', 'finishing'))")
}

pub(crate) fn quest_not_paused_sql(run: &str, session: &str) -> String {
    format!(
        "NOT ({run}.kind IN ('review', 'publish') AND {session}.asked_by->>'manual' IS DISTINCT FROM 'true'
           AND EXISTS (
             SELECT 1 FROM agent_tasks paused
             WHERE paused.id = COALESCE({run}.task_id, {session}.task_id)
               AND paused.status = 'todo'
           ))
         AND NOT ({run}.kind IN ('task', 'followup', 'review', 'publish')
           AND EXISTS (
             SELECT 1 FROM agent_tasks closed
             WHERE closed.id = COALESCE({run}.task_id, {session}.task_id)
               AND closed.status = 'cancelled'
           ))"
    )
}

pub fn folder_free_sql(run: &str, session: &str) -> String {
    format!(
        "(NOT {writes} OR NOT EXISTS (
            SELECT 1 FROM agent_sessions held
            WHERE {shares} AND (
              EXISTS (
                SELECT 1 FROM session_runs writer
                WHERE writer.session_id = held.id AND writer.kind IN {WRITER_KINDS_SQL}
                  AND (writer.status = 'running' OR {writer_leased}))
              OR ({run}.kind <> 'publish' AND held.id <> {session}.id AND held.status <> 'archived' AND (
                EXISTS (
                  SELECT 1 FROM session_runs pending
                  WHERE pending.session_id = held.id AND pending.kind = 'publish' AND pending.status = 'queued')
                OR EXISTS (
                  SELECT 1 FROM agent_sessions reviewing JOIN session_runs review ON review.session_id = reviewing.id
                  WHERE reviewing.parent_session_id = held.id AND reviewing.role = 'review' AND review.kind = 'review'
                    AND reviewing.asked_by->>'manual' IS DISTINCT FROM 'true'
                    AND (review.status IN ('queued', 'running') OR {review_leased}))
                OR EXISTS (
                  SELECT 1 FROM session_runs carrying
                  WHERE carrying.session_id = held.id AND carrying.carries_on IS NOT NULL))))))",
        writes = writes_folder_sql(run, session),
        shares = shares_folder_sql("held", session),
        writer_leased = leased_sql("writer"),
        review_leased = leased_sql("review"),
    )
}

pub(crate) fn folder_lock_sql(runner: &str, folder: &str) -> String {
    format!("hashtextextended('loka-folder:' || COALESCE({runner}::text, '') || ':' || {folder}, 0)")
}

pub fn withdrawn_note(by: &str) -> String {
    format!("Withdrawn by {by} before it started. Do not restart this work unless they ask.")
}

pub struct FolderHold {
    pub(super) conn: sqlx::PgConnection,
    pub(super) runner: Option<Uuid>,
    pub(super) folder: String,
}

impl FolderHold {
    pub async fn release(mut self) -> Result<()> {
        sqlx::query(&format!("SELECT pg_advisory_unlock({}), pg_notify('session_runs', '')", folder_lock_sql("$1::uuid", "$2::text")))
            .persistent(false)
            .bind(self.runner)
            .bind(&self.folder)
            .execute(&mut self.conn)
            .await?;
        sqlx::Connection::close(self.conn).await?;
        Ok(())
    }
}

pub struct CarryOn {
    pub(super) conn: sqlx::PgConnection,
    pub(super) withdrawn: Uuid,
    pub(super) prior: Uuid,
}

impl CarryOn {
    pub fn prior(&self) -> Uuid {
        self.prior
    }

    pub async fn complete(mut self) -> Result<()> {
        let mut tx = <sqlx::PgConnection as sqlx::Connection>::begin(&mut self.conn).await?;
        let runner = sqlx::query_scalar::<_, Option<Uuid>>(
            "UPDATE session_runs w SET carries_on = NULL
             FROM agent_sessions s
             WHERE w.id = $1 AND w.carries_on = $2 AND s.id = w.session_id
             RETURNING s.runner_id",
        )
        .bind(self.withdrawn)
        .bind(self.prior)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(runner) = runner {
            sqlx::query("SELECT pg_notify('session_runs', $1)")
                .bind(self.withdrawn.to_string())
                .execute(&mut *tx)
                .await?;
            if let Some(runner) = runner {
                sqlx::query("SELECT pg_notify('runner_jobs', $1)")
                    .bind(runner.to_string())
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        sqlx::Connection::close(self.conn).await?;
        Ok(())
    }

    pub async fn release(self) -> Result<()> {
        sqlx::Connection::close(self.conn).await?;
        Ok(())
    }
}

pub fn urgent_inbox_sql(alias: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM agent_inbox ui JOIN agent_tasks ut ON ut.id = world_uuid(ui.payload->>'task_id')
           WHERE ui.agent_id = {alias}.id AND ui.status = 'pending' AND ut.pace = 'urgent')"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowupAdvance {
    Wait,
    Advance { was_completed: bool },
}

#[derive(Debug, Clone)]
pub enum TaskResume {
    Fresh,
    Parked,
    Busy { session_id: Uuid, kind: String, status: String },
    AwaitingPlan(Uuid),
    AwaitingClarification,
    Resumed { session_id: Uuid, run_id: Uuid },
}

impl TaskResume {
    pub fn problem(&self) -> Option<String> {
        match self {
            TaskResume::Busy { session_id, kind, status } => Some(crate::quests::busy_problem(&crate::quests::ActiveRun {
                session_id: *session_id,
                kind: kind.clone(),
                status: status.clone(),
            })),
            TaskResume::AwaitingPlan(session_id) => Some(format!("session {session_id} has a plan that {}", crate::quests::PLAN_WAITING)),
            TaskResume::AwaitingClarification => Some(format!("this quest {}", crate::quests::CLARIFICATION_WAITING)),
            TaskResume::Fresh | TaskResume::Parked | TaskResume::Resumed { .. } => None,
        }
    }
}

pub const KEY_REJECTED_PAUSE: &str = "Model key rejected";

pub const KEY_REJECTED_REASON: &str = "model_key_unauthorized";

pub fn limit_retry_at(error: &str) -> Option<DateTime<Utc>> {
    if crate::run_causes::update_pause(error) {
        return Some(Utc::now());
    }
    crate::cli_errors::classify(error).and_then(|failure| failure.retry_at(Utc::now()))
}

pub fn requeue_inbox_sql(target: &str) -> String {
    let defer = "$3::timestamptz IS NOT NULL AND created_at > NOW() - INTERVAL '3 days'";
    format!(
        "UPDATE agent_inbox SET
           status = CASE WHEN {defer} THEN 'pending'
                         WHEN attempts >= 3 OR starts_with($2, 'Failed to spawn') THEN 'failed' ELSE 'pending' END,
           attempts = CASE WHEN {defer} THEN GREATEST(attempts - 1, 0) ELSE attempts END,
           retry_at = CASE WHEN {defer} THEN $3::timestamptz ELSE retry_at END,
           error = $2
         WHERE ({target}) AND NOT (status = 'done' AND payload ? 'clarification_continuation')"
    )
}

pub const QUEST_FORKS: &[&str] = &["task", "followup", "review"];

pub const EVERY_FORK: &[&str] = &["task", "followup", "review", "aside", "quick"];

pub struct RunClone<'a> {
    pub kind: Option<&'a str>,
    pub fork_from: Option<Uuid>,
    pub prompt: &'a str,
    pub activity: Option<&'a str>,
    pub retry_cause: Option<&'a str>,
    pub not_before: Option<DateTime<Utc>>,
    pub retry: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointRecovery {
    NotApplicable,
    Scheduled(Uuid),
    Exhausted,
}

pub fn steer_text(prompt: &str) -> String {
    let body = [FOLLOWUP_ASK, REOPENED_ASK]
        .iter()
        .find_map(|ask| prompt.strip_suffix(ask))
        .unwrap_or(prompt)
        .trim_end();
    format!(
        "{body}\n\nThis arrived while you were working. Take it into account and keep going. If it asks a question, answer it briefly in your next message. When you finish, end with the full report block as usual."
    )
}

pub fn direct_steer_text(prompt: &str) -> String {
    format!(
        "{}\n\nThis arrived while you were working. Take it into account and keep going. If it asks a question, answer it briefly in your next message.",
        prompt.trim_end()
    )
}

pub fn is_step_stop_prompt(prompt: &str) -> bool {
    let body = strip_followup_ask(prompt).0;
    let body = body
        .strip_prefix("[follow-up from ")
        .and_then(|rest| rest.split_once("]\n").map(|(_, after)| after))
        .unwrap_or(body)
        .trim();
    body.contains("stopped the step you were running. Do not run it again the same way")
        || body.contains("pressed Stop on the step you were running. Do not run it again the same way")
}

#[derive(Debug, Clone, Serialize)]
pub struct RetriedRun {
    pub run: Option<SessionRun>,
    pub retry_mode: String,
}

#[derive(Debug)]
pub enum RetryRunError {
    NotFound,
    Conflict(String),
    Database(sqlx::Error),
    Internal(anyhow::Error),
}

impl fmt::Display for RetryRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "run not found"),
            Self::Conflict(message) => f.write_str(message),
            Self::Database(error) => error.fmt(f),
            Self::Internal(error) => error.fmt(f),
        }
    }
}

impl StdError for RetryRunError {}

impl From<sqlx::Error> for RetryRunError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl From<anyhow::Error> for RetryRunError {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ReplayGap {
    pub head: i64,
    pub missed: i64,
}

pub const REPLAY_MAX_EVENTS: i64 = 2000;

#[derive(Debug, PartialEq, Eq)]
pub enum Resume {
    Replay(i64),
    Resync(i64),
}

impl ReplayGap {
    pub fn resume_from(&self, after_seq: i64) -> Resume {
        if after_seq < 0 || after_seq > self.head || self.missed > REPLAY_MAX_EVENTS {
            Resume::Resync(self.head)
        } else {
            Resume::Replay(after_seq)
        }
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct WorldEvent {
    pub seq: i64,
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub event_type: String,
    pub agent_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    #[serde(default)]
    pub org_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(skip)]
    pub quest_scope: Option<Value>,
}

impl WorldEvent {
    pub fn channel_id(&self) -> Option<Uuid> {
        self.payload.get("channel_id").and_then(Value::as_str).and_then(|id| Uuid::parse_str(id).ok())
    }

    pub fn in_channel(&self, channels: &HashSet<Uuid>) -> bool {
        self.channel_id().is_some_and(|id| channels.contains(&id))
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: i64,
    pub agent_id: Uuid,
    pub kind: String,
    pub event_seq: Option<i64>,
    pub payload: Value,
    pub status: String,
    pub attempts: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AgentMessage {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub session_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub author_kind: String,
    pub author_user_id: Option<Uuid>,
    pub author_agent_id: Option<Uuid>,
    pub body: String,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    pub session_role: Option<String>,
    #[sqlx(default)]
    pub meta: Value,
    #[sqlx(default)]
    pub edited_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default)]
    pub reply_to: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default)]
    pub reply_count: i32,
    #[sqlx(default)]
    #[serde(default)]
    pub last_reply_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default)]
    pub reply_authors: Option<Value>,
    #[sqlx(default)]
    #[serde(default)]
    pub seen_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by_session: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routes_to: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_status: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub needs_input: bool,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_label: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tag: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_resolved_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_resolution: Option<String>,
}

pub const INPUT_RESOLUTION_ANSWERED: &str = "answered";
pub const INPUT_RESOLUTION_QUOTED_REPLY: &str = "quoted_reply";
pub const INPUT_RESOLUTION_REPLIED: &str = "replied";
pub const INPUT_RESOLUTION_DISMISSED: &str = "dismissed";
pub const INPUT_RESOLUTION_AGENT_RESOLVED: &str = "agent_resolved";
pub const INPUT_RESOLUTION_AUTO_RESOLVED: &str = "auto_resolved";

#[derive(Debug, Clone)]
pub struct ReplyAttention<'a> {
    pub agent_id: Uuid,
    pub viewer: Uuid,
    pub answers: Option<Uuid>,
    pub reply_to: Option<Uuid>,
    pub quoted_msg_refs: Vec<String>,
    pub quoted_source: Option<&'a str>,
    pub text: &'a str,
    pub up_to_seq: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct ReplySettlement {
    pub resolved_ids: Vec<Uuid>,
    pub cleared_notification_ids: Vec<i64>,
    pub remaining_open_anchors: usize,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct InputTag {
    pub id: Uuid,
    pub owner_user_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<Uuid>,
    pub slug: String,
    pub label: String,
    pub tone: String,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ChatInputAnchor {
    pub id: Uuid,
    pub agent_id: Uuid,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    pub author_kind: String,
    pub input_label: String,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tag: Option<String>,
    pub excerpt: String,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[sqlx(default)]
    #[serde(default)]
    pub has_choices: bool,
    #[sqlx(default)]
    #[serde(default)]
    pub has_drafts: bool,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
}
#[derive(Debug, Clone, Default)]
pub struct NewEvent {
    pub event_type: String,
    pub agent_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub payload: Value,
}

impl NewEvent {
    pub fn new(event_type: &str) -> Self {
        Self {
            event_type: event_type.to_string(),
            payload: Value::Object(Default::default()),
            ..Default::default()
        }
    }

    pub fn agent(mut self, id: Uuid) -> Self {
        self.agent_id = Some(id);
        self
    }

    pub fn session(mut self, id: Uuid) -> Self {
        self.session_id = Some(id);
        self
    }

    pub fn run(mut self, id: Uuid) -> Self {
        self.run_id = Some(id);
        self
    }

    pub fn task(mut self, id: Option<Uuid>) -> Self {
        self.task_id = id;
        self
    }

    pub fn actor(mut self, id: Option<Uuid>) -> Self {
        self.actor_user_id = id;
        self
    }

    pub fn payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }
}

pub struct NewAgent<'a> {
    pub slug: &'a str,
    pub name: &'a str,
    pub avatar_emoji: &'a str,
    pub cli: &'a str,
    pub model: &'a str,
    pub persona: Option<&'a str>,
    pub role: &'a str,
    pub look: Value,
    pub gear: Value,
    pub visibility: &'a str,
    pub owner_user_id: Option<Uuid>,
    pub org_id: Option<Uuid>,
    pub revoked_powers: Option<Vec<String>>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct RunEvent {
    pub id: i64,
    pub run_id: Uuid,
    pub kind: String,
    pub tool: Option<String>,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow)]
pub(super) struct RunLiveRow {
    org_id: Option<Uuid>,
    task_id: Option<Uuid>,
    owner_user_id: Option<Uuid>,
    runner_owner_id: Option<Uuid>,
    kind: String,
    session_id: Uuid,
    asked_by: Option<Value>,
    turn_reply_to: Option<String>,
    turn_owner_chat: bool,
}

#[derive(Debug, Clone)]
pub struct RunLiveContext {
    pub org_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub owner_user_id: Option<Uuid>,
    pub runner_owner_id: Option<Uuid>,
    pub is_guest: bool,
    pub target: crate::live_stream::LiveTarget,
}

impl RunLiveContext {
    pub fn owner_allowed(&self) -> bool {
        self.owner_user_id.is_some()
            && !self.is_guest
            && (self.runner_owner_id.is_none() || self.runner_owner_id == self.owner_user_id)
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct RunTranscriptTarget {
    pub run_id: Uuid,
    pub session_id: Uuid,
    pub agent_id: Uuid,
    pub agent_owner_user_id: Option<Uuid>,
    pub runner_id: Option<Uuid>,
    pub runner_owner_user_id: Option<Uuid>,
    pub runner_name: Option<String>,
    pub runner_platform: Option<String>,
    pub runner_status: Option<String>,
    pub run_kind: String,
    pub cli_backend: String,
    pub cli_session_id: Option<String>,
    pub transcript_span: Option<Value>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl RunTranscriptTarget {
    pub fn owned_by(&self, user: Uuid) -> bool {
        self.agent_owner_user_id == Some(user) && self.runner_owner_user_id == Some(user)
    }

    pub fn device(&self) -> Option<crate::transcripts::TranscriptDevice> {
        Some(crate::transcripts::TranscriptDevice {
            id: self.runner_id?,
            name: self.runner_name.clone()?,
            platform: self.runner_platform.clone()?,
        })
    }

    pub fn parsed_span(&self) -> Option<crate::transcripts::TranscriptSpan> {
        self.transcript_span
            .clone()
            .and_then(|value| serde_json::from_value::<crate::transcripts::TranscriptSpan>(value).ok())
            .filter(|span| !span.is_empty() && span.valid())
    }
}

impl From<RunLiveRow> for RunLiveContext {
    fn from(row: RunLiveRow) -> Self {
        let is_guest = row
            .asked_by
            .as_ref()
            .and_then(|v| v.get("guest"))
            .and_then(Value::as_bool)
            == Some(true);
        let quick_session_id = (row.kind == "quick").then_some(row.session_id);
        let reply_to = if row.kind == "quick" {
            row.asked_by
                .as_ref()
                .and_then(|v| v.get("thread_root"))
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
        } else if row.kind == "turn" {
            row.turn_reply_to.as_deref().and_then(|s| s.parse().ok())
        } else {
            None
        };
        let (chat, chat_surface) = match row.kind.as_str() {
            "turn" if row.turn_owner_chat && reply_to.is_some() => (true, Some("thread".to_string())),
            "turn" if row.turn_owner_chat => (true, Some("main".to_string())),
            "quick" if !is_guest => (true, Some("quick".to_string())),
            "aside" if !is_guest => (true, Some("aside".to_string())),
            _ => (false, None),
        };
        Self {
            org_id: row.org_id,
            task_id: row.task_id,
            owner_user_id: row.owner_user_id,
            runner_owner_id: row.runner_owner_id,
            is_guest,
            target: crate::live_stream::LiveTarget {
                run_kind: row.kind,
                chat,
                chat_surface,
                quick_session_id,
                reply_to,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SessionScope<'a> {
    pub usable: &'a [Uuid],
    pub managed: &'a [Uuid],
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SessionBrief {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub role: String,
    pub backend: String,
    pub model: String,
    pub status: String,
    pub task_id: Option<Uuid>,
    pub task_title: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
    #[sqlx(default)]
    #[serde(default)]
    pub input_tokens: i64,
    #[sqlx(default)]
    #[serde(default)]
    pub cached_input_tokens: i64,
    pub runs: i64,
    pub running: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[sqlx(default)]
    pub working_dir: Option<String>,
    #[sqlx(default)]
    pub base_branch: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub plan_state: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub attempt: Option<i16>,
    #[sqlx(default)]
    #[serde(default)]
    pub attempt_state: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentUpdate {
    pub handle: Option<String>,
    pub name: Option<String>,
    pub persona: Option<String>,
    pub cli: Option<String>,
    pub model: Option<String>,
    pub avatar_emoji: Option<String>,
    pub look: Option<Value>,
    pub gear: Option<Value>,
    pub visibility: Option<String>,
    pub tags: Option<Vec<String>>,
    pub expertise: Option<String>,
    pub revoked_powers: Option<Vec<String>>,
    pub approval_mode: Option<String>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub reviewer: Option<Value>,
    #[serde(default)]
    pub paused: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub delete_after_days: Option<Value>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub daily_budget_usd: Option<Value>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub daily_token_budget: Option<Value>,
    #[serde(default)]
    pub quest_context: Option<String>,
    #[serde(default)]
    pub asking: Option<String>,
    #[serde(default)]
    pub crew_variants: Option<Vec<Value>>,
    #[serde(default, deserialize_with = "explicit_null")]
    pub reasoning_effort: Option<Value>,
}

pub const HANDOFF_RECENT_QUESTS: i64 = 10;

pub const FRESH_START_RECENT_QUESTS: i64 = 3;

pub const MAX_DAILY_TOKEN_BUDGET: f64 = 10_000_000_000.0;

impl AgentUpdate {
    pub fn budget_valid(&self) -> bool {
        let money = match &self.daily_budget_usd {
            None | Some(Value::Null) => true,
            Some(v) => v.as_f64().is_some_and(|n| (0.0..=100_000.0).contains(&n)),
        };
        let tokens = match &self.daily_token_budget {
            None | Some(Value::Null) => true,
            Some(v) => v.as_f64().is_some_and(|n| (0.0..=MAX_DAILY_TOKEN_BUDGET).contains(&n)),
        };
        money && tokens
    }

    pub fn changes_budget(&self) -> bool {
        self.daily_budget_usd.is_some() || self.daily_token_budget.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandleRename {
    Unchanged,
    Renamed { from: String, to: String },
}

#[derive(Debug)]
pub enum RenameHandleError {
    Invalid,
    Taken(String),
    NotFound,
    Internal(anyhow::Error),
}

impl std::fmt::Display for RenameHandleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => f.write_str("handles use lowercase letters, digits and dashes"),
            Self::Taken(handle) => write!(f, "@{handle} is taken"),
            Self::NotFound => f.write_str("agent not found"),
            Self::Internal(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RenameHandleError {}

impl From<sqlx::Error> for RenameHandleError {
    fn from(e: sqlx::Error) -> Self {
        Self::Internal(e.into())
    }
}

pub(crate) fn explicit_null<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Value>, D::Error> {
    Ok(Some(Value::deserialize(d)?))
}

pub struct NewMessage<'a> {
    pub agent_id: Uuid,
    pub author_kind: &'a str,
    pub author_user_id: Option<Uuid>,
    pub author_agent_id: Option<Uuid>,
    pub body: &'a str,
    pub session_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub meta: Value,
}

pub struct NewSession<'a> {
    pub agent_id: Uuid,
    pub role: &'a str,
    pub backend: &'a str,
    pub model: &'a str,
    pub parent_session_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub working_dir: Option<&'a str>,
    pub usage_baseline: Value,
}

pub struct NewRun<'a> {
    pub session_id: Uuid,
    pub agent_id: Uuid,
    pub task_id: Option<Uuid>,
    pub kind: &'a str,
    pub status: &'a str,
    pub fork_from: Option<Uuid>,
    pub prompt: &'a str,
    pub timeout_secs: i32,
    pub request: Option<crate::run_request::RunRequest>,
}

pub struct RunOutcome<'a> {
    pub status: &'a str,
    pub output: Option<&'a str>,
    pub error: Option<&'a str>,
    pub cost_usd: f64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_write_input_tokens: Option<i64>,
    pub cache_usage_measured: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeforeBigWork {
    #[default]
    AskWhenUnclear,
    JustBuild,
    AlwaysShowPlan,
}

impl BeforeBigWork {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AskWhenUnclear => "ask_when_unclear",
            Self::JustBuild => "just_build",
            Self::AlwaysShowPlan => "always_show_plan",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ask_when_unclear" => Some(Self::AskWhenUnclear),
            "just_build" => Some(Self::JustBuild),
            "always_show_plan" => Some(Self::AlwaysShowPlan),
            _ => None,
        }
    }
}

impl fmt::Display for BeforeBigWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod before_big_work_tests {
    use super::{BeforeBigWork, WorldStore};
    use anyhow::Result;
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    #[test]
    fn preference_codes_round_trip() {
        for value in [BeforeBigWork::AskWhenUnclear, BeforeBigWork::JustBuild, BeforeBigWork::AlwaysShowPlan] {
            assert_eq!(BeforeBigWork::parse(value.as_str()), Some(value));
            assert_eq!(serde_json::from_str::<BeforeBigWork>(&format!("\"{}\"", value.as_str())).unwrap(), value);
        }
        assert_eq!(BeforeBigWork::default(), BeforeBigWork::AskWhenUnclear);
        assert_eq!(BeforeBigWork::parse("always_ask"), None);
    }

    #[tokio::test]
    async fn preference_defaults_and_changes() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = PgPoolOptions::new().max_connections(1).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());
        let user: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("{}@before-big-work.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        assert_eq!(store.before_big_work(user).await?, BeforeBigWork::AskWhenUnclear);
        for value in [BeforeBigWork::JustBuild, BeforeBigWork::AlwaysShowPlan, BeforeBigWork::AskWhenUnclear] {
            store.set_before_big_work(user, value).await?;
            assert_eq!(store.before_big_work(user).await?, value);
        }
        Ok(())
    }
}

pub type MeRow = (Uuid, Option<String>, Option<String>, Option<Uuid>, Option<String>, Option<String>, String);

pub const OWNER_SPEECH_KINDS: &[&str] = &["message", "channel.message", "channel.mention"];

pub(crate) const OWNER_SPOKE: &str = "payload->>'from_owner' = 'true' AND COALESCE(payload->>'shell_share', 'false') <> 'true'";

pub const RESET_INBOX_KIND: &str = "context.reset";

pub fn is_reset_item(item: &InboxItem) -> bool {
    item.kind == RESET_INBOX_KIND
}

pub fn partition_reset_items(items: Vec<InboxItem>) -> (Vec<InboxItem>, Vec<InboxItem>) {
    items.into_iter().partition(is_reset_item)
}
