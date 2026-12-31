use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

use crate::world::{notify_run_channels, AgentSession, NewEvent, ReviewerChoice, WorldStore};

pub const MIN_DEADLINE_MINUTES: u32 = 5;
pub const MAX_DEADLINE_MINUTES: u32 = 1440;
pub const DEFAULT_DEADLINE_MINUTES: u32 = 120;
pub const MAX_EXTEND_MINUTES: i32 = 1440;
pub const LEDGER_MAX_CHARS: usize = 4_000;
pub const PERSISTENT_CONTEXT_ROTATE_PCT: i64 = 65;
pub const ASSUMPTION_CHALLENGE_STREAK: usize = 2;
pub const SOFT_SLICE_STEER_PCT: u64 = 85;
pub const SOFT_DEADLINE_STEER_PCT: u64 = 90;
pub const PERSISTENT_ATTEMPT_NUDGE: &str = "persistent_attempt";
pub const OUTCOMES: [&str; 4] = ["improved", "regressed", "blocked", "inconclusive"];
pub const EVAL_VERDICTS: [&str; 4] = ["improved", "within_noise", "overfit", "below_floor"];
pub const EVAL_STALL_BUCKET_STREAK: usize = 2;
pub const MAX_VERIFY_COMMAND_CHARS: usize = 1_000;
pub const MAX_TEXT_FIELD_CHARS: usize = 2_000;
pub const MAX_LIST_ITEMS: usize = 32;
pub const MAX_ESCALATION_CHAIN: usize = 6;

type CheckpointTaskRow = (Option<Uuid>, Option<DateTime<Utc>>, Option<i32>);
type SwitchTaskRow = (String, Option<Uuid>, Option<String>, Option<String>);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistentConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_attempts: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_interval_mins: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub escalation_chain: Vec<ReviewerChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_minutes: Option<u32>,
}

impl PersistentConfig {
    pub fn from_value(value: &Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }

    pub fn validate(&self) -> std::result::Result<(), String> {
        if let Some(min) = self.min_attempts {
            if !(1..=50).contains(&min) {
                return Err("min_attempts must be between 1 and 50".into());
            }
        }
        if let Some(max) = self.max_attempts {
            if !(1..=100).contains(&max) {
                return Err("max_attempts must be between 1 and 100".into());
            }
        }
        if let (Some(min), Some(max)) = (self.min_attempts, self.max_attempts) {
            if min > max {
                return Err("min_attempts cannot exceed max_attempts".into());
            }
        }
        if let Some(interval) = self.checkpoint_interval_mins {
            if !(1..=240).contains(&interval) {
                return Err("checkpoint_interval_mins must be between 1 and 240".into());
            }
        }
        if let Some(score) = self.target_score {
            if !score.is_finite() {
                return Err("target_score must be a finite number".into());
            }
        }
        if self.escalation_chain.len() > MAX_ESCALATION_CHAIN {
            return Err(format!("escalation_chain supports at most {MAX_ESCALATION_CHAIN} steps"));
        }
        for step in &self.escalation_chain {
            if step.model.trim().is_empty() {
                return Err("each escalation_chain entry must name a model".into());
            }
        }
        if let Some(effort) = self.reasoning_effort.as_deref() {
            let trimmed = effort.trim();
            if !matches!(trimmed, "low" | "medium" | "high" | "max" | "xhigh") {
                return Err("reasoning_effort must be low, medium, high, max or xhigh".into());
            }
        }
        if let Some(mins) = self.deadline_minutes {
            if !(MIN_DEADLINE_MINUTES..=MAX_DEADLINE_MINUTES).contains(&mins) {
                return Err(format!(
                    "deadline_minutes must be between {MIN_DEADLINE_MINUTES} and {MAX_DEADLINE_MINUTES}"
                ));
            }
        }
        Ok(())
    }

    pub fn effective_min_attempts(&self) -> i32 {
        self.min_attempts.unwrap_or(1).max(1)
    }

