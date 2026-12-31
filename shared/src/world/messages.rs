#[allow(unused_imports)]
use super::*;

pub(super) async fn kept_memory(tx: &mut Transaction<'_, Postgres>, session_id: Uuid, before: DateTime<Utc>) -> Result<String> {
    let kept = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT prompt, output FROM session_runs
         WHERE session_id = $1 AND kind = 'turn' AND status = 'completed' AND created_at < $2
           AND prompt <> '/compact'
         ORDER BY created_at DESC LIMIT 40",
    )
    .bind(session_id)
    .bind(before)
    .fetch_all(&mut **tx)
    .await?;
    Ok(replay_memory(&kept))
}

pub(super) fn replay_memory(newest_first: &[(String, Option<String>)]) -> String {
    const BUDGET: usize = 60_000;
    let mut parts: Vec<String> = Vec::new();
    let mut used = 0;
    for (prompt, output) in newest_first {
        let part = format!(
            "[what you were told]\n{}\n[what you answered]\n{}",
            prompt.trim(),
            output.as_deref().unwrap_or("").trim()
        );
        used += part.len();
        if used > BUDGET && !parts.is_empty() {
            break;
        }
        parts.push(part);
    }
    parts.reverse();
    format!(
        "Your conversation was rewound to an earlier point and your mind restarted. This is the part you keep, oldest first. Anything after it never happened:\n\n{}",
        parts.join("\n\n")
    )
}

