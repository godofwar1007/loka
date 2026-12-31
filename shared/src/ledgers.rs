use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::world::{InboxItem, WorldStore};

pub const MAX_DAYS: i32 = 90;
pub const LEDGER_RETENTION_DAYS: i32 = 90;
pub const PROMPT_SCAFFOLD_ENV: &str = "WORLD_PROMPT_SCAFFOLD";

type RunMeterPersistentRow = (bool, Option<chrono::DateTime<chrono::Utc>>, Option<i32>, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptScaffold {
    #[default]
    Standard,
    Frontier,
}

impl PromptScaffold {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Frontier => "frontier",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::Standard),
            "frontier" => Some(Self::Frontier),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaffoldMode {
    Standard,
    #[default]
    Frontier,
    Ab,
}

impl ScaffoldMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Frontier => "frontier",
            Self::Ab => "ab",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" | "off" | "0" | "false" => Some(Self::Standard),
            "frontier" | "lean" | "on" | "1" | "true" => Some(Self::Frontier),
            "ab" | "a/b" | "split" | "experiment" => Some(Self::Ab),
            _ => None,
        }
    }

    pub fn from_env() -> Self {
        std::env::var(PROMPT_SCAFFOLD_ENV)
            .ok()
            .and_then(|raw| Self::parse(&raw))
            .unwrap_or_default()
    }
}

pub fn choose_prompt_scaffold(mode: ScaffoldMode, model: &str, task_id: Uuid) -> (PromptScaffold, crate::starter_team::ModelTier) {
    let tier = crate::starter_team::model_tier(model);
    if tier != crate::starter_team::ModelTier::Frontier {
        return (PromptScaffold::Standard, tier);
    }
    let scaffold = match mode {
        ScaffoldMode::Standard => PromptScaffold::Standard,
        ScaffoldMode::Frontier => PromptScaffold::Frontier,
        ScaffoldMode::Ab => {
            let mut input = Vec::with_capacity(24 + 16);
            input.extend_from_slice(b"loka.prompt_scaffold.v1:");
            input.extend_from_slice(task_id.as_bytes());
            let digest = ring::digest::digest(&ring::digest::SHA256, &input);
            if digest.as_ref()[0] & 1 == 1 {
                PromptScaffold::Frontier
            } else {
                PromptScaffold::Standard
            }
        }
    };
    (scaffold, tier)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefixRole {
    Main,
    Quest,
    Quick,
    Aside,
    Review,
}

impl PrefixRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Quest => "quest",
            Self::Quick => "quick",
            Self::Aside => "aside",
            Self::Review => "review",
        }
    }

    pub fn from_run_kind(kind: &str) -> Option<Self> {
        match kind {
            "turn" => Some(Self::Main),
            "task" | "followup" | "direct" => Some(Self::Quest),
            "quick" => Some(Self::Quick),
            "aside" => Some(Self::Aside),
            "review" => Some(Self::Review),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeOutcome {
    Pending,
    WorkDone,
    Routine,
    Noop,
    Failed,
    Cancelled,
}

impl WakeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::WorkDone => "work_done",
            Self::Routine => "routine",
            Self::Noop => "noop",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrefixSections {
    pub template_bytes: usize,
    pub rules_bytes: usize,
    pub approvals_bytes: usize,
    pub notes_skills_bytes: usize,
    pub tool_schemas_bytes: usize,
    pub brief_messages_bytes: usize,
}

impl PrefixSections {
    pub fn total_bytes(&self) -> usize {
        self.template_bytes
            .saturating_add(self.rules_bytes)
            .saturating_add(self.approvals_bytes)
            .saturating_add(self.notes_skills_bytes)
            .saturating_add(self.tool_schemas_bytes)
            .saturating_add(self.brief_messages_bytes)
    }

    pub fn total_tokens(&self) -> i32 {
        est_tokens(self.template_bytes)
            .saturating_add(est_tokens(self.rules_bytes))
            .saturating_add(est_tokens(self.approvals_bytes))
            .saturating_add(est_tokens(self.notes_skills_bytes))
            .saturating_add(est_tokens(self.tool_schemas_bytes))
            .saturating_add(est_tokens(self.brief_messages_bytes))
    }
}

pub fn est_tokens(bytes: usize) -> i32 {
    clamp_i32(bytes.saturating_add(3) / 4)
}

fn clamp_i32(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

#[derive(Debug, Clone)]
pub struct NewPrefixLedger<'a> {
    pub run_id: Uuid,
    pub agent_id: Uuid,
    pub session_id: Uuid,
    pub task_id: Option<Uuid>,
    pub role: PrefixRole,
    pub cli: &'a str,
    pub model: &'a str,
    pub sections: PrefixSections,
}

#[derive(Debug, Clone)]
pub struct NewWakeLedger<'a> {
    pub run_id: Uuid,
    pub agent_id: Uuid,
    pub session_id: Uuid,
    pub task_id: Option<Uuid>,
    pub role: PrefixRole,
    pub cli: &'a str,
    pub model: &'a str,
    pub cause: &'a str,
    pub item_count: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WakeFinish {
    pub outcome: Option<WakeOutcome>,
    pub cost_usd: f64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub output_tokens: i64,
}

pub fn wake_cause_from_items(items: &[InboxItem]) -> &'static str {
    if items.is_empty() {
        return "inbox";
    }
    if items.iter().any(|item| {
        matches!(item.kind.as_str(), "message" | "card.answer" | "todo.approved" | "context.compact" | "context.reset")
            || (item.kind == "channel.mention" && item.payload.get("from_agent").is_none())
    }) {
        return "user";
    }
    if items.iter().any(|item| item.kind == "actions.problem") {
        return "nudge";
    }
    if items.iter().any(|item| item.kind == "review.finished") {
        return "review";
    }
    if items.iter().any(|item| {
        matches!(
            item.kind.as_str(),
            "task.merged" | "task.pr_closed" | "pr.feedback" | "pr.checks" | "github.event" | "action.ran" | "action.skipped" | "action.failed"
        )
    }) {
        return "pr";
    }
    if items.iter().any(|item| matches!(item.kind.as_str(), "tick" | "timer.done")) {
        return "schedule";
    }
    if items.iter().any(|item| item.kind == "feed.item" || item.payload.get("watch_id").is_some()) {
        return "watch";
    }
    "inbox"
}

pub fn wake_cause_from_run(kind: &str, prompt: &str, items: &[InboxItem]) -> &'static str {
    if kind == "turn" {
        if prompt == "/compact" || prompt.starts_with("[context reset]") {
            return "nudge";
        }
        return wake_cause_from_items(items);
    }
    if kind == "review" {
        return "review";
    }
    let head = prompt.trim_start();
    if head.starts_with("[report")
        || head.starts_with("[verdict")
        || head.starts_with("[plan")
        || head.starts_with("[auto-retry")
        || head.starts_with("[nudge")
    {
        return "nudge";
    }
    if head.starts_with("[pr ") || head.starts_with("[ci ") || head.starts_with("[review round") {
        return "pr";
    }
    match kind {
        "quick" | "direct" | "aside" => "user",
        _ => "inbox",
    }
}