    pub fn effective_max_attempts(&self) -> i32 {
        self.max_attempts.unwrap_or(20).max(self.effective_min_attempts())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintCheck {
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ConstraintCheck {
    pub fn normalized(self) -> Self {
        let status = match self.status.trim().to_lowercase().as_str() {
            "pass" | "passed" | "ok" | "true" => "pass",
            "fail" | "failed" | "error" | "false" => "fail",
            "pending" | "running" => "pending",
            _ => "unknown",
        };
        Self {
            name: clip_text(self.name.trim(), 160),
            status: status.to_string(),
            detail: self
                .detail
                .map(|d| clip_text(d.trim(), 400))
                .filter(|d| !d.is_empty()),
        }
    }

    pub fn is_pass(&self) -> bool {
        self.status == "pass"
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningState {
    pub task_id: Uuid,
    pub session_id: Option<Uuid>,
    pub revision: i32,
    pub deadline_at: Option<DateTime<Utc>>,
    pub paused_remaining_secs: Option<i32>,
    pub best_attempt_id: Option<Uuid>,
    pub best_score: Option<f64>,
    pub best_git_sha: Option<String>,
    pub hypothesis: String,
    pub pinned_guidance: String,
    pub open_questions: Vec<String>,
    pub dead_ends: Vec<String>,
    pub constraints_status: Vec<ConstraintCheck>,
    pub next_plan: String,
    pub updated_by_cli: Option<String>,
    pub updated_by_model: Option<String>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_eval_verdict: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningAttempt {
    pub id: Uuid,
    pub task_id: Uuid,
    pub session_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub attempt_num: i32,
    pub cli: String,
    pub model: String,
    pub hypothesis: String,
    pub approach: String,
    pub outcome: String,
    pub score: Option<f64>,
    pub checks_summary: Vec<ConstraintCheck>,
    pub git_sha: Option<String>,
    pub key_learning: String,
    pub cost_usd: f64,
    pub duration_secs: i32,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_verdict: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistentSummary {
    pub attempt_num: i32,
    pub deadline_at: Option<DateTime<Utc>>,
    pub paused_remaining_secs: Option<i32>,
    pub best_score: Option<f64>,
    pub best_git_sha: Option<String>,
    pub checks_passed: i32,
    pub checks_total: i32,
    pub active_cli: Option<String>,
    pub active_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_verdict: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningLedgerResponse {
    pub state: ReasoningState,
    pub attempts: Vec<ReasoningAttempt>,
    pub persistent_mode: bool,
    pub verify_command: Option<String>,
    pub persistent_config: PersistentConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReasoningCheckpointInput {
    #[serde(default)]
    pub clock_only: bool,
    #[serde(default)]
    pub hypothesis: Option<String>,
    #[serde(default)]
    pub approach: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub train_score: Option<f64>,
    #[serde(default)]
    pub test_score: Option<f64>,
    #[serde(default)]
    pub noise_band: Option<f64>,
    #[serde(default)]
    pub quality_floor: Option<f64>,
    #[serde(default)]
    pub git_sha: Option<String>,
    #[serde(default)]
    pub dead_ends: Option<Vec<String>>,
    #[serde(default)]
    pub open_questions: Option<Vec<String>>,
    #[serde(default)]
    pub constraints_status: Option<Vec<ConstraintCheck>>,
    #[serde(default)]
    pub next_plan: Option<String>,
    #[serde(default)]
    pub key_learning: Option<String>,
    #[serde(default)]
    pub checks_summary: Option<Vec<ConstraintCheck>>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub duration_secs: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningClockReadout {
    pub now_utc: DateTime<Utc>,
    pub deadline_utc: Option<DateTime<Utc>>,
    pub remaining_secs: Option<i64>,
    pub paused: bool,
    pub attempt_num: i32,
    pub best_score: Option<f64>,
    pub best_git_sha: Option<String>,
    pub budget_left_usd: Option<f64>,
    pub wakes_left: Option<i64>,
    pub revision: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_guidance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub should_revert: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_bucket_recommended: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReasoningPatch {
    #[serde(default)]
    pub hypothesis: Option<String>,
    #[serde(default)]
    pub pinned_guidance: Option<String>,
    #[serde(default)]
    pub dead_ends: Option<Vec<String>>,
    #[serde(default)]
    pub open_questions: Option<Vec<String>>,
    #[serde(default)]
    pub constraints_status: Option<Vec<ConstraintCheck>>,
    #[serde(default)]
    pub next_plan: Option<String>,
    #[serde(default)]
    pub extend_minutes: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchExecutorResult {
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub cli: String,
    pub model: String,
    pub same_cli: bool,
    pub revision: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredEvalState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    best_train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    best_test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latest_verdict: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredEvalMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    train_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    noise_band: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quality_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verdict: Option<String>,
}

fn parse_eval_state(value: &Value) -> StoredEvalState {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

fn parse_eval_metrics(value: &Value) -> StoredEvalMetrics {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
pub struct EvalEvaluation {
    pub verdict: &'static str,
    pub should_revert: bool,
    pub guidance: String,
    pub effective_noise_band: Option<f64>,
    pub effective_quality_floor: Option<f64>,
}

pub fn evaluate_eval_checkpoint(
    train_score: Option<f64>,
    test_score: Option<f64>,
    best_train_score: Option<f64>,
    best_test_score: Option<f64>,
    noise_band: Option<f64>,
    quality_floor: Option<f64>,
) -> std::result::Result<Option<EvalEvaluation>, String> {
    if let Some(v) = train_score {
        if !v.is_finite() {
            return Err("train_score must be a finite number".into());
        }
    }
    if let Some(v) = test_score {
        if !v.is_finite() {
            return Err("test_score must be a finite number".into());
        }
    }
    if let Some(v) = noise_band {
        if !v.is_finite() || v < 0.0 {
            return Err("noise_band must be a finite non-negative number".into());
        }
    }
    if let Some(v) = quality_floor {
        if !v.is_finite() {
            return Err("quality_floor must be a finite number".into());
        }
    }
    let Some(test) = test_score else {
        return Ok(None);
    };
    let eps = 1e-9;
    if let Some(floor) = quality_floor {
        if test + eps < floor {
            return Ok(Some(EvalEvaluation {
                verdict: "below_floor",
                should_revert: true,
                guidance: format!(
                    "Held-out test score ({test:.3}) dropped below quality_floor ({floor:.3}). Revert this change to your previous best commit before testing another hypothesis."
                ),
                effective_noise_band: noise_band,
                effective_quality_floor: quality_floor,
            }));
        }
    }
    let Some(prev_best_test) = best_test_score else {
        return Ok(Some(EvalEvaluation {
            verdict: "improved",
            should_revert: false,
            guidance: format!(
                "Baseline eval recorded on held-out test ({test:.3}). Keep this as your reference commit and test one isolated change per round."
            ),
            effective_noise_band: noise_band,
            effective_quality_floor: quality_floor,
        }));
    };
    let band = noise_band.unwrap_or(0.0).max(0.0);
    let test_delta = test - prev_best_test;
    if test_delta > band + eps {
        return Ok(Some(EvalEvaluation {
            verdict: "improved",
            should_revert: false,
            guidance: format!(
                "Held-out test improved by {test_delta:+.3} ({prev_best_test:.3} -> {test:.3}, exceeds noise band {band:.3}). Keep this commit as the new best baseline."
            ),
            effective_noise_band: noise_band,
            effective_quality_floor: quality_floor,
        }));
    }
    let train_improved = match (train_score, best_train_score) {
        (Some(tr), Some(prev_tr)) => tr - prev_tr > band + eps,
        _ => false,
    };
    if train_improved {
        let tr = train_score.unwrap_or_default();
        let prev_tr = best_train_score.unwrap_or_default();
        return Ok(Some(EvalEvaluation {
            verdict: "overfit",
            should_revert: true,
            guidance: format!(
                "Overfit detected: train improved ({prev_tr:.3} -> {tr:.3}) while held-out test stayed flat or dropped ({prev_best_test:.3} -> {test:.3}, delta {test_delta:+.3}, noise band {band:.3}). Revert this edit and fix the general root cause on train failures instead of case-fitting."
            ),
            effective_noise_band: noise_band,
            effective_quality_floor: quality_floor,
        }));
    }
    let guidance = if test_delta < -(band + eps) {
        format!(
            "Held-out test regressed by {test_delta:+.3} ({prev_best_test:.3} -> {test:.3}, noise band {band:.3}). Revert this edit before testing a different hypothesis."
        )
    } else {
        format!(
            "Held-out test delta ({test_delta:+.3}) is within the noise band ({band:.3}). Revert this edit so noisy churn does not accumulate."
        )
    };
    Ok(Some(EvalEvaluation {
        verdict: "within_noise",
        should_revert: true,
        guidance,
        effective_noise_band: noise_band,
        effective_quality_floor: quality_floor,
    }))
}

pub fn consecutive_eval_stall(attempts: &[ReasoningAttempt]) -> usize {
    let mut streak = 0usize;
    for attempt in attempts.iter().rev() {
        match attempt.eval_verdict.as_deref() {
            Some("improved") => break,
            Some("within_noise" | "overfit" | "below_floor") => streak += 1,
            _ => {}
        }
    }
    streak
}

#[derive(Debug, Clone, FromRow)]
struct ReasoningStateRow {
    task_id: Uuid,
    session_id: Option<Uuid>,
    revision: i32,
    deadline_at: Option<DateTime<Utc>>,
    paused_remaining_secs: Option<i32>,
    best_attempt_id: Option<Uuid>,
    best_score: Option<f64>,
    best_git_sha: Option<String>,
    hypothesis: String,
    pinned_guidance: String,
    open_questions: Value,
    dead_ends: Value,
    constraints_status: Value,
    next_plan: String,
    updated_by_cli: Option<String>,
    updated_by_model: Option<String>,
    updated_at: DateTime<Utc>,
    eval_state: Value,
}

impl From<ReasoningStateRow> for ReasoningState {
    fn from(row: ReasoningStateRow) -> Self {
        let eval = parse_eval_state(&row.eval_state);
        Self {
            task_id: row.task_id,
            session_id: row.session_id,
            revision: row.revision,
            deadline_at: row.deadline_at,
            paused_remaining_secs: row.paused_remaining_secs,
            best_attempt_id: row.best_attempt_id,
            best_score: row.best_score,
            best_git_sha: row.best_git_sha,
            hypothesis: row.hypothesis,
            pinned_guidance: row.pinned_guidance,
            open_questions: parse_string_list(&row.open_questions),
            dead_ends: parse_string_list(&row.dead_ends),
            constraints_status: parse_constraints(&row.constraints_status),
            next_plan: row.next_plan,
            updated_by_cli: row.updated_by_cli,
            updated_by_model: row.updated_by_model,
            updated_at: row.updated_at,
            best_train_score: eval.best_train_score,
            best_test_score: eval.best_test_score,
            noise_band: eval.noise_band,
            quality_floor: eval.quality_floor,
            latest_eval_verdict: eval.latest_verdict,
        }
    }
}

#[derive(Debug, Clone, FromRow)]
struct ReasoningAttemptRow {
    id: Uuid,
    task_id: Uuid,
    session_id: Option<Uuid>,
    run_id: Option<Uuid>,
    attempt_num: i32,
    cli: String,
    model: String,
    hypothesis: String,
    approach: String,
    outcome: String,
    score: Option<f64>,
    checks_summary: Value,
    git_sha: Option<String>,
    key_learning: String,
    cost_usd: f64,
    duration_secs: i32,
    created_at: DateTime<Utc>,
    eval_metrics: Value,
}

impl From<ReasoningAttemptRow> for ReasoningAttempt {
    fn from(row: ReasoningAttemptRow) -> Self {
        let eval = parse_eval_metrics(&row.eval_metrics);
        Self {
            id: row.id,
            task_id: row.task_id,
            session_id: row.session_id,
            run_id: row.run_id,
            attempt_num: row.attempt_num,
            cli: row.cli,
            model: row.model,
            hypothesis: row.hypothesis,
            approach: row.approach,
            outcome: row.outcome,
            score: row.score,
            checks_summary: parse_constraints(&row.checks_summary),
            git_sha: row.git_sha,
            key_learning: row.key_learning,
            cost_usd: row.cost_usd,
            duration_secs: row.duration_secs,
            created_at: row.created_at,
            train_score: eval.train_score,
            test_score: eval.test_score,
            noise_band: eval.noise_band,
            quality_floor: eval.quality_floor,
            eval_verdict: eval.verdict,
        }
    }
}

#[derive(Debug, Clone, FromRow)]
struct PersistentTaskRow {
    persistent_mode: bool,
    persistent_deadline_at: Option<DateTime<Utc>>,
    persistent_paused_remaining_secs: Option<i32>,
    verify_command: Option<String>,
    persistent_config: Value,
    assigned_agent_id: Option<Uuid>,
}

#[derive(Debug, Clone, FromRow)]
struct SummaryRow {
    task_id: Uuid,
    deadline_at: Option<DateTime<Utc>>,
    paused_remaining_secs: Option<i32>,
    best_score: Option<f64>,
    best_git_sha: Option<String>,
    constraints_status: Option<Value>,
    attempt_num: i32,
    active_cli: Option<String>,
    active_model: Option<String>,
    eval_state: Option<Value>,
}

fn parse_string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn parse_constraints(value: &Value) -> Vec<ConstraintCheck> {
    serde_json::from_value::<Vec<ConstraintCheck>>(value.clone())
        .unwrap_or_default()
        .into_iter()
        .map(ConstraintCheck::normalized)
        .filter(|c| !c.name.is_empty())
        .collect()
}

fn clean_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in items {
        let trimmed = clip_text(raw.trim(), 300);
        if !trimmed.is_empty() && !out.contains(&trimmed) {
            out.push(trimmed);
            if out.len() >= MAX_LIST_ITEMS {
                break;
            }
        }
    }
    out
}

fn clean_constraints(items: Vec<ConstraintCheck>) -> Vec<ConstraintCheck> {
    let mut out: Vec<ConstraintCheck> = Vec::new();
    for raw in items {
        let norm = raw.normalized();
        if norm.name.is_empty() {
            continue;
        }
        if let Some(slot) = out.iter_mut().find(|existing| existing.name.eq_ignore_ascii_case(&norm.name)) {
            *slot = norm;
        } else if out.len() < MAX_LIST_ITEMS {
            out.push(norm);
        }
    }
    out
}

fn clip_text(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        text.to_string()
    } else {
        let keep = max.saturating_sub(3);
        format!("{}...", text.chars().take(keep).collect::<String>())
    }
}

pub fn validate_outcome(raw: &str) -> std::result::Result<&'static str, String> {
    let lower = raw.trim().to_lowercase();
    OUTCOMES
        .iter()
        .copied()
        .find(|allowed| *allowed == lower)
        .ok_or_else(|| format!("outcome must be one of: {}", OUTCOMES.join(", ")))
}

pub fn validate_verify_command(raw: &str) -> std::result::Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("verify_command cannot be empty".into());
    }
    if trimmed.chars().count() > MAX_VERIFY_COMMAND_CHARS {
        return Err(format!("verify_command must be at most {MAX_VERIFY_COMMAND_CHARS} characters"));
    }
    if trimmed.contains('\0') {
        return Err("verify_command cannot contain NUL bytes".into());
    }
    Ok(trimmed.to_string())
}

pub fn remaining_deadline_secs(
    deadline_at: Option<DateTime<Utc>>,
    paused_remaining_secs: Option<i32>,
    now: DateTime<Utc>,
) -> (Option<i64>, bool) {
    if let Some(paused) = paused_remaining_secs {
        return (Some(i64::from(paused.max(0))), true);
    }
    match deadline_at {
        Some(deadline) => (Some((deadline - now).num_seconds().max(0)), false),
        None => (None, false),
    }
}

pub fn consecutive_non_improving(attempts: &[ReasoningAttempt]) -> usize {
    let mut streak = 0usize;
    for attempt in attempts.iter().rev() {
        if attempt.outcome == "improved" {
            break;
        }
        streak += 1;
    }
    streak
}

pub fn next_escalation_step<'a>(
    chain: &'a [ReviewerChoice],
    current_cli: &str,
    current_model: &str,
) -> Option<&'a ReviewerChoice> {
    if chain.is_empty() {
        return None;
    }
    let matches_step = |c: &ReviewerChoice| {
        let cli_match = c.cli.as_deref().is_none_or(|cli| cli.eq_ignore_ascii_case(current_cli));
        cli_match && c.model.eq_ignore_ascii_case(current_model)
    };
    if let Some(pos) = chain.iter().position(matches_step) {
        return chain.get(pos + 1);
    }
    chain.iter().find(|c| !matches_step(c))
}

pub fn format_duration_compact(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn render_reasoning_ledger(
    state: &ReasoningState,
    attempts: &[ReasoningAttempt],
    now: DateTime<Utc>,
) -> String {
    let mut sections: Vec<String> = Vec::new();
    let (remaining, paused) = remaining_deadline_secs(state.deadline_at, state.paused_remaining_secs, now);
    let mut header = vec![format!("Revision: {}", state.revision), format!("Attempts recorded: {}", attempts.len())];
    if let Some(secs) = remaining {
        if paused {
            header.push(format!("Clock: paused ({} left)", format_duration_compact(secs)));
        } else {
            header.push(format!("Clock: {} left", format_duration_compact(secs)));
        }
    }
    if let Some(sha) = state.best_git_sha.as_deref().filter(|s| !s.is_empty()) {
        let short_sha: String = sha.chars().take(12).collect();
        match state.best_score {
            Some(score) => header.push(format!("Best: {short_sha} (score {score:.3})")),
            None => header.push(format!("Best: {short_sha}")),
        }
    } else if let Some(score) = state.best_score {
        header.push(format!("Best score: {score:.3}"));
    }
    let mut eval_parts: Vec<String> = Vec::new();
    if let Some(t) = state.best_test_score {
        eval_parts.push(format!("test {t:.3}"));
    }
    if let Some(tr) = state.best_train_score {
        eval_parts.push(format!("train {tr:.3}"));
    }
    if let Some(band) = state.noise_band {
        eval_parts.push(format!("noise +/-{band:.3}"));
    }
    if let Some(floor) = state.quality_floor {
        eval_parts.push(format!("floor {floor:.3}"));
    }
    if let Some(verdict) = state.latest_eval_verdict.as_deref() {
        eval_parts.push(format!("verdict {verdict}"));
    }
    if !eval_parts.is_empty() {
        header.push(format!("Eval: {}", eval_parts.join(", ")));
    }
    sections.push(header.join(" | "));
    if !state.pinned_guidance.trim().is_empty() {
        sections.push(format!("Pinned owner guidance: {}", clip_text(state.pinned_guidance.trim(), 500)));
    }
    if !state.hypothesis.trim().is_empty() {
        sections.push(format!("Current hypothesis: {}", clip_text(state.hypothesis.trim(), 600)));
    }
    if !state.next_plan.trim().is_empty() {
        sections.push(format!("Next plan: {}", clip_text(state.next_plan.trim(), 500)));
    }
    if !state.constraints_status.is_empty() {
        let lines: Vec<String> = state
            .constraints_status
            .iter()
            .take(10)
            .map(|c| match c.detail.as_deref() {
                Some(detail) => format!("- [{}] {}: {}", c.status, c.name, clip_text(detail, 120)),
                None => format!("- [{}] {}", c.status, c.name),
            })
            .collect();
        sections.push(format!("Constraints:\n{}", lines.join("\n")));
    }
    if !state.dead_ends.is_empty() {
        let lines: Vec<String> = state
            .dead_ends
            .iter()
            .take(10)
            .map(|d| format!("- {}", clip_text(d, 180)))
            .collect();
        sections.push(format!("Ruled-out dead ends (do not repeat):\n{}", lines.join("\n")));
    }
    if !state.open_questions.is_empty() {
        let lines: Vec<String> = state
            .open_questions
            .iter()
            .take(6)
            .map(|q| format!("- {}", clip_text(q, 160)))
            .collect();
        sections.push(format!("Open questions:\n{}", lines.join("\n")));
    }
    if !attempts.is_empty() {
        let recent: Vec<String> = attempts
            .iter()
            .rev()
            .take(5)
            .rev()
            .map(|a| {
                let model = if a.model.is_empty() { a.cli.as_str() } else { a.model.as_str() };
                let score = a.score.map(|s| format!(" score={s:.3}")).unwrap_or_default();
                let train = a.train_score.map(|s| format!(" train={s:.3}")).unwrap_or_default();
                let test = a.test_score.map(|s| format!(" test={s:.3}")).unwrap_or_default();
                let verdict = a
                    .eval_verdict
                    .as_deref()
                    .map(|v| format!(" verdict={v}"))
                    .unwrap_or_default();
                let sha = a
                    .git_sha
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" sha={}", s.chars().take(8).collect::<String>()))
                    .unwrap_or_default();
                let learning = if a.key_learning.trim().is_empty() {
                    clip_text(a.approach.trim(), 140)
                } else {
                    clip_text(a.key_learning.trim(), 140)
                };
                format!("- #{} [{} | {model}{score}{train}{test}{verdict}{sha}]: {learning}", a.attempt_num, a.outcome)
            })
            .collect();
        sections.push(format!("Recent attempts:\n{}", recent.join("\n")));
    }
    clip_text(&sections.join("\n"), LEDGER_MAX_CHARS)
}

pub fn assumption_challenge_nudge(attempts: &[ReasoningAttempt], dead_ends: &[String]) -> String {
    let eval_stall = consecutive_eval_stall(attempts);
    let mut lines = if eval_stall >= EVAL_STALL_BUCKET_STREAK {
        vec![
            "[persistent reasoning: eval stall - bucket train failures]".to_string(),
            format!(
                "The last {eval_stall} eval rounds produced no held-out test gain above the noise band. Pause edits, bucket the remaining train-split failures by root cause (never inspect held-out test inputs), and switch to a new structural hypothesis."
            ),
        ]
    } else {
        vec![
            "[persistent reasoning: challenge your assumptions]".to_string(),
            "The last two or more attempts did not improve the result. Stop patching the same idea. Question your core assumption, check the evidence directly, and choose a materially different approach.".to_string(),
        ]
    };
    let recent: Vec<String> = attempts
        .iter()
        .rev()
        .take(4)
        .rev()
        .map(|a| {
            let detail = if !a.key_learning.trim().is_empty() {
                a.key_learning.trim()
            } else {
                a.approach.trim()
            };
            let eval_tag = match (a.train_score, a.test_score, a.eval_verdict.as_deref()) {
                (Some(tr), Some(te), Some(v)) => format!(" | train={tr:.3} test={te:.3} {v}"),
                (None, Some(te), Some(v)) => format!(" | test={te:.3} {v}"),
                (_, _, Some(v)) => format!(" | {v}"),
                _ => String::new(),
            };
            format!("- Attempt #{} ({}{eval_tag}): {}", a.attempt_num, a.outcome, clip_text(detail, 180))
        })
        .collect();
    if !recent.is_empty() {
        lines.push("Prior attempts:".to_string());
        lines.extend(recent);
    }
    if !dead_ends.is_empty() {
        lines.push("Known dead ends:".to_string());
        lines.extend(dead_ends.iter().take(6).map(|d| format!("- {}", clip_text(d, 160))));
    }
    lines.push("Record your revised hypothesis with reasoning_checkpoint before or after testing it.".to_string());
    lines.join("\n")
}

pub fn soft_deadline_steer_text(slice_warning: bool, remaining_secs: Option<i64>) -> String {
    let time_note = remaining_secs
        .map(|s| format!(" ({} remaining)", format_duration_compact(s)))
        .unwrap_or_default();
    if slice_warning {
        format!(
            "[clock notice] This execution slice is nearing its time limit{time_note}. Finish the current verification step, call reasoning_checkpoint with your hypothesis, checks, dead ends, best git SHA, and next_plan so the next slice continues cleanly, then wrap up this slice."
        )
    } else {
        format!(
            "[deadline notice] The persistent reasoning deadline is almost reached{time_note}. Stop exploring new branches, verify your best known state, call reasoning_checkpoint with final findings, and call submit_report with your best verified result."
        )
    }
}

pub(crate) async fn pause_persistent_deadline_in(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<i32>> {
    let row: Option<(bool, Option<DateTime<Utc>>, Option<i32>)> = sqlx::query_as(
        "SELECT persistent_mode, persistent_deadline_at, persistent_paused_remaining_secs
         FROM agent_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((true, Some(deadline_at), None)) = row else {
        return Ok(None);
    };
    let remaining = (deadline_at - now).num_seconds().clamp(0, i64::from(i32::MAX)) as i32;
    sqlx::query(
        "UPDATE agent_tasks
         SET persistent_paused_remaining_secs = $2, persistent_deadline_at = NULL, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(task_id)
    .bind(remaining)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE quest_reasoning_state
         SET paused_remaining_secs = $2, deadline_at = NULL, updated_at = NOW()
         WHERE task_id = $1",
    )
    .bind(task_id)
    .bind(remaining)
    .execute(&mut **tx)
    .await?;
    Ok(Some(remaining))
}

pub(crate) async fn resume_persistent_deadline_in(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>> {
    let row: Option<(bool, Option<i32>)> = sqlx::query_as(
        "SELECT persistent_mode, persistent_paused_remaining_secs
         FROM agent_tasks WHERE id = $1 FOR UPDATE",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((true, Some(remaining))) = row else {
        return Ok(None);
    };
    let new_deadline = now + Duration::seconds(i64::from(remaining.max(0)));
    sqlx::query(
        "UPDATE agent_tasks
         SET persistent_deadline_at = $2, persistent_paused_remaining_secs = NULL, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(task_id)
    .bind(new_deadline)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE quest_reasoning_state
         SET deadline_at = $2, paused_remaining_secs = NULL, updated_at = NOW()
         WHERE task_id = $1",
    )
    .bind(task_id)
    .bind(new_deadline)
    .execute(&mut **tx)
    .await?;
    Ok(Some(new_deadline))
}

pub(crate) async fn ensure_reasoning_state_in(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    session_id: Option<Uuid>,
) -> Result<ReasoningState> {
    let task_meta: Option<(Option<DateTime<Utc>>, Option<i32>)> = sqlx::query_as(
        "SELECT persistent_deadline_at, persistent_paused_remaining_secs FROM agent_tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((deadline_at, paused_remaining_secs)) = task_meta else {
        bail!("quest not found");
    };
    let row = sqlx::query_as::<_, ReasoningStateRow>(
        "INSERT INTO quest_reasoning_state (task_id, session_id, deadline_at, paused_remaining_secs)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (task_id) DO UPDATE
           SET session_id = COALESCE(quest_reasoning_state.session_id, EXCLUDED.session_id),
               deadline_at = COALESCE(EXCLUDED.deadline_at, quest_reasoning_state.deadline_at),
               paused_remaining_secs = EXCLUDED.paused_remaining_secs
        RETURNING task_id, session_id, revision, deadline_at, paused_remaining_secs,
                  best_attempt_id, best_score, best_git_sha, hypothesis, pinned_guidance,
                  open_questions, dead_ends, constraints_status, next_plan,
                  updated_by_cli, updated_by_model, updated_at, eval_state",
    )
    .bind(task_id)
    .bind(session_id)
    .bind(deadline_at)
    .bind(paused_remaining_secs)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row.into())
}

fn count_checks(constraints: &[ConstraintCheck]) -> (i32, i32) {
    let total = constraints.len() as i32;
    let passed = constraints.iter().filter(|c| c.is_pass()).count() as i32;
    (passed, total)
}

impl WorldStore {
    pub async fn reasoning_ledger(&self, task_id: Uuid) -> Result<Option<ReasoningLedgerResponse>> {
        let task = sqlx::query_as::<_, PersistentTaskRow>(
            "SELECT persistent_mode, persistent_deadline_at, persistent_paused_remaining_secs,
                    verify_command, persistent_config, assigned_agent_id
             FROM agent_tasks WHERE id = $1",
        )
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?;
        let Some(task) = task else {
            return Ok(None);
        };
        let state_row = sqlx::query_as::<_, ReasoningStateRow>(
            "SELECT task_id, session_id, revision, deadline_at, paused_remaining_secs,
                    best_attempt_id, best_score, best_git_sha, hypothesis, pinned_guidance,
                    open_questions, dead_ends, constraints_status, next_plan,
                    updated_by_cli, updated_by_model, updated_at, eval_state
             FROM quest_reasoning_state WHERE task_id = $1",
        )
        .bind(task_id)
        .fetch_optional(self.pool())
        .await?;
        let state = match state_row {
            Some(mut row) => {
                row.deadline_at = task.persistent_deadline_at.or(row.deadline_at);
                row.paused_remaining_secs = task.persistent_paused_remaining_secs;
                ReasoningState::from(row)
            }
            None => ReasoningState {
                task_id,
                session_id: None,
                revision: 0,
                deadline_at: task.persistent_deadline_at,
                paused_remaining_secs: task.persistent_paused_remaining_secs,
                best_attempt_id: None,
                best_score: None,
                best_git_sha: None,
                hypothesis: String::new(),
                pinned_guidance: String::new(),
                open_questions: Vec::new(),
                dead_ends: Vec::new(),
                constraints_status: Vec::new(),
                next_plan: String::new(),
                updated_by_cli: None,
                updated_by_model: None,
                updated_at: Utc::now(),
                best_train_score: None,
                best_test_score: None,
                noise_band: None,
                quality_floor: None,
                latest_eval_verdict: None,
            },
        };
        let attempts = self.list_reasoning_attempts(task_id, 50).await?;
        Ok(Some(ReasoningLedgerResponse {
            state,
            attempts,
            persistent_mode: task.persistent_mode,
            verify_command: task.verify_command,
            persistent_config: PersistentConfig::from_value(&task.persistent_config),
        }))
    }

    pub async fn list_reasoning_attempts(&self, task_id: Uuid, limit: i64) -> Result<Vec<ReasoningAttempt>> {
        let rows = sqlx::query_as::<_, ReasoningAttemptRow>(
            "SELECT id, task_id, session_id, run_id, attempt_num, cli, model,
                    hypothesis, approach, outcome, score, checks_summary, git_sha,
                    key_learning, cost_usd, duration_secs, created_at, eval_metrics
             FROM quest_reasoning_attempts
             WHERE task_id = $1
             ORDER BY attempt_num DESC
             LIMIT $2",
        )
        .bind(task_id)
        .bind(limit.clamp(1, 200))
        .fetch_all(self.pool())
        .await?;
        let mut attempts: Vec<ReasoningAttempt> = rows.into_iter().map(ReasoningAttempt::from).collect();
        attempts.reverse();
        Ok(attempts)
    }

    pub async fn reasoning_ledger_text(&self, task_id: Uuid) -> Result<Option<String>> {
        let Some(ledger) = self.reasoning_ledger(task_id).await? else {
            return Ok(None);
        };
        let has_content = ledger.persistent_mode
            || ledger.state.revision > 0
            || !ledger.attempts.is_empty()
            || !ledger.state.hypothesis.trim().is_empty()
            || !ledger.state.pinned_guidance.trim().is_empty()
            || !ledger.state.dead_ends.is_empty();
        if !has_content {
            return Ok(None);
        }
        Ok(Some(render_reasoning_ledger(&ledger.state, &ledger.attempts, Utc::now())))
    }

    pub async fn persistent_summaries_for_tasks(&self, task_ids: &[Uuid]) -> Result<HashMap<Uuid, PersistentSummary>> {
        if task_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query_as::<_, SummaryRow>(
            "SELECT
               t.id AS task_id,
               COALESCE(t.persistent_deadline_at, rs.deadline_at) AS deadline_at,
               COALESCE(t.persistent_paused_remaining_secs, rs.paused_remaining_secs) AS paused_remaining_secs,
               rs.best_score,
               rs.best_git_sha,
               rs.constraints_status,
               COALESCE((SELECT MAX(a.attempt_num) FROM quest_reasoning_attempts a WHERE a.task_id = t.id), 0) AS attempt_num,
               COALESCE(
                 (SELECT s.backend FROM agent_sessions s WHERE s.task_id = t.id AND s.role = 'task' AND s.status <> 'archived' ORDER BY s.updated_at DESC LIMIT 1),
                 rs.updated_by_cli,
                 t.cli
               ) AS active_cli,
               COALESCE(
                 (SELECT s.model FROM agent_sessions s WHERE s.task_id = t.id AND s.role = 'task' AND s.status <> 'archived' ORDER BY s.updated_at DESC LIMIT 1),
                 rs.updated_by_model,
                 t.model
              ) AS active_model,
              rs.eval_state
             FROM agent_tasks t
             LEFT JOIN quest_reasoning_state rs ON rs.task_id = t.id
             WHERE t.id = ANY($1)
               AND (t.persistent_mode = TRUE OR rs.task_id IS NOT NULL)",
        )
        .bind(task_ids)
        .fetch_all(self.pool())
        .await?;
        let mut out = HashMap::with_capacity(rows.len());
        for row in rows {
            let constraints = row
                .constraints_status
                .as_ref()
                .map(parse_constraints)
                .unwrap_or_default();
            let (checks_passed, checks_total) = count_checks(&constraints);
            let eval = row
                .eval_state
                .as_ref()
                .map(parse_eval_state)
                .unwrap_or_default();
            out.insert(
                row.task_id,
                PersistentSummary {
                    attempt_num: row.attempt_num,
                    deadline_at: row.deadline_at,
                    paused_remaining_secs: row.paused_remaining_secs,
                    best_score: row.best_score,
                    best_git_sha: row.best_git_sha,
                    checks_passed,
                    checks_total,
                    active_cli: row.active_cli,
                    active_model: row.active_model,
                    best_train_score: eval.best_train_score,
                    best_test_score: eval.best_test_score,
                    noise_band: eval.noise_band,
                    quality_floor: eval.quality_floor,
                    eval_verdict: eval.latest_verdict,
                },
            );
        }
        Ok(out)
    }

    pub async fn persistent_summary_for_task(&self, task_id: Uuid) -> Result<Option<PersistentSummary>> {
        Ok(self.persistent_summaries_for_tasks(&[task_id]).await?.remove(&task_id))
    }

    pub async fn task_persistent_deadline_for_run(&self, run_id: Uuid) -> Result<Option<DateTime<Utc>>> {
        let deadline: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT t.persistent_deadline_at
             FROM session_runs r
             JOIN agent_tasks t ON t.id = r.task_id
             WHERE r.id = $1 AND t.persistent_mode = TRUE AND t.persistent_paused_remaining_secs IS NULL",
        )
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?
        .flatten();
        Ok(deadline)
    }

    pub async fn record_reasoning_checkpoint(
        &self,
        task_id: Uuid,
        session_id: Option<Uuid>,
        run_id: Option<Uuid>,
        cli: &str,
        model: &str,
        input: ReasoningCheckpointInput,
    ) -> Result<ReasoningClockReadout> {
        let now = Utc::now();
        let mut tx = self.pool().begin().await?;
        let task_meta: Option<CheckpointTaskRow> = sqlx::query_as(
            "SELECT assigned_agent_id, persistent_deadline_at, persistent_paused_remaining_secs
             FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((assigned_agent_id, deadline_at, paused_remaining_secs)) = task_meta else {
            bail!("quest not found");
        };
        let mut state = ensure_reasoning_state_in(&mut tx, task_id, session_id).await?;
        let latest_attempt_num: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(attempt_num), 0) FROM quest_reasoning_attempts WHERE task_id = $1",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        let mut attempt_num = latest_attempt_num;
        let mut eval_verdict_out: Option<String> = state.latest_eval_verdict.clone();
        let mut eval_guidance_out: Option<String> = None;
        let mut should_revert_out: Option<bool> = None;
        let mut stall_bucket_out: Option<bool> = None;

        if !input.clock_only {
            let mut changed = false;
            if let Some(h) = input.hypothesis.as_deref() {
                state.hypothesis = clip_text(h.trim(), MAX_TEXT_FIELD_CHARS);
                changed = true;
            }
            if let Some(p) = input.next_plan.as_deref() {
                state.next_plan = clip_text(p.trim(), MAX_TEXT_FIELD_CHARS);
                changed = true;
            }
            if let Some(dead_ends) = input.dead_ends {
                let mut merged = state.dead_ends.clone();
                merged.extend(dead_ends);
                state.dead_ends = clean_list(merged);
                changed = true;
            }
            if let Some(open_q) = input.open_questions {
                state.open_questions = clean_list(open_q);
                changed = true;
            }
            if let Some(constraints) = input.constraints_status {
                let mut merged = state.constraints_status.clone();
                merged.extend(constraints);
                state.constraints_status = clean_constraints(merged);
                changed = true;
            }
            let effective_noise_band = input.noise_band.or(state.noise_band);
            let effective_quality_floor = input.quality_floor.or(state.quality_floor);
            let eval_result = evaluate_eval_checkpoint(
                input.train_score,
                input.test_score,
                state.best_train_score,
                state.best_test_score,
                effective_noise_band,
                effective_quality_floor,
            )
            .map_err(|e| anyhow!(e))?;

            if let Some(band) = input.noise_band {
                state.noise_band = Some(band);
                changed = true;
            }
            if let Some(floor) = input.quality_floor {
                state.quality_floor = Some(floor);
                changed = true;
            }

            let record_attempt = input.outcome.is_some()
                || input.approach.as_deref().is_some_and(|s| !s.trim().is_empty())
                || input.key_learning.as_deref().is_some_and(|s| !s.trim().is_empty())
                || input.score.is_some()
                || input.train_score.is_some()
                || input.test_score.is_some()
                || input.checks_summary.is_some();

            if record_attempt {
                let raw_outcome = match input.outcome.as_deref() {
                    Some(raw) => validate_outcome(raw).map_err(|e| anyhow!(e))?,
                    None => "inconclusive",
                };
                if let Some(score) = input.score {
                    if !score.is_finite() {
                        bail!("score must be a finite number");
                    }
                }
                let effective_score = input.score.or(input.test_score);
                let outcome = match eval_result.as_ref().map(|e| e.verdict) {
                    Some("improved") if raw_outcome != "blocked" => "improved",
                    Some("overfit" | "below_floor") if raw_outcome != "blocked" => "regressed",
                    Some("within_noise") if !matches!(raw_outcome, "regressed" | "blocked") => "inconclusive",
                    _ => raw_outcome,
                };
                let checks = input
                    .checks_summary
                    .map(clean_constraints)
                    .unwrap_or_else(|| state.constraints_status.clone());
                if !checks.is_empty() {
                    let mut merged = state.constraints_status.clone();
                    merged.extend(checks.clone());
                    state.constraints_status = clean_constraints(merged);
                }
                let git_sha = input
                    .git_sha
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| clip_text(s, 64));
                let stored_eval_metrics = StoredEvalMetrics {
                    train_score: input.train_score,
                    test_score: input.test_score,
                    noise_band: effective_noise_band.filter(|_| input.train_score.is_some() || input.test_score.is_some()),
                    quality_floor: effective_quality_floor.filter(|_| input.train_score.is_some() || input.test_score.is_some()),
                    verdict: eval_result.as_ref().map(|e| e.verdict.to_string()),
                };
                attempt_num = latest_attempt_num + 1;
                let attempt_id: Uuid = sqlx::query_scalar(
                    "INSERT INTO quest_reasoning_attempts (
                       task_id, session_id, run_id, attempt_num, cli, model,
                       hypothesis, approach, outcome, score, checks_summary,
                       git_sha, key_learning, cost_usd, duration_secs, eval_metrics
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                     RETURNING id",
                )
                .bind(task_id)
                .bind(session_id)
                .bind(run_id)
                .bind(attempt_num)
                .bind(cli)
                .bind(model)
                .bind(&state.hypothesis)
                .bind(clip_text(input.approach.as_deref().unwrap_or("").trim(), MAX_TEXT_FIELD_CHARS))
                .bind(outcome)
                .bind(effective_score)
                .bind(serde_json::to_value(&checks)?)
                .bind(git_sha.as_deref())
                .bind(clip_text(input.key_learning.as_deref().unwrap_or("").trim(), MAX_TEXT_FIELD_CHARS))
                .bind(input.cost_usd.unwrap_or(0.0).max(0.0))
                .bind(input.duration_secs.unwrap_or(0).max(0))
                .bind(serde_json::to_value(&stored_eval_metrics)?)
                .fetch_one(&mut *tx)
                .await?;

                if let Some(ev) = eval_result {
                    state.latest_eval_verdict = Some(ev.verdict.to_string());
                    eval_verdict_out = Some(ev.verdict.to_string());
                    should_revert_out = Some(ev.should_revert);
                    let mut guidance = ev.guidance;
                    if ev.verdict == "improved" {
                        state.best_attempt_id = Some(attempt_id);
                        if effective_score.is_some() {
                            state.best_score = effective_score;
                        }
                        if input.test_score.is_some() {
                            state.best_test_score = input.test_score;
                        }
                        if input.train_score.is_some() {
                            state.best_train_score = input.train_score;
                        }
                        if git_sha.is_some() {
                            state.best_git_sha = git_sha;
                        }
                    } else {
                        let recent_eval_rows: Vec<(Value,)> = sqlx::query_as(
                            "SELECT eval_metrics FROM quest_reasoning_attempts
                             WHERE task_id = $1
                             ORDER BY attempt_num DESC
                             LIMIT 10",
                        )
                        .bind(task_id)
                        .fetch_all(&mut *tx)
                        .await?;
                        let mut stall_streak = 0usize;
                        for (val,) in recent_eval_rows {
                            match parse_eval_metrics(&val).verdict.as_deref() {
                                Some("improved") => break,
                                Some("within_noise" | "overfit" | "below_floor") => stall_streak += 1,
                                _ => {}
                            }
                        }
                        if stall_streak >= EVAL_STALL_BUCKET_STREAK {
                            stall_bucket_out = Some(true);
                            guidance.push_str(&format!(
                                " Stall detected ({stall_streak} rounds without held-out gain): pause edits, bucket remaining train failures by root cause, and switch to a new structural hypothesis."
                            ));
                        }
                    }
                    eval_guidance_out = Some(guidance);
                } else {
                    let is_new_best = match (effective_score, state.best_score) {
                        (Some(new), Some(prev)) => new > prev || (outcome == "improved" && new >= prev),
                        (Some(_), None) => true,
                        (None, None) => outcome == "improved" && git_sha.is_some(),
                        (None, Some(_)) => false,
                    };
                    if is_new_best {
                        state.best_attempt_id = Some(attempt_id);
                        if effective_score.is_some() {
                            state.best_score = effective_score;
                        }
                        if git_sha.is_some() {
                            state.best_git_sha = git_sha;
                        }
                    } else if state.best_git_sha.is_none() && git_sha.is_some() && outcome == "improved" {
                        state.best_git_sha = git_sha;
                        state.best_attempt_id = Some(attempt_id);
                    }
                }
                changed = true;
            } else if let Some(sha) = input
                .git_sha
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if state.best_git_sha.is_none() {
                    state.best_git_sha = Some(clip_text(sha, 64));
                    changed = true;
                }
            }

            if changed {
                state.revision += 1;
                let stored_eval_state = StoredEvalState {
                    best_train_score: state.best_train_score,
                    best_test_score: state.best_test_score,
                    noise_band: state.noise_band,
                    quality_floor: state.quality_floor,
                    latest_verdict: state.latest_eval_verdict.clone(),
                };
                sqlx::query(
                    "UPDATE quest_reasoning_state
                     SET session_id = COALESCE($2, session_id),
                         revision = $3,
                         deadline_at = $4,
                         paused_remaining_secs = $5,
                         best_attempt_id = $6,
                         best_score = $7,
                         best_git_sha = $8,
                         hypothesis = $9,
                         open_questions = $10,
                         dead_ends = $11,
                         constraints_status = $12,
                         next_plan = $13,
                         updated_by_cli = $14,
                         updated_by_model = $15,
                         eval_state = $16,
                         updated_at = NOW()
                     WHERE task_id = $1",
                )
                .bind(task_id)
                .bind(session_id)
                .bind(state.revision)
                .bind(deadline_at)
                .bind(paused_remaining_secs)
                .bind(state.best_attempt_id)
                .bind(state.best_score)
                .bind(state.best_git_sha.as_deref())
                .bind(&state.hypothesis)
                .bind(serde_json::to_value(&state.open_questions)?)
                .bind(serde_json::to_value(&state.dead_ends)?)
                .bind(serde_json::to_value(&state.constraints_status)?)
                .bind(&state.next_plan)
                .bind(cli)
                .bind(model)
                .bind(serde_json::to_value(&stored_eval_state)?)
                .execute(&mut *tx)
                .await?;

                let mut event = NewEvent::new("reasoning.updated")
                    .task(Some(task_id))
                    .payload(json!({
                        "task_id": task_id,
                        "revision": state.revision,
                        "attempt_num": attempt_num,
                        "best_score": state.best_score,
                        "best_git_sha": state.best_git_sha,
                        "best_train_score": state.best_train_score,
                        "best_test_score": state.best_test_score,
                        "eval_verdict": state.latest_eval_verdict,
                        "cli": cli,
                        "model": model,
                        "quiet": true,
                    }));
                if let Some(agent_id) = assigned_agent_id {
                    event = event.agent(agent_id);
                }
                if let Some(sid) = session_id {
                    event = event.session(sid);
                }
                if let Some(rid) = run_id {
                    event = event.run(rid);
                }
                crate::world::emit_in(&mut tx, &event, None).await?;
            }
        }

        let budget = crate::quests::quest_budget_in(&mut tx, task_id).await?;
        tx.commit().await?;

        let (remaining_secs, paused) = remaining_deadline_secs(deadline_at, paused_remaining_secs, now);
        let budget_left_usd = budget
            .as_ref()
            .map(|b| (b.max_spend_usd - b.spend_usd).max(0.0));
        let wakes_left = budget
            .as_ref()
            .map(|b| (i64::from(b.max_wakes) - b.wakes_used).max(0));

        Ok(ReasoningClockReadout {
            now_utc: now,
            deadline_utc: deadline_at,
            remaining_secs,
            paused,
            attempt_num,
            best_score: state.best_score,
            best_git_sha: state.best_git_sha,
            budget_left_usd,
            wakes_left,
            revision: state.revision,
            best_train_score: state.best_train_score,
            best_test_score: state.best_test_score,
            noise_band: state.noise_band,
            quality_floor: state.quality_floor,
            eval_verdict: eval_verdict_out,
            eval_guidance: eval_guidance_out,
            should_revert: should_revert_out,
            stall_bucket_recommended: stall_bucket_out,
        })
    }

    pub async fn patch_reasoning_state(
        &self,
        task_id: Uuid,
        patch: ReasoningPatch,
        by: &str,
    ) -> Result<ReasoningLedgerResponse> {
        let mut tx = self.pool().begin().await?;
        let task: Option<PersistentTaskRow> = sqlx::query_as(
            "SELECT persistent_mode, persistent_deadline_at, persistent_paused_remaining_secs,
                    verify_command, persistent_config, assigned_agent_id
             FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(mut task) = task else {
            bail!("quest not found");
        };
        let mut state = ensure_reasoning_state_in(&mut tx, task_id, None).await?;
        let mut deadline_changed = false;
        let now = Utc::now();

        if let Some(ext) = patch.extend_minutes {
            if !(1..=MAX_EXTEND_MINUTES).contains(&ext) {
                bail!("extend_minutes must be between 1 and {MAX_EXTEND_MINUTES}");
            }
            let add_secs = i64::from(ext) * 60;
            if let Some(paused) = task.persistent_paused_remaining_secs {
                let cap = i64::from(MAX_DEADLINE_MINUTES) * 60;
                let updated = (i64::from(paused) + add_secs).min(cap) as i32;
                task.persistent_paused_remaining_secs = Some(updated);
                state.paused_remaining_secs = Some(updated);
                task.persistent_deadline_at = None;
                state.deadline_at = None;
            } else {
                let base = task
                    .persistent_deadline_at
                    .filter(|d| *d > now)
                    .unwrap_or(now);
                let max_deadline = now + Duration::minutes(i64::from(MAX_DEADLINE_MINUTES));
                let updated = (base + Duration::seconds(add_secs)).min(max_deadline);
                task.persistent_deadline_at = Some(updated);
                state.deadline_at = Some(updated);
            }
            task.persistent_mode = true;
            sqlx::query(
                "UPDATE agent_tasks
                 SET persistent_mode = TRUE,
                     persistent_deadline_at = $2,
                     persistent_paused_remaining_secs = $3,
                     updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(task_id)
            .bind(task.persistent_deadline_at)
            .bind(task.persistent_paused_remaining_secs)
            .execute(&mut *tx)
            .await?;
            deadline_changed = true;
        }

        if let Some(h) = patch.hypothesis {
            state.hypothesis = clip_text(h.trim(), MAX_TEXT_FIELD_CHARS);
        }
        if let Some(g) = patch.pinned_guidance {
            state.pinned_guidance = clip_text(g.trim(), MAX_TEXT_FIELD_CHARS);
        }
        if let Some(d) = patch.dead_ends {
            state.dead_ends = clean_list(d);
        }
        if let Some(q) = patch.open_questions {
            state.open_questions = clean_list(q);
        }
        if let Some(c) = patch.constraints_status {
            state.constraints_status = clean_constraints(c);
        }
        if let Some(p) = patch.next_plan {
            state.next_plan = clip_text(p.trim(), MAX_TEXT_FIELD_CHARS);
        }
        state.revision += 1;
        state.updated_at = now;

        sqlx::query(
            "UPDATE quest_reasoning_state
             SET revision = $2,
                 deadline_at = $3,
                 paused_remaining_secs = $4,
                 hypothesis = $5,
                 pinned_guidance = $6,
                 open_questions = $7,
                 dead_ends = $8,
                 constraints_status = $9,
                 next_plan = $10,
                 updated_at = NOW()
             WHERE task_id = $1",
        )
        .bind(task_id)
        .bind(state.revision)
        .bind(state.deadline_at)
        .bind(state.paused_remaining_secs)
        .bind(&state.hypothesis)
        .bind(&state.pinned_guidance)
        .bind(serde_json::to_value(&state.open_questions)?)
        .bind(serde_json::to_value(&state.dead_ends)?)
        .bind(serde_json::to_value(&state.constraints_status)?)
        .bind(&state.next_plan)
        .execute(&mut *tx)
        .await?;

        let mut updated_event = NewEvent::new("reasoning.updated")
            .task(Some(task_id))
            .payload(json!({
                "task_id": task_id,
                "revision": state.revision,
                "by": by,
                "quiet": true,
            }));
        if let Some(agent_id) = task.assigned_agent_id {
            updated_event = updated_event.agent(agent_id);
        }
        crate::world::emit_in(&mut tx, &updated_event, None).await?;

        if deadline_changed {
            let mut deadline_event = NewEvent::new("deadline.updated")
                .task(Some(task_id))
                .payload(json!({
                    "task_id": task_id,
                    "deadline_at": state.deadline_at,
                    "paused_remaining_secs": state.paused_remaining_secs,
                    "by": by,
                    "quiet": true,
                }));
            if let Some(agent_id) = task.assigned_agent_id {
                deadline_event = deadline_event.agent(agent_id);
            }
            crate::world::emit_in(&mut tx, &deadline_event, None).await?;
        }

        tx.commit().await?;
        let attempts = self.list_reasoning_attempts(task_id, 50).await?;
        Ok(ReasoningLedgerResponse {
            state,
            attempts,
            persistent_mode: task.persistent_mode,
            verify_command: task.verify_command,
            persistent_config: PersistentConfig::from_value(&task.persistent_config),
        })
    }

    pub async fn attach_verify_check_to_latest_attempt(
        &self,
        task_id: Uuid,
        session_id: Uuid,
        run_id: Uuid,
        cli: &str,
        model: &str,
        check: ConstraintCheck,
    ) -> Result<()> {
        let check = check.normalized();
        let mut tx = self.pool().begin().await?;
        let mut state = ensure_reasoning_state_in(&mut tx, task_id, Some(session_id)).await?;
        let mut merged = state.constraints_status.clone();
        merged.push(check.clone());
        state.constraints_status = clean_constraints(merged);
        state.revision += 1;
        sqlx::query(
            "UPDATE quest_reasoning_state
             SET constraints_status = $2, revision = $3, updated_at = NOW()
             WHERE task_id = $1",
        )
        .bind(task_id)
        .bind(serde_json::to_value(&state.constraints_status)?)
        .bind(state.revision)
        .execute(&mut *tx)
        .await?;

        let existing_for_run: Option<(Uuid, Value)> = sqlx::query_as(
            "SELECT id, checks_summary FROM quest_reasoning_attempts
             WHERE task_id = $1 AND run_id = $2
             ORDER BY attempt_num DESC LIMIT 1 FOR UPDATE",
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some((attempt_id, summary_val)) = existing_for_run {
            let mut checks = parse_constraints(&summary_val);
            checks.push(check);
            let checks = clean_constraints(checks);
            sqlx::query("UPDATE quest_reasoning_attempts SET checks_summary = $2 WHERE id = $1")
                .bind(attempt_id)
                .bind(serde_json::to_value(&checks)?)
                .execute(&mut *tx)
                .await?;
        } else {
            let next_num: i32 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(attempt_num), 0) + 1 FROM quest_reasoning_attempts WHERE task_id = $1",
            )
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
            let outcome = if check.is_pass() { "improved" } else { "inconclusive" };
            sqlx::query(
                "INSERT INTO quest_reasoning_attempts (
                   task_id, session_id, run_id, attempt_num, cli, model,
                   hypothesis, approach, outcome, checks_summary, key_learning
                 )
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(task_id)
            .bind(session_id)
            .bind(run_id)
            .bind(next_num)
            .bind(cli)
            .bind(model)
            .bind(&state.hypothesis)
            .bind("deterministic verify_command check")
            .bind(outcome)
            .bind(serde_json::to_value(vec![check.clone()])?)
            .bind(check.detail.unwrap_or_default())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn verify_check_for_run(&self, task_id: Uuid, run_id: Uuid) -> Result<Option<(bool, String)>> {
        let summary: Option<Value> = sqlx::query_scalar(
            "SELECT checks_summary FROM quest_reasoning_attempts
             WHERE task_id = $1 AND run_id = $2
             ORDER BY attempt_num DESC LIMIT 1",
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(summary.and_then(|val| {
            parse_constraints(&val)
                .into_iter()
                .find(|check| check.name == "verify_command")
                .map(|check| (check.is_pass(), check.detail.unwrap_or_default()))
        }))
    }

    pub async fn queue_persistent_continuation(
        &self,
        task_id: Uuid,
        session_id: Uuid,
        agent_id: Uuid,
        prompt: &str,
    ) -> Result<Option<Uuid>> {
        let mut tx = self.pool().begin().await?;
        crate::world::lock_quest(&mut tx, task_id).await?;
        if crate::world::quest_held_in(&mut tx, task_id).await? {
            return Ok(None);
        }
        let status: Option<String> = sqlx::query_scalar("SELECT status FROM agent_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?;
        if matches!(status.as_deref(), None | Some("cancelled") | Some("done")) {
            return Ok(None);
        }
        if crate::quests::quest_cap_breached_in(&mut tx, task_id).await?.is_some() {
            return Ok(None);
        }
        let runner_id: Option<Uuid> = sqlx::query_scalar("SELECT runner_id FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
        let active_session: Option<String> = sqlx::query_scalar(
            "SELECT status FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        if active_session.as_deref() == Some("archived") || active_session.is_none() {
            return Ok(None);
        }
        sqlx::query(
            "UPDATE agent_sessions SET status = 'active', updated_at = NOW() WHERE id = $1 AND status <> 'archived'",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, prompt, status, activity, runner_id, nudge)
             VALUES ($1, $2, $3, 'followup', $4, 'queued', 'Continuing persistent reasoning', $5, $6)
             RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .bind(prompt)
        .bind(runner_id)
        .bind(PERSISTENT_ATTEMPT_NUDGE)
        .fetch_one(&mut *tx)
        .await?;
        notify_run_channels(&mut tx, run_id, runner_id).await?;
        tx.commit().await?;
        Ok(Some(run_id))
    }

    pub async fn switch_quest_executor(
        &self,
        task_id: Uuid,
        cli: &str,
        model: &str,
        note: Option<&str>,
        by: &str,
    ) -> Result<SwitchExecutorResult> {
        let cli = cli.trim().to_lowercase();
        let model = model.trim().to_string();
        if !crate::backends::AGENT_CLIS.contains(&cli.as_str()) {
            bail!("unsupported CLI {cli}");
        }
        if model.is_empty() || model.len() > 160 || model.starts_with('-') || model.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("that model name is not valid");
        }

        let ledger_text = self.reasoning_ledger_text(task_id).await?;
        let mut tx = self.pool().begin().await?;
        crate::world::lock_quest(&mut tx, task_id).await?;

        let task_row: Option<SwitchTaskRow> = sqlx::query_as(
            "SELECT status, assigned_agent_id, repo, branch FROM agent_tasks WHERE id = $1",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((task_status, assigned_agent_id, repo, branch)) = task_row else {
            bail!("quest not found");
        };
        if matches!(task_status.as_str(), "cancelled") {
            bail!("cannot switch model on a cancelled quest");
        }
        let session = sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions
             WHERE task_id = $1 AND role = 'task' AND status <> 'archived'
             ORDER BY updated_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow!("no active task session found for this quest"))?;

        let running_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND status = 'running'",
        )
        .bind(session.id)
        .fetch_one(&mut *tx)
        .await?;
        if running_count > 0 {
            bail!("wait for the current running slice to finish or stop it before switching models");
        }

        let same_cli = session.backend.eq_ignore_ascii_case(&cli);
        let prev_cli = session.backend.clone();
        let prev_model = session.model.clone();

        if same_cli {
            sqlx::query(
                "UPDATE agent_sessions
                 SET model = $2, status = 'active', updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(session.id)
            .bind(&model)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "UPDATE agent_sessions
                 SET backend = $2, model = $3, cli_session_id = NULL, usage_baseline = '{}'::jsonb,
                     context_tokens = 0, context_sent = '{}'::jsonb, rules_hash = NULL,
                     compact_floor = NULL, auto_compact_floor = NULL, rewind = NULL,
                     last_handoff_at = NOW(), handoff_count = handoff_count + 1,
                     status = 'active', updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(session.id)
            .bind(&cli)
            .bind(&model)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query(
            "UPDATE agent_tasks
             SET status = CASE WHEN status IN ('failed', 'done', 'review') THEN 'in_progress' ELSE status END,
                 updated_at = NOW()
             WHERE id = $1",
        )
        .bind(task_id)
        .execute(&mut *tx)
        .await?;

        let mut state = ensure_reasoning_state_in(&mut tx, task_id, Some(session.id)).await?;
        state.revision += 1;
        sqlx::query(
            "UPDATE quest_reasoning_state
             SET session_id = $2, revision = $3, updated_by_cli = $4, updated_by_model = $5, updated_at = NOW()
             WHERE task_id = $1",
        )
        .bind(task_id)
        .bind(session.id)
        .bind(state.revision)
        .bind(&cli)
        .bind(&model)
        .execute(&mut *tx)
        .await?;

        let worktree_line = session
            .working_dir
            .as_deref()
            .map(|dir| format!("Worktree: {dir}"))
            .unwrap_or_default();
        let repo_line = repo
            .as_deref()
            .map(|r| match branch.as_deref() {
                Some(b) => format!("Repository: {r} (branch {b})"),
                None => format!("Repository: {r}"),
            })
            .unwrap_or_default();
        let note_line = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("Handoff note from {by}: {s}"))
            .unwrap_or_default();

        let prompt = if same_cli {
            let mut lines = vec![
                format!("[model switched by {by}: {prev_cli}/{prev_model} -> {cli}/{model}]"),
                "Continue this quest in the same session and worktree. Review the current git state and Reasoning Ledger before editing.".to_string(),
            ];
            if !note_line.is_empty() {
                lines.push(note_line);
            }
            if let Some(ledger) = ledger_text.as_deref() {
                lines.push(format!("[reasoning ledger]\n{ledger}"));
            }
            lines.join("\n\n")
        } else {
            let handoff = crate::context_budget::Handoff {
                intro: format!(
                    "[cross-model handoff by {by}: {prev_cli}/{prev_model} -> {cli}/{model}]\nYou are taking over this quest in the existing worktree. Preserve working changes, do not repeat ruled-out dead ends, and continue from the structured Reasoning Ledger below."
                ),
                worktree: {
                    let parts: Vec<&str> = [worktree_line.as_str(), repo_line.as_str()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect();
                    (!parts.is_empty()).then(|| parts.join("\n"))
                },
                reasoning_ledger: ledger_text,
                note: (!note_line.is_empty()).then_some(note_line),
                latest: Some((
                    "[next step]".to_string(),
                    "Inspect git status/diff, review the Reasoning Ledger, continue iterating toward full verification, call reasoning_checkpoint, and submit_report when verified.".to_string(),
                )),
                ..crate::context_budget::Handoff::default()
            };
            handoff.render()
        };

        let runner_id: Option<Uuid> = sqlx::query_scalar("SELECT runner_id FROM agent_profiles WHERE id = $1")
            .bind(session.agent_id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();

        let context_path = if same_cli { None } else { Some("checkpoint") };
        let context_note = json!({
            "handoff_reason": "model_switch",
            "from_cli": prev_cli,
            "from_model": prev_model,
            "to_cli": cli,
            "to_model": model,
            "by": by,
        });

        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO session_runs (
               session_id, agent_id, task_id, kind, prompt, status, activity,
               runner_id, nudge, context_path, context_note
             )
             VALUES ($1, $2, $3, 'followup', $4, 'queued', $5, $6, $7, $8, $9)
             RETURNING id",
        )
        .bind(session.id)
        .bind(session.agent_id)
        .bind(task_id)
        .bind(&prompt)
        .bind(format!("Switched to {cli}/{model}"))
        .bind(runner_id)
        .bind(PERSISTENT_ATTEMPT_NUDGE)
        .bind(context_path)
        .bind(context_note)
        .fetch_one(&mut *tx)
        .await?;

        let mut event = NewEvent::new("reasoning.updated")
            .agent(assigned_agent_id.unwrap_or(session.agent_id))
            .session(session.id)
            .run(run_id)
            .task(Some(task_id))
            .payload(json!({
                "task_id": task_id,
                "session_id": session.id,
                "run_id": run_id,
                "revision": state.revision,
                "switched": true,
                "from_cli": prev_cli,
                "from_model": prev_model,
                "cli": cli,
                "model": model,
                "same_cli": same_cli,
                "by": by,
                "quiet": true,
            }));
        if assigned_agent_id.is_none() {
            event = event.agent(session.agent_id);
        }
        crate::world::emit_in(&mut tx, &event, None).await?;
        notify_run_channels(&mut tx, run_id, runner_id).await?;
        tx.commit().await?;

        Ok(SwitchExecutorResult {
            session_id: session.id,
            run_id,
            cli,
            model,
            same_cli,
            revision: state.revision,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_renders_structured_summary_within_4kb_cap() {
        let now = Utc::now();
        let state = ReasoningState {
            task_id: Uuid::new_v4(),
            session_id: Some(Uuid::new_v4()),
            revision: 4,
            deadline_at: Some(now + Duration::minutes(95)),
            paused_remaining_secs: None,
            best_attempt_id: Some(Uuid::new_v4()),
            best_score: Some(0.92),
            best_git_sha: Some("abcdef1234567890".into()),
            hypothesis: "x".repeat(1500),
            pinned_guidance: "Keep backward compatibility".into(),
            open_questions: vec!["Should we cache negative hits?".into()],
            dead_ends: (0..15).map(|i| format!("dead end {i}: {}", "y".repeat(250))).collect(),
            constraints_status: vec![
                ConstraintCheck { name: "cargo test".into(), status: "pass".into(), detail: Some("12 passed".into()) },
                ConstraintCheck { name: "clippy".into(), status: "fail".into(), detail: Some("1 warning".into()) },
            ],
            next_plan: "z".repeat(1200),
            updated_by_cli: Some("claude".into()),
            updated_by_model: Some("claude-sonnet-4".into()),
            updated_at: now,
            best_train_score: None,
            best_test_score: None,
            noise_band: None,
            quality_floor: None,
            latest_eval_verdict: None,
        };
        let attempts: Vec<ReasoningAttempt> = (1..=6)
            .map(|i| ReasoningAttempt {
                id: Uuid::new_v4(),
                task_id: state.task_id,
                session_id: state.session_id,
                run_id: None,
                attempt_num: i,
                cli: "omp".into(),
                model: "gemini-4-neon".into(),
                hypothesis: "h".into(),
                approach: "a".repeat(300),
                outcome: if i == 4 { "improved".into() } else { "inconclusive".into() },
                score: Some(0.5 + i as f64 * 0.05),
                checks_summary: vec![],
                git_sha: Some("abcdef123456".into()),
                key_learning: format!("learning {i}: {}", "k".repeat(250)),
                cost_usd: 0.42,
                duration_secs: 90,
                created_at: now,
                train_score: None,
                test_score: None,
                noise_band: None,
                quality_floor: None,
                eval_verdict: None,
            })
            .collect();

        let rendered = render_reasoning_ledger(&state, &attempts, now);
        assert!(rendered.chars().count() <= LEDGER_MAX_CHARS, "len={}", rendered.chars().count());
        assert!(rendered.contains("Revision: 4"));
        assert!(rendered.contains("Pinned owner guidance: Keep backward compatibility"));
        assert!(rendered.contains("Best: abcdef123456 (score 0.920)"));
        assert!(rendered.contains("Ruled-out dead ends"));
        assert!(rendered.contains("Recent attempts:"));
    }

    #[test]
    fn consecutive_non_improving_counts_tail_streak() {
        let now = Utc::now();
        let mk = |num: i32, outcome: &str| ReasoningAttempt {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            session_id: None,
            run_id: None,
            attempt_num: num,
            cli: "claude".into(),
            model: "sonnet".into(),
            hypothesis: String::new(),
            approach: String::new(),
            outcome: outcome.into(),
            score: None,
            checks_summary: vec![],
            git_sha: None,
            key_learning: String::new(),
            cost_usd: 0.0,
            duration_secs: 0,
            created_at: now,
            train_score: None,
            test_score: None,
            noise_band: None,
            quality_floor: None,
            eval_verdict: None,
        };
        assert_eq!(consecutive_non_improving(&[mk(1, "improved"), mk(2, "inconclusive"), mk(3, "regressed")]), 2);
        assert_eq!(consecutive_non_improving(&[mk(1, "regressed"), mk(2, "improved")]), 0);
        assert_eq!(consecutive_non_improving(&[mk(1, "blocked"), mk(2, "inconclusive")]), 2);
    }

    #[test]
    fn next_escalation_step_advances_chain() {
        let chain = vec![
            ReviewerChoice { cli: Some("omp".into()), model: "gemini-4-neon".into() },
            ReviewerChoice { cli: Some("claude".into()), model: "claude-opus-4".into() },
            ReviewerChoice { cli: Some("codex".into()), model: "gpt-6.3-astra".into() },
        ];
        let step1 = next_escalation_step(&chain, "omp", "gemini-4-neon").unwrap();
        assert_eq!((step1.cli.as_deref(), step1.model.as_str()), (Some("claude"), "claude-opus-4"));
        let step2 = next_escalation_step(&chain, "claude", "claude-opus-4").unwrap();
        assert_eq!((step2.cli.as_deref(), step2.model.as_str()), (Some("codex"), "gpt-6.3-astra"));
        assert!(next_escalation_step(&chain, "codex", "gpt-6.3-astra").is_none());
    }

    #[test]
    fn eval_checkpoint_verdicts_and_stall_nudge() {
        let baseline = evaluate_eval_checkpoint(Some(0.72), Some(0.70), None, None, Some(0.02), Some(0.65))
            .unwrap()
            .unwrap();
        assert_eq!(baseline.verdict, "improved");
        assert!(!baseline.should_revert);

        let real_gain = evaluate_eval_checkpoint(Some(0.78), Some(0.76), Some(0.72), Some(0.70), Some(0.02), Some(0.65))
            .unwrap()
            .unwrap();
        assert_eq!(real_gain.verdict, "improved");
        assert!(!real_gain.should_revert);

        let noisy = evaluate_eval_checkpoint(Some(0.79), Some(0.77), Some(0.78), Some(0.76), Some(0.02), Some(0.65))
            .unwrap()
            .unwrap();
        assert_eq!(noisy.verdict, "within_noise");
        assert!(noisy.should_revert);

        let overfit = evaluate_eval_checkpoint(Some(0.88), Some(0.765), Some(0.78), Some(0.76), Some(0.02), Some(0.65))
            .unwrap()
            .unwrap();
        assert_eq!(overfit.verdict, "overfit");
        assert!(overfit.should_revert);
        assert!(overfit.guidance.contains("Overfit"));

        let below = evaluate_eval_checkpoint(Some(0.90), Some(0.60), Some(0.78), Some(0.76), Some(0.02), Some(0.65))
            .unwrap()
            .unwrap();
        assert_eq!(below.verdict, "below_floor");
        assert!(below.should_revert);
        assert!(below.guidance.contains("quality_floor"));

        assert!(evaluate_eval_checkpoint(Some(0.5), Some(0.5), None, None, Some(-0.01), None).is_err());
        assert!(evaluate_eval_checkpoint(Some(f64::NAN), Some(0.5), None, None, None, None).is_err());
        assert!(evaluate_eval_checkpoint(Some(0.5), None, None, None, Some(0.02), None).unwrap().is_none());

        let now = Utc::now();
        let mk_eval = |num: i32, verdict: &str| ReasoningAttempt {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            session_id: None,
            run_id: None,
            attempt_num: num,
            cli: "omp".into(),
            model: "gemini-4-neon".into(),
            hypothesis: String::new(),
            approach: "Edit prompt".into(),
            outcome: if verdict == "improved" { "improved" } else { "inconclusive" }.into(),
            score: Some(0.76),
            checks_summary: vec![],
            git_sha: Some("abc12345".into()),
            key_learning: "Tried phrasing tweak".into(),
            cost_usd: 0.0,
            duration_secs: 0,
            created_at: now,
            train_score: Some(0.84),
            test_score: Some(0.76),
            noise_band: Some(0.02),
            quality_floor: Some(0.65),
            eval_verdict: Some(verdict.into()),
        };
        let stalled = vec![mk_eval(1, "improved"), mk_eval(2, "within_noise"), mk_eval(3, "overfit")];
        assert_eq!(consecutive_eval_stall(&stalled), 2);
        let nudge = assumption_challenge_nudge(&stalled, &[]);
        assert!(nudge.contains("bucket the remaining train-split failures"));
        assert!(nudge.contains("overfit"));
    }

    #[tokio::test]
    async fn persistent_reasoning_db_lifecycle_wait_pause_switch_and_search() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(2).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());

        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("{}@persistent.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (name, slug) VALUES ('PR Org', $1) RETURNING id")
            .bind(format!("pr-org-{}", &Uuid::new_v4().simple().to_string()[..8]))
            .fetch_one(&pool)
            .await?;
        let slug = format!("pr{}", &Uuid::new_v4().simple().to_string()[..8]);
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, approval_mode)
             VALUES ($1, 'Reasoner', 'omp', 'gemini-4-neon', $2, $3, 'auto') RETURNING id",
        )
        .bind(&slug)
        .bind(owner)
        .bind(org)
        .fetch_one(&pool)
        .await?;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (title, description, status, user_id, org_id, assigned_agent_id)
             VALUES ('Persistent solver quest', 'Solve hard optimization', 'in_progress', $1, $2, $3) RETURNING id",
        )
        .bind(owner)
        .bind(org)
        .bind(agent_id)
        .fetch_one(&pool)
        .await?;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, task_id, backend, model, status, working_dir)
             VALUES ($1, 'task', $2, 'omp', 'gemini-4-neon', 'active', 'tasks/pr-1/repo') RETURNING id",
        )
        .bind(agent_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await?;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, prompt, status)
             VALUES ($1, $2, $3, 'task', 'solve it', 'running') RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await?;

        let choice = crate::quests::QuestChoice {
            persistent: Some(true),
            deadline_minutes: Some(120),
            verify_command: Some("cargo test --lib".into()),
            persistent_config: Some(serde_json::to_value(&PersistentConfig {
                deadline_minutes: Some(120),
                min_attempts: Some(2),
                max_attempts: Some(8),
                checkpoint_interval_mins: Some(15),
                target_score: Some(0.95),
                escalation_chain: vec![
                    ReviewerChoice { cli: Some("omp".into()), model: "gemini-4-neon".into() },
                    ReviewerChoice { cli: Some("claude".into()), model: "claude-opus-4".into() },
                ],
                reasoning_effort: Some("high".into()),
            })?),
            ..Default::default()
        }
        .validate()
        .map_err(|e| anyhow::anyhow!(e))?;
        store.set_quest_options(task_id, &choice).await?;

        let clock = store
            .record_reasoning_checkpoint(
                task_id,
                Some(session_id),
                Some(run_id),
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput { clock_only: true, ..Default::default() },
            )
            .await?;
        assert_eq!(clock.attempt_num, 0);
        assert!(!clock.paused);
        assert!(clock.remaining_secs.is_some_and(|s| s > 7000 && s <= 7200));

        let unique_hyp = format!("SpectralRelaxation{}", &Uuid::new_v4().simple().to_string()[..6]);
        let unique_learning = format!("LagrangianDualGap{}", &Uuid::new_v4().simple().to_string()[..6]);
        let cp1 = store
            .record_reasoning_checkpoint(
                task_id,
                Some(session_id),
                Some(run_id),
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    clock_only: false,
                    hypothesis: Some(format!("Use {unique_hyp} for primal bound")),
                    approach: Some("Implemented spectral relaxation pass".into()),
                    outcome: Some("improved".into()),
                    score: Some(0.88),
                    git_sha: Some("111122223333".into()),
                    dead_ends: Some(vec!["Naive greedy search stalls at 0.5".into()]),
                    open_questions: Some(vec!["Check sparse edge case".into()]),
                    constraints_status: Some(vec![ConstraintCheck {
                        name: "unit_tests".into(),
                        status: "pass".into(),
                        detail: Some("24 passed".into()),
                    }]),
                    next_plan: Some("Tighten dual bound".into()),
                    key_learning: Some(format!("Observed {unique_learning} shrinks after warm start")),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(cp1.attempt_num, 1);
        assert_eq!(cp1.best_score, Some(0.88));
        assert_eq!(cp1.best_git_sha.as_deref(), Some("111122223333"));
        assert!(cp1.revision >= 1);

        let patched = store
            .patch_reasoning_state(
                task_id,
                ReasoningPatch {
                    pinned_guidance: Some("Do not change public SQL schema.".into()),
                    extend_minutes: Some(30),
                    ..Default::default()
                },
                "Owner",
            )
            .await?;
        assert_eq!(patched.state.pinned_guidance, "Do not change public SQL schema.");
        assert!(patched.state.revision > cp1.revision);

        let script_spec = crate::script_schedules::ScriptSpec {
            command: "exit 0".into(),
            cwd: None,
            timeout_secs: 30,
            label: None,
        };
        let cond = crate::conditional_schedules::Condition::ExitCode { value: 0 };
        let _wait = store
            .create_quest_wait(crate::conditional_schedules::NewQuestWait {
                user_id: owner,
                agent_id,
                task_id,
                source_run_id: Some(run_id),
                session_id,
                reason: "Waiting for GPU benchmark",
                kind: crate::conditional_schedules::KIND_SCRIPT,
                script: Some(&script_spec),
                check_config: None,
                condition: &cond,
                interval_secs: 60,
                max_wait_minutes: 30,
            })
            .await?;
        let paused_ledger = store.reasoning_ledger(task_id).await?.unwrap();
        assert!(paused_ledger.state.paused_remaining_secs.is_some_and(|s| s > 8500));

        let cancelled = store.cancel_quest_wait_by_task(task_id, "Owner").await?;
        assert!(cancelled);
        let resumed_ledger = store.reasoning_ledger(task_id).await?.unwrap();
        assert!(resumed_ledger.state.paused_remaining_secs.is_none());
        assert!(resumed_ledger.state.deadline_at.is_some());

        let summaries = store.persistent_summaries_for_tasks(&[task_id]).await?;
        let summary = summaries.get(&task_id).expect("persistent summary present");
        assert_eq!(summary.attempt_num, 1);
        assert_eq!(summary.checks_passed, 1);
        assert_eq!(summary.checks_total, 1);
        assert_eq!(summary.best_git_sha.as_deref(), Some("111122223333"));

        assert!(
            store.switch_quest_executor(task_id, "claude", "claude-opus-4", None, "Owner").await.is_err(),
            "switch_quest_executor must refuse while a slice is still running"
        );
        sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1")
            .bind(run_id)
            .execute(&pool)
            .await?;
        let switched = store
            .switch_quest_executor(task_id, "claude", "claude-opus-4", Some("Try deeper proof"), "Owner")
            .await?;
        assert_eq!(switched.session_id, session_id);
        assert_eq!(switched.cli, "claude");
        assert_eq!(switched.model, "claude-opus-4");
        assert!(!switched.same_cli);
        let new_session = store.get_session(switched.session_id).await?.unwrap();
        assert_eq!(new_session.working_dir.as_deref(), Some("tasks/pr-1/repo"));
        assert_eq!(new_session.backend, "claude");
        assert_eq!(new_session.model, "claude-opus-4");
        assert!(new_session.cli_session_id.is_none());
        assert!(
            store.switch_quest_executor(task_id, "claude", "--bad-flag", None, "Owner").await.is_err(),
            "switch_quest_executor must reject leading-dash model names"
        );
        assert!(
            store.switch_quest_executor(task_id, "claude", "bad model", None, "Owner").await.is_err(),
            "switch_quest_executor must reject model names containing whitespace"
        );

        for n in 2..=55 {
            sqlx::query(
                "INSERT INTO quest_reasoning_attempts (task_id, attempt_num, cli, model, hypothesis, approach, outcome)
                 VALUES ($1, $2, 'claude', 'claude-opus-4', 'h', 'a', 'inconclusive')",
            )
            .bind(task_id)
            .bind(n)
            .execute(&pool)
            .await?;
        }
        let latest = store.list_reasoning_attempts(task_id, 50).await?;
        assert_eq!(latest.len(), 50);
        assert_eq!(latest.first().map(|a| a.attempt_num), Some(6));
        assert_eq!(latest.last().map(|a| a.attempt_num), Some(55));
        let ledger_after_55 = store.reasoning_ledger(task_id).await?.unwrap();
        assert_eq!(ledger_after_55.attempts.last().map(|a| a.attempt_num), Some(55));

        let hyp_hits = store.search(owner, crate::access::Role::Admin, org, &unique_hyp, 10).await?;
        assert!(hyp_hits.quests.iter().any(|q| q.id == task_id), "search should match reasoning hypothesis");
        let learn_hits = store.search(owner, crate::access::Role::Admin, org, &unique_learning, 10).await?;
        assert!(learn_hits.quests.iter().any(|q| q.id == task_id), "search should match attempt key_learning");
        Ok(())
    }

    #[tokio::test]
    async fn eval_guard_db_round_trip() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(2).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());

        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("{}@evalguard.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (name, slug) VALUES ('Eval Org', $1) RETURNING id")
            .bind(format!("eval-org-{}", &Uuid::new_v4().simple().to_string()[..8]))
            .fetch_one(&pool)
            .await?;
        let slug = format!("ev{}", &Uuid::new_v4().simple().to_string()[..8]);
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, approval_mode)
             VALUES ($1, 'EvalAgent', 'omp', 'gemini-4-neon', $2, $3, 'auto') RETURNING id",
        )
        .bind(&slug)
        .bind(owner)
        .bind(org)
        .fetch_one(&pool)
        .await?;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (title, description, status, user_id, org_id, assigned_agent_id, persistent_mode)
             VALUES ('Hillclimb prompt', 'Tune classifier', 'in_progress', $1, $2, $3, TRUE) RETURNING id",
        )
        .bind(owner)
        .bind(org)
        .bind(agent_id)
        .fetch_one(&pool)
        .await?;

        let r1 = store
            .record_reasoning_checkpoint(
                task_id,
                None,
                None,
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    hypothesis: Some("5-pass baseline".into()),
                    approach: Some("Baseline measurement".into()),
                    train_score: Some(0.72),
                    test_score: Some(0.70),
                    noise_band: Some(0.02),
                    quality_floor: Some(0.68),
                    git_sha: Some("base1111".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(r1.eval_verdict.as_deref(), Some("improved"));
        assert_eq!(r1.should_revert, Some(false));
        assert_eq!(r1.best_test_score, Some(0.70));
        assert_eq!(r1.best_train_score, Some(0.72));
        assert_eq!(r1.best_git_sha.as_deref(), Some("base1111"));

        let r2 = store
            .record_reasoning_checkpoint(
                task_id,
                None,
                None,
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    approach: Some("Add structured decision boundary".into()),
                    train_score: Some(0.80),
                    test_score: Some(0.78),
                    git_sha: Some("good2222".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(r2.eval_verdict.as_deref(), Some("improved"));
        assert_eq!(r2.best_test_score, Some(0.78));
        assert_eq!(r2.best_train_score, Some(0.80));
        assert_eq!(r2.best_git_sha.as_deref(), Some("good2222"));

        let r3 = store
            .record_reasoning_checkpoint(
                task_id,
                None,
                None,
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    approach: Some("Small wording tweak".into()),
                    train_score: Some(0.81),
                    test_score: Some(0.79),
                    git_sha: Some("noisy333".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(r3.eval_verdict.as_deref(), Some("within_noise"));
        assert_eq!(r3.should_revert, Some(true));
        assert_eq!(r3.best_test_score, Some(0.78));
        assert_eq!(r3.best_git_sha.as_deref(), Some("good2222"));

        let r4 = store
            .record_reasoning_checkpoint(
                task_id,
                None,
                None,
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    approach: Some("Memorize train edge cases".into()),
                    train_score: Some(0.92),
                    test_score: Some(0.77),
                    git_sha: Some("over4444".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(r4.eval_verdict.as_deref(), Some("overfit"));
        assert_eq!(r4.should_revert, Some(true));
        assert_eq!(r4.stall_bucket_recommended, Some(true));
        assert_eq!(r4.best_test_score, Some(0.78));
        assert_eq!(r4.best_git_sha.as_deref(), Some("good2222"));

        let r5 = store
            .record_reasoning_checkpoint(
                task_id,
                None,
                None,
                "omp",
                "gemini-4-neon",
                ReasoningCheckpointInput {
                    approach: Some("Swap to tiny model".into()),
                    train_score: Some(0.66),
                    test_score: Some(0.64),
                    git_sha: Some("drop5555".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(r5.eval_verdict.as_deref(), Some("below_floor"));
        assert_eq!(r5.should_revert, Some(true));
        assert_eq!(r5.best_test_score, Some(0.78));
        assert_eq!(r5.best_git_sha.as_deref(), Some("good2222"));

        let ledger = store.reasoning_ledger(task_id).await?.unwrap();
        assert_eq!(ledger.state.best_test_score, Some(0.78));
        assert_eq!(ledger.state.best_train_score, Some(0.80));
        assert_eq!(ledger.state.noise_band, Some(0.02));
        assert_eq!(ledger.state.quality_floor, Some(0.68));
        assert_eq!(ledger.state.latest_eval_verdict.as_deref(), Some("below_floor"));
        assert_eq!(ledger.attempts.len(), 5);
        assert_eq!(ledger.attempts[2].eval_verdict.as_deref(), Some("within_noise"));
        assert_eq!(ledger.attempts[3].eval_verdict.as_deref(), Some("overfit"));
        assert_eq!(ledger.attempts[4].eval_verdict.as_deref(), Some("below_floor"));

        let summary = store.persistent_summary_for_task(task_id).await?.unwrap();
        assert_eq!(summary.best_test_score, Some(0.78));
        assert_eq!(summary.best_train_score, Some(0.80));
        assert_eq!(summary.eval_verdict.as_deref(), Some("below_floor"));
        Ok(())
    }
}