pub fn clean_input_label(raw: &str) -> Option<String> {
    let cleaned = raw
        .replace(['\u{2014}', '\u{2013}'], "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(60).collect();
    if chars.next().is_some() {
        Some(format!("{}...", head.chars().take(57).collect::<String>().trim_end()))
    } else {
        Some(head)
    }
}

pub fn derive_input_label(body: &str, meta: &Value) -> String {
    if let Some(drafts) = meta.get("drafts").and_then(Value::as_array) {
        if drafts.len() == 1 {
            return "Approve draft".into();
        }
        if drafts.len() > 1 {
            return format!("Approve {} drafts", drafts.len());
        }
    }
    if let Some(site) = meta.get("browser_help").and_then(|v| v.get("site")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return clean_input_label(&format!("Browser help: {site}")).unwrap_or_else(|| "Browser help".into());
    }
    if meta.get("browser_help").is_some() {
        return "Browser help".into();
    }
    if meta.get("host_access").is_some() {
        return "Allow host command".into();
    }
    if meta.get("apps").is_some() {
        return "Approve app access".into();
    }
    let first = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let stripped = first
        .trim_start_matches(['#', '>', '*', '-', '+', ' ', '\t'])
        .replace(['*', '`', '~'], "");
    clean_input_label(&stripped)
        .map(|s| {
            let mut chars = s.chars();
            let head: String = chars.by_ref().take(56).collect();
            if chars.next().is_some() {
                format!("{}...", head.chars().take(53).collect::<String>().trim_end())
            } else {
                head
            }
        })
        .unwrap_or_else(|| "Needs your input".into())
}

pub fn input_event_payload(msg: &AgentMessage) -> Value {
    let mut payload = json!({
        "message_id": msg.id,
        "needs_input": msg.needs_input,
        "input_label": msg.input_label,
        "input_tag": msg.input_tag,
        "input_resolved_at": msg.input_resolved_at,
        "input_resolution": msg.input_resolution,
        "quiet": true,
    });
    if let Some(thread) = msg.meta.get("thread_user_id").and_then(Value::as_str) {
        payload["thread_user_id"] = json!(thread);
    }
    payload
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Upload {
    pub id: Uuid,
    pub mime: String,
    pub name: String,
    pub size: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageWindow {
    pub messages: Vec<AgentMessage>,
    pub has_older: bool,
    pub has_newer: bool,
    pub anchor_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DismissAllInputResult {
    pub dismissed: usize,
    pub message_ids: Vec<Uuid>,
    pub tag: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    Waiting,
    Running,
    Failed,
    Settled,
    Dismissed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CardStepStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CardRisk {
    Low,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardStep {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub status: CardStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardState {
    pub status: CardStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<CardStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_choice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_note: Option<String>,
    pub risk: CardRisk,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decline_choice: Option<String>,
}

fn is_canonical_decline_label(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "no" | "deny" | "decline" | "cancel" | "skip" | "skip all" | "dismiss" | "not now"
    )
}

fn is_drafts_all_skipped(text: &str) -> bool {
    let trimmed = text.trim();
    if !trimmed.to_ascii_lowercase().starts_with("my decisions on your drafts:") {
        return false;
    }
    let bullets: Vec<&str> = trimmed
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|line| line.starts_with("- "))
        .collect();
    !bullets.is_empty()
        && bullets
            .iter()
            .all(|line| line.to_ascii_lowercase().contains("skip it, do not send"))
}

fn implicit_decline_slot(meta: &Value) -> Option<&'static str> {
    if meta.get("host_access").is_some() {
        return Some("Deny");
    }
    if meta.get("apps").is_some() {
        return Some("Not now");
    }
    if meta.get("browser_help").is_some() {
        return Some("I can't right now");
    }
    if let Some(t3) = meta.get("t3_runtime_request").and_then(Value::as_object) {
        return (t3.get("kind").and_then(Value::as_str) != Some("user_input")).then_some("Deny");
    }
    if meta.get("plan").is_some() {
        return Some("Redirect");
    }
    if meta.get("quest_cap").is_some() {
        return Some("Wrap up as is");
    }
    if meta.get("drafts").and_then(Value::as_array).is_some_and(|d| !d.is_empty()) {
        return Some("Skip all");
    }
    if meta.get("rule_offer").is_some() || meta.get("outcome_offer").is_some() {
        return Some("Not now");
    }
    None
}

pub fn is_decline_choice_for(text: &str, state: Option<&CardState>, meta: Option<&Value>) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if meta
        .and_then(|m| m.get("drafts"))
        .and_then(Value::as_array)
        .is_some_and(|d| !d.is_empty())
        && (is_drafts_all_skipped(trimmed)
            || trimmed.eq_ignore_ascii_case("skip all")
            || trimmed.eq_ignore_ascii_case("not now"))
    {
        return true;
    }
    let explicit = state
        .and_then(|s| s.decline_choice.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            meta.and_then(|m| m.pointer("/card_state/decline_choice"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    if let Some(slot) = explicit {
        return trimmed.eq_ignore_ascii_case(slot);
    }
    if meta
        .and_then(implicit_decline_slot)
        .is_some_and(|slot| trimmed.eq_ignore_ascii_case(slot))
    {
        return true;
    }
    is_canonical_decline_label(trimmed)
}

pub fn is_decline_choice(text: &str) -> bool {
    is_decline_choice_for(text, None, None)
}

fn clip_card_text(text: &str, max: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{}...", head.chars().take(max.saturating_sub(3)).collect::<String>().trim_end())
    } else {
        head
    }
}

fn infer_draft_service(to: Option<&str>, path: Option<&str>, pr: Option<&str>) -> String {
    if path.is_some() || pr.is_some() {
        return "github".into();
    }
    let lower = to.unwrap_or("").to_ascii_lowercase();
    if lower.contains('@') || lower.contains("email") || lower.contains("mail") {
        return "email".into();
    }
    if lower.starts_with('#') || lower.contains("slack") || lower.contains("channel") || lower.contains("dm") {
        return "slack".into();
    }
    if lower.contains("x ") || lower.contains("twitter") || lower.contains("linkedin") || lower.contains("post") {
        return "social".into();
    }
    "message".into()
}

pub type DraftStepSpec<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>, Option<&'a str>);

impl CardState {
    pub fn waiting(risk: CardRisk, steps: Vec<CardStep>, policy_note: Option<String>) -> Self {
        Self {
            status: CardStatus::Waiting,
            steps,
            approved_at: None,
            approved_choice: None,
            policy_note: policy_note.filter(|s| !s.trim().is_empty()),
            risk,
            decline_choice: None,
        }
    }

    pub fn with_decline_choice(mut self, choice: impl Into<String>) -> Self {
        let value = choice.into();
        let trimmed = value.trim();
        self.decline_choice = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }

    pub fn for_drafts(items: &[DraftStepSpec<'_>]) -> Self {
        let is_review = items.iter().any(|(_, _, path, _)| path.is_some());
        let steps = items
            .iter()
            .enumerate()
            .map(|(idx, (to, subject, path, pr))| {
                let label = if let Some(path) = path {
                    format!("Comment on {}", clip_card_text(path, 48))
                } else if let Some(to) = to {
                    format!("Send to {}", clip_card_text(to, 48))
                } else {
                    format!("Send draft {}", idx + 1)
                };
                let detail = subject
                    .or(*pr)
                    .map(|s| clip_card_text(s, 72))
                    .filter(|s| !s.is_empty());
                CardStep {
                    id: format!("draft-{}", idx + 1),
                    label,
                    service: Some(infer_draft_service(*to, *path, *pr)),
                    detail,
                    status: CardStepStatus::Pending,
                    error: None,
                }
            })
            .collect::<Vec<_>>();
        let policy_note = if is_review {
            Some(if items.len() == 1 {
                "Posts 1 GitHub review comment".into()
            } else {
                format!("Posts {} GitHub review comments", items.len())
            })
        } else if items.len() == 1 {
            Some("External send in your name".into())
        } else if items.len() > 1 {
            Some(format!("External send to {} recipients", items.len()))
        } else {
            None
        };
        Self::waiting(CardRisk::High, steps, policy_note).with_decline_choice("Skip all")
    }

    pub fn for_ask(choices: &[String], clarify_request: bool) -> Self {
        let risk = if choices.iter().any(|c| {
            let l = c.to_ascii_lowercase();
            l.contains("delete") || l.contains("force") || l.contains("always allow") || l.contains("publish")
        }) {
            CardRisk::High
        } else {
            CardRisk::Low
        };
        let policy_note = if clarify_request {
            Some("Task waits for your answer before starting".into())
        } else {
            None
        };
        let mut state = Self::waiting(risk, Vec::new(), policy_note);
        if let Some(decline) = choices.iter().find(|choice| is_canonical_decline_label(choice)) {
            state = state.with_decline_choice(decline.clone());
        }
        state
    }

    pub fn for_host_access(command: &str, similar: Option<&str>) -> Self {
        let mut steps = vec![CardStep {
            id: "host-command".into(),
            label: "Run command outside sandbox".into(),
            service: Some("terminal".into()),
            detail: Some(clip_card_text(command, 88)),
            status: CardStepStatus::Pending,
            error: None,
        }];
        if let Some(pattern) = similar.filter(|s| !s.trim().is_empty()) {
            steps.push(CardStep {
                id: "host-similar".into(),
                label: "Optional pattern grant".into(),
                service: Some("terminal".into()),
                detail: Some(clip_card_text(pattern, 88)),
                status: CardStepStatus::Pending,
                error: None,
            });
        }
        Self::waiting(
            CardRisk::High,
            steps,
            Some("Always allow runs outside the sandbox on your Mac".into()),
        )
        .with_decline_choice("Deny")
    }

    pub fn for_app_control(title: &str, reason: &str) -> Self {
        let detail = if reason.trim().is_empty() {
            Some(clip_card_text(title, 72))
        } else {
            Some(clip_card_text(reason, 88))
        };
        Self::waiting(
            CardRisk::High,
            vec![CardStep {
                id: "app-control".into(),
                label: "Allow Mac app control".into(),
                service: Some("mac".into()),
                detail,
                status: CardStepStatus::Pending,
                error: None,
            }],
            Some("Applies only to this task on your Mac".into()),
        )
        .with_decline_choice("Not now")
    }

    pub fn for_browser_help(site: &str, reason: &str) -> Self {
        Self::waiting(
            CardRisk::Low,
            vec![CardStep {
                id: "browser-help".into(),
                label: format!("Finish step on {}", clip_card_text(site, 48)),
                service: Some("browser".into()),
                detail: (!reason.trim().is_empty()).then(|| clip_card_text(reason, 88)),
                status: CardStepStatus::Pending,
                error: None,
            }],
            None,
        )
        .with_decline_choice("I can't right now")
    }

    pub fn for_t3_runtime(kind: &str, detail: Option<&str>) -> Self {
        let is_question = kind == "user_input";
        let label = if is_question {
            "Answer remote device prompt"
        } else {
            "Approve remote device action"
        };
        let state = Self::waiting(
            if is_question { CardRisk::Low } else { CardRisk::High },
            vec![CardStep {
                id: "t3-runtime".into(),
                label: label.into(),
                service: Some("device".into()),
                detail: detail.map(|s| clip_card_text(s, 88)).filter(|s| !s.is_empty()),
                status: CardStepStatus::Pending,
                error: None,
            }],
            (!is_question).then(|| "Runs on your paired remote device".into()),
        );
        if is_question {
            state
        } else {
            state.with_decline_choice("Deny")
        }
    }

    pub fn for_plan(title: &str) -> Self {
        Self::waiting(
            CardRisk::Low,
            vec![CardStep {
                id: "plan-approval".into(),
                label: "Approve plan and start task".into(),
                service: Some("task".into()),
                detail: Some(clip_card_text(title, 72)),
                status: CardStepStatus::Pending,
                error: None,
            }],
            None,
        )
        .with_decline_choice("Redirect")
    }

    pub fn for_quest_cap(title: &str, reason: &str) -> Self {
        Self::waiting(
            CardRisk::High,
            vec![CardStep {
                id: "quest-cap".into(),
                label: format!("Raise cap for {}", clip_card_text(title, 48)),
                service: Some("task".into()),
                detail: Some(clip_card_text(reason, 88)),
                status: CardStepStatus::Pending,
                error: None,
            }],
            Some(clip_card_text(reason, 88)),
        )
        .with_decline_choice("Wrap up as is")
    }

    pub fn for_rule_offer(body: &str, target: &str) -> Self {
        let broad = target == "org" || target == "all";
        Self::waiting(
            if broad { CardRisk::High } else { CardRisk::Low },
            vec![CardStep {
                id: "rule-offer".into(),
                label: "Save standing rule".into(),
                service: Some("rules".into()),
                detail: Some(clip_card_text(body, 88)),
                status: CardStepStatus::Pending,
                error: None,
            }],
            broad.then(|| if target == "org" { "Applies across your organization".into() } else { "Applies to all your agents".into() }),
        )
        .with_decline_choice("Not now")
    }

    pub fn for_outcome_offer(title: &str) -> Self {
        Self::waiting(
            CardRisk::Low,
            vec![CardStep {
                id: "outcome-offer".into(),
                label: clip_card_text(title, 72),
                service: Some("task".into()),
                detail: None,
                status: CardStepStatus::Pending,
                error: None,
            }],
            None,
        )
        .with_decline_choice("Not now")
    }

    pub fn apply_settlement(&mut self, choice: &str, dismissed: bool, failed_error: Option<&str>, now: DateTime<Utc>) {
        let clean_choice = clip_card_text(choice, 120);
        if !clean_choice.is_empty() {
            self.approved_choice = Some(clean_choice);
        }
        if let Some(err) = failed_error.map(str::trim).filter(|s| !s.is_empty()) {
            self.status = CardStatus::Failed;
            let err_text = clip_card_text(err, 220);
            if let Some(step) = self
                .steps
                .iter_mut()
                .find(|s| matches!(s.status, CardStepStatus::Running | CardStepStatus::Pending | CardStepStatus::Failed))
            {
                step.status = CardStepStatus::Failed;
                step.error = Some(err_text);
            } else {
                self.steps.push(CardStep {
                    id: "action".into(),
                    label: "Run action".into(),
                    service: None,
                    detail: None,
                    status: CardStepStatus::Failed,
                    error: Some(err_text),
                });
            }
            return;
        }
        self.approved_at = Some(now);
        self.status = if dismissed { CardStatus::Dismissed } else { CardStatus::Settled };
        for step in &mut self.steps {
            step.error = None;
            if !dismissed {
                step.status = CardStepStatus::Done;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageRefTarget {
    Exact(Uuid),
    Prefix(String),
}

pub fn parse_message_ref(raw: &str) -> Option<MessageRefTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("msg:")
        .or_else(|| trimmed.strip_prefix("MSG:"))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() {
        return None;
    }
    if let Ok(uuid) = Uuid::parse_str(stripped) {
        return Some(MessageRefTarget::Exact(uuid));
    }
    let lower = stripped.to_ascii_lowercase();
    let hex_count = lower.chars().filter(|c| c.is_ascii_hexdigit()).count();
    if hex_count >= 8 && lower.len() <= 36 && lower.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Some(MessageRefTarget::Prefix(lower));
    }
    None
}

pub const QUEST_CARD_HISTORY_CAP: usize = 12;

#[derive(Debug, Clone)]
pub struct QuestCardPatch<'a> {
    pub agent_id: Uuid,
    pub task_id: Uuid,
    pub main_session_id: Option<Uuid>,
    pub body: &'a str,
    pub meta: Value,
    pub record_history: bool,
}

fn quest_card_lock_key(agent_id: Uuid, task_id: Uuid) -> i64 {
    let a = agent_id.as_u128();
    let t = task_id.as_u128();
    let mixed = a.rotate_left(17) ^ t.rotate_right(13) ^ 0x517c_c1b7_2722_0a95u128;
    ((mixed >> 64) ^ mixed) as i64
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn quest_history_entry(at: DateTime<Utc>, body: &str, meta: &serde_json::Map<String, Value>) -> Value {
    let status = non_empty_str(meta.get("status")).unwrap_or("done");
    let summary = body.trim();
    let verdict = non_empty_str(meta.get("verdict"));
    let pr_url = non_empty_str(meta.get("pr_url"));
    let error = non_empty_str(meta.get("error")).or_else(|| non_empty_str(meta.get("reason")));
    json!({
        "at": at.to_rfc3339(),
        "status": status,
        "summary": (!summary.is_empty()).then_some(summary),
        "verdict": verdict,
        "pr_url": pr_url,
        "error": error,
    })
}

fn same_quest_history_entry(a: &Value, b: &Value) -> bool {
    const KEYS: [&str; 5] = ["status", "summary", "verdict", "pr_url", "error"];
    KEYS.iter().all(|k| a.get(*k) == b.get(*k))
}

pub(crate) struct ExistingQuestCard<'a> {
    pub meta: &'a Value,
    pub body: &'a str,
    pub at: DateTime<Utc>,
}

pub(crate) fn merge_quest_card_meta(
    existing: Option<ExistingQuestCard<'_>>,
    task_id: Uuid,
    patch_meta: Value,
    patch_body: &str,
    record_history: bool,
    now: DateTime<Utc>,
) -> (String, Value) {
    let mut next = patch_meta.as_object().cloned().unwrap_or_default();
    next.insert("kind".into(), json!("quest"));
    next.insert("task_id".into(), json!(task_id));

    let existing_body = existing.as_ref().map(|e| e.body);
    let existing_at = existing.as_ref().map(|e| e.at);
    let prev_obj = existing.as_ref().and_then(|e| e.meta.as_object());
    let next_status = non_empty_str(next.get("status")).unwrap_or("done").to_string();

    if let Some(prev) = prev_obj {
        for key in ["title", "session_id", "pr_url", "pace"] {
            if non_empty_str(next.get(key)).is_none() {
                if let Some(val) = prev.get(key).filter(|v| !v.is_null()) {
                    next.insert(key.into(), val.clone());
                }
            }
        }
        let has_outputs = next
            .get("outputs")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        if !has_outputs {
            if let Some(prev_outputs) = prev.get("outputs").and_then(Value::as_array).filter(|arr| !arr.is_empty()) {
                next.insert("outputs".into(), Value::Array(prev_outputs.clone()));
            }
        }
        if next_status != "started" && next.get("timing").is_none_or(Value::is_null) {
            if let Some(prev_timing) = prev.get("timing").filter(|v| !v.is_null()) {
                next.insert("timing".into(), prev_timing.clone());
            }
        }
        if next_status == "done" && non_empty_str(next.get("verdict")).is_none() {
            if let Some(prev_verdict) = prev.get("verdict").filter(|v| !v.is_null()) {
                next.insert("verdict".into(), prev_verdict.clone());
            }
        }
    }

    if next_status == "started" {
        for key in ["error", "cause", "reason", "merged", "watching", "verdict", "synthesized"] {
            if next.get(key).is_none_or(Value::is_null) {
                next.remove(key);
            }
        }
    } else if next_status == "done" && non_empty_str(next.get("error")).is_none() {
        for key in ["error", "cause", "reason"] {
            if next.get(key).is_none_or(Value::is_null) {
                next.remove(key);
            }
        }
    }

    let trimmed_patch = patch_body.trim();
    let final_body = if !trimmed_patch.is_empty() {
        trimmed_patch.to_string()
    } else if matches!(next_status.as_str(), "started" | "done") {
        existing_body.map(str::trim).unwrap_or("").to_string()
    } else {
        String::new()
    };

    let mut history: Vec<Value> = prev_obj
        .and_then(|prev| prev.get("history"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if record_history {
        if history.is_empty() {
            if let Some(prev) = prev_obj {
                let prev_status = non_empty_str(prev.get("status")).unwrap_or("");
                let prev_body = existing_body.map(str::trim).unwrap_or("");
                if !prev_status.is_empty() && prev_status != "started" && (!prev_body.is_empty() || non_empty_str(prev.get("error")).is_some()) {
                    history.push(quest_history_entry(existing_at.unwrap_or(now), prev_body, prev));
                }
            }
        }
        let entry = quest_history_entry(now, &final_body, &next);
        if history.last().is_none_or(|last| !same_quest_history_entry(last, &entry)) {
            history.push(entry);
        }
        if history.len() > QUEST_CARD_HISTORY_CAP {
            let drop_count = history.len() - QUEST_CARD_HISTORY_CAP;
            history.drain(..drop_count);
        }
    }

    if history.is_empty() {
        next.remove("history");
    } else {
        next.insert("history".into(), Value::Array(history));
    }

    (final_body, Value::Object(next))
}
impl WorldStore {
    pub async fn insert_message(&self, m: NewMessage<'_>) -> Result<AgentMessage> {
        self.insert_reply(m, None).await
    }

    pub async fn insert_reply(&self, m: NewMessage<'_>, reply_to: Option<Uuid>) -> Result<AgentMessage> {
        self.insert_reply_with(&self.pool, m, reply_to).await
    }

    pub async fn insert_reply_with<'e, E: sqlx::PgExecutor<'e>>(&self, executor: E, m: NewMessage<'_>, reply_to: Option<Uuid>) -> Result<AgentMessage> {
        Ok(sqlx::query_as::<_, AgentMessage>(
            "INSERT INTO agent_messages (agent_id, author_kind, author_user_id, author_agent_id, body, session_id, run_id, meta, reply_to)
             VALUES ($1, $2, $3, $4, $5, $6, $7, COALESCE($8, '{}'::jsonb), $9) RETURNING *",
        )
        .bind(m.agent_id)
        .bind(m.author_kind)
        .bind(m.author_user_id)
        .bind(m.author_agent_id)
        .bind(m.body)
        .bind(m.session_id)
        .bind(m.run_id)
        .bind(if m.meta.is_null() { None } else { Some(&m.meta) })
        .bind(reply_to)
        .fetch_one(executor)
        .await?)
    }

    pub async fn insert_upload(&self, mime: &str, name: &str, bytes: &[u8], user: Option<Uuid>) -> Result<Upload> {
        Ok(sqlx::query_as::<_, Upload>(
            "INSERT INTO world_uploads (mime, name, size, bytes, uploaded_by) VALUES ($1, $2, $3, $4, $5)
             RETURNING id, mime, name, size",
        )
        .bind(mime)
        .bind(name)
        .bind(bytes.len() as i32)
        .bind(bytes)
        .bind(user)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn get_upload(&self, id: Uuid, org: Option<Uuid>) -> Result<Option<(String, Vec<u8>)>> {
        Ok(sqlx::query_as::<_, (String, Vec<u8>)>("SELECT mime, bytes FROM world_uploads WHERE id = $1 AND ($2::uuid IS NULL OR org_id = $2)")
            .bind(id)
            .bind(org)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn upload_infos(&self, ids: &[Uuid]) -> Result<Vec<(Uuid, String, i32)>> {
        Ok(sqlx::query_as::<_, (Uuid, String, i32)>("SELECT id, mime, size FROM world_uploads WHERE id = ANY($1)").bind(ids).fetch_all(&self.pool).await?)
    }

    pub async fn upload_name(&self, id: Uuid) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, String>("SELECT name FROM world_uploads WHERE id = $1").bind(id).fetch_optional(&self.pool).await?)
    }

    pub async fn own_uploads(&self, ids: &[Uuid], user: Uuid, org: Option<Uuid>) -> Result<Vec<Upload>> {
        Ok(sqlx::query_as::<_, Upload>(
            "SELECT id, mime, name, size FROM world_uploads
             WHERE id = ANY($1) AND uploaded_by = $2 AND org_id IS NOT DISTINCT FROM $3",
        )
        .bind(ids)
        .bind(user)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn upload_for_viewer(&self, id: Uuid, viewer: &crate::access::Viewer) -> Result<Option<(String, Vec<u8>)>> {
        self.upload_query(id, viewer, "u.mime, u.bytes").await
    }

    pub async fn upload_info_for_viewer(&self, id: Uuid, viewer: &crate::access::Viewer) -> Result<Option<(String, i64)>> {
        self.upload_query(id, viewer, "u.mime, octet_length(u.bytes)::bigint").await
    }

    pub async fn upload_slice(&self, id: Uuid, start: i64, len: i64) -> Result<Vec<u8>> {
        Ok(sqlx::query_scalar::<_, Vec<u8>>("SELECT substring(bytes FROM $2::int FOR $3::int) FROM world_uploads WHERE id = $1")
            .bind(id)
            .bind(start + 1)
            .bind(len)
            .fetch_optional(&self.pool)
            .await?
            .unwrap_or_default())
    }

    async fn upload_query<T>(&self, id: Uuid, viewer: &crate::access::Viewer, columns: &str) -> Result<Option<T>>
    where
        T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
    {
        let Some(org) = viewer.org else {
            return Ok(None);
        };
        let admin = viewer.role == crate::access::Role::Admin;
        Ok(sqlx::query_as::<_, T>(&format!(
            "SELECT {columns} FROM world_uploads u
             WHERE u.id = $1 AND u.org_id = $2
               AND (
                 u.uploaded_by = $3
                 OR EXISTS (
                   SELECT 1 FROM agent_messages m JOIN agent_profiles a ON a.id = m.agent_id
                   WHERE m.meta ? 'attachments'
                     AND m.meta->'attachments' @> jsonb_build_array(jsonb_build_object('id', u.id::text))
                     AND a.org_id = $2
                     AND ($4 OR a.visibility = 'public' OR a.owner_user_id = $3)
                     AND COALESCE((m.meta->>'thread_user_id')::uuid, CASE WHEN m.author_kind = 'user' THEN m.author_user_id END, a.owner_user_id) = $3
                 )
                 OR EXISTS (
                   SELECT 1 FROM channel_messages m JOIN channels c ON c.id = m.channel_id
                   WHERE m.meta ? 'attachments'
                     AND m.meta->'attachments' @> jsonb_build_array(jsonb_build_object('id', u.id::text))
                     AND c.org_id = $2
                     AND (c.kind = 'channel' OR EXISTS (
                       SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = c.id AND cm.member_kind = 'user' AND cm.member_id = $3
                     ))
                 )
                 OR EXISTS (
                   SELECT 1 FROM world_reports r
                   WHERE r.org_id = $2
                     AND ($4 OR {reader})
                     AND strpos(r.body, '/api/world/uploads/' || u.id::text) > 0
                 )
                 OR EXISTS (
                   SELECT 1 FROM world_practice_attempts p JOIN world_reports r ON r.id = p.report_id
                   WHERE p.image_upload_id = u.id AND r.org_id = $2
                     AND ($4 OR {reader})
                 )
               )",
            reader = crate::reports::reader_sql("r", "$3"),
        ))
        .bind(id)
        .bind(org)
        .bind(viewer.user)
        .bind(admin)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn edit_user_message(&self, agent_id: Uuid, message_id: Uuid, user_id: Uuid, body: &str) -> Result<Option<(AgentMessage, String)>> {
        let mut tx = self.pool.begin().await?;
        let previous = sqlx::query_scalar::<_, String>(
            "SELECT body FROM agent_messages
             WHERE id = $1 AND agent_id = $2 AND author_kind = 'user' AND author_user_id = $3
             FOR UPDATE",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(previous) = previous else {
            return Ok(None);
        };
        let message = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages SET body = $2, edited_at = now() WHERE id = $1
             RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(message_id)
        .bind(body)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some((message, previous)))
    }

    pub async fn replace_pending_message(
        &self,
        agent_id: Uuid,
        message_id: Uuid,
        user_id: Uuid,
        body: &str,
        meta: &Value,
        payload: &Value,
    ) -> Result<Option<AgentMessage>> {
        let mut tx = self.pool.begin().await?;
        let replaced = sqlx::query(
            "UPDATE agent_inbox SET payload = ($3 - 'from_owner' - 'trusted')
               || jsonb_build_object('from_owner', COALESCE(payload->'from_owner', 'false'::jsonb), 'trusted', COALESCE(payload->'trusted', 'false'::jsonb))
             WHERE agent_id = $1 AND kind = 'message' AND status = 'pending' AND payload->>'message_id' = $2",
        )
        .bind(agent_id)
        .bind(message_id.to_string())
        .bind(payload)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if replaced == 0 {
            return Ok(None);
        }
        let message = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages SET body = $4, meta = meta || $5, edited_at = now()
             WHERE id = $1 AND agent_id = $2 AND author_kind = 'user' AND author_user_id = $3
             RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(user_id)
        .bind(body)
        .bind(meta)
        .fetch_optional(&mut *tx)
        .await?;
        if message.is_some() {
            tx.commit().await?;
        }
        Ok(message)
    }

    pub async fn withdraw_pending_message(&self, agent_id: Uuid, message_id: Uuid, user_id: Uuid) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let waiting = sqlx::query(
            "DELETE FROM agent_inbox WHERE agent_id = $1 AND kind = 'message' AND status = 'pending' AND payload->>'message_id' = $2",
        )
        .bind(agent_id)
        .bind(message_id.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if waiting == 0 {
            return Ok(false);
        }
        let removed = sqlx::query(
            "DELETE FROM agent_messages
             WHERE id = $1 AND agent_id = $2 AND author_kind = 'user' AND author_user_id = $3 AND meta->>'answers' IS NULL",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed == 0 {
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn rewind_to_message(&self, agent_id: Uuid, message_id: Uuid, user_id: Uuid) -> Result<Rewound> {
        let mut tx = self.pool.begin().await?;
        let claimed = sqlx::query_scalar::<_, Option<String>>(
            "SELECT inbox_claimed_by FROM agent_profiles WHERE id = $1 FOR UPDATE",
        )
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(claimed) = claimed else {
            return Ok(Rewound::NotFound);
        };
        if claimed.is_some() {
            return Ok(Rewound::Busy);
        }
        let Some(sent_at) = sqlx::query_scalar::<_, DateTime<Utc>>(
            "SELECT created_at FROM agent_messages
             WHERE id = $1 AND agent_id = $2 AND author_kind = 'user' AND author_user_id = $3",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(Rewound::NotFound);
        };
        let main = sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions WHERE agent_id = $1 AND role = 'main' AND status = 'active' FOR UPDATE",
        )
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(main) = &main {
            let busy = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM session_runs WHERE session_id = $1 AND status IN ('queued', 'running'))",
            )
            .bind(main.id)
            .fetch_one(&mut *tx)
            .await?;
            if busy {
                return Ok(Rewound::Busy);
            }
        }
        let item = sqlx::query_as::<_, (String, DateTime<Utc>)>(
            "SELECT status, created_at FROM agent_inbox
             WHERE agent_id = $1 AND kind = 'message' AND payload->>'message_id' = $2
             ORDER BY id LIMIT 1",
        )
        .bind(agent_id)
        .bind(message_id.to_string())
        .fetch_optional(&mut *tx)
        .await?;
        let mut rewind = None;
        if let (Some(main), Some((status, queued_at))) = (&main, &item) {
            if status != "pending" {
                let dropped = sqlx::query_as::<_, (DateTime<Utc>, String)>(
                    "SELECT created_at, prompt FROM session_runs
                     WHERE session_id = $1 AND kind = 'turn' AND created_at >= $2
                     ORDER BY created_at LIMIT 1",
                )
                .bind(main.id)
                .bind(queued_at)
                .fetch_optional(&mut *tx)
                .await?;
                let Some((dropped_at, dropped_prompt)) = dropped else {
                    return Ok(Rewound::Unsupported(
                        "That message was answered by an earlier mind of this agent, so it cannot be rewound".into(),
                    ));
                };
                let kept = sqlx::query_as::<_, (Option<String>,)>(
                    "SELECT checkpoint FROM session_runs
                     WHERE session_id = $1 AND kind = 'turn' AND status = 'completed' AND created_at < $2
                     ORDER BY created_at DESC LIMIT 1",
                )
                .bind(main.id)
                .bind(dropped_at)
                .fetch_optional(&mut *tx)
                .await?;
                let kept_anchor = kept
                    .as_ref()
                    .and_then(|(raw,)| raw.as_deref())
                    .filter(|raw| crate::runners::RunCheckpoint::parse(raw).is_none())
                    .map(str::to_string);
                rewind = Some(match (&kept, kept_anchor, main.backend.as_str()) {
                    (None, _, _) => json!({ "fresh": true }),
                    (Some(_), Some(at), "claude" | "cursor" | "opencode") => json!({ "from": main.cli_session_id, "at": at, "before": dropped_at }),
                    (Some(_), _, "codex" | "omp") => json!({
                        "from": main.cli_session_id,
                        "drop": dropped_prompt.chars().take(400).collect::<String>(),
                        "before": dropped_at,
                    }),
                    (Some(_), _, _) => json!({ "fresh": true, "memory": kept_memory(&mut tx, main.id, dropped_at).await? }),
                });
            }
        }
        let deleted = sqlx::query_scalar::<_, Uuid>(&format!(
            "DELETE FROM agent_messages m
             WHERE m.agent_id = $1 AND m.created_at >= $2
               AND COALESCE(m.meta->>'kind', '') <> 'quest'
               AND NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.id = m.session_id AND s.role = 'aside')
               AND {}
             RETURNING m.id",
            crate::guests::thread_filter("$1", "$3")
        ))
        .bind(agent_id)
        .bind(sent_at)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        let ids: Vec<String> = deleted.iter().map(Uuid::to_string).collect();
        sqlx::query(
            "DELETE FROM agent_inbox
             WHERE agent_id = $1 AND status = 'pending' AND payload->>'message_id' = ANY($2)",
        )
        .bind(agent_id)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
        if let (Some(main), Some(rewind)) = (&main, &rewind) {
            let fresh = rewind.get("fresh").is_some();
            sqlx::query(
                "UPDATE agent_sessions
                 SET rewind = $2 - 'memory',
                     summary = CASE WHEN $3 THEN COALESCE($2->>'memory', summary) ELSE summary END,
                     cli_session_id = CASE WHEN $3 THEN NULL ELSE cli_session_id END,
                     usage_baseline = CASE WHEN $3 THEN '{}'::jsonb ELSE usage_baseline END,
                     rules_hash = CASE WHEN $3 THEN NULL ELSE rules_hash END,
                     context_sent = CASE WHEN $3 THEN '{}'::jsonb ELSE context_sent END,
                     context_tokens = CASE WHEN $3 THEN 0 ELSE context_tokens END,
                     updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(main.id)
            .bind(rewind)
            .bind(fresh)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(Rewound::Done { deleted, rewound_session: rewind.is_some() })
    }

    pub async fn fall_back_to_replay(&self, session_id: Uuid) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let rewind = sqlx::query_scalar::<_, Option<Value>>(
            "SELECT rewind FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let Some(before) = rewind
            .as_ref()
            .filter(|r| r.get("fresh").is_none())
            .and_then(|r| r.get("before"))
            .and_then(|v| serde_json::from_value::<DateTime<Utc>>(v.clone()).ok())
        else {
            return Ok(false);
        };
        let memory = kept_memory(&mut tx, session_id, before).await?;
        sqlx::query(
            "UPDATE agent_sessions
             SET rewind = $2, summary = $3, cli_session_id = NULL, usage_baseline = '{}'::jsonb,
                 rules_hash = NULL, context_sent = '{}'::jsonb, context_tokens = 0, updated_at = NOW()
             WHERE id = $1",
        )
        .bind(session_id)
        .bind(json!({ "fresh": true }))
        .bind(memory)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn upsert_quest_card(&self, patch: QuestCardPatch<'_>) -> Result<AgentMessage> {
        let mut tx = self.pool.begin().await?;
        let msg = self.upsert_quest_card_in(&mut tx, patch).await?;
        tx.commit().await?;
        Ok(msg)
    }

    pub async fn upsert_quest_card_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        patch: QuestCardPatch<'_>,
    ) -> Result<AgentMessage> {
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(quest_card_lock_key(patch.agent_id, patch.task_id))
            .execute(&mut **tx)
            .await?;
        let existing = sqlx::query_as::<_, (Uuid, String, Value, DateTime<Utc>, Option<DateTime<Utc>>)>(
            "SELECT id, body, meta, created_at, edited_at FROM agent_messages
             WHERE agent_id = $1
               AND meta->>'kind' = 'quest'
               AND meta->>'task_id' = $2
               AND reply_to IS NULL
               AND NOT (meta ? 'room_only')
             ORDER BY created_at DESC, id DESC
             LIMIT 1
             FOR UPDATE",
        )
        .bind(patch.agent_id)
        .bind(patch.task_id.to_string())
        .fetch_optional(&mut **tx)
        .await?;

        let now = Utc::now();
        let status_tag = non_empty_str(patch.meta.get("status")).unwrap_or("done").to_string();
        if let Some((id, prev_body, prev_meta, prev_created, prev_edited)) = existing {
            let (body, meta) = merge_quest_card_meta(
                Some(ExistingQuestCard {
                    meta: &prev_meta,
                    body: &prev_body,
                    at: prev_edited.unwrap_or(prev_created),
                }),
                patch.task_id,
                patch.meta,
                patch.body,
                patch.record_history,
                now,
            );
            let msg = sqlx::query_as::<_, AgentMessage>(
                "UPDATE agent_messages
                 SET body = $2, meta = $3, edited_at = NOW()
                 WHERE id = $1
                 RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
            )
            .bind(id)
            .bind(&body)
            .bind(&meta)
            .fetch_one(&mut **tx)
            .await?;
            let event = NewEvent::new("message.edited")
                .agent(patch.agent_id)
                .task(Some(patch.task_id))
                .payload(json!({
                    "message_id": msg.id,
                    "author_kind": "system",
                    "quest": status_tag,
                    "task_id": patch.task_id,
                    "body": msg.body,
                    "meta": msg.meta,
                    "edited_at": msg.edited_at,
                    "quiet": true,
                }));
            emit_in(tx, &event, None).await?;
            Ok(msg)
        } else {
            let main_session_id = match patch.main_session_id {
                Some(id) => Some(id),
                None => {
                    sqlx::query_scalar::<_, Uuid>(
                        "SELECT id FROM agent_sessions WHERE agent_id = $1 AND role = 'main' AND status = 'active'",
                    )
                    .bind(patch.agent_id)
                    .fetch_optional(&mut **tx)
                    .await?
                }
            };
            let (body, meta) = merge_quest_card_meta(
                None,
                patch.task_id,
                patch.meta,
                patch.body,
                patch.record_history,
                now,
            );
            let msg = self
                .insert_reply_with(
                    &mut **tx,
                    NewMessage {
                        agent_id: patch.agent_id,
                        author_kind: "system",
                        author_user_id: None,
                        author_agent_id: Some(patch.agent_id),
                        body: &body,
                        session_id: main_session_id,
                        run_id: None,
                        meta,
                    },
                    None,
                )
                .await?;
            let event = NewEvent::new("message.created")
                .agent(patch.agent_id)
                .task(Some(patch.task_id))
                .payload(json!({
                    "message_id": msg.id,
                    "author_kind": "system",
                    "quest": status_tag,
                    "task_id": patch.task_id,
                    "quiet": true,
                }));
            emit_in(tx, &event, None).await?;
            Ok(msg)
        }
    }

    pub async fn post_quest_started(&self, agent_id: Uuid, task_id: Uuid, task_session_id: Uuid, title: &str, brief: Option<&str>) -> Result<()> {
        self.upsert_quest_card(QuestCardPatch {
            agent_id,
            task_id,
            main_session_id: None,
            body: brief.map(str::trim).unwrap_or(""),
            meta: json!({
                "kind": "quest",
                "title": title,
                "status": "started",
                "task_id": task_id,
                "session_id": task_session_id,
            }),
            record_history: false,
        })
        .await?;
        Ok(())
    }

    pub async fn update_card_state(
        &self,
        agent_id: Uuid,
        message_id: Uuid,
        card_state: &CardState,
        actor: Option<Uuid>,
    ) -> Result<Option<AgentMessage>> {
        let state_val = serde_json::to_value(card_state)?;
        let msg = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages
             SET meta = jsonb_set(COALESCE(meta, '{}'::jsonb), '{card_state}', $3::jsonb, true),
                 edited_at = NOW()
             WHERE id = $1 AND agent_id = $2
             RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(&state_val)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(updated) = &msg {
            let mut payload = json!({
                "message_id": updated.id,
                "author_kind": updated.author_kind,
                "body": updated.body,
                "meta": updated.meta,
                "edited_at": updated.edited_at,
                "quiet": true,
            });
            if let Some(thread) = updated.meta.get("thread_user_id").and_then(Value::as_str) {
                payload["thread"] = json!(thread);
            }
            self.emit(
                NewEvent::new("message.edited")
                    .agent(agent_id)
                    .actor(actor)
                    .payload(payload),
                None,
            )
            .await?;
        }
        Ok(msg)
    }

    pub async fn settle_card_state(
        &self,
        agent_id: Uuid,
        message_id: Uuid,
        choice: &str,
        actor: Option<Uuid>,
        dismissed: Option<bool>,
        failed_error: Option<&str>,
    ) -> Result<Option<AgentMessage>> {
        let existing_meta: Option<Value> = sqlx::query_scalar(
            "SELECT meta FROM agent_messages WHERE id = $1 AND agent_id = $2",
        )
        .bind(message_id)
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(existing_meta) = existing_meta else {
            return Ok(None);
        };
        let mut state: CardState = existing_meta
            .get("card_state")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_else(|| {
                let risk = if existing_meta.get("drafts").is_some()
                    || existing_meta.get("host_access").is_some()
                    || existing_meta.get("apps").is_some()
                    || existing_meta.get("quest_cap").is_some()
                {
                    CardRisk::High
                } else {
                    CardRisk::Low
                };
                CardState::waiting(risk, Vec::new(), None)
            });
        let is_dismissed = dismissed.unwrap_or_else(|| is_decline_choice_for(choice, Some(&state), Some(&existing_meta)));
        state.apply_settlement(choice, is_dismissed, failed_error, Utc::now());
        self.update_card_state(agent_id, message_id, &state, actor).await
    }

    pub async fn supersede_action_message(
        &self,
        agent_id: Uuid,
        target_ref: &str,
        thread_user_id: Option<Uuid>,
        new_body: &str,
        new_meta: Value,
    ) -> Result<Option<AgentMessage>> {
        let Some(target) = parse_message_ref(target_ref) else {
            return Ok(None);
        };
        let mut tx = self.pool.begin().await?;
        let thread_text = thread_user_id.map(|id| id.to_string());
        let candidate: Option<(Uuid, Value, bool)> = match target {
            MessageRefTarget::Exact(uuid) => sqlx::query_as(
                "SELECT id, meta, needs_input FROM agent_messages
                 WHERE id = $1
                   AND agent_id = $2
                   AND author_kind = 'agent'
                   AND meta->>'kind' = 'ask'
                   AND (meta->>'thread_user_id') IS NOT DISTINCT FROM $3
                   AND input_resolved_at IS NULL
                   AND COALESCE(meta->'card_state'->>'status', 'waiting') NOT IN ('settled', 'dismissed')
                   AND NOT EXISTS (
                       SELECT 1 FROM agent_messages a
                        WHERE a.agent_id = agent_messages.agent_id
                          AND a.meta->>'answers' = agent_messages.id::text
                   )
                 FOR UPDATE",
            )
            .bind(uuid)
            .bind(agent_id)
            .bind(&thread_text)
            .fetch_optional(&mut *tx)
            .await?,
            MessageRefTarget::Prefix(prefix) => {
                let rows: Vec<(Uuid, Value, bool)> = sqlx::query_as(
                    "SELECT id, meta, needs_input FROM agent_messages
                     WHERE agent_id = $1
                       AND id::text ILIKE $2
                       AND author_kind = 'agent'
                       AND meta->>'kind' = 'ask'
                       AND (meta->>'thread_user_id') IS NOT DISTINCT FROM $3
                       AND input_resolved_at IS NULL
                       AND COALESCE(meta->'card_state'->>'status', 'waiting') NOT IN ('settled', 'dismissed')
                       AND NOT EXISTS (
                           SELECT 1 FROM agent_messages a
                            WHERE a.agent_id = agent_messages.agent_id
                              AND a.meta->>'answers' = agent_messages.id::text
                       )
                     ORDER BY created_at DESC
                     LIMIT 2
                     FOR UPDATE",
                )
                .bind(agent_id)
                .bind(format!("{prefix}%"))
                .bind(&thread_text)
                .fetch_all(&mut *tx)
                .await?;
                if rows.len() == 1 {
                    rows.into_iter().next()
                } else {
                    None
                }
            }
        };
        let Some((target_id, prev_meta, needs_input)) = candidate else {
            return Ok(None);
        };
        let mut merged = new_meta.as_object().cloned().unwrap_or_default();
        merged.insert("kind".into(), json!("ask"));
        if let Some(prev_obj) = prev_meta.as_object() {
            for keep in ["thread_user_id", "task_id", "clarify_request", "clarify_source"] {
                match merged.get(keep) {
                    None => {
                        if let Some(val) = prev_obj.get(keep).filter(|v| !v.is_null()) {
                            merged.insert(keep.into(), val.clone());
                        }
                    }
                    Some(Value::Null) => {
                        merged.remove(keep);
                    }
                    Some(_) => {}
                }
            }
            let prev_rev = prev_obj.get("revision").and_then(Value::as_u64).unwrap_or(1);
            merged.insert("revision".into(), json!(prev_rev + 1));
        } else {
            merged.insert("revision".into(), json!(2));
        }
        let now = Utc::now();
        merged.insert("superseded_at".into(), json!(now.to_rfc3339()));
        let merged_val = Value::Object(merged);
        let next_label = needs_input.then(|| derive_input_label(new_body, &merged_val));
        let msg = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages
             SET body = $2,
                 meta = $3,
                 input_label = COALESCE($4, input_label),
                 edited_at = NOW()
             WHERE id = $1
             RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(target_id)
        .bind(new_body)
        .bind(&merged_val)
        .bind(&next_label)
        .fetch_one(&mut *tx)
        .await?;
        let mut payload = json!({
            "message_id": msg.id,
            "author_kind": "agent",
            "body": msg.body,
            "meta": msg.meta,
            "edited_at": msg.edited_at,
            "superseded": true,
            "quiet": true,
        });
        if let Some(thread) = msg.meta.get("thread_user_id").and_then(Value::as_str) {
            payload["thread"] = json!(thread);
        }
        let event = NewEvent::new("message.edited")
            .agent(agent_id)
            .payload(payload);
        emit_in(&mut tx, &event, None).await?;
        tx.commit().await?;
        Ok(Some(msg))
    }

    pub async fn clear_session_rewind(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET rewind = NULL WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_messages(&self, agent_id: Uuid, viewer: Uuid, limit: i64) -> Result<Vec<AgentMessage>> {
        self.list_messages_page(agent_id, viewer, limit, None, None).await
    }

    pub async fn list_messages_page(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        limit: i64,
        after: Option<DateTime<Utc>>,
        before: Option<DateTime<Utc>>,
    ) -> Result<Vec<AgentMessage>> {
        Ok(self.messages_page_with_owner(agent_id, viewer, limit, after, before).await?.0)
    }

    pub async fn messages_page_with_owner(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        limit: i64,
        after: Option<DateTime<Utc>>,
        before: Option<DateTime<Utc>>,
    ) -> Result<(Vec<AgentMessage>, Option<Uuid>)> {
        let order = if after.is_some() { "ASC" } else { "DESC" };
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT owner_user_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let window = format!(
            "AND ($3::timestamptz IS NULL OR m.created_at >= $3 OR m.edited_at >= $3)
             AND ($4::timestamptz IS NULL OR m.created_at < $4)
             AND m.reply_to IS NULL
             AND s.role IS DISTINCT FROM 'quick'
             AND m.kind IN ('chat', 'needs_you') AND NOT (m.meta ? 'room_only')
             AND {}",
            crate::guests::thread_filter_known(owner == Some(viewer), "$5")
        );
        let sql = format!(
            "SELECT * FROM (
               (SELECT m.*, s.role AS session_role FROM agent_messages m
                LEFT JOIN agent_sessions s ON s.id = m.session_id
                WHERE m.agent_id = $1 {window}
                ORDER BY m.created_at {order} LIMIT $2)
               UNION ALL
               (SELECT m.*, s.role AS session_role FROM agent_messages m
                LEFT JOIN agent_sessions s ON s.id = m.session_id
                WHERE m.author_kind = 'agent' AND m.author_agent_id = $1 AND m.agent_id <> $1 AND m.author_agent_id <> m.agent_id {window}
                ORDER BY m.created_at {order} LIMIT $2)
             ) page
             ORDER BY page.created_at {order} LIMIT $2"
        );
        let mut rows = sqlx::query_as::<_, AgentMessage>(&sql)
            .bind(agent_id)
            .bind(limit)
            .bind(after)
            .bind(before)
            .bind(viewer)
            .fetch_all(&self.pool)
            .await?;
        if after.is_none() {
            rows.reverse();
        }
        self.fill_reply_authors(&mut rows, viewer, owner == Some(viewer)).await?;
        Ok((rows, owner))
    }
    pub async fn messages_around_with_owner(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        around_id: Uuid,
        limit: i64,
    ) -> Result<Option<(MessageWindow, Option<Uuid>)>> {
        let limit = limit.clamp(1, 200);
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT owner_user_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let owns = owner == Some(viewer);
        let shell_filter = if owns {
            ""
        } else {
            "AND COALESCE(m.meta->>'kind', '') <> 'shell' AND NOT (m.meta ? 'shell_share') AND NOT (m.meta ? 'shell_command')"
        };
        let common = format!(
            "AND m.reply_to IS NULL
             AND s.role IS DISTINCT FROM 'quick'
             AND m.kind IN ('chat', 'needs_you') AND NOT (m.meta ? 'room_only')
             {shell_filter}
             AND {}",
            crate::guests::thread_filter_known(owns, "$3")
        );
        let target_sql = format!(
            "SELECT m.*, s.role AS session_role FROM agent_messages m
             LEFT JOIN agent_sessions s ON s.id = m.session_id
             WHERE m.id = $2
               AND (m.agent_id = $1 OR (m.author_kind = 'agent' AND m.author_agent_id = $1 AND m.agent_id <> $1 AND m.author_agent_id <> m.agent_id))
               {common}
             LIMIT 1"
        );
        let Some(target) = sqlx::query_as::<_, AgentMessage>(&target_sql)
            .bind(agent_id)
            .bind(around_id)
            .bind(viewer)
            .fetch_optional(&self.pool)
            .await?
        else {
            return Ok(None);
        };
        let remaining = (limit - 1).max(0) as usize;
        let fetch_cap = (remaining + 1) as i64;
        let side_sql = |cmp: &str, dir: &str| {
            format!(
                "SELECT * FROM (
                   (SELECT m.*, s.role AS session_role FROM agent_messages m
                    LEFT JOIN agent_sessions s ON s.id = m.session_id
                    WHERE m.agent_id = $1 AND (m.created_at, m.id) {cmp} ($4, $5) {common}
                    ORDER BY m.created_at {dir}, m.id {dir} LIMIT $2)
                   UNION ALL
                   (SELECT m.*, s.role AS session_role FROM agent_messages m
                    LEFT JOIN agent_sessions s ON s.id = m.session_id
                    WHERE m.author_kind = 'agent' AND m.author_agent_id = $1 AND m.agent_id <> $1 AND m.author_agent_id <> m.agent_id
                      AND (m.created_at, m.id) {cmp} ($4, $5) {common}
                    ORDER BY m.created_at {dir}, m.id {dir} LIMIT $2)
                 ) page
                 ORDER BY page.created_at {dir}, page.id {dir} LIMIT $2"
            )
        };
        let older_all = sqlx::query_as::<_, AgentMessage>(&side_sql("<", "DESC"))
            .bind(agent_id)
            .bind(fetch_cap)
            .bind(viewer)
            .bind(target.created_at)
            .bind(target.id)
            .fetch_all(&self.pool)
            .await?;
        let newer_all = sqlx::query_as::<_, AgentMessage>(&side_sql(">", "ASC"))
            .bind(agent_id)
            .bind(fetch_cap)
            .bind(viewer)
            .bind(target.created_at)
            .bind(target.id)
            .fetch_all(&self.pool)
            .await?;
        let before_want = remaining / 2;
        let after_want = remaining - before_want;
        let mut take_before = before_want.min(older_all.len());
        let mut take_after = after_want.min(newer_all.len());
        let mut leftover = remaining.saturating_sub(take_before + take_after);
        if leftover > 0 && older_all.len() > take_before {
            let add = leftover.min(older_all.len() - take_before);
            take_before += add;
            leftover -= add;
        }
        if leftover > 0 && newer_all.len() > take_after {
            let add = leftover.min(newer_all.len() - take_after);
            take_after += add;
        }
        let has_older = older_all.len() > take_before;
        let has_newer = newer_all.len() > take_after;
        let mut rows = Vec::with_capacity(take_before + 1 + take_after);
        rows.extend(older_all.into_iter().take(take_before).rev());
        let anchor_id = target.id;
        rows.push(target);
        rows.extend(newer_all.into_iter().take(take_after));
        self.fill_reply_authors(&mut rows, viewer, owns).await?;
        Ok(Some((MessageWindow { messages: rows, has_older, has_newer, anchor_id }, owner)))
    }

    async fn fill_reply_authors(&self, rows: &mut [AgentMessage], viewer: Uuid, viewer_owns_agent: bool) -> Result<()> {
        let roots: Vec<Uuid> = rows.iter().filter(|m| m.reply_count > 0).map(|m| m.id).collect();
        if roots.is_empty() {
            return Ok(());
        }
        let authors = sqlx::query_as::<_, (Uuid, String, Option<Uuid>, Option<Uuid>, Option<String>, Option<Value>, Option<String>)>(&format!(
            "SELECT m.reply_to, m.author_kind, m.author_user_id,
                    COALESCE(m.author_agent_id, CASE WHEN m.author_kind = 'agent' THEN m.agent_id END) AS author_agent_id,
                    COALESCE(a.name, u.name, split_part(u.email, '@', 1)) AS name,
                    a.look AS look, a.avatar_emoji AS emoji
             FROM agent_messages m
             LEFT JOIN agent_profiles a ON a.id = COALESCE(m.author_agent_id, CASE WHEN m.author_kind = 'agent' THEN m.agent_id END)
             LEFT JOIN users u ON u.id = m.author_user_id
             WHERE m.reply_to = ANY($1) AND {}
             GROUP BY 1, 2, 3, 4, 5, 6, 7
             ORDER BY MAX(m.created_at) DESC",
            crate::guests::thread_filter_known(viewer_owns_agent, "$2")
        ))
        .bind(&roots)
        .bind(viewer)
        .fetch_all(&self.pool)
        .await?;
        let mut by_root: HashMap<Uuid, Vec<Value>> = HashMap::new();
        for (root, kind, user_id, agent_id, name, look, emoji) in authors {
            let list = by_root.entry(root).or_default();
            if list.len() < 4 {
                list.push(json!({ "kind": kind, "user_id": user_id, "agent_id": agent_id, "name": name, "look": look, "emoji": emoji }));
            }
        }
        for row in rows.iter_mut() {
            if let Some(list) = by_root.remove(&row.id) {
                row.reply_authors = Some(Value::Array(list));
            }
        }
        Ok(())
    }

    pub async fn events_since_in(&self, org: Uuid, after_seq: i64, limit: i64) -> Result<Vec<WorldEvent>> {
        Ok(sqlx::query_as::<_, WorldEvent>(
            "SELECT * FROM world_events WHERE seq > $1 AND org_id = $3 ORDER BY seq LIMIT $2",
        )
        .bind(after_seq)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn replay_gap(&self, org: Uuid, after_seq: i64, cap: i64) -> Result<ReplayGap> {
        let (head, missed): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT COALESCE(MAX(seq), 0) FROM world_events WHERE org_id = $2),
                    (SELECT COUNT(*) FROM (SELECT 1 FROM world_events WHERE seq > $1 AND org_id = $2 LIMIT $3) gap)",
        )
        .bind(after_seq)
        .bind(org)
        .bind(cap + 1)
        .fetch_one(&self.pool)
        .await?;
        Ok(ReplayGap { head, missed })
    }

    pub async fn recent_events(&self, agent_id: Option<Uuid>, limit: i64) -> Result<Vec<WorldEvent>> {
        self.recent_events_in(None, agent_id, limit).await
    }

    pub async fn recent_events_in(&self, org: Option<Uuid>, agent_id: Option<Uuid>, limit: i64) -> Result<Vec<WorldEvent>> {
        let mut rows = sqlx::query_as::<_, WorldEvent>(
            "SELECT * FROM world_events WHERE ($1::uuid IS NULL OR agent_id = $1) AND ($3::uuid IS NULL OR org_id = $3) ORDER BY seq DESC LIMIT $2",
        )
        .bind(agent_id)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    pub async fn agent_feed(&self, org: Option<Uuid>, agent_id: Option<Uuid>, types: &[String], limit: i64) -> Result<Vec<WorldEvent>> {
        let patterns = event_type_patterns(types);
        let mut rows = sqlx::query_as::<_, WorldEvent>(
            "SELECT * FROM world_events
             WHERE (cardinality($1::text[]) = 0 OR type LIKE ANY($1))
               AND ($2::uuid IS NULL OR agent_id = $2)
               AND ($4::uuid IS NULL OR org_id = $4)
               AND (cardinality($1::text[]) > 0 OR COALESCE(payload->>'quiet', '') <> 'true')
             ORDER BY seq DESC LIMIT $3",
        )
        .bind(&patterns)
        .bind(agent_id)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    pub async fn mcp_agent_feed(
        &self,
        org: Uuid,
        caller: Uuid,
        owner: Option<Uuid>,
        owned: &[Uuid],
        types: &[String],
        limit: i64,
    ) -> Result<Vec<WorldEvent>> {
        let patterns = event_type_patterns(types);
        let org_visible: Vec<String> = crate::event_scope::ORG_VISIBLE
            .iter()
            .map(|kind| if kind.ends_with('.') { format!("{kind}%") } else { (*kind).to_string() })
            .collect();
        let loka_private: Vec<String> = crate::loka::PRIVATE_PREFIXES.iter().map(|kind| format!("{kind}%")).collect();
        let mut rows = sqlx::query_as::<_, WorldEvent>(
            "SELECT e.* FROM world_events e
             CROSS JOIN LATERAL (
               SELECT COALESCE(
                 e.related_task_id,
                 world_event_related_task_id(e.task_id, e.run_id, e.session_id, e.payload)
               ) AS task_id
             ) event_quest
             LEFT JOIN agent_tasks quest ON quest.id = event_quest.task_id
             WHERE (cardinality($1::text[]) = 0 OR e.type LIKE ANY($1))
               AND e.org_id = $2
               AND (e.agent_id IS NULL
                 OR e.agent_id = ANY($5)
                 OR (e.quest_scope IS NOT NULL AND e.type = 'task.changed'))
               AND (cardinality($1::text[]) > 0 OR COALESCE(e.payload->>'quiet', '') <> 'true')
               AND ((e.type IN ('task.changed', 'task.deleted')
                     AND (e.quest_scope IS NOT NULL
                       OR (e.agent_id IS NULL AND jsonb_typeof(e.payload->'audience') = 'array')))
                 OR (event_quest.task_id IS NULL AND e.type NOT LIKE 'task.%')
                 OR (quest.org_id = e.org_id
                   AND CASE WHEN $4::uuid IS NULL THEN quest.assigned_agent_id = $3
                     ELSE EXISTS (
                       SELECT 1 FROM agent_profiles quest_agent
                       WHERE quest_agent.id = quest.assigned_agent_id AND quest_agent.owner_user_id = $4)
                       OR (quest.assigned_agent_id IS NULL AND (quest.user_id = $4 OR quest.assignee_user_id = $4))
                   END))
               AND NOT EXISTS (
                 SELECT 1 FROM channels c
                 WHERE c.id = world_safe_uuid(e.payload->>'channel_id') AND c.kind <> 'channel'
                   AND NOT EXISTS (
                     SELECT 1 FROM channel_members m
                     WHERE m.channel_id = c.id
                       AND ((m.member_kind = 'user' AND m.member_id = $4)
                         OR (m.member_kind = 'agent' AND m.member_id = $3))))
               AND CASE WHEN $4::uuid IS NULL THEN
                 e.type NOT LIKE 'slack.%'
                 AND NOT (e.type IN ('task.changed', 'task.deleted')
                          AND (e.quest_scope IS NOT NULL OR e.agent_id IS NULL)
                          AND NOT (e.type = 'task.deleted' AND e.quest_scope IS NOT NULL AND e.agent_id = $3))
                 AND (e.type LIKE ANY($6) OR e.agent_id = $3)
               ELSE
                 NOT (((e.type LIKE 'slack.%' OR e.type LIKE 'todo.%' OR e.type LIKE 'github.%')
                       AND e.payload->>'owner_user_id' IS DISTINCT FROM $4::text)
                   OR (e.type LIKE 'timer.%' AND COALESCE(jsonb_typeof(e.payload->'owner_user_id') = 'string', false)
                       AND e.payload->>'owner_user_id' IS DISTINCT FROM $4::text))
                 AND NOT (
                   e.payload->>'owner_user_id' IS DISTINCT FROM $4::text
                   AND NOT (e.type LIKE 'team.%' AND COALESCE(e.payload->'audience' ? $4::text, false))
                   AND ((e.type LIKE ANY($7)
                         AND NOT (e.type LIKE ANY(ARRAY['region.%', 'report.%', 'presence.%'])
                                  AND COALESCE(e.payload->>'visibility' = 'public', false)))
                     OR (e.type LIKE 'item.%' AND COALESCE(e.payload->'private' = 'true'::jsonb, false))))
                 AND CASE
                   WHEN e.agent_id IS NOT NULL AND world_safe_uuid(e.payload->>'thread_user_id') IS NOT NULL
                     THEN world_safe_uuid(e.payload->>'thread_user_id') = $4
                   WHEN e.agent_id IS NOT NULL AND (e.type LIKE 'message.%' OR e.type LIKE 'messages.%')
                     THEN CASE WHEN e.actor_user_id IS NOT NULL THEN e.actor_user_id = $4 ELSE e.agent_id = ANY($5) END
                   WHEN e.quest_scope IS NOT NULL AND e.type IN ('task.changed', 'task.deleted')
                     THEN CASE WHEN e.type = 'task.deleted'
                       THEN world_quest_event_detail_allows_in(e.quest_scope, $4, e.org_id)
                       ELSE world_quest_event_scope_allows_in(e.quest_scope, $4, e.org_id)
                     END
                   WHEN e.agent_id IS NULL AND e.type IN ('task.changed', 'task.deleted')
                     THEN COALESCE(e.payload->'audience' ? $4::text, false)
                   WHEN e.type LIKE ANY($6) THEN true
                   ELSE e.actor_user_id = $4
                     OR e.payload->>'owner_user_id' = $4::text
                     OR COALESCE(e.payload->'audience' ? $4::text, false)
                     OR e.agent_id = ANY($5)
                 END
               END
             ORDER BY e.seq DESC LIMIT $8",
        )
        .bind(&patterns)
        .bind(org)
        .bind(caller)
        .bind(owner)
        .bind(owned)
        .bind(&org_visible)
        .bind(&loka_private)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.reverse();
        if let Some(viewer) = owner {
            rows = rows
                .into_iter()
                .map(|event| crate::event_scope::card_invalidation_for_viewer(event, viewer, false, false))
                .collect();
        }
        Ok(rows)
    }

    pub async fn mark_message_needs_input(
        &self,
        agent_id: Uuid,
        message_id: Option<Uuid>,
        label: &str,
        tag: Option<&str>,
    ) -> Result<Option<AgentMessage>> {
        let clean_label = clean_input_label(label);
        let clean_tag = tag.and_then(clean_input_tag_slug);
        let mut tx = self.pool.begin().await?;
        let target_id = match message_id {
            Some(id) => sqlx::query_scalar::<_, Uuid>(
                "SELECT m.id FROM agent_messages m
                 LEFT JOIN agent_sessions s ON s.id = m.session_id
                 WHERE m.id = $1 AND m.agent_id = $2
                   AND m.author_kind <> 'user'
                   AND m.reply_to IS NULL
                   AND s.role IS DISTINCT FROM 'quick'
                   AND NOT (COALESCE(m.meta, '{}'::jsonb) ? 'room_only')
                FOR UPDATE OF m",
            )
            .bind(id)
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?,
            None => sqlx::query_scalar::<_, Uuid>(
                "SELECT m.id FROM agent_messages m
                 LEFT JOIN agent_sessions s ON s.id = m.session_id
                 WHERE m.agent_id = $1
                   AND m.author_kind = 'agent'
                   AND m.author_agent_id = $1
                   AND m.reply_to IS NULL
                   AND s.role IS DISTINCT FROM 'quick'
                   AND NOT (COALESCE(m.meta, '{}'::jsonb) ? 'room_only')
                   AND COALESCE(m.meta->>'kind', '') NOT IN ('quest', 'shell', 'reset')
                 ORDER BY m.created_at DESC LIMIT 1
                FOR UPDATE OF m",
            )
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?,
        };
        let Some(target_id) = target_id else {
            return Ok(None);
        };
        let message = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages
                SET needs_input = TRUE,
                    input_label = COALESCE($2, NULLIF(btrim(input_label), ''), world_derive_input_label(body, meta)),
                    input_tag = COALESCE($3, NULLIF(btrim(input_tag), ''), world_derive_input_tag(meta, kind)),
                    input_resolved_at = NULL,
                    input_resolution = NULL
              WHERE id = $1
              RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(target_id)
        .bind(clean_label.as_deref())
        .bind(clean_tag.as_deref())
        .fetch_one(&mut *tx)
        .await?;
        let effective_label = message
            .input_label
            .clone()
            .unwrap_or_else(|| derive_input_label(&message.body, &message.meta));
        let agent_name: Option<String> = sqlx::query_scalar("SELECT name FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?;
        let has_open_bell: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM world_notifications WHERE kind = 'ask' AND ref = $1 AND cleared_at IS NULL)",
        )
        .bind(message.id.to_string())
        .fetch_one(&mut *tx)
        .await?;
        let event = NewEvent::new("message.input_updated")
            .agent(agent_id)
            .payload(input_event_payload(&message));
        emit_in(&mut tx, &event, None).await?;
        if !has_open_bell {
            let mut attn = json!({
                "text": effective_label,
                "input_label": effective_label,
                "input_tag": message.input_tag,
                "agent": agent_name.unwrap_or_else(|| "Agent".into()),
                "message_id": message.id,
                "needs_input": true,
            });
            if let Some(thread) = message.meta.get("thread_user_id").and_then(Value::as_str) {
                attn["thread_user_id"] = json!(thread);
            }
            let attn_event = NewEvent::new("attention.requested").agent(agent_id).payload(attn);
            emit_in(&mut tx, &attn_event, None).await?;
        }
        tx.commit().await?;
        Ok(Some(message))
    }

    pub async fn resolve_message_input(
        &self,
        message_id: Uuid,
        agent_id: Option<Uuid>,
        resolution: &str,
        actor: Option<Uuid>,
    ) -> Result<Option<AgentMessage>> {
        let mut tx = self.pool.begin().await?;
        let row: Option<(Uuid, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
            "SELECT m.agent_id, a.owner_user_id, a.org_id
               FROM agent_messages m
               JOIN agent_profiles a ON a.id = m.agent_id
              WHERE m.id = $1 AND ($2::uuid IS NULL OR m.agent_id = $2)",
        )
        .bind(message_id)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((resolved_agent_id, owner_user_id, org_id)) = row else {
            return Ok(None);
        };
        let (resolved, cleared_ids) = resolve_inputs_with_siblings_in(
            &mut tx,
            resolved_agent_id,
            &[message_id],
            resolution,
            actor,
            None,
        )
        .await?;
        let primary = resolved.into_iter().find(|m| m.id == message_id);
        let Some(message) = primary else {
            return Ok(None);
        };
        clear_clarification_waiting_in(&mut tx, &[resolved_agent_id]).await?;
        if let Some(sync_user) = actor.or(owner_user_id) {
            emit_notifications_sync_in(
                &mut tx,
                sync_user,
                org_id,
                "agent",
                Some(resolved_agent_id),
                None,
                &cleared_ids,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(Some(message))
    }

    pub async fn dismiss_all_agent_inputs(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        tag: Option<&str>,
    ) -> Result<DismissAllInputResult> {
        let clean_tag = match tag {
            Some(raw) if !raw.trim().is_empty() => match clean_input_tag_slug(raw) {
                Some(slug) => Some(slug),
                None => return Ok(DismissAllInputResult { dismissed: 0, message_ids: Vec::new(), tag: None }),
            },
            _ => None,
        };
        let owner_org: Option<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT owner_user_id, org_id FROM agent_profiles WHERE id = $1")
                .bind(agent_id)
                .fetch_optional(&self.pool)
                .await?;
        let (owner, org_id) = owner_org.unwrap_or((None, None));
        let owns = owner == Some(viewer);
        let shell_filter = if owns {
            ""
        } else {
            "AND COALESCE(m.meta->>'kind', '') <> 'shell' AND NOT (m.meta ? 'shell_share') AND NOT (m.meta ? 'shell_command')"
        };
        let mut tx = self.pool.begin().await?;
        let sql = format!(
            "UPDATE agent_messages m
                SET input_resolved_at = NOW(),
                    input_resolution = $3
              WHERE m.agent_id = $1
                AND m.needs_input
                AND m.input_resolved_at IS NULL
                AND m.reply_to IS NULL
                AND m.kind IN ('chat', 'needs_you')
                AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
                AND NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.id = m.session_id AND s.role = 'quick')
                AND ($4::text IS NULL OR COALESCE(NULLIF(btrim(m.input_tag), ''), world_derive_input_tag(m.meta, m.kind)) = $4)
                {shell_filter}
                AND {}
              RETURNING m.id, m.input_resolved_at",
            crate::guests::thread_filter_known(owns, "$2")
        );
        let resolved = sqlx::query_as::<_, (Uuid, Option<DateTime<Utc>>)>(&sql)
            .bind(agent_id)
            .bind(viewer)
            .bind(INPUT_RESOLUTION_DISMISSED)
            .bind(clean_tag.as_deref())
            .fetch_all(&mut *tx)
            .await?;
        let ids: Vec<Uuid> = resolved.iter().map(|(id, _)| *id).collect();
        if !ids.is_empty() {
            let id_strings: Vec<String> = ids.iter().map(Uuid::to_string).collect();
            let cleared_ids: Vec<i64> = sqlx::query_scalar(
                "UPDATE world_notifications SET cleared_at = NOW()
                  WHERE kind = 'ask' AND cleared_at IS NULL
                    AND (ref = ANY($1) OR message_id = ANY($2))
                  RETURNING id",
            )
            .bind(&id_strings)
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?;
            let resolved_at = resolved.first().and_then(|(_, at)| *at).unwrap_or_else(Utc::now);
            let mut payload = json!({
                "owner_user_id": viewer,
                "agent_id": agent_id,
                "tag": clean_tag,
                "message_ids": ids,
                "resolution": INPUT_RESOLUTION_DISMISSED,
                "resolved_at": resolved_at,
                "quiet": true,
            });
            if !owns {
                payload["thread_user_id"] = json!(viewer);
            }
            let event = NewEvent::new("messages.input_cleared")
                .agent(agent_id)
                .actor(Some(viewer))
                .payload(payload);
            emit_in(&mut tx, &event, None).await?;
            clear_clarification_waiting_in(&mut tx, &[agent_id]).await?;
            emit_notifications_sync_in(
                &mut tx,
                viewer,
                org_id,
                "agent",
                Some(agent_id),
                None,
                &cleared_ids,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(DismissAllInputResult { dismissed: ids.len(), message_ids: ids, tag: clean_tag })
    }

    pub async fn reopen_message_input(&self, message_id: Uuid, actor: Option<Uuid>) -> Result<Option<AgentMessage>> {
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages
                SET input_resolved_at = NULL,
                    input_resolution = NULL
              WHERE id = $1
                AND needs_input
                AND input_resolved_at IS NOT NULL
              RETURNING *, (SELECT role FROM agent_sessions s WHERE s.id = agent_messages.session_id) AS session_role",
        )
        .bind(message_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(message) = updated else {
            return Ok(None);
        };
        sqlx::query(
            "UPDATE world_notifications SET cleared_at = NULL
              WHERE id = (
                SELECT id FROM world_notifications
                 WHERE kind = 'ask' AND (ref = $1 OR message_id = $2)
                 ORDER BY id DESC LIMIT 1
              )",
        )
        .bind(message.id.to_string())
        .bind(message.id)
        .execute(&mut *tx)
        .await?;
        let event = NewEvent::new("message.input_updated")
            .agent(message.agent_id)
            .actor(actor)
            .payload(input_event_payload(&message));
        emit_in(&mut tx, &event, None).await?;
        let owner_org: Option<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT owner_user_id, org_id FROM agent_profiles WHERE id = $1")
                .bind(message.agent_id)
                .fetch_optional(&mut *tx)
                .await?;
        let (owner, org_id) = owner_org.unwrap_or((None, None));
        if let Some(sync_user) = actor.or(owner) {
            emit_notifications_sync_in(
                &mut tx,
                sync_user,
                org_id,
                "agent",
                Some(message.agent_id),
                None,
                &[],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(Some(message))
    }

    pub async fn resolve_agent_message_refs(&self, agent_id: Uuid, refs: &[String]) -> Result<Vec<Uuid>> {
        let mut conn = self.pool.acquire().await?;
        resolve_agent_message_refs_with(&mut conn, agent_id, refs).await
    }

    pub async fn auto_resolve_referenced_inputs(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        target_ids: &[Uuid],
        resolution: &str,
    ) -> Result<Vec<AgentMessage>> {
        if target_ids.is_empty() {
            return Ok(Vec::new());
        }
        let owner_org: Option<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT owner_user_id, org_id FROM agent_profiles WHERE id = $1")
                .bind(agent_id)
                .fetch_optional(&self.pool)
                .await?;
        let (owner, org_id) = owner_org.unwrap_or((None, None));
        let mut tx = self.pool.begin().await?;
        let (resolved, cleared_ids) = resolve_inputs_with_siblings_in(
            &mut tx,
            agent_id,
            target_ids,
            resolution,
            Some(viewer),
            Some((viewer, owner == Some(viewer))),
        )
        .await?;
        if !resolved.is_empty() || !cleared_ids.is_empty() {
            clear_clarification_waiting_in(&mut tx, &[agent_id]).await?;
            emit_notifications_sync_in(
                &mut tx,
                viewer,
                org_id,
                "agent",
                Some(agent_id),
                None,
                &cleared_ids,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(resolved)
    }

    pub async fn settle_answered_message_input(&self, agent_id: Uuid, card_id: Uuid, actor: Option<Uuid>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        emit_answered_card_settlement_in(&mut tx, agent_id, card_id, actor).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn settle_reply_attention(&self, req: ReplyAttention<'_>) -> Result<ReplySettlement> {
        let mut tx = self.pool.begin().await?;
        let (effective_seq, org_id, mut cleared_ids) = mark_conversation_read_in(
            &mut tx,
            req.viewer,
            None,
            ConversationScope::Agent,
            req.agent_id,
            req.up_to_seq,
        )
        .await?;
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT owner_user_id FROM agent_profiles WHERE id = $1")
            .bind(req.agent_id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
        let owns = owner == Some(req.viewer);
        let viewer_scope = Some((req.viewer, owns));
        let mut resolved_ids: Vec<Uuid> = Vec::new();
        let mut had_explicit_target = false;

        if let Some(card_id) = req.answers {
            had_explicit_target = true;
            let (resolved, extra_cleared) = emit_answered_card_input_events_in(
                &mut tx,
                req.agent_id,
                card_id,
                Some(req.viewer),
                viewer_scope,
            )
            .await?;
            resolved_ids.extend(resolved);
            cleared_ids.extend(extra_cleared);
        }

        if let Some(root) = req.reply_to {
            had_explicit_target = true;
            let (resolved, extra_cleared) = resolve_inputs_with_siblings_in(
                &mut tx,
                req.agent_id,
                &[root],
                INPUT_RESOLUTION_REPLIED,
                Some(req.viewer),
                viewer_scope,
            )
            .await?;
            resolved_ids.extend(resolved.into_iter().map(|m| m.id));
            cleared_ids.extend(extra_cleared);
        }

        if !req.quoted_msg_refs.is_empty() {
            let ids = resolve_agent_message_refs_with(&mut tx, req.agent_id, &req.quoted_msg_refs).await?;
            if !ids.is_empty() {
                had_explicit_target = true;
                let (resolved, extra_cleared) = resolve_inputs_with_siblings_in(
                    &mut tx,
                    req.agent_id,
                    &ids,
                    INPUT_RESOLUTION_QUOTED_REPLY,
                    Some(req.viewer),
                    viewer_scope,
                )
                .await?;
                resolved_ids.extend(resolved.into_iter().map(|m| m.id));
                cleared_ids.extend(extra_cleared);
            }
        }

        let mut report_refs = extract_entity_refs(req.text, "report");
        let mut quest_refs = extract_entity_refs(req.text, "quest");
        let mut from_quote = false;
        if let Some(src) = req.quoted_source {
            for r in extract_entity_refs(src, "report") {
                if !report_refs.contains(&r) {
                    report_refs.push(r);
                }
                from_quote = true;
            }
            for q in extract_entity_refs(src, "quest") {
                if !quest_refs.contains(&q) {
                    quest_refs.push(q);
                }
                from_quote = true;
            }
        }
        if (!report_refs.is_empty() || !quest_refs.is_empty())
            && (is_explicit_card_or_approval_reply(req.text) || from_quote)
        {
            let candidates = open_anchors_for_settlement_in(&mut tx, req.agent_id, req.viewer, owns).await?;
            let matched: Vec<Uuid> = candidates
                .iter()
                .filter(|c| {
                    report_refs.iter().any(|r| anchor_matches_ref(&c.body, &c.meta, "report", r))
                        || quest_refs.iter().any(|q| anchor_matches_ref(&c.body, &c.meta, "quest", q))
                })
                .map(|c| c.id)
                .collect();
            if !matched.is_empty() {
                had_explicit_target = true;
                let resolution = if from_quote {
                    INPUT_RESOLUTION_QUOTED_REPLY
                } else {
                    INPUT_RESOLUTION_REPLIED
                };
                let (resolved, extra_cleared) = resolve_inputs_with_siblings_in(
                    &mut tx,
                    req.agent_id,
                    &matched,
                    resolution,
                    Some(req.viewer),
                    viewer_scope,
                )
                .await?;
                resolved_ids.extend(resolved.into_iter().map(|m| m.id));
                cleared_ids.extend(extra_cleared);
            }
        }

        let mut remaining_open = open_anchors_for_settlement_in(&mut tx, req.agent_id, req.viewer, owns).await?;
        if !had_explicit_target && !req.text.trim().is_empty() && !remaining_open.is_empty() {
            let auto_targets: Vec<Uuid> = if remaining_open.len() == 1 {
                vec![remaining_open[0].id]
            } else {
                let cutoff = Utc::now() - chrono::Duration::hours(24);
                remaining_open
                    .iter()
                    .find(|c| {
                        c.created_at >= cutoff
                            && matches!(c.effective_tag.as_deref(), None | Some("ask") | Some("reply"))
                    })
                    .map(|c| vec![c.id])
                    .unwrap_or_default()
            };
            if !auto_targets.is_empty() {
                let (resolved, extra_cleared) = resolve_inputs_with_siblings_in(
                    &mut tx,
                    req.agent_id,
                    &auto_targets,
                    INPUT_RESOLUTION_REPLIED,
                    Some(req.viewer),
                    viewer_scope,
                )
                .await?;
                let newly_resolved: HashSet<Uuid> = resolved.iter().map(|m| m.id).collect();
                resolved_ids.extend(resolved.into_iter().map(|m| m.id));
                cleared_ids.extend(extra_cleared);
                remaining_open.retain(|c| !newly_resolved.contains(&c.id));
            }
        }

        clear_clarification_waiting_in(&mut tx, &[req.agent_id]).await?;
        resolved_ids.sort_unstable();
        resolved_ids.dedup();
        cleared_ids.sort_unstable();
        cleared_ids.dedup();
        emit_notifications_sync_in(
            &mut tx,
            req.viewer,
            org_id,
            "agent",
            Some(req.agent_id),
            Some(effective_seq),
            &cleared_ids,
        )
        .await?;
        tx.commit().await?;
        Ok(ReplySettlement {
            resolved_ids,
            cleared_notification_ids: cleared_ids,
            remaining_open_anchors: remaining_open.len(),
        })
    }

    pub async fn has_open_input_anchors(&self, agent_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                 SELECT 1 FROM agent_messages
                  WHERE agent_id = $1 AND needs_input AND input_resolved_at IS NULL
             )",
        )
        .bind(agent_id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn recent_conversation_context(
        &self,
        agent_id: Uuid,
        viewer: Uuid,
        limit: i64,
    ) -> Result<Vec<(String, String)>> {
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT owner_user_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let owns = owner == Some(viewer);
        let sql = format!(
            "SELECT m.author_kind, left(m.body, 280)
               FROM agent_messages m
               LEFT JOIN agent_sessions s ON s.id = m.session_id
              WHERE m.agent_id = $1
                AND m.reply_to IS NULL
                AND s.role IS DISTINCT FROM 'quick'
                AND m.kind IN ('chat', 'needs_you')
                AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
                AND {}
              ORDER BY m.created_at DESC
              LIMIT $2",
            crate::guests::thread_filter_known(owns, "$3")
        );
        let mut rows: Vec<(String, String)> = sqlx::query_as(&sql)
            .bind(agent_id)
            .bind(limit)
            .bind(viewer)
            .fetch_all(&self.pool)
            .await?;
        rows.reverse();
        Ok(rows)
    }

    pub async fn list_open_input_anchors(&self, agent_id: Uuid, viewer: Uuid, limit: i64) -> Result<Vec<ChatInputAnchor>> {
        let owner: Option<Uuid> = sqlx::query_scalar("SELECT owner_user_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let owns = owner == Some(viewer);
        let shell_filter = if owns {
            ""
        } else {
            "AND COALESCE(m.meta->>'kind', '') <> 'shell' AND NOT (m.meta ? 'shell_share') AND NOT (m.meta ? 'shell_command')"
        };
        let sql = format!(
            "SELECT m.id, m.agent_id, a.name AS agent_name, m.author_kind,
                    COALESCE(NULLIF(btrim(m.input_label), ''), world_derive_input_label(m.body, m.meta)) AS input_label,
                    COALESCE(NULLIF(btrim(m.input_tag), ''), world_derive_input_tag(m.meta, m.kind)) AS input_tag,
                    left(m.body, 320) AS excerpt,
                    m.created_at, m.kind,
                    COALESCE(jsonb_typeof(m.meta->'choices') = 'array' AND jsonb_array_length(m.meta->'choices') > 0, FALSE) AS has_choices,
                    COALESCE(jsonb_typeof(m.meta->'drafts') = 'array' AND jsonb_array_length(m.meta->'drafts') > 0, FALSE) AS has_drafts,
                    world_safe_uuid(m.meta->>'task_id') AS task_id
               FROM agent_messages m
               JOIN agent_profiles a ON a.id = m.agent_id
               LEFT JOIN agent_sessions s ON s.id = m.session_id
              WHERE m.agent_id = $1
                AND m.needs_input
                AND m.input_resolved_at IS NULL
                AND m.reply_to IS NULL
                AND s.role IS DISTINCT FROM 'quick'
                AND m.kind IN ('chat', 'needs_you')
                AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
                {shell_filter}
                AND {}
              ORDER BY m.created_at ASC
              LIMIT $2",
            crate::guests::thread_filter_known(owns, "$3")
        );
        Ok(sqlx::query_as::<_, ChatInputAnchor>(&sql)
            .bind(agent_id)
            .bind(limit)
            .bind(viewer)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn list_viewer_open_input_anchors(&self, viewer: &crate::access::Viewer, limit: i64) -> Result<Vec<ChatInputAnchor>> {
        let Some(org) = viewer.org else {
            return Ok(Vec::new());
        };
        if viewer.role < crate::access::Role::Write {
            return Ok(Vec::new());
        }
        let admin = viewer.role == crate::access::Role::Admin;
        let sql = format!(
            "SELECT m.id, m.agent_id, a.name AS agent_name, m.author_kind,
                    COALESCE(NULLIF(btrim(m.input_label), ''), world_derive_input_label(m.body, m.meta)) AS input_label,
                    COALESCE(NULLIF(btrim(m.input_tag), ''), world_derive_input_tag(m.meta, m.kind)) AS input_tag,
                    left(m.body, 320) AS excerpt,
                    m.created_at, m.kind,
                    COALESCE(jsonb_typeof(m.meta->'choices') = 'array' AND jsonb_array_length(m.meta->'choices') > 0, FALSE) AS has_choices,
                    COALESCE(jsonb_typeof(m.meta->'drafts') = 'array' AND jsonb_array_length(m.meta->'drafts') > 0, FALSE) AS has_drafts,
                    world_safe_uuid(m.meta->>'task_id') AS task_id
               FROM agent_messages m
               JOIN agent_profiles a ON a.id = m.agent_id
               LEFT JOIN agent_sessions s ON s.id = m.session_id
              WHERE a.org_id = $1
                AND a.archived_at IS NULL
                AND ($3 OR a.visibility = 'public' OR a.owner_user_id = $2)
                AND m.needs_input
                AND m.input_resolved_at IS NULL
                AND m.reply_to IS NULL
                AND s.role IS DISTINCT FROM 'quick'
                AND m.kind IN ('chat', 'needs_you')
                AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
                AND (a.owner_user_id = $2 OR (
                  COALESCE(m.meta->>'kind', '') <> 'shell'
                  AND NOT (m.meta ? 'shell_share')
                  AND NOT (m.meta ? 'shell_command')
                ))
                AND {}
              ORDER BY m.created_at DESC
              LIMIT $4",
            crate::guests::thread_filter("a.id", "$2")
        );
        Ok(sqlx::query_as::<_, ChatInputAnchor>(&sql)
            .bind(org)
            .bind(viewer.user)
            .bind(admin)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn get_message_for_input_action(
        &self,
        message_id: Uuid,
        viewer: &crate::access::Viewer,
    ) -> Result<Option<(AgentMessage, WorldAgent)>> {
        let message = sqlx::query_as::<_, AgentMessage>(
            "SELECT m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role
               FROM agent_messages m
              WHERE m.id = $1",
        )
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(message) = message else {
            return Ok(None);
        };
        let Some(agent) = self.get_agent(message.agent_id).await? else {
            return Ok(None);
        };
        if !crate::access::can_see(viewer, &agent) || !crate::access::can_use(viewer, &agent) {
            return Ok(None);
        }
        let thread_user = message
            .meta
            .get("thread_user_id")
            .and_then(Value::as_str)
            .and_then(|id| id.parse::<Uuid>().ok());
        let allowed = match thread_user {
            Some(uid) => uid == viewer.user,
            None => agent.owner_user_id == Some(viewer.user),
        };
        if !allowed {
            return Ok(None);
        }
        Ok(Some((message, agent)))
    }

    pub async fn emit_message_input_state(&self, message_id: Uuid, actor: Option<Uuid>) -> Result<()> {
        let msg = sqlx::query_as::<_, AgentMessage>(
            "SELECT m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role
               FROM agent_messages m
              WHERE m.id = $1 AND m.needs_input",
        )
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(message) = msg {
            self.emit(
                NewEvent::new("message.input_updated")
                    .agent(message.agent_id)
                    .actor(actor)
                    .payload(input_event_payload(&message)),
                None,
            )
                .await?;
        }
        Ok(())
    }

    pub async fn set_run_pending_input_label(&self, run_id: Uuid, label: &str, tag: Option<&str>) -> Result<bool> {
        let cleaned = clean_input_label(label).ok_or_else(|| anyhow::anyhow!("label is required"))?;
        let clean_tag = tag.and_then(clean_input_tag_slug);
        let done = sqlx::query("UPDATE session_runs SET pending_input_label = $2, pending_input_tag = $3 WHERE id = $1")
            .bind(run_id)
            .bind(&cleaned)
            .bind(clean_tag.as_deref())
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn take_run_pending_input_label(&self, run_id: Uuid) -> Result<Option<(String, Option<String>)>> {
        let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "UPDATE session_runs
                SET pending_input_label = NULL, pending_input_tag = NULL
              WHERE id = $1 AND pending_input_label IS NOT NULL
              RETURNING pending_input_label, pending_input_tag",
        )
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|(label, tag)| label.map(|l| (l, tag))))
    }

    pub async fn latest_run_agent_message(&self, agent_id: Uuid, run_id: Uuid) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM agent_messages WHERE agent_id = $1 AND run_id = $2 AND author_kind = 'agent' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(agent_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn latest_run_ui_message(&self, agent_id: Uuid, run_id: Uuid) -> Result<Option<(Uuid, Value)>> {
        Ok(sqlx::query_as::<_, (Uuid, Value)>(
            "SELECT id, meta FROM agent_messages
              WHERE agent_id = $1 AND run_id = $2 AND author_kind = 'agent'
                AND COALESCE(meta->>'kind', '') = 'ui'
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(agent_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn run_has_open_anchor(&self, agent_id: Uuid, run_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                 SELECT 1 FROM agent_messages
                  WHERE agent_id = $1 AND run_id = $2
                    AND needs_input AND input_resolved_at IS NULL
             )",
        )
        .bind(agent_id)
        .bind(run_id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn resolve_agent_message_id(&self, agent_id: Uuid, raw: &str) -> Result<Option<Uuid>> {
        let trimmed = raw.trim().strip_prefix("msg:").unwrap_or(raw.trim()).trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if let Ok(id) = Uuid::parse_str(trimmed) {
            return Ok(sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM agent_messages WHERE id = $1 AND agent_id = $2",
            )
            .bind(id)
            .bind(agent_id)
            .fetch_optional(&self.pool)
            .await?);
        }
        let hex: String = trimmed.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if hex.len() < 6 {
            return Ok(None);
        }
        let prefix = format!("{}%", hex.to_ascii_lowercase());
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM agent_messages WHERE agent_id = $1 AND replace(id::text, '-', '') LIKE $2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(agent_id)
        .bind(prefix)
        .fetch_optional(&self.pool)
        .await?)
    }
}

#[derive(sqlx::FromRow)]
struct OpenAnchorCandidate {
    id: Uuid,
    body: String,
    meta: Value,
    created_at: DateTime<Utc>,
    effective_tag: Option<String>,
}

async fn open_anchors_for_settlement_in(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: Uuid,
    viewer: Uuid,
    owns: bool,
) -> Result<Vec<OpenAnchorCandidate>> {
    let shell_filter = if owns {
        ""
    } else {
        "AND COALESCE(m.meta->>'kind', '') <> 'shell' AND NOT (m.meta ? 'shell_share') AND NOT (m.meta ? 'shell_command')"
    };
    let sql = format!(
        "SELECT m.id, m.body, COALESCE(m.meta, '{{}}'::jsonb) AS meta, m.created_at,
                COALESCE(NULLIF(btrim(m.input_tag), ''), world_derive_input_tag(m.meta, m.kind)) AS effective_tag
           FROM agent_messages m
           LEFT JOIN agent_sessions s ON s.id = m.session_id
          WHERE m.agent_id = $1
            AND m.needs_input
            AND m.input_resolved_at IS NULL
            AND m.reply_to IS NULL
            AND s.role IS DISTINCT FROM 'quick'
            AND m.kind IN ('chat', 'needs_you')
            AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
            {shell_filter}
            AND {}
          ORDER BY m.created_at DESC
          LIMIT 50",
        crate::guests::thread_filter_known(owns, "$2")
    );
    Ok(sqlx::query_as::<_, OpenAnchorCandidate>(&sql)
        .bind(agent_id)
        .bind(viewer)
        .fetch_all(&mut **tx)
        .await?)
}

async fn resolve_agent_message_refs_with(
    conn: &mut sqlx::PgConnection,
    agent_id: Uuid,
    refs: &[String],
) -> Result<Vec<Uuid>> {
    let mut out = Vec::new();
    for raw in refs {
        let trimmed = raw.trim();
        let stripped = trimmed
            .strip_prefix("msg:")
            .or_else(|| trimmed.strip_prefix("MSG:"))
            .unwrap_or(trimmed)
            .trim();
        if let Ok(id) = stripped.parse::<Uuid>() {
            if !out.contains(&id) {
                out.push(id);
            }
            continue;
        }
        let hex: String = stripped
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect::<String>()
            .to_ascii_lowercase();
        if hex.len() < 6 || hex.len() > 32 {
            continue;
        }
        if let Some(id) = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM agent_messages
              WHERE agent_id = $1 AND needs_input AND input_resolved_at IS NULL
                AND replace(id::text, '-', '') LIKE $2
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(agent_id)
        .bind(format!("{hex}%"))
        .fetch_optional(&mut *conn)
        .await?
        {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    Ok(out)
}

async fn resolve_inputs_with_siblings_in(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: Uuid,
    target_ids: &[Uuid],
    resolution: &str,
    actor: Option<Uuid>,
    viewer_scope: Option<(Uuid, bool)>,
) -> Result<(Vec<AgentMessage>, Vec<i64>)> {
    if target_ids.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let resolved = if let Some((viewer, owns)) = viewer_scope {
        let sql = format!(
            "WITH targets AS (
                SELECT id, run_id FROM agent_messages WHERE agent_id = $1 AND id = ANY($2)
             )
             UPDATE agent_messages m
                SET input_resolved_at = NOW(),
                    input_resolution = $3
              WHERE m.agent_id = $1
                AND m.needs_input
                AND m.input_resolved_at IS NULL
                AND (
                    m.id = ANY($2)
                    OR EXISTS (
                        SELECT 1 FROM targets t
                         WHERE t.run_id IS NOT NULL AND t.run_id = m.run_id
                    )
                )
                AND {}
              RETURNING m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role",
            crate::guests::thread_filter_known(owns, "$4")
        );
        sqlx::query_as::<_, AgentMessage>(&sql)
            .bind(agent_id)
            .bind(target_ids)
            .bind(resolution)
            .bind(viewer)
            .fetch_all(&mut **tx)
            .await?
    } else {
        sqlx::query_as::<_, AgentMessage>(
            "WITH targets AS (
                SELECT id, run_id FROM agent_messages WHERE agent_id = $1 AND id = ANY($2)
             )
             UPDATE agent_messages m
                SET input_resolved_at = NOW(),
                    input_resolution = $3
              WHERE m.agent_id = $1
                AND m.needs_input
                AND m.input_resolved_at IS NULL
                AND (
                    m.id = ANY($2)
                    OR EXISTS (
                        SELECT 1 FROM targets t
                         WHERE t.run_id IS NOT NULL AND t.run_id = m.run_id
                    )
                )
              RETURNING m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role",
        )
        .bind(agent_id)
        .bind(target_ids)
        .bind(resolution)
        .fetch_all(&mut **tx)
        .await?
    };

    let mut notif_uuids: Vec<Uuid> = resolved.iter().map(|m| m.id).collect();
    for id in target_ids {
        if !notif_uuids.contains(id) {
            notif_uuids.push(*id);
        }
    }
    let notif_strings: Vec<String> = notif_uuids.iter().map(Uuid::to_string).collect();
    let cleared_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE world_notifications
            SET cleared_at = NOW()
          WHERE agent_id = $1
            AND kind = 'ask'
            AND cleared_at IS NULL
            AND (ref = ANY($2) OR message_id = ANY($3))
          RETURNING id",
    )
    .bind(agent_id)
    .bind(&notif_strings)
    .bind(&notif_uuids)
    .fetch_all(&mut **tx)
    .await?;

    for message in &resolved {
        let event = NewEvent::new("message.input_updated")
            .agent(message.agent_id)
            .actor(actor)
            .payload(input_event_payload(message));
        emit_in(tx, &event, None).await?;
    }
    Ok((resolved, cleared_ids))
}

async fn emit_answered_card_input_events_in(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: Uuid,
    card_id: Uuid,
    actor: Option<Uuid>,
    viewer_scope: Option<(Uuid, bool)>,
) -> Result<(Vec<Uuid>, Vec<i64>)> {
    let (newly_resolved, mut cleared_ids) = resolve_inputs_with_siblings_in(
        tx,
        agent_id,
        &[card_id],
        INPUT_RESOLUTION_ANSWERED,
        actor,
        viewer_scope,
    )
    .await?;
    let mut emitted_ids: Vec<Uuid> = newly_resolved.iter().map(|m| m.id).collect();
    let already: Vec<AgentMessage> = sqlx::query_as(
        "WITH target AS (
            SELECT id, run_id FROM agent_messages WHERE id = $1 AND agent_id = $2
         )
         SELECT m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role
           FROM agent_messages m
           JOIN target t ON (
               m.id = t.id
               OR (t.run_id IS NOT NULL AND m.agent_id = $2 AND m.run_id = t.run_id)
           )
          WHERE m.needs_input
            AND m.input_resolved_at IS NOT NULL
            AND NOT (m.id = ANY($3))",
    )
    .bind(card_id)
    .bind(agent_id)
    .bind(&emitted_ids)
    .fetch_all(&mut **tx)
    .await?;
    if !already.is_empty() {
        let already_uuids: Vec<Uuid> = already.iter().map(|m| m.id).collect();
        let already_strings: Vec<String> = already_uuids.iter().map(Uuid::to_string).collect();
        let extra: Vec<i64> = sqlx::query_scalar(
            "UPDATE world_notifications
                SET cleared_at = NOW()
              WHERE agent_id = $1
                AND kind = 'ask'
                AND cleared_at IS NULL
                AND (ref = ANY($2) OR message_id = ANY($3))
              RETURNING id",
        )
        .bind(agent_id)
        .bind(&already_strings)
        .bind(&already_uuids)
        .fetch_all(&mut **tx)
        .await?;
        cleared_ids.extend(extra);
        for message in &already {
            let event = NewEvent::new("message.input_updated")
                .agent(message.agent_id)
                .actor(actor)
                .payload(input_event_payload(message));
            emit_in(tx, &event, None).await?;
            emitted_ids.push(message.id);
        }
    }
    Ok((emitted_ids, cleared_ids))
}

pub(crate) async fn emit_answered_card_settlement_in(
    tx: &mut Transaction<'_, Postgres>,
    agent_id: Uuid,
    card_id: Uuid,
    actor: Option<Uuid>,
) -> Result<Vec<i64>> {
    let (_, cleared_ids) =
        emit_answered_card_input_events_in(tx, agent_id, card_id, actor, None).await?;
    clear_clarification_waiting_in(tx, &[agent_id]).await?;
    let owner_org: Option<(Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("SELECT owner_user_id, org_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&mut **tx)
            .await?;
    let (owner, org_id) = owner_org.unwrap_or((None, None));
    if let Some(sync_user) = actor.or(owner) {
        emit_notifications_sync_in(
            tx,
            sync_user,
            org_id,
            "agent",
            Some(agent_id),
            None,
            &cleared_ids,
        )
        .await?;
    }
    Ok(cleared_ids)
}

pub fn extract_entity_refs(text: &str, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let needle = format!("{prefix}:");
    let nlen = needle.len();
    let mut i = 0;
    while i + nlen <= bytes.len() {
        let lead_ok = i == 0 || !(bytes[i - 1] as char).is_ascii_alphanumeric();
        if lead_ok && text.is_char_boundary(i) && text.is_char_boundary(i + nlen) && text[i..i + nlen].eq_ignore_ascii_case(&needle) {
            let start = i + nlen;
            let end = text[start..]
                .find(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
                .map(|n| start + n)
                .unwrap_or(text.len());
            let hex: String = text[start..end]
                .chars()
                .filter(char::is_ascii_hexdigit)
                .collect::<String>()
                .to_ascii_lowercase();
            if (6..=32).contains(&hex.len()) && !out.contains(&hex) {
                out.push(hex);
                if out.len() >= 8 {
                    break;
                }
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn is_explicit_card_or_approval_reply(text: &str) -> bool {
    let trimmed = text.trim_start();
    if trimmed.len() >= 13 && trimmed[..13].eq_ignore_ascii_case("about report:") {
        return true;
    }
    if trimmed.len() >= 12 && trimmed[..12].eq_ignore_ascii_case("about quest:") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let phrases = ["go ahead", "ship it", "looks good"];
    if phrases.iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| matches!(word, "approve" | "approved" | "lgtm" | "reject" | "rejected" | "skip" | "cancel" | "dismiss" | "deny" | "denied"))
}

fn hex_ref_matches(candidate: &str, target: &str) -> bool {
    if candidate.len() < 6 || target.len() < 6 {
        return false;
    }
    candidate.starts_with(target) || target.starts_with(candidate)
}

fn anchor_matches_ref(body: &str, meta: &Value, prefix: &str, ref_hex: &str) -> bool {
    if extract_entity_refs(body, prefix)
        .iter()
        .any(|candidate| hex_ref_matches(candidate, ref_hex))
    {
        return true;
    }
    let meta_ids: Vec<&str> = match prefix {
        "report" => meta.get("report_id").and_then(Value::as_str).into_iter().collect(),
        "quest" => [
            meta.get("task_id").and_then(Value::as_str),
            meta.pointer("/clarification/task_id").and_then(Value::as_str),
            meta.pointer("/clarify_request/task_id").and_then(Value::as_str),
            meta.pointer("/plan/task_id").and_then(Value::as_str),
        ]
        .into_iter()
        .flatten()
        .collect(),
        _ => Vec::new(),
    };
    meta_ids.into_iter().any(|raw| {
        let hex: String = raw
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect::<String>()
            .to_ascii_lowercase();
        hex_ref_matches(&hex, ref_hex)
    })
}

#[cfg(test)]
mod quest_card_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_quest_card_meta_preserves_fields_clears_stale_error_and_caps_history() {
        let task_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let now = Utc::now();
        let initial = json!({
            "kind": "quest",
            "task_id": task_id,
            "title": "Fix main chat",
            "status": "failed",
            "error": "Build failed",
            "pr_url": "https://github.com/acme/castle/pull/42"
        });
        let (restarted_body, restarted_meta) = merge_quest_card_meta(
            Some(ExistingQuestCard {
                meta: &initial,
                body: "Build failed",
                at: now - chrono::Duration::seconds(30),
            }),
            task_id,
            json!({
                "kind": "quest",
                "task_id": task_id,
                "status": "started"
            }),
            "Retrying fix",
            false,
            now,
        );
        assert_eq!(restarted_body, "Retrying fix");
        assert_eq!(restarted_meta["status"], "started");
        assert_eq!(restarted_meta["title"], "Fix main chat");
        assert_eq!(restarted_meta["pr_url"], "https://github.com/acme/castle/pull/42");
        assert!(restarted_meta.get("error").is_none());

        let mut body = restarted_body;
        let mut meta = restarted_meta;
        for round in 1..=(QUEST_CARD_HISTORY_CAP + 4) {
            let summary = format!("Completed round {round}");
            let (next_body, next_meta) = merge_quest_card_meta(
                Some(ExistingQuestCard {
                    meta: &meta,
                    body: &body,
                    at: now + chrono::Duration::seconds(round as i64 - 1),
                }),
                task_id,
                json!({
                    "kind": "quest",
                    "task_id": task_id,
                    "status": "done",
                    "verdict": "approve"
                }),
                &summary,
                true,
                now + chrono::Duration::seconds(round as i64),
            );
            body = next_body;
            meta = next_meta;
        }
        let history = meta["history"].as_array().expect("history array");
        assert_eq!(history.len(), QUEST_CARD_HISTORY_CAP);
        assert_eq!(history.last().unwrap()["summary"], format!("Completed round {}", QUEST_CARD_HISTORY_CAP + 4));

        let (dup_body, dup_meta) = merge_quest_card_meta(
            Some(ExistingQuestCard {
                meta: &meta,
                body: &body,
                at: now + chrono::Duration::seconds(98),
            }),
            task_id,
            json!({
                "kind": "quest",
                "task_id": task_id,
                "status": "done",
                "verdict": "approve"
            }),
            &body,
            true,
            now + chrono::Duration::seconds(99),
        );
        assert_eq!(dup_body, body);
        assert_eq!(dup_meta["history"].as_array().unwrap().len(), QUEST_CARD_HISTORY_CAP);
        assert_eq!(dup_meta["history"].as_array().unwrap().last(), history.last());
    }

    #[test]
    fn merge_quest_card_meta_seeds_legacy_snapshot_before_appending() {
        let task_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let now = Utc::now();
        let legacy = json!({
            "kind": "quest",
            "task_id": task_id,
            "status": "done",
            "verdict": "approve",
            "pr_url": "https://github.com/acme/castle/pull/9"
        });
        let (_, merged) = merge_quest_card_meta(
            Some(ExistingQuestCard {
                meta: &legacy,
                body: "Round 1 summary",
                at: now - chrono::Duration::seconds(60),
            }),
            task_id,
            json!({
                "kind": "quest",
                "task_id": task_id,
                "status": "done",
                "merged": true,
                "pr_url": "https://github.com/acme/castle/pull/9"
            }),
            "The pull request was merged.",
            true,
            now,
        );
        let history = merged["history"].as_array().expect("history array");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["summary"], "Round 1 summary");
        assert_eq!(history[1]["summary"], "The pull request was merged.");
    }
}