pub fn classify_turn_outcome(
    replied: bool,
    actions_count: usize,
    started_or_created: bool,
    text_non_empty: bool,
    routine_system: bool,
) -> WakeOutcome {
    if routine_system {
        return WakeOutcome::Routine;
    }
    if started_or_created || replied {
        return WakeOutcome::WorkDone;
    }
    if actions_count > 0 || text_non_empty {
        return WakeOutcome::Routine;
    }
    WakeOutcome::Noop
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PrefixSummaryRow {
    pub role: String,
    pub cli: String,
    pub model: String,
    pub runs: i64,
    pub avg_total_tokens: i64,
    pub max_total_tokens: i64,
    pub avg_template_tokens: i64,
    pub avg_rules_tokens: i64,
    pub avg_approvals_tokens: i64,
    pub avg_notes_skills_tokens: i64,
    pub avg_tool_schemas_tokens: i64,
    pub avg_brief_messages_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct WakeSummaryRow {
    pub role: String,
    pub cause: String,
    pub outcome: String,
    pub wakes: i64,
    pub cost_usd: f64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScaffoldComparisonRow {
    pub scaffold: String,
    pub quests: i64,
    pub runs: i64,
    pub avg_prefix_tokens: i64,
    pub avg_template_tokens: i64,
    pub avg_cost_usd: f64,
    pub avg_wakes: f64,
    pub done_quests: i64,
    pub failed_quests: i64,
    pub pass_rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaffoldComparison {
    pub days: i32,
    pub frontier_models_only: bool,
    pub mode: String,
    pub rows: Vec<ScaffoldComparisonRow>,
}

#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct ScaffoldSample {
    pub scaffold: String,
    pub model: String,
    pub recorded_tier: Option<String>,
    pub runs: i64,
    pub total_prefix_tokens: i64,
    pub total_template_tokens: i64,
    pub quest_cost_usd: f64,
    pub quest_wakes: i64,
    pub outcome: String,
}

pub fn aggregate_scaffold_comparison(samples: &[ScaffoldSample], frontier_models_only: bool) -> Vec<ScaffoldComparisonRow> {
    #[derive(Default)]
    struct Acc {
        quests: i64,
        runs: i64,
        prefix_tokens: i64,
        template_tokens: i64,
        cost_usd: f64,
        wakes: i64,
        done: i64,
        failed: i64,
    }
    let mut frontier = Acc::default();
    let mut standard = Acc::default();
    for sample in samples {
        let is_frontier_model = match sample.recorded_tier.as_deref() {
            Some("frontier") => true,
            Some("standard") => false,
            _ => crate::starter_team::is_frontier_model(&sample.model),
        };
        if frontier_models_only && !is_frontier_model {
            continue;
        }
        let acc = match sample.scaffold.as_str() {
            "frontier" => &mut frontier,
            "standard" => &mut standard,
            _ => continue,
        };
        acc.quests += 1;
        acc.runs += sample.runs.max(1);
        acc.prefix_tokens += sample.total_prefix_tokens.max(0);
        acc.template_tokens += sample.total_template_tokens.max(0);
        if sample.quest_cost_usd.is_finite() && sample.quest_cost_usd > 0.0 {
            acc.cost_usd += sample.quest_cost_usd;
        }
        acc.wakes += sample.quest_wakes.max(1);
        match sample.outcome.as_str() {
            "done" => acc.done += 1,
            "failed" => acc.failed += 1,
            _ => {}
        }
    }
    let finish = |scaffold: &str, acc: Acc| -> Option<ScaffoldComparisonRow> {
        if acc.quests == 0 {
            return None;
        }
        let settled = acc.done + acc.failed;
        let pass_rate = (settled > 0).then_some(acc.done as f64 / settled as f64);
        Some(ScaffoldComparisonRow {
            scaffold: scaffold.to_string(),
            quests: acc.quests,
            runs: acc.runs,
            avg_prefix_tokens: (acc.prefix_tokens as f64 / acc.runs as f64).round() as i64,
            avg_template_tokens: (acc.template_tokens as f64 / acc.runs as f64).round() as i64,
            avg_cost_usd: acc.cost_usd / acc.quests as f64,
            avg_wakes: acc.wakes as f64 / acc.quests as f64,
            done_quests: acc.done,
            failed_quests: acc.failed,
            pass_rate,
        })
    };
    [("frontier", frontier), ("standard", standard)]
        .into_iter()
        .filter_map(|(name, acc)| finish(name, acc))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunMeter {
    pub tool_calls: Option<u64>,
    pub context_pct: Option<u8>,
    pub compaction_active: bool,
    pub cost_usd: Option<f64>,
    pub elapsed_secs: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub budget_left_usd: Option<f64>,
    pub wakes_left: Option<i64>,
    pub attempt_num: Option<i32>,
    pub persistent_deadline_remaining_secs: Option<i64>,
    pub persistent_paused: bool,
}

fn format_usd(cost: f64) -> String {
    if cost > 0.0 && cost < 0.01 {
        format!("${cost:.4}")
    } else {
        format!("${cost:.2}")
    }
}

fn format_elapsed(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn format_elapsed_short(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 && secs % 60 == 0 {
        format!("{}m", secs / 60)
    } else {
        format_elapsed(secs)
    }
}

fn format_timeout_limit(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs <= 3600 && secs % 60 == 0 {
        format!("{}m", secs / 60)
    } else if secs % 3600 == 0 {
        format!("{}h", secs / 3600)
    } else {
        format_elapsed(secs)
    }
}

pub fn meter_under_pressure(meter: &RunMeter) -> bool {
    let time_pressure = match (meter.elapsed_secs.filter(|&s| s > 0), meter.timeout_secs.filter(|&t| t > 0)) {
        (Some(elapsed), Some(limit)) => elapsed.saturating_mul(100) / limit >= 60 || limit.saturating_sub(elapsed) <= 600,
        _ => false,
    };
    let spend_pressure = match meter.budget_left_usd.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(left) if left <= 2.0 => true,
        Some(left) => meter
            .cost_usd
            .filter(|c| c.is_finite() && *c > 0.0)
            .is_some_and(|spent| left / (spent + left) <= 0.25),
        None => false,
    };
    let wake_pressure = meter.wakes_left.is_some_and(|w| w <= 1);
    let context_pressure = !meter.compaction_active && meter.context_pct.is_some_and(|p| p >= 70);
    let deadline_pressure = !meter.persistent_paused
        && meter.persistent_deadline_remaining_secs.is_some_and(|rem| rem <= 600);
    time_pressure || spend_pressure || wake_pressure || context_pressure || deadline_pressure
}

pub fn should_emit_meter(meter: &RunMeter, prev_tools: Option<u64>, elapsed_since_last_secs: Option<u64>) -> bool {
    let Some(prev) = prev_tools else {
        return true;
    };
    if meter_under_pressure(meter) {
        return elapsed_since_last_secs.is_none_or(|s| s >= 30);
    }
    if elapsed_since_last_secs.is_some_and(|s| s >= 120) {
        return true;
    }
    meter.tool_calls.is_some_and(|now| now >= prev.saturating_add(10))
}

pub fn format_meter(meter: &RunMeter) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(attempt) = meter.attempt_num.filter(|&n| n > 0) {
        parts.push(format!("attempt #{attempt}"));
    }
    if let Some(tools) = meter.tool_calls.filter(|&n| n > 0) {
        let unit = if tools == 1 { "tool" } else { "tools" };
        parts.push(format!("{tools} {unit}"));
    }
    if !meter.compaction_active {
        if let Some(pct) = meter.context_pct.filter(|&p| p > 0) {
            parts.push(format!("ctx {}%", pct.min(100)));
        }
    }
    if let Some(cost) = meter.cost_usd.filter(|c| c.is_finite() && *c > 0.0) {
        parts.push(format_usd(cost));
    }
    match (meter.elapsed_secs.filter(|&s| s > 0), meter.timeout_secs.filter(|&t| t > 0)) {
        (Some(secs), Some(limit)) => parts.push(format!("{}/{}", format_elapsed_short(secs), format_timeout_limit(limit))),
        (None, Some(limit)) => parts.push(format!("0s/{}", format_timeout_limit(limit))),
        (Some(secs), None) => parts.push(format_elapsed(secs)),
        (None, None) => {}
    }
    if let Some(rem) = meter.persistent_deadline_remaining_secs {
        if meter.persistent_paused {
            parts.push(format!("deadline paused ({} left)", format_elapsed_short(rem.max(0))));
        } else {
            parts.push(format!("deadline {} left", format_elapsed_short(rem.max(0))));
        }
    }
    let left_usd = meter.budget_left_usd.filter(|v| v.is_finite() && *v >= 0.0);
    let left_wakes = meter.wakes_left.filter(|&w| w >= 0);
    match (left_usd, left_wakes) {
        (Some(usd), Some(wakes)) => {
            let unit = if wakes == 1 { "wake" } else { "wakes" };
            parts.push(format!("budget ${usd:.2} / {wakes} {unit} left"));
        }
        (Some(usd), None) => parts.push(format!("budget ${usd:.2} left")),
        (None, Some(wakes)) => {
            let unit = if wakes == 1 { "wake" } else { "wakes" };
            parts.push(format!("{wakes} {unit} left"));
        }
        (None, None) => {}
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("[meter: {}]", parts.join(" · ")))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerSummary {
    pub days: i32,
    pub prefix: Vec<PrefixSummaryRow>,
    pub wakes: Vec<WakeSummaryRow>,
    #[serde(default)]
    pub scaffold_ab: Vec<ScaffoldComparisonRow>,
}

impl WorldStore {
    pub async fn record_prefix_ledger(&self, entry: NewPrefixLedger<'_>) -> Result<()> {
        let s = entry.sections;
        let total_bytes = s.total_bytes();
        let template_tokens = est_tokens(s.template_bytes);
        let rules_tokens = est_tokens(s.rules_bytes);
        let approvals_tokens = est_tokens(s.approvals_bytes);
        let notes_skills_tokens = est_tokens(s.notes_skills_bytes);
        let tool_schemas_tokens = est_tokens(s.tool_schemas_bytes);
        let brief_messages_tokens = est_tokens(s.brief_messages_bytes);
        let total_tokens = s.total_tokens();
        sqlx::query(
            "INSERT INTO run_prefix_ledgers (
               run_id, agent_id, session_id, task_id, role, cli, model,
               template_bytes, rules_bytes, approvals_bytes, notes_skills_bytes, tool_schemas_bytes, brief_messages_bytes, total_bytes,
               template_tokens, rules_tokens, approvals_tokens, notes_skills_tokens, tool_schemas_tokens, brief_messages_tokens, total_tokens
             ) VALUES (
               $1, $2, $3, $4, $5, $6, $7,
               $8, $9, $10, $11, $12, $13, $14,
               $15, $16, $17, $18, $19, $20, $21
             )
             ON CONFLICT (run_id) DO UPDATE SET
               role = EXCLUDED.role,
               cli = EXCLUDED.cli,
               model = EXCLUDED.model,
               template_bytes = EXCLUDED.template_bytes,
               rules_bytes = EXCLUDED.rules_bytes,
               approvals_bytes = EXCLUDED.approvals_bytes,
               notes_skills_bytes = EXCLUDED.notes_skills_bytes,
               tool_schemas_bytes = EXCLUDED.tool_schemas_bytes,
               brief_messages_bytes = EXCLUDED.brief_messages_bytes,
               total_bytes = EXCLUDED.total_bytes,
               template_tokens = EXCLUDED.template_tokens,
               rules_tokens = EXCLUDED.rules_tokens,
               approvals_tokens = EXCLUDED.approvals_tokens,
               notes_skills_tokens = EXCLUDED.notes_skills_tokens,
               tool_schemas_tokens = EXCLUDED.tool_schemas_tokens,
               brief_messages_tokens = EXCLUDED.brief_messages_tokens,
               total_tokens = EXCLUDED.total_tokens",
        )
        .bind(entry.run_id)
        .bind(entry.agent_id)
        .bind(entry.session_id)
        .bind(entry.task_id)
        .bind(entry.role.as_str())
        .bind(entry.cli)
        .bind(entry.model)
        .bind(clamp_i32(s.template_bytes))
        .bind(clamp_i32(s.rules_bytes))
        .bind(clamp_i32(s.approvals_bytes))
        .bind(clamp_i32(s.notes_skills_bytes))
        .bind(clamp_i32(s.tool_schemas_bytes))
        .bind(clamp_i32(s.brief_messages_bytes))
        .bind(clamp_i32(total_bytes))
        .bind(template_tokens)
        .bind(rules_tokens)
        .bind(approvals_tokens)
        .bind(notes_skills_tokens)
        .bind(tool_schemas_tokens)
        .bind(brief_messages_tokens)
        .bind(total_tokens)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn record_wake_start(&self, entry: NewWakeLedger<'_>) -> Result<()> {
        sqlx::query(
            "INSERT INTO agent_wake_ledgers (
               run_id, agent_id, session_id, task_id, role, cli, model, cause, item_count
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (run_id) DO UPDATE SET
               cause = EXCLUDED.cause,
               item_count = EXCLUDED.item_count,
               cli = EXCLUDED.cli,
               model = EXCLUDED.model",
        )
        .bind(entry.run_id)
        .bind(entry.agent_id)
        .bind(entry.session_id)
        .bind(entry.task_id)
        .bind(entry.role.as_str())
        .bind(entry.cli)
        .bind(entry.model)
        .bind(entry.cause)
        .bind(clamp_i32(entry.item_count))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn finish_wake(&self, run_id: Uuid, finish: WakeFinish) -> Result<()> {
        let outcome = finish.outcome.unwrap_or(WakeOutcome::WorkDone).as_str();
        sqlx::query(
            "UPDATE agent_wake_ledgers
             SET outcome = $2,
                 cost_usd = GREATEST(cost_usd, $3),
                 input_tokens = GREATEST(input_tokens, $4),
                 cached_input_tokens = GREATEST(cached_input_tokens, $5),
                 output_tokens = GREATEST(output_tokens, $6),
                 finished_at = COALESCE(finished_at, NOW())
             WHERE run_id = $1",
        )
        .bind(run_id)
        .bind(outcome)
        .bind(finish.cost_usd)
        .bind(finish.input_tokens)
        .bind(finish.cached_input_tokens)
        .bind(finish.output_tokens)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn finish_wake_from_run(&self, run_id: Uuid, outcome: WakeOutcome) -> Result<()> {
        sqlx::query(
            "UPDATE agent_wake_ledgers w
             SET outcome = $2,
                 cost_usd = GREATEST(w.cost_usd, COALESCE(r.cost_usd, 0)),
                 input_tokens = GREATEST(w.input_tokens, COALESCE(r.input_tokens, 0)),
                 cached_input_tokens = GREATEST(w.cached_input_tokens, COALESCE(r.cached_input_tokens, 0)),
                 output_tokens = GREATEST(w.output_tokens, COALESCE(r.output_tokens, 0)),
                 finished_at = COALESCE(w.finished_at, r.finished_at, NOW())
             FROM session_runs r
             WHERE w.run_id = $1 AND r.id = $1",
        )
        .bind(run_id)
        .bind(outcome.as_str())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn ledger_summary(&self, owner: Uuid, org: Uuid, agent: Option<Uuid>, days: i32) -> Result<LedgerSummary> {
        let days = days.clamp(1, MAX_DAYS);
        let prefix = sqlx::query_as::<_, PrefixSummaryRow>(
            "SELECT l.role, l.cli, l.model,
                    COUNT(*)::int8 AS runs,
                    ROUND(AVG(l.total_tokens))::int8 AS avg_total_tokens,
                    COALESCE(MAX(l.total_tokens), 0)::int8 AS max_total_tokens,
                    ROUND(AVG(l.template_tokens))::int8 AS avg_template_tokens,
                    ROUND(AVG(l.rules_tokens))::int8 AS avg_rules_tokens,
                    ROUND(AVG(l.approvals_tokens))::int8 AS avg_approvals_tokens,
                    ROUND(AVG(l.notes_skills_tokens))::int8 AS avg_notes_skills_tokens,
                    ROUND(AVG(l.tool_schemas_tokens))::int8 AS avg_tool_schemas_tokens,
                    ROUND(AVG(l.brief_messages_tokens))::int8 AS avg_brief_messages_tokens
             FROM run_prefix_ledgers l
             JOIN agent_profiles a ON a.id = l.agent_id
             WHERE a.owner_user_id = $1
               AND a.org_id = $2
               AND ($3::uuid IS NULL OR a.id = $3)
               AND l.created_at >= NOW() - make_interval(days => $4)
             GROUP BY l.role, l.cli, l.model
             ORDER BY avg_total_tokens DESC, runs DESC",
        )
        .bind(owner)
        .bind(org)
        .bind(agent)
        .bind(days)
        .fetch_all(self.pool())
        .await?;

        let wakes = sqlx::query_as::<_, WakeSummaryRow>(
            "SELECT w.role, w.cause, w.outcome,
                    COUNT(*)::int8 AS wakes,
                    COALESCE(SUM(w.cost_usd), 0)::float8 AS cost_usd,
                    COALESCE(SUM(w.input_tokens), 0)::int8 AS input_tokens,
                    COALESCE(SUM(w.cached_input_tokens), 0)::int8 AS cached_input_tokens,
                    COALESCE(SUM(w.output_tokens), 0)::int8 AS output_tokens
             FROM agent_wake_ledgers w
             JOIN agent_profiles a ON a.id = w.agent_id
             WHERE a.owner_user_id = $1
               AND a.org_id = $2
               AND ($3::uuid IS NULL OR a.id = $3)
               AND w.created_at >= NOW() - make_interval(days => $4)
             GROUP BY w.role, w.cause, w.outcome
             ORDER BY cost_usd DESC, wakes DESC",
        )
        .bind(owner)
        .bind(org)
        .bind(agent)
        .bind(days)
        .fetch_all(self.pool())
        .await?;
        let scaffold_ab = self.scaffold_comparison(owner, org, agent, days, true).await?.rows;
        Ok(LedgerSummary { days, prefix, wakes, scaffold_ab })
    }

    async fn fetch_scaffold_samples(
        &self,
        owner: Option<Uuid>,
        org: Option<Uuid>,
        agent: Option<Uuid>,
        days: i32,
    ) -> Result<Vec<ScaffoldSample>> {
        let days = days.clamp(1, MAX_DAYS);
        Ok(sqlx::query_as::<_, ScaffoldSample>(
            "WITH task_runs AS (
               SELECT
                 COALESCE(l.task_id, r.task_id) AS task_id,
                 COALESCE(l.task_id, r.task_id, l.run_id) AS group_key,
                 COALESCE(
                   NULLIF(r.request->>'prompt_scaffold', ''),
                   CASE WHEN r.prompt LIKE '%[task session, frontier]%' THEN 'frontier' ELSE 'standard' END
                 ) AS scaffold,
                 l.model,
                 NULLIF(r.request->>'model_tier', '') AS recorded_tier,
                 l.total_tokens::bigint AS total_tokens,
                 l.template_tokens::bigint AS template_tokens,
                 r.cost_usd::float8 AS run_cost_usd,
                 r.status AS run_status,
                 t.status AS task_status
               FROM run_prefix_ledgers l
               JOIN session_runs r ON r.id = l.run_id
               JOIN agent_profiles a ON a.id = l.agent_id
               LEFT JOIN agent_tasks t ON t.id = COALESCE(l.task_id, r.task_id)
              WHERE ($1::uuid IS NULL OR a.owner_user_id = $1)
                AND ($2::uuid IS NULL OR a.org_id = $2)
                AND ($3::uuid IS NULL OR a.id = $3)
                AND l.role = 'quest'
                AND r.kind = 'task'
                AND r.prompt NOT LIKE '%[task session, quick]%'
                AND COALESCE(r.request->>'prompt_scaffold', '') <> 'quick'
                AND l.created_at >= NOW() - make_interval(days => $4)
            ),
             per_quest AS (
               SELECT
                 group_key,
                 MAX(task_id::text)::uuid AS task_id,
                 scaffold,
                 MAX(model) AS model,
                 MAX(recorded_tier) AS recorded_tier,
                 COUNT(*)::bigint AS runs,
                 COALESCE(SUM(total_tokens), 0)::bigint AS total_prefix_tokens,
                 COALESCE(SUM(template_tokens), 0)::bigint AS total_template_tokens,
                 COALESCE(SUM(run_cost_usd), 0)::float8 AS fallback_cost_usd,
                 MAX(task_status) AS task_status,
                 BOOL_OR(run_status = 'completed') AS any_completed,
                 BOOL_OR(run_status IN ('failed', 'timed_out')) AS any_failed
               FROM task_runs
               GROUP BY group_key, scaffold
             )
             SELECT
               pq.scaffold,
               pq.model,
               pq.recorded_tier,
               pq.runs,
               pq.total_prefix_tokens,
               pq.total_template_tokens,
               CASE
                 WHEN pq.task_id IS NOT NULL THEN COALESCE(
                   (SELECT SUM(sr.cost_usd)::float8 FROM session_runs sr WHERE sr.task_id = pq.task_id AND sr.status <> 'cancelled'),
                   pq.fallback_cost_usd
                 )
                 ELSE pq.fallback_cost_usd
               END AS quest_cost_usd,
               CASE
                 WHEN pq.task_id IS NOT NULL THEN GREATEST(
                   COALESCE(
                     (SELECT COUNT(*)::bigint FROM session_runs sr WHERE sr.task_id = pq.task_id AND sr.kind IN ('task', 'followup', 'review') AND sr.status <> 'cancelled'),
                     0
                   ),
                   pq.runs
                 )
                 ELSE pq.runs
               END AS quest_wakes,
               CASE
                 WHEN pq.task_status = 'done' THEN 'done'
                 WHEN pq.task_status = 'failed' THEN 'failed'
                 WHEN pq.task_status IS NULL AND pq.any_completed THEN 'done'
                 WHEN pq.task_status IS NULL AND pq.any_failed THEN 'failed'
                 ELSE 'other'
               END AS outcome
             FROM per_quest pq",
        )
        .bind(owner)
        .bind(org)
        .bind(agent)
        .bind(days)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn scaffold_comparison(
        &self,
        owner: Uuid,
        org: Uuid,
        agent: Option<Uuid>,
        days: i32,
        frontier_models_only: bool,
    ) -> Result<ScaffoldComparison> {
        let days = days.clamp(1, MAX_DAYS);
        let samples = self.fetch_scaffold_samples(Some(owner), Some(org), agent, days).await?;
        let rows = aggregate_scaffold_comparison(&samples, frontier_models_only);
        Ok(ScaffoldComparison {
            days,
            frontier_models_only,
            mode: ScaffoldMode::from_env().as_str().to_string(),
            rows,
        })
    }

    pub async fn agent_scaffold_comparison(&self, agent_id: Uuid, days: i32) -> Result<Vec<ScaffoldComparisonRow>> {
        let samples = self.fetch_scaffold_samples(None, None, Some(agent_id), days).await?;
        Ok(aggregate_scaffold_comparison(&samples, true))
    }

    pub async fn run_meter(
        &self,
        run_id: Option<Uuid>,
        session_id: Option<Uuid>,
        task_id: Option<Uuid>,
    ) -> Result<Option<RunMeter>> {
        #[derive(FromRow)]
        struct RunMeterRow {
            task_id: Option<Uuid>,
            backend: String,
            model: String,
            context_tokens: i64,
            cost_usd: f64,
            elapsed_secs: Option<i64>,
            timeout_secs: i64,
            tool_calls: i64,
            live_bytes: i64,
        }
        let row: Option<RunMeterRow> = if let Some(run_id) = run_id {
            sqlx::query_as::<_, RunMeterRow>(
                "SELECT
                   r.task_id,
                   s.backend,
                   s.model,
                   s.context_tokens,
                   r.cost_usd::float8 AS cost_usd,
                  CASE WHEN r.started_at IS NOT NULL THEN GREATEST(EXTRACT(EPOCH FROM COALESCE(r.finished_at, NOW()) - r.started_at)::bigint, 0) ELSE NULL END AS elapsed_secs,
                  r.timeout_secs::bigint AS timeout_secs,
                  (SELECT COUNT(*)::bigint FROM session_run_events e WHERE e.run_id = r.id AND e.kind = 'tool') AS tool_calls,
                  (octet_length(COALESCE(r.prompt, '')) + COALESCE((SELECT SUM(GREATEST(COALESCE(e.raw_bytes, 0), octet_length(e.body))) FROM session_run_events e WHERE e.run_id = r.id AND e.kind IN ('text', 'tool', 'result', 'error')), 0))::bigint AS live_bytes
                 FROM session_runs r
                 JOIN agent_sessions s ON s.id = r.session_id
                 WHERE r.id = $1",
            )
            .bind(run_id)
            .fetch_optional(self.pool())
            .await?
        } else if let Some(session_id) = session_id {
            sqlx::query_as::<_, RunMeterRow>(
                "SELECT
                   r.task_id,
                   s.backend,
                   s.model,
                   s.context_tokens,
                   r.cost_usd::float8 AS cost_usd,
                  CASE WHEN r.started_at IS NOT NULL THEN GREATEST(EXTRACT(EPOCH FROM COALESCE(r.finished_at, NOW()) - r.started_at)::bigint, 0) ELSE NULL END AS elapsed_secs,
                  r.timeout_secs::bigint AS timeout_secs,
                  (SELECT COUNT(*)::bigint FROM session_run_events e WHERE e.run_id = r.id AND e.kind = 'tool') AS tool_calls,
                  (octet_length(COALESCE(r.prompt, '')) + COALESCE((SELECT SUM(GREATEST(COALESCE(e.raw_bytes, 0), octet_length(e.body))) FROM session_run_events e WHERE e.run_id = r.id AND e.kind IN ('text', 'tool', 'result', 'error')), 0))::bigint AS live_bytes
                 FROM session_runs r
                 JOIN agent_sessions s ON s.id = r.session_id
                 WHERE r.session_id = $1 AND r.status = 'running'
                 ORDER BY r.created_at DESC
                 LIMIT 1",
            )
            .bind(session_id)
            .fetch_optional(self.pool())
            .await?
        } else {
            None
        };
        let Some(row) = row else {
            return Ok(None);
        };
        let resolved_task = task_id.or(row.task_id);
        let budget = match resolved_task {
            Some(tid) => self.quest_budget(tid).await?,
            None => None,
        };
        let used_tokens = if row.context_tokens > 0 {
            row.context_tokens
        } else if row.live_bytes > 0 {
            crate::context::estimated_tokens(0, row.live_bytes)
        } else {
            0
        };
        let compaction_active = crate::context_budget::auto_compaction_active(&row.backend);
        let context_pct = if compaction_active {
            None
        } else {
            crate::context::window(&row.backend, &row.model).and_then(|win| {
                if win <= 0 || used_tokens <= 0 {
                    return None;
                }
                let pct = ((used_tokens.saturating_mul(100)) / win).min(100);
                (pct > 0).then_some(pct as u8)
            })
        };
        let raw_cost = if row.cost_usd > 0.0 {
            row.cost_usd
        } else {
            budget.as_ref().map_or(0.0, |b| b.spend_usd)
        };
        let (attempt_num, persistent_deadline_remaining_secs, persistent_paused) = if let Some(tid) = resolved_task {
            let row: Option<RunMeterPersistentRow> = sqlx::query_as(
                "SELECT t.persistent_mode, t.persistent_deadline_at, t.persistent_paused_remaining_secs,
                        COALESCE((SELECT MAX(a.attempt_num) FROM quest_reasoning_attempts a WHERE a.task_id = t.id), 0)
                 FROM agent_tasks t WHERE t.id = $1",
            )
            .bind(tid)
            .fetch_optional(self.pool())
            .await?;
            match row {
                Some((true, deadline_at, paused_secs, latest_attempt)) => {
                    let (rem, paused) = crate::persistent_reasoning::remaining_deadline_secs(
                        deadline_at,
                        paused_secs,
                        chrono::Utc::now(),
                    );
                    (Some(latest_attempt.max(1)), rem, paused)
                }
                _ => (None, None, false),
            }
        } else {
            (None, None, false)
        };
        Ok(Some(RunMeter {
            tool_calls: (row.tool_calls > 0).then_some(row.tool_calls as u64),
            context_pct,
            compaction_active,
            cost_usd: (raw_cost.is_finite() && raw_cost > 0.0).then_some(raw_cost),
            elapsed_secs: row.elapsed_secs.filter(|&s| s > 0),
            timeout_secs: (row.timeout_secs > 0).then_some(row.timeout_secs),
            budget_left_usd: budget.as_ref().map(|b| (b.max_spend_usd - b.spend_usd).max(0.0)),
            wakes_left: budget.as_ref().map(|b| (i64::from(b.max_wakes) - b.wakes_used).max(0)),
            attempt_num,
            persistent_deadline_remaining_secs,
            persistent_paused,
        }))
    }

    pub async fn agent_prefix_summary(&self, agent_id: Uuid, days: i32) -> Result<Vec<PrefixSummaryRow>> {
        let days = days.clamp(1, MAX_DAYS);
        Ok(sqlx::query_as::<_, PrefixSummaryRow>(
            "SELECT l.role, l.cli, l.model,
                    COUNT(*)::int8 AS runs,
                    ROUND(AVG(l.total_tokens))::int8 AS avg_total_tokens,
                    COALESCE(MAX(l.total_tokens), 0)::int8 AS max_total_tokens,
                    ROUND(AVG(l.template_tokens))::int8 AS avg_template_tokens,
                    ROUND(AVG(l.rules_tokens))::int8 AS avg_rules_tokens,
                    ROUND(AVG(l.approvals_tokens))::int8 AS avg_approvals_tokens,
                    ROUND(AVG(l.notes_skills_tokens))::int8 AS avg_notes_skills_tokens,
                    ROUND(AVG(l.tool_schemas_tokens))::int8 AS avg_tool_schemas_tokens,
                    ROUND(AVG(l.brief_messages_tokens))::int8 AS avg_brief_messages_tokens
             FROM run_prefix_ledgers l
             WHERE l.agent_id = $1 AND l.created_at >= NOW() - make_interval(days => $2)
             GROUP BY l.role, l.cli, l.model
             ORDER BY avg_total_tokens DESC, runs DESC",
        )
        .bind(agent_id)
        .bind(days)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn agent_wake_summary(&self, agent_id: Uuid, days: i32) -> Result<Vec<WakeSummaryRow>> {
        let days = days.clamp(1, MAX_DAYS);
        Ok(sqlx::query_as::<_, WakeSummaryRow>(
            "SELECT w.role, w.cause, w.outcome,
                    COUNT(*)::int8 AS wakes,
                    COALESCE(SUM(w.cost_usd), 0)::float8 AS cost_usd,
                    COALESCE(SUM(w.input_tokens), 0)::int8 AS input_tokens,
                    COALESCE(SUM(w.cached_input_tokens), 0)::int8 AS cached_input_tokens,
                    COALESCE(SUM(w.output_tokens), 0)::int8 AS output_tokens
             FROM agent_wake_ledgers w
             WHERE w.agent_id = $1 AND w.created_at >= NOW() - make_interval(days => $2)
             GROUP BY w.role, w.cause, w.outcome
             ORDER BY cost_usd DESC, wakes DESC",
        )
        .bind(agent_id)
        .bind(days)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn settle_wake_for_run(&self, run_id: Uuid) -> Result<()> {
        sqlx::query(
            "UPDATE agent_wake_ledgers w
             SET outcome = CASE
                   WHEN r.status = 'cancelled' THEN 'cancelled'
                   WHEN r.status = 'completed' THEN 'work_done'
                   ELSE 'failed'
                 END,
                 cost_usd = GREATEST(w.cost_usd, COALESCE(r.cost_usd, 0)),
                 input_tokens = GREATEST(w.input_tokens, COALESCE(r.input_tokens, 0)),
                 cached_input_tokens = GREATEST(w.cached_input_tokens, COALESCE(r.cached_input_tokens, 0)),
                 output_tokens = GREATEST(w.output_tokens, COALESCE(r.output_tokens, 0)),
                 finished_at = COALESCE(w.finished_at, r.finished_at, NOW())
             FROM session_runs r
             WHERE w.run_id = $1 AND r.id = $1 AND w.outcome = 'pending'",
        )
        .bind(run_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn settle_closed_wakes(&self) -> Result<u64> {
        Ok(sqlx::query(
            "UPDATE agent_wake_ledgers w
             SET outcome = CASE
                   WHEN r.status = 'cancelled' THEN 'cancelled'
                   WHEN r.status = 'completed' THEN 'work_done'
                   ELSE 'failed'
                 END,
                 cost_usd = GREATEST(w.cost_usd, COALESCE(r.cost_usd, 0)),
                 input_tokens = GREATEST(w.input_tokens, COALESCE(r.input_tokens, 0)),
                 cached_input_tokens = GREATEST(w.cached_input_tokens, COALESCE(r.cached_input_tokens, 0)),
                 output_tokens = GREATEST(w.output_tokens, COALESCE(r.output_tokens, 0)),
                 finished_at = COALESCE(w.finished_at, r.finished_at, NOW())
             FROM session_runs r
             WHERE w.outcome = 'pending'
               AND r.id = w.run_id
               AND r.status IN ('completed', 'failed', 'timed_out', 'cancelled')",
        )
        .execute(self.pool())
        .await?
        .rows_affected())
    }

    pub async fn prune_ledgers(&self, older_than_days: i32) -> Result<(u64, u64)> {
        let days = older_than_days.max(1);
        let prefix = sqlx::query(
            "DELETE FROM run_prefix_ledgers WHERE created_at < NOW() - make_interval(days => $1)",
        )
        .bind(days)
        .execute(self.pool())
        .await?
        .rows_affected();
        let wakes = sqlx::query(
            "DELETE FROM agent_wake_ledgers WHERE created_at < NOW() - make_interval(days => $1)",
        )
        .bind(days)
        .execute(self.pool())
        .await?
        .rows_affected();
        Ok((prefix, wakes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn item(kind: &str, payload: serde_json::Value) -> InboxItem {
        InboxItem {
            id: 1,
            agent_id: Uuid::new_v4(),
            event_seq: None,
            kind: kind.into(),
            payload,
            status: "processing".into(),
            attempts: 0,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn wake_cause_prioritizes_user_then_nudge_review_pr_schedule_watch() {
        assert_eq!(wake_cause_from_items(&[item("message", json!({}))]), "user");
        assert_eq!(wake_cause_from_items(&[item("tick", json!({})), item("message", json!({}))]), "user");
        assert_eq!(wake_cause_from_items(&[item("actions.problem", json!({}))]), "nudge");
        assert_eq!(wake_cause_from_items(&[item("review.finished", json!({}))]), "review");
        assert_eq!(wake_cause_from_items(&[item("task.merged", json!({}))]), "pr");
        assert_eq!(wake_cause_from_items(&[item("tick", json!({}))]), "schedule");
        assert_eq!(wake_cause_from_items(&[item("feed.item", json!({}))]), "watch");
        assert_eq!(wake_cause_from_items(&[item("task.finished", json!({ "watch_id": "w1" }))]), "watch");
        assert_eq!(wake_cause_from_items(&[item("task.finished", json!({}))]), "inbox");
    }

    #[test]
    fn turn_outcome_distinguishes_work_routine_and_noop() {
        assert_eq!(classify_turn_outcome(true, 1, true, true, false), WakeOutcome::WorkDone);
        assert_eq!(classify_turn_outcome(false, 1, true, false, false), WakeOutcome::WorkDone);
        assert_eq!(classify_turn_outcome(false, 1, false, false, false), WakeOutcome::Routine);
        assert_eq!(classify_turn_outcome(true, 0, false, true, true), WakeOutcome::Routine);
        assert_eq!(classify_turn_outcome(false, 0, false, false, false), WakeOutcome::Noop);
    }

    #[test]
    fn prefix_sections_sum_bytes_and_estimated_tokens() {
        let sections = PrefixSections {
            template_bytes: 4000,
            rules_bytes: 1200,
            approvals_bytes: 800,
            notes_skills_bytes: 400,
            tool_schemas_bytes: 2000,
            brief_messages_bytes: 401,
        };
        assert_eq!(sections.total_bytes(), 8801);
        assert_eq!(sections.total_tokens(), 1000 + 300 + 200 + 100 + 500 + 101);
    }

    #[tokio::test]
    async fn ledgers_and_scoped_rules_round_trip_in_postgres() {
        let Some(url) = crate::test_db::url().await.expect("test database") else {
            return;
        };
        let options = url
            .parse::<sqlx::postgres::PgConnectOptions>()
            .expect("parse test db")
            .statement_cache_capacity(0);
        let max = std::env::var("DATABASE_MAX_CONNECTIONS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(1);
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(max)
            .connect_with(options)
            .await
            .expect("connect test db");
        let store = WorldStore::new(pool.clone());
        let uid = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'Ledger Tester')")
            .bind(uid)
            .bind(format!("ledger-{uid}@example.test"))
            .execute(&pool)
            .await
            .expect("insert user");
        let agent = store
            .create_agent(crate::world::NewAgent {
                slug: &format!("ledger-{}", &uid.to_string()[..8]),
                name: "Ledger Bot",
                avatar_emoji: "🤖",
                cli: "claude",
                model: "sonnet",
                persona: Some("Tests ledgers."),
                role: "worker",
                look: json!({}),
                gear: json!({}),
                visibility: "private",
                owner_user_id: Some(uid),
                org_id: None,
                revoked_powers: None,
            })
            .await
            .expect("create agent");
        let session = store
            .create_session(crate::world::NewSession {
                agent_id: agent.id,
                role: "task",
                backend: "claude",
                model: "sonnet",
                parent_session_id: None,
                task_id: None,
                working_dir: None,
                usage_baseline: json!({}),
            })
            .await
            .expect("create session");
        let run = store
            .create_run(crate::world::NewRun {
                session_id: session.id,
                agent_id: agent.id,
                task_id: None,
                kind: "task",
                status: "completed",
                fork_from: None,
                prompt: "Run checks",
                timeout_secs: 600,
                request: None,
            })
            .await
            .expect("create run");
        sqlx::query("UPDATE session_runs SET cost_usd = 0.25, input_tokens = 1200, cached_input_tokens = 800, output_tokens = 300 WHERE id = $1")
            .bind(run.id)
            .execute(&pool)
            .await
            .expect("update run usage");

        store
            .record_prefix_ledger(NewPrefixLedger {
                run_id: run.id,
                agent_id: agent.id,
                session_id: session.id,
                task_id: None,
                role: PrefixRole::Quest,
                cli: "claude",
                model: "sonnet",
                sections: PrefixSections {
                    template_bytes: 6000,
                    rules_bytes: 1600,
                    approvals_bytes: 400,
                    notes_skills_bytes: 800,
                    tool_schemas_bytes: 2000,
                    brief_messages_bytes: 1200,
                },
            })
            .await
            .expect("record prefix ledger");
        store
            .record_wake_start(NewWakeLedger {
                run_id: run.id,
                agent_id: agent.id,
                session_id: session.id,
                task_id: None,
                role: PrefixRole::Quest,
                cli: "claude",
                model: "sonnet",
                cause: "quest",
                item_count: 1,
            })
            .await
            .expect("record wake start");
        store
            .finish_wake_from_run(run.id, WakeOutcome::WorkDone)
            .await
            .expect("finish wake from run");

        let org = agent.org_id.unwrap_or(crate::orgs::DEFAULT_ORG);
        let summary = store.ledger_summary(uid, org, Some(agent.id), 7).await.expect("ledger summary");
        assert_eq!(summary.prefix.len(), 1);
        assert_eq!(summary.prefix[0].role, "quest");
        assert_eq!(summary.prefix[0].runs, 1);
        assert_eq!(summary.prefix[0].avg_total_tokens, 3000);
        assert_eq!(summary.wakes.len(), 1);
        assert_eq!(summary.wakes[0].cause, "quest");
        assert_eq!(summary.wakes[0].outcome, "work_done");
        assert_eq!(summary.wakes[0].wakes, 1);
        assert!((summary.wakes[0].cost_usd - 0.25).abs() < 1e-6);

        sqlx::query("INSERT INTO session_run_events (run_id, kind, tool, body) VALUES ($1, 'text', NULL, 'thinking'), ($1, 'tool', 'read', 'read file'), ($1, 'tool', 'bash', 'run test')")
            .bind(run.id)
            .execute(&pool)
            .await
            .expect("insert run events");

        let haiku_run = store
            .create_run(crate::world::NewRun {
                session_id: session.id,
                agent_id: agent.id,
                task_id: None,
                kind: "task",
                status: "completed",
                fork_from: None,
                prompt: "Smaller model task",
                timeout_secs: 600,
                request: Some(crate::run_request::RunRequest::default().with_scaffold("standard", "standard")),
            })
            .await
            .expect("create haiku run");
        store
            .record_prefix_ledger(NewPrefixLedger {
                run_id: haiku_run.id,
                agent_id: agent.id,
                session_id: session.id,
                task_id: None,
                role: PrefixRole::Quest,
                cli: "claude",
                model: "haiku",
                sections: PrefixSections {
                    template_bytes: 6000,
                    rules_bytes: 800,
                    approvals_bytes: 0,
                    notes_skills_bytes: 0,
                    tool_schemas_bytes: 1200,
                    brief_messages_bytes: 400,
                },
            })
            .await
            .expect("record haiku prefix ledger");

        let ab_frontier = store.scaffold_comparison(uid, org, Some(agent.id), 7, true).await.expect("scaffold ab frontier");
        assert_eq!(ab_frontier.rows.len(), 1);
        assert_eq!(ab_frontier.rows[0].scaffold, "standard");
        assert_eq!(ab_frontier.rows[0].quests, 1);
        assert_eq!(ab_frontier.rows[0].avg_prefix_tokens, 3000);
        let ab_all = store.scaffold_comparison(uid, org, Some(agent.id), 7, false).await.expect("scaffold ab all");
        assert_eq!(ab_all.rows.len(), 1);
        assert_eq!(ab_all.rows[0].quests, 2);
        let other_owner_ab = store.scaffold_comparison(Uuid::new_v4(), org, None, 7, true).await.expect("other owner ab");
        assert!(other_owner_ab.rows.is_empty(), "other owners never see someone else's ledgers");

        let meter = store.run_meter(Some(run.id), Some(session.id), None).await.expect("run meter").expect("meter present");
        assert_eq!(meter.cost_usd, Some(0.25));
        assert_eq!(meter.tool_calls, Some(2));

        let summary_after_haiku = store.ledger_summary(uid, org, Some(agent.id), 7).await.expect("ledger summary frontier default");
        assert_eq!(summary_after_haiku.scaffold_ab.len(), 1);
        assert_eq!(summary_after_haiku.scaffold_ab[0].quests, 1);

        let agent_usage = store.agent_usage(agent.id, 7).await.expect("agent usage");
        assert_eq!(agent_usage.prefix.len(), 2);
        assert_eq!(agent_usage.wakes.len(), 1);
        assert_eq!(agent_usage.scaffold_ab.len(), 1);
        assert_eq!(agent_usage.scaffold_ab[0].quests, 1);

        let report = store.usage_report(uid, org, Some(agent.id), 7).await.expect("usage report");
        let rendered = crate::usage::render(&report);
        assert!(rendered.contains("Prompt prefix breakdown"), "{rendered}");
        assert!(rendered.contains("Wakes by cause and outcome"), "{rendered}");
        assert!(rendered.contains("Prompt scaffold A/B"), "{rendered}");
        let rule = store
            .create_rule(Some(uid), Some(crate::orgs::DEFAULT_ORG), "allow", "Run cargo test in acme org repos")
            .await
            .expect("create rule");
        let rule = store
            .set_rule_repos(rule.id, uid, crate::orgs::DEFAULT_ORG, false, &["acme/*".to_string()])
            .await
            .expect("set repos")
            .expect("rule present");
        let rule = store
            .set_rule_task_kinds(rule.id, uid, crate::orgs::DEFAULT_ORG, false, &["review".to_string()])
            .await
            .expect("set task_kinds")
            .expect("rule present");
        assert_eq!(rule.github_repos, vec!["acme/*".to_string()]);
        assert_eq!(rule.task_kinds, vec!["review".to_string()]);

        let all_rules = store.rules_for(Some(uid), None).await.expect("rules_for");
        let matched_review = crate::world::rules_reaching(
            all_rules.clone(),
            &crate::world::RulePlace { agent: agent.id, teams: &[], repo: Some("acme/web"), kind: Some("review"), domains: &[] },
        );
        assert!(matched_review.iter().any(|r| r.id == rule.id));
        let matched_task = crate::world::rules_reaching(
            all_rules,
            &crate::world::RulePlace { agent: agent.id, teams: &[], repo: Some("acme/web"), kind: Some("task"), domains: &[] },
        );
        assert!(!matched_task.iter().any(|r| r.id == rule.id));

        assert!(crate::pr_actions::clean_repos(&["acme/*".to_string()]).is_err());
        assert_eq!(crate::pr_actions::clean_rule_repos(&["acme/*".to_string()]).expect("rule wildcard"), vec!["acme/*".to_string()]);

        let granted_via_wildcard = store
            .grants_repo(Some(uid), None, "acme/web", agent.id, &[])
            .await
            .expect("grants_repo wildcard");
        assert!(!granted_via_wildcard);
        store
            .set_rule_repos(rule.id, uid, crate::orgs::DEFAULT_ORG, false, &["acme/web".to_string()])
            .await
            .expect("set exact repo");
        let granted_review_only = store
            .grants_repo(Some(uid), Some(crate::orgs::DEFAULT_ORG), "acme/web", agent.id, &[])
            .await
            .expect("grants_repo review-only");
        assert!(!granted_review_only, "review-only allow rule must not grant pr_action");
        store
            .set_rule_task_kinds(rule.id, uid, crate::orgs::DEFAULT_ORG, false, &["task".to_string()])
            .await
            .expect("set task kind");
        let granted_exact = store
            .grants_repo(Some(uid), Some(crate::orgs::DEFAULT_ORG), "acme/web", agent.id, &[])
            .await
            .expect("grants_repo exact");
        assert!(granted_exact);

        let cancelled_run = store
            .create_run(crate::world::NewRun {
                session_id: session.id,
                agent_id: agent.id,
                task_id: None,
                kind: "task",
                status: "cancelled",
                fork_from: None,
                prompt: "Cancelled task",
                timeout_secs: 600,
                request: None,
            })
            .await
            .expect("create cancelled run");
        store
            .record_wake_start(NewWakeLedger {
                run_id: cancelled_run.id,
                agent_id: agent.id,
                session_id: session.id,
                task_id: None,
                role: PrefixRole::Quest,
                cli: "claude",
                model: "sonnet",
                cause: "quest",
                item_count: 1,
            })
            .await
            .expect("record cancelled wake start");
        let settled = store.settle_closed_wakes().await.expect("settle closed wakes");
        assert!(settled >= 1);
        let cancelled_outcome: String = sqlx::query_scalar("SELECT outcome FROM agent_wake_ledgers WHERE run_id = $1")
            .bind(cancelled_run.id)
            .fetch_one(&pool)
            .await
            .expect("cancelled outcome");
        assert_eq!(cancelled_outcome, "cancelled");

        sqlx::query("UPDATE run_prefix_ledgers SET created_at = NOW() - INTERVAL '95 days' WHERE run_id = $1")
            .bind(run.id)
            .execute(&pool)
            .await
            .expect("age prefix ledger");
        sqlx::query("UPDATE agent_wake_ledgers SET created_at = NOW() - INTERVAL '95 days' WHERE run_id = $1")
            .bind(cancelled_run.id)
            .execute(&pool)
            .await
            .expect("age wake ledger");
        let (pruned_prefix, pruned_wakes) = store.prune_ledgers(LEDGER_RETENTION_DAYS).await.expect("prune ledgers");
        assert!(pruned_prefix >= 1 && pruned_wakes >= 1);
        let kept_recent: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_wake_ledgers WHERE run_id = $1")
            .bind(run.id)
            .fetch_one(&pool)
            .await
            .expect("recent wake kept");
        assert_eq!(kept_recent, 1);
    }

    #[test]
    fn model_tier_and_scaffold_ab_selection() {
        use crate::starter_team::{is_frontier_model, model_tier, ModelTier, CLAUDE_FRONTIER_SUBSTRINGS, FRONTIER_SUBSTRINGS};

        for prefix in CLAUDE_FRONTIER_SUBSTRINGS {
            assert!(FRONTIER_SUBSTRINGS.contains(prefix), "{prefix} missing from FRONTIER_SUBSTRINGS");
        }
        assert_eq!(ScaffoldMode::default(), ScaffoldMode::Frontier);
        assert_eq!(ScaffoldMode::parse("standard"), Some(ScaffoldMode::Standard));
        assert_eq!(ScaffoldMode::parse("lean"), Some(ScaffoldMode::Frontier));
        assert_eq!(ScaffoldMode::parse("frontier"), Some(ScaffoldMode::Frontier));
        assert_eq!(ScaffoldMode::parse("ab"), Some(ScaffoldMode::Ab));

        for model in ["opus", "claude-opus-4-6", "sonnet", "claude-sonnet-4-5", "claude-sonnet-5-5", "fable", "claude-fable-5-1", "mythos", "claude-mythos-5", "gpt-5.4", "gpt-5.3-codex", "google-vertex/gemini-4-neon", "gemini-3-pro", "o3", "openai/o4", "fal/kimi-k3", "composer-2.5"] {
            assert_eq!(model_tier(model), ModelTier::Frontier, "{model}");
            assert!(is_frontier_model(model), "{model}");
            assert_eq!(choose_prompt_scaffold(ScaffoldMode::default(), model, Uuid::nil()), (PromptScaffold::Frontier, ModelTier::Frontier), "{model}");
        }
        for model in ["haiku", "claude-haiku-4-5", "gpt-5.4-mini", "gpt-5-codex-mini", "gemini-3-flash", "gemini-2.5-flash-lite", "o3-mini", "o4-mini", "deepseek-r1:free", "auto", "default", "", "qwen-2.5-7b"] {
            assert_eq!(model_tier(model), ModelTier::Standard, "{model}");
            assert!(!is_frontier_model(model), "{model}");
            assert_eq!(choose_prompt_scaffold(ScaffoldMode::default(), model, Uuid::nil()), (PromptScaffold::Standard, ModelTier::Standard), "{model}");
        }

        let task = Uuid::parse_str("785c9c11-25aa-4cd7-8e61-5cae7e176e4f").unwrap();
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Standard, "opus", task), (PromptScaffold::Standard, ModelTier::Frontier));
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Frontier, "opus", task), (PromptScaffold::Frontier, ModelTier::Frontier));
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Frontier, "fable", task), (PromptScaffold::Frontier, ModelTier::Frontier));
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Frontier, "mythos", task), (PromptScaffold::Frontier, ModelTier::Frontier));
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Frontier, "haiku", task), (PromptScaffold::Standard, ModelTier::Standard));
        assert_eq!(choose_prompt_scaffold(ScaffoldMode::Ab, "gpt-5.4-mini", task), (PromptScaffold::Standard, ModelTier::Standard));

        let first = choose_prompt_scaffold(ScaffoldMode::Ab, "opus", task);
        assert_eq!(first, choose_prompt_scaffold(ScaffoldMode::Ab, "opus", task));
        let mut frontier_count = 0usize;
        for i in 0u128..200 {
            let id = Uuid::from_u128(0x019a_0000_0000_7000_8000_0000_0000_0000 + i);
            if choose_prompt_scaffold(ScaffoldMode::Ab, "opus", id).0 == PromptScaffold::Frontier {
                frontier_count += 1;
            }
        }
        assert!((70..=130).contains(&frontier_count), "expected ~50/50 split, got {frontier_count}/200");
    }

    #[test]
    fn run_meter_formats_factual_fields_and_omits_unknowns() {
        let full = RunMeter {
            tool_calls: Some(4),
            context_pct: Some(28),
            compaction_active: false,
            cost_usd: Some(0.42),
            elapsed_secs: Some(372),
            timeout_secs: Some(3600),
            budget_left_usd: Some(4.58),
            wakes_left: Some(6),
            ..Default::default()
        };
        assert_eq!(
            format_meter(&full).as_deref(),
            Some("[meter: 4 tools · ctx 28% · $0.42 · 6m12s/60m · budget $4.58 / 6 wakes left]")
        );

        let compacted = RunMeter {
            tool_calls: Some(12),
            context_pct: Some(68),
            compaction_active: true,
            cost_usd: Some(0.42),
            elapsed_secs: Some(720),
            timeout_secs: Some(3600),
            budget_left_usd: Some(14.58),
            wakes_left: Some(7),
            ..Default::default()
        };
        assert_eq!(
            format_meter(&compacted).as_deref(),
            Some("[meter: 12 tools · $0.42 · 12m/60m · budget $14.58 / 7 wakes left]")
        );

        let partial = RunMeter {
            tool_calls: Some(1),
            context_pct: Some(0),
            compaction_active: true,
            cost_usd: Some(0.0),
            elapsed_secs: Some(45),
            timeout_secs: None,
            budget_left_usd: Some(15.0),
            wakes_left: Some(1),
            ..Default::default()
        };
        assert_eq!(
            format_meter(&partial).as_deref(),
            Some("[meter: 1 tool · 45s · budget $15.00 / 1 wake left]")
        );

        let long = RunMeter {
            tool_calls: Some(12),
            context_pct: Some(105),
            compaction_active: false,
            cost_usd: Some(0.0042),
            elapsed_secs: Some(3900),
            timeout_secs: Some(7200),
            budget_left_usd: None,
            wakes_left: None,
            ..Default::default()
        };
        assert_eq!(
            format_meter(&long).as_deref(),
            Some("[meter: 12 tools · ctx 100% · $0.0042 · 1h05m/2h]")
        );

        assert_eq!(format_meter(&RunMeter::default()), None);
    }

    #[test]
    fn meter_emission_cadence_suppresses_noise_until_threshold_or_pressure() {
        let calm = RunMeter {
            tool_calls: Some(5),
            context_pct: Some(85),
            compaction_active: true,
            cost_usd: Some(0.20),
            elapsed_secs: Some(60),
            timeout_secs: Some(3600),
            budget_left_usd: Some(14.80),
            wakes_left: Some(7),
            ..Default::default()
        };
        assert!(!meter_under_pressure(&calm));
        assert!(should_emit_meter(&calm, None, None));
        assert!(!should_emit_meter(&calm, Some(5), Some(15)));
        assert!(should_emit_meter(&calm, Some(5), Some(125)));
        let ten_more = RunMeter { tool_calls: Some(15), ..calm.clone() };
        assert!(should_emit_meter(&ten_more, Some(5), Some(20)));

        let low_time = RunMeter { elapsed_secs: Some(3100), ..calm.clone() };
        assert!(meter_under_pressure(&low_time));
        assert!(!should_emit_meter(&low_time, Some(5), Some(10)));
        assert!(should_emit_meter(&low_time, Some(5), Some(35)));
    }

    #[test]
    fn scaffold_ab_aggregates_metrics_and_respects_frontier_filter() {
        let samples = vec![
            ScaffoldSample {
                scaffold: "frontier".into(),
                model: "opus".into(),
                recorded_tier: Some("frontier".into()),
                runs: 1,
                total_prefix_tokens: 4_000,
                total_template_tokens: 580,
                quest_cost_usd: 0.80,
                quest_wakes: 1,
                outcome: "done".into(),
            },
            ScaffoldSample {
                scaffold: "frontier".into(),
                model: "google-vertex/gemini-4-neon".into(),
                recorded_tier: None,
                runs: 2,
                total_prefix_tokens: 8_600,
                total_template_tokens: 1_160,
                quest_cost_usd: 1.20,
                quest_wakes: 3,
                outcome: "other".into(),
            },
            ScaffoldSample {
                scaffold: "standard".into(),
                model: "opus".into(),
                recorded_tier: Some("frontier".into()),
                runs: 1,
                total_prefix_tokens: 6_000,
                total_template_tokens: 1_800,
                quest_cost_usd: 1.50,
                quest_wakes: 2,
                outcome: "failed".into(),
            },
            ScaffoldSample {
                scaffold: "standard".into(),
                model: "haiku".into(),
                recorded_tier: Some("standard".into()),
                runs: 1,
                total_prefix_tokens: 5_000,
                total_template_tokens: 1_800,
                quest_cost_usd: 0.10,
                quest_wakes: 1,
                outcome: "done".into(),
            },
        ];

        let all = aggregate_scaffold_comparison(&samples, false);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].scaffold, "frontier");
        assert_eq!((all[0].quests, all[0].runs), (2, 3));
        assert_eq!((all[0].avg_prefix_tokens, all[0].avg_template_tokens), (4_200, 580));
        assert!((all[0].avg_cost_usd - 1.00).abs() < 1e-9);
        assert!((all[0].avg_wakes - 2.0).abs() < 1e-9);
        assert_eq!((all[0].done_quests, all[0].failed_quests, all[0].pass_rate), (1, 0, Some(1.0)));

        assert_eq!(all[1].scaffold, "standard");
        assert_eq!((all[1].quests, all[1].runs), (2, 2));
        assert!((all[1].avg_cost_usd - 0.80).abs() < 1e-9);
        assert_eq!((all[1].done_quests, all[1].failed_quests, all[1].pass_rate), (1, 1, Some(0.5)));

        let frontier_only = aggregate_scaffold_comparison(&samples, true);
        assert_eq!(frontier_only.len(), 2);
        assert_eq!(frontier_only[1].scaffold, "standard");
        assert_eq!(frontier_only[1].quests, 1);
        assert!((frontier_only[1].avg_cost_usd - 1.50).abs() < 1e-9);
        assert_eq!(frontier_only[1].pass_rate, Some(0.0));
    }
}
