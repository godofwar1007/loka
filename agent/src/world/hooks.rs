use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

use loka_shared::run_causes::Required;
use loka_shared::world::AgentSession;
use serde_json::Value;
use uuid::Uuid;

use super::mcp::tool_results;
use super::prompts;
use super::tool_catalog::Role as ToolRole;

pub const MAX_TOOL_ARG_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ARG_DEPTH: usize = 32;
pub const REPEAT_FAILURE_THRESHOLD: usize = 3;
const MAX_TRACKED_SCOPES: usize = 512;

pub const MISSING_REPORT_FEEDBACK: &str =
    "No task report was submitted yet. Call submit_report (or end with a valid <!-- report --> JSON block) with status done or blocked.";
pub const MISSING_VERDICT_FEEDBACK: &str =
    "No review verdict was submitted yet. Call submit_verdict (or end with a valid <!-- verdict --> JSON block) with verdict approve or changes.";

#[derive(Debug, Clone)]
pub struct PreToolCtx<'a> {
    pub tool_name: &'a str,
    pub args: &'a Value,
    pub role: ToolRole,
    pub scope_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreToolDecision {
    Allow,
    Deny(String),
}

pub trait PreToolHook: Send + Sync {
    fn name(&self) -> &'static str;
    fn before_call(&self, ctx: &PreToolCtx<'_>) -> PreToolDecision;
}

#[derive(Debug, Clone)]
pub struct PostToolCtx<'a> {
    pub tool_name: &'a str,
    pub args: &'a Value,
    pub role: ToolRole,
    pub scope_id: Uuid,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostToolResult {
    pub text: String,
    pub is_error: bool,
    pub repeat_failure_count: usize,
    pub truncated: bool,
}

pub trait PostToolHook: Send + Sync {
    fn name(&self) -> &'static str;
    fn after_call(&self, ctx: &PostToolCtx<'_>, result: &mut PostToolResult);
}

#[derive(Debug, Clone)]
pub struct PersistentStopState<'a> {
    pub attempt_num: i32,
    pub min_attempts: i32,
    pub max_attempts: i32,
    pub deadline_remaining_secs: Option<i64>,
    pub paused: bool,
    pub cap_breached: bool,
    pub verify_passed: Option<bool>,
    pub verify_detail: Option<&'a str>,
    pub consecutive_non_improving: usize,
    pub latest_eval_verdict: Option<&'a str>,
    pub eval_stall_streak: usize,
    pub best_git_sha: Option<&'a str>,
    pub quality_floor_met: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct StopCtx<'a> {
    pub kind: &'a str,
    pub session: &'a AgentSession,
    pub output: &'a str,
    pub submitted_report: Option<&'a Value>,
    pub submitted_verdict: Option<&'a Value>,
    pub yielded_to_wait: bool,
    pub pr_merged: bool,
    pub persistent: Option<PersistentStopState<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    SubmittedReport,
    SubmittedVerdict,
    YieldedToWait,
    ParsedContract,
    NotRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopDecision {
    Complete(StopReason),
    PreworkPending,
    NeedsFeedback { required: Required, feedback: String },
    ContinuePersistent { feedback: String, challenge_assumptions: bool },
}

impl StopDecision {
    pub fn contract_open(&self) -> bool {
        matches!(
            self,
            Self::NeedsFeedback { .. } | Self::PreworkPending | Self::ContinuePersistent { .. }
        )
    }
    #[allow(dead_code)]
    pub fn skips_completion_check(&self) -> bool {
        matches!(
            self,
            Self::Complete(
                StopReason::SubmittedReport | StopReason::SubmittedVerdict | StopReason::YieldedToWait
            )
        )
    }

    #[allow(dead_code)]
    pub fn required(&self) -> Option<Required> {
        match self {
            Self::NeedsFeedback { required, .. } => Some(*required),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopOutcome {
    pub merged_output: String,
    pub decision: StopDecision,
}

pub trait StopHook: Send + Sync {
    fn name(&self) -> &'static str;
    fn evaluate(&self, ctx: &StopCtx<'_>, merged_output: &str) -> Option<StopDecision>;
}

#[derive(Default)]
pub struct HookPipeline {
    pre: Vec<Box<dyn PreToolHook>>,
    post: Vec<Box<dyn PostToolHook>>,
    stop: Vec<Box<dyn StopHook>>,
}

impl HookPipeline {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn default_loka(tracker: Arc<RepeatFailureTracker>) -> Self {
        Self::empty()
            .with_pre(Box::new(StructuralArgsGuard))
            .with_post(Box::new(OutputBoundHook::default()))
            .with_post(Box::new(RepeatFailureHook::new(tracker, REPEAT_FAILURE_THRESHOLD)))
            .with_stop(Box::new(PersistentVerifyStopHook))
            .with_stop(Box::new(NativeCompletionStopHook))
            .with_stop(Box::new(ContractStopHook))
    }

    pub fn with_pre(mut self, hook: Box<dyn PreToolHook>) -> Self {
        self.pre.push(hook);
        self
    }

    pub fn with_post(mut self, hook: Box<dyn PostToolHook>) -> Self {
        self.post.push(hook);
        self
    }

    pub fn with_stop(mut self, hook: Box<dyn StopHook>) -> Self {
        self.stop.push(hook);
        self
    }

    #[allow(dead_code)]
    pub fn pre_hook_names(&self) -> Vec<&'static str> {
        self.pre.iter().map(|h| h.name()).collect()
    }

    #[allow(dead_code)]
    pub fn post_hook_names(&self) -> Vec<&'static str> {
        self.post.iter().map(|h| h.name()).collect()
    }

    #[allow(dead_code)]
    pub fn stop_hook_names(&self) -> Vec<&'static str> {
        self.stop.iter().map(|h| h.name()).collect()
    }

    pub fn run_pre(&self, ctx: &PreToolCtx<'_>) -> PreToolDecision {
        for hook in &self.pre {
            if let PreToolDecision::Deny(reason) = hook.before_call(ctx) {
                tracing::debug!(
                    hook = hook.name(),
                    tool = ctx.tool_name,
                    role = ?ctx.role,
                    scope = %ctx.scope_id,
                    "PreToolUse hook denied tool call"
                );
                return PreToolDecision::Deny(reason);
            }
        }
        PreToolDecision::Allow
    }

    pub fn run_post(&self, ctx: &PostToolCtx<'_>, text: String) -> PostToolResult {
        let mut result = PostToolResult {
            text,
            is_error: ctx.is_error,
            repeat_failure_count: 0,
            truncated: false,
        };
        for hook in &self.post {
            let before_len = result.text.len();
            hook.after_call(ctx, &mut result);
            if result.text.len() != before_len {
                tracing::debug!(
                    hook = hook.name(),
                    tool = ctx.tool_name,
                    role = ?ctx.role,
                    scope = %ctx.scope_id,
                    "PostToolUse hook adjusted tool result"
                );
            }
        }
        result
    }

    pub fn run_stop(&self, ctx: &StopCtx<'_>) -> StopOutcome {
        let merged_output = match ctx.kind {
            "task" | "followup" => prompts::merge_submitted_report(ctx.output, ctx.submitted_report),
            "review" => prompts::merge_submitted_verdict(ctx.output, ctx.submitted_verdict),
            _ => ctx.output.to_string(),
        };
        let mut matched: Option<(&'static str, StopDecision)> = None;
        for hook in &self.stop {
            if let Some(decision) = hook.evaluate(ctx, &merged_output) {
                matched = Some((hook.name(), decision));
                break;
            }
        }
        let (hook_name, decision) = matched.unwrap_or(("default", StopDecision::Complete(StopReason::NotRequired)));
        tracing::debug!(
            hook = hook_name,
            kind = ctx.kind,
            session = %ctx.session.id,
            open = decision.contract_open(),
            "Stop hook evaluated run completion"
        );
        StopOutcome { merged_output, decision }
    }
}

pub struct StructuralArgsGuard;

impl PreToolHook for StructuralArgsGuard {
    fn name(&self) -> &'static str {
        "structural_args_guard"
    }

    fn before_call(&self, ctx: &PreToolCtx<'_>) -> PreToolDecision {
        let tool = ctx.tool_name.trim();
        if tool.is_empty() {
            return PreToolDecision::Deny("tool name is required".into());
        }
        if !ctx.args.is_object() {
            return PreToolDecision::Deny(format!("{tool} expects a JSON object for arguments"));
        }
        if exceeds_depth(ctx.args, MAX_ARG_DEPTH) {
            return PreToolDecision::Deny(format!("{tool} arguments are nested deeper than Loka's {MAX_ARG_DEPTH} level limit"));
        }
        if contains_nul(ctx.args) {
            return PreToolDecision::Deny(format!("{tool} arguments contain a NUL byte, which is not allowed"));
        }
        let serialized_len = serde_json::to_vec(ctx.args).map(|bytes| bytes.len()).unwrap_or(0);
        if serialized_len > MAX_TOOL_ARG_BYTES {
            return PreToolDecision::Deny(format!(
                "{tool} arguments are {serialized_len} bytes, over Loka's {MAX_TOOL_ARG_BYTES} byte limit"
            ));
        }
        PreToolDecision::Allow
    }
}

fn exceeds_depth(value: &Value, max_depth: usize) -> bool {
    match value {
        Value::Array(items) => max_depth == 0 || items.iter().any(|item| exceeds_depth(item, max_depth - 1)),
        Value::Object(map) => max_depth == 0 || map.values().any(|item| exceeds_depth(item, max_depth - 1)),
        _ => false,
    }
}

fn contains_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.as_bytes().contains(&0),
        Value::Array(items) => items.iter().any(contains_nul),
        Value::Object(map) => map.iter().any(|(k, v)| k.as_bytes().contains(&0) || contains_nul(v)),
        _ => false,
    }
}

pub struct OutputBoundHook {
    budget: usize,
}

impl Default for OutputBoundHook {
    fn default() -> Self {
        Self { budget: tool_results::INLINE_BYTES }
    }
}

impl OutputBoundHook {
    #[allow(dead_code)]
    pub fn with_budget(budget: usize) -> Self {
        Self { budget }
    }
}

impl PostToolHook for OutputBoundHook {
    fn name(&self) -> &'static str {
        "output_bound"
    }

    fn after_call(&self, ctx: &PostToolCtx<'_>, result: &mut PostToolResult) {
        if !result.is_error && ctx.tool_name == "read_tool_result" {
            return;
        }
        if result.text.len() <= self.budget {
            return;
        }
        let marker = format!(
            "\n\n[Output shortened from {} bytes to stay within Loka's inline tool-result budget.]\n\n",
            result.text.len()
        );
        result.text = tool_results::excerpt(&result.text, self.budget, &marker);
        result.truncated = true;
    }
}

#[derive(Debug, Clone, Copy)]
struct FailureStreak {
    fingerprint: u64,
    count: usize,
}

#[derive(Default)]
pub struct RepeatFailureTracker {
    streaks: Mutex<HashMap<Uuid, FailureStreak>>,
}

impl RepeatFailureTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, scope_id: Uuid, tool_name: &str, args: &Value, is_error: bool) -> usize {
        let mut guard = self.streaks.lock().unwrap();
        if !is_error {
            guard.remove(&scope_id);
            return 0;
        }
        let fingerprint = call_fingerprint(tool_name, args);
        if guard.len() >= MAX_TRACKED_SCOPES && !guard.contains_key(&scope_id) {
            guard.clear();
        }
        let next = match guard.get(&scope_id).copied() {
            Some(prev) if prev.fingerprint == fingerprint => prev.count.saturating_add(1),
            _ => 1,
        };
        guard.insert(scope_id, FailureStreak { fingerprint, count: next });
        next
    }

    pub fn clear(&self, scope_id: Uuid) {
        let mut guard = self.streaks.lock().unwrap();
        guard.remove(&scope_id);
    }

    #[allow(dead_code)]
    pub fn tracked_scopes(&self) -> usize {
        self.streaks.lock().unwrap().len()
    }
}

pub struct RepeatFailureHook {
    tracker: Arc<RepeatFailureTracker>,
    threshold: usize,
}

impl RepeatFailureHook {
    pub fn new(tracker: Arc<RepeatFailureTracker>, threshold: usize) -> Self {
        Self {
            tracker,
            threshold: threshold.max(2),
        }
    }
}

impl PostToolHook for RepeatFailureHook {
    fn name(&self) -> &'static str {
        "repeat_failure_detector"
    }

    fn after_call(&self, ctx: &PostToolCtx<'_>, result: &mut PostToolResult) {
        let count = self.tracker.record(ctx.scope_id, ctx.tool_name, ctx.args, result.is_error);
        result.repeat_failure_count = count;
        if result.is_error && count >= self.threshold {
            let hint = format!(
                "[hint: this exact {} call failed {count} times in a row. Check your inputs or try a different approach instead of retrying unchanged.]",
                ctx.tool_name.trim()
            );
            if result.text.is_empty() {
                result.text = hint;
            } else {
                result.text = format!("{}\n\n{hint}", result.text);
            }
        }
    }
}

fn call_fingerprint(tool_name: &str, args: &Value) -> u64 {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    hash_bytes(&mut state, tool_name.trim().as_bytes());
    hash_bytes(&mut state, &[0xff]);
    hash_value(&mut state, args);
    state
}

fn hash_bytes(state: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *state ^= u64::from(byte);
        *state = state.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn hash_value(state: &mut u64, value: &Value) {
    match value {
        Value::Null => hash_bytes(state, b"n"),
        Value::Bool(b) => hash_bytes(state, if *b { b"t" } else { b"f" }),
        Value::Number(n) => {
            hash_bytes(state, b"#");
            hash_bytes(state, n.to_string().as_bytes());
            hash_bytes(state, b";");
        }
        Value::String(s) => {
            hash_bytes(state, b"s");
            hash_bytes(state, &(s.len() as u64).to_le_bytes());
            hash_bytes(state, s.as_bytes());
        }
        Value::Array(items) => {
            hash_bytes(state, b"[");
            hash_bytes(state, &(items.len() as u64).to_le_bytes());
            for item in items {
                hash_value(state, item);
            }
            hash_bytes(state, b"]");
        }
        Value::Object(map) => {
            hash_bytes(state, b"{");
            let sorted: BTreeMap<&str, &Value> = map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            hash_bytes(state, &(sorted.len() as u64).to_le_bytes());
            for (k, v) in sorted {
                hash_bytes(state, &(k.len() as u64).to_le_bytes());
                hash_bytes(state, k.as_bytes());
                hash_value(state, v);
            }
            hash_bytes(state, b"}");
        }
    }
}

pub struct PersistentVerifyStopHook;

impl StopHook for PersistentVerifyStopHook {
    fn name(&self) -> &'static str {
        "persistent_verify_stop"
    }

    fn evaluate(&self, ctx: &StopCtx<'_>, merged_output: &str) -> Option<StopDecision> {
        if !matches!(ctx.kind, "task" | "followup") {
            return None;
        }
        let p = ctx.persistent.as_ref()?;
        if ctx.yielded_to_wait || p.paused {
            return Some(StopDecision::Complete(StopReason::YieldedToWait));
        }
        if p.cap_breached {
            return None;
        }
        if p.deadline_remaining_secs.is_some_and(|secs| secs <= 0) {
            return None;
        }
        if p.attempt_num >= p.max_attempts {
            return None;
        }
        let challenge_assumptions = p.consecutive_non_improving
            >= loka_shared::persistent_reasoning::ASSUMPTION_CHALLENGE_STREAK
            || p.eval_stall_streak >= loka_shared::persistent_reasoning::EVAL_STALL_BUCKET_STREAK;
        let mut eval_notes: Vec<String> = Vec::new();
        if let Some(verdict) = p
            .latest_eval_verdict
            .filter(|v| matches!(*v, "overfit" | "within_noise" | "below_floor"))
        {
            let target_ref = p
                .best_git_sha
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("commit {}", s.chars().take(12).collect::<String>()))
                .unwrap_or_else(|| "the previous best commit".to_string());
            eval_notes.push(format!(
                "Eval guard flagged the latest checkpoint as {verdict}: revert to {target_ref} before testing the next hypothesis."
            ));
        }
        if p.eval_stall_streak >= loka_shared::persistent_reasoning::EVAL_STALL_BUCKET_STREAK {
            eval_notes.push(format!(
                "Eval stall detected ({} rounds without held-out test gain): pause edits, bucket remaining train failures by root cause (never inspect held-out test inputs), and switch to a new structural hypothesis.",
                p.eval_stall_streak
            ));
        }
        let eval_suffix = if eval_notes.is_empty() {
            String::new()
        } else {
            format!("\n{}", eval_notes.join("\n"))
        };
        let parsed = prompts::parse_report(merged_output);
        match parsed.as_ref().and_then(|r| r.status.as_deref()) {
            Some("blocked") => None,
            Some("done") => {
                let verify_ok = p.verify_passed.unwrap_or(true);
                let min_ok = p.attempt_num >= p.min_attempts;
                let floor_ok = p.quality_floor_met.unwrap_or(true);
                if verify_ok && min_ok && floor_ok {
                    return None;
                }
                let mut reasons = Vec::new();
                if !verify_ok {
                    let detail = p
                        .verify_detail
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("verify_command exited non-zero");
                    reasons.push(format!("Deterministic verification failed: {detail}"));
                }
                if !min_ok {
                    reasons.push(format!(
                        "Only {} of {} required persistent reasoning attempts recorded so far; inspect edge cases, record another attempt via reasoning_checkpoint, and re-verify.",
                        p.attempt_num, p.min_attempts
                    ));
                }
                if !floor_ok {
                    reasons.push(
                        "Best held-out test score has not met quality_floor yet; keep iterating to clear the floor or submit status blocked if it cannot be reached.".to_string()
                    );
                }
                reasons.extend(eval_notes);
                Some(StopDecision::ContinuePersistent {
                    feedback: reasons.join("\n"),
                    challenge_assumptions,
                })
            }
            _ => {
                let remaining = p
                    .deadline_remaining_secs
                    .map(|s| format!(" ({} remaining before deadline)", loka_shared::persistent_reasoning::format_duration_compact(s)))
                    .unwrap_or_default();
                let detail = match p.verify_passed {
                    Some(false) => format!(
                        "\nLatest verify_command check failed: {}",
                        p.verify_detail.unwrap_or("non-zero exit")
                    ),
                    _ => String::new(),
                };
                Some(StopDecision::ContinuePersistent {
                    feedback: format!(
                        "[persistent reasoning slice continuation]{remaining}\nContinue from your Reasoning Ledger and current worktree state. Test your next plan, record progress with reasoning_checkpoint, and call submit_report with status done only once every check passes.{detail}{eval_suffix}"
                    ),
                    challenge_assumptions,
                })
            }
        }
    }
}

pub struct NativeCompletionStopHook;

impl StopHook for NativeCompletionStopHook {
    fn name(&self) -> &'static str {
        "native_completion_stop"
    }

    fn evaluate(&self, ctx: &StopCtx<'_>, merged_output: &str) -> Option<StopDecision> {
        if matches!(ctx.kind, "task" | "followup") && ctx.yielded_to_wait {
            return Some(StopDecision::Complete(StopReason::YieldedToWait));
        }
        if matches!(ctx.kind, "task" | "followup")
            && ctx.submitted_report.is_some()
            && prompts::parse_report(merged_output).is_some_and(|report| report.status.is_some())
        {
            return Some(StopDecision::Complete(StopReason::SubmittedReport));
        }
        if ctx.kind == "review" && ctx.submitted_verdict.is_some() && !prompts::needs_verdict(merged_output) {
            return Some(StopDecision::Complete(StopReason::SubmittedVerdict));
        }
        None
    }
}

pub struct ContractStopHook;

impl StopHook for ContractStopHook {
    fn name(&self) -> &'static str {
        "contract_stop"
    }

    fn evaluate(&self, ctx: &StopCtx<'_>, merged_output: &str) -> Option<StopDecision> {
        if matches!(ctx.kind, "task" | "followup")
            && loka_shared::quests::single_prework_phase(ctx.session.asked_by.as_ref()).is_some()
        {
            return Some(StopDecision::PreworkPending);
        }
        let reported = || prompts::parse_report(merged_output).is_some_and(|report| report.status.is_some());
        let decision = match ctx.kind {
            "task" => {
                if ctx.session.planning() {
                    StopDecision::Complete(StopReason::NotRequired)
                } else if reported() {
                    StopDecision::Complete(StopReason::ParsedContract)
                } else {
                    StopDecision::NeedsFeedback {
                        required: Required::Report,
                        feedback: MISSING_REPORT_FEEDBACK.into(),
                    }
                }
            }
            "followup" => {
                if ctx.session.role != "task"
                    || ctx.session.status != "active"
                    || ctx.session.planning()
                    || ctx.pr_merged
                {
                    StopDecision::Complete(StopReason::NotRequired)
                } else if reported()
                    || prompts::stored_report(ctx.session.summary.as_deref())
                        .and_then(|report| report.status)
                        .is_some()
                {
                    StopDecision::Complete(StopReason::ParsedContract)
                } else {
                    StopDecision::NeedsFeedback {
                        required: Required::Report,
                        feedback: MISSING_REPORT_FEEDBACK.into(),
                    }
                }
            }
            "review" => {
                if loka_shared::quests::compare_candidates(ctx.session).is_some() {
                    StopDecision::Complete(StopReason::NotRequired)
                } else if !prompts::needs_verdict(merged_output) {
                    StopDecision::Complete(StopReason::ParsedContract)
                } else {
                    StopDecision::NeedsFeedback {
                        required: Required::Verdict,
                        feedback: MISSING_VERDICT_FEEDBACK.into(),
                    }
                }
            }
            _ => StopDecision::Complete(StopReason::NotRequired),
        };
        Some(decision)
    }
}

static GLOBAL_TRACKER: LazyLock<Arc<RepeatFailureTracker>> =
    LazyLock::new(|| Arc::new(RepeatFailureTracker::new()));

static DEFAULT_PIPELINE: LazyLock<HookPipeline> =
    LazyLock::new(|| HookPipeline::default_loka(GLOBAL_TRACKER.clone()));

pub fn default_pipeline() -> &'static HookPipeline {
    &DEFAULT_PIPELINE
}

pub fn clear_run_state(scope_id: Uuid) {
    GLOBAL_TRACKER.clear(scope_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn sample_session(role: &str, status: &str, summary: Option<&str>) -> AgentSession {
        serde_json::from_value(json!({
            "id": Uuid::new_v4(),
            "agent_id": Uuid::new_v4(),
            "role": role,
            "backend": "claude",
            "model": "sonnet",
            "task_id": Uuid::new_v4(),
            "working_dir": "tasks/test",
            "status": status,
            "summary": summary,
            "usage_baseline": null,
            "review": false,
            "review_rounds": 0,
            "context_tokens": 0,
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap()
    }

    #[test]
    fn pre_tool_guard_validates_tool_name_shape_nul_depth_and_size() {
        let pipeline = HookPipeline::default_loka(Arc::new(RepeatFailureTracker::new()));
        let scope = Uuid::new_v4();

        assert_eq!(
            pipeline.run_pre(&PreToolCtx { tool_name: "my_quest", args: &json!({}), role: ToolRole::Quest, scope_id: scope }),
            PreToolDecision::Allow
        );

        assert!(matches!(
            pipeline.run_pre(&PreToolCtx { tool_name: "   ", args: &json!({}), role: ToolRole::Quest, scope_id: scope }),
            PreToolDecision::Deny(msg) if msg.contains("tool name is required")
        ));

        for bad_args in [json!([1, 2]), json!("text"), json!(42), json!(true), Value::Null] {
            assert!(
                matches!(
                    pipeline.run_pre(&PreToolCtx { tool_name: "my_quest", args: &bad_args, role: ToolRole::Quest, scope_id: scope }),
                    PreToolDecision::Deny(msg) if msg.contains("JSON object")
                ),
                "expected non-object args {bad_args} to be denied"
            );
        }

        let with_nul = json!({ "title": "hello\0world" });
        assert!(matches!(
            pipeline.run_pre(&PreToolCtx { tool_name: "create_task", args: &with_nul, role: ToolRole::Main, scope_id: scope }),
            PreToolDecision::Deny(msg) if msg.contains("NUL byte")
        ));

        let mut deep = json!({ "leaf": 1 });
        for _ in 0..=MAX_ARG_DEPTH {
            deep = json!({ "nested": deep });
        }
        assert!(matches!(
            pipeline.run_pre(&PreToolCtx { tool_name: "show_ui", args: &deep, role: ToolRole::Main, scope_id: scope }),
            PreToolDecision::Deny(msg) if msg.contains("nested deeper")
        ));

        let huge = json!({ "body": "x".repeat(MAX_TOOL_ARG_BYTES + 64) });
        assert!(matches!(
            pipeline.run_pre(&PreToolCtx { tool_name: "write_report", args: &huge, role: ToolRole::Quest, scope_id: scope }),
            PreToolDecision::Deny(msg) if msg.contains("byte limit")
        ));
    }

    #[test]
    fn post_tool_repeat_failure_detects_three_identical_failures_and_resets() {
        let tracker = Arc::new(RepeatFailureTracker::new());
        let pipeline = HookPipeline::default_loka(tracker.clone());
        let scope = Uuid::new_v4();
        let args_a = json!({ "b": 2, "a": 1 });
        let args_b = json!({ "a": 1, "b": 2 });

        let ctx_a = PostToolCtx { tool_name: "create_task", args: &args_a, role: ToolRole::Main, scope_id: scope, is_error: true };
        let ctx_b = PostToolCtx { tool_name: "create_task", args: &args_b, role: ToolRole::Main, scope_id: scope, is_error: true };

        let first = pipeline.run_post(&ctx_a, "title is required".into());
        assert_eq!(first.repeat_failure_count, 1);
        assert!(!first.text.contains("[hint:"));

        let second = pipeline.run_post(&ctx_b, "title is required".into());
        assert_eq!(second.repeat_failure_count, 2);
        assert!(!second.text.contains("[hint:"));

        let third = pipeline.run_post(&ctx_a, "title is required".into());
        assert_eq!(third.repeat_failure_count, 3);
        assert!(third.text.contains("failed 3 times in a row"));
        assert!(third.text.contains("different approach"));

        let fourth = pipeline.run_post(&ctx_b, "title is required".into());
        assert_eq!(fourth.repeat_failure_count, 4);
        assert!(fourth.text.contains("failed 4 times in a row"));

        let other_scope = PostToolCtx { scope_id: Uuid::new_v4(), ..ctx_a.clone() };
        let isolated = pipeline.run_post(&other_scope, "title is required".into());
        assert_eq!(isolated.repeat_failure_count, 1);
        assert!(!isolated.text.contains("[hint:"));

        let ok = pipeline.run_post(&PostToolCtx { is_error: false, ..ctx_a.clone() }, "created".into());
        assert_eq!(ok.repeat_failure_count, 0);
        assert_eq!(ok.text, "created");

        let after_ok = pipeline.run_post(&ctx_a, "title is required".into());
        assert_eq!(after_ok.repeat_failure_count, 1);
        assert!(!after_ok.text.contains("[hint:"));

        tracker.clear(scope);
        assert_eq!(tracker.tracked_scopes(), 1);
    }

    #[test]
    fn post_tool_output_bound_truncates_oversized_results_except_read_tool_result() {
        let pipeline = HookPipeline::empty().with_post(Box::new(OutputBoundHook::with_budget(512)));
        let scope = Uuid::new_v4();
        let big = "line\n".repeat(400);

        let err_ctx = PostToolCtx { tool_name: "run_log", args: &json!({}), role: ToolRole::Main, scope_id: scope, is_error: true };
        let bounded = pipeline.run_post(&err_ctx, big.clone());
        assert!(bounded.truncated);
        assert!(bounded.text.len() <= 512);
        assert!(bounded.text.contains("Output shortened from"));

        let read_ctx = PostToolCtx { tool_name: "read_tool_result", args: &json!({}), role: ToolRole::Quest, scope_id: scope, is_error: false };
        let kept = pipeline.run_post(&read_ctx, big.clone());
        assert!(!kept.truncated);
        assert_eq!(kept.text.len(), big.len());
    }

    #[test]
    fn stop_hooks_integrate_submit_report_submit_verdict_and_wait_for_condition() {
        let pipeline = HookPipeline::default_loka(Arc::new(RepeatFailureTracker::new()));
        let task_session = sample_session("task", "active", None);

        let submitted = json!({ "status": "done", "summary": "Completed task and ran checks." });
        let report_stop = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "All set.",
            submitted_report: Some(&submitted),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(report_stop.decision, StopDecision::Complete(StopReason::SubmittedReport));
        assert!(!report_stop.decision.contract_open());
        assert!(report_stop.decision.skips_completion_check());
        assert!(prompts::parse_report(&report_stop.merged_output).is_some());

        let wait_stop = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Waiting for CI checks to finish.",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: true,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(wait_stop.decision, StopDecision::Complete(StopReason::YieldedToWait));
        assert!(!wait_stop.decision.contract_open());
        assert!(wait_stop.decision.skips_completion_check());

        let missing_report = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "I edited the file.",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(missing_report.decision.required(), Some(Required::Report));
        assert!(missing_report.decision.contract_open());
        assert!(!missing_report.decision.skips_completion_check());
        assert!(matches!(
            missing_report.decision,
            StopDecision::NeedsFeedback { ref feedback, .. } if feedback.contains("submit_report")
        ));

        let review_session = sample_session("review", "active", None);
        let verdict_val = json!({ "verdict": "approve", "summary": "Looks solid.", "findings": [] });
        let verdict_stop = pipeline.run_stop(&StopCtx {
            kind: "review",
            session: &review_session,
            output: "LGTM.",
            submitted_report: None,
            submitted_verdict: Some(&verdict_val),
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(verdict_stop.decision, StopDecision::Complete(StopReason::SubmittedVerdict));
        assert!(!verdict_stop.decision.contract_open());
        assert!(verdict_stop.decision.skips_completion_check());
        assert!(!prompts::needs_verdict(&verdict_stop.merged_output));

        let missing_verdict = pipeline.run_stop(&StopCtx {
            kind: "review",
            session: &review_session,
            output: "Checked the diff, looks mostly fine.",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(missing_verdict.decision.required(), Some(Required::Verdict));
        assert!(missing_verdict.decision.contract_open());
        assert!(matches!(
            missing_verdict.decision,
            StopDecision::NeedsFeedback { ref feedback, .. } if feedback.contains("submit_verdict")
        ));

        let legacy_block = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.\n<!-- report\n{\"status\":\"done\",\"summary\":\"legacy\"}\nreport -->",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(legacy_block.decision, StopDecision::Complete(StopReason::ParsedContract));
        assert!(!legacy_block.decision.contract_open());
    }

    #[test]
    fn custom_composable_hooks_run_in_registration_order() {
        struct BlockTool(&'static str);
        impl PreToolHook for BlockTool {
            fn name(&self) -> &'static str {
                "block_tool"
            }
            fn before_call(&self, ctx: &PreToolCtx<'_>) -> PreToolDecision {
                if ctx.tool_name == self.0 {
                    PreToolDecision::Deny(format!("{} blocked by test hook", self.0))
                } else {
                    PreToolDecision::Allow
                }
            }
        }

        struct TagPost;
        impl PostToolHook for TagPost {
            fn name(&self) -> &'static str {
                "tag_post"
            }
            fn after_call(&self, _ctx: &PostToolCtx<'_>, result: &mut PostToolResult) {
                result.text.push_str(" [tagged]");
            }
        }

        let pipeline = HookPipeline::default_loka(Arc::new(RepeatFailureTracker::new()))
            .with_pre(Box::new(BlockTool("delete_task")))
            .with_post(Box::new(TagPost));

        assert_eq!(pipeline.pre_hook_names(), vec!["structural_args_guard", "block_tool"]);
        assert_eq!(pipeline.post_hook_names(), vec!["output_bound", "repeat_failure_detector", "tag_post"]);
        assert_eq!(pipeline.stop_hook_names(), vec!["persistent_verify_stop", "native_completion_stop", "contract_stop"]);

        let scope = Uuid::new_v4();
        assert!(matches!(
            pipeline.run_pre(&PreToolCtx { tool_name: "delete_task", args: &json!({}), role: ToolRole::Main, scope_id: scope }),
            PreToolDecision::Deny(msg) if msg.contains("blocked by test hook")
        ));
        let post = pipeline.run_post(
            &PostToolCtx { tool_name: "list_tasks", args: &json!({}), role: ToolRole::Main, scope_id: scope, is_error: false },
            "ok".into(),
        );
        assert_eq!(post.text, "ok [tagged]");
    }

    #[test]
    fn persistent_verify_stop_hook_gates_completion_and_challenges_assumptions() {
        let pipeline = HookPipeline::default_loka(Arc::new(RepeatFailureTracker::new()));
        let task_session = sample_session("task", "active", None);
        let done_report = json!({ "status": "done", "summary": "Fixed it." });

        let failed_verify = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 2,
                min_attempts: 1,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: false,
                verify_passed: Some(false),
                verify_detail: Some("test_foo failed"),
                consecutive_non_improving: 2,
                latest_eval_verdict: None,
                eval_stall_streak: 0,
                best_git_sha: None,
                quality_floor_met: None,
            }),
        });
        assert!(matches!(
            failed_verify.decision,
            StopDecision::ContinuePersistent { ref feedback, challenge_assumptions: true }
                if feedback.contains("test_foo failed")
        ));
        assert!(failed_verify.decision.contract_open());

        let verified_done = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 2,
                min_attempts: 2,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: false,
                verify_passed: Some(true),
                verify_detail: Some("all tests passed"),
                consecutive_non_improving: 0,
                latest_eval_verdict: None,
                eval_stall_streak: 0,
                best_git_sha: None,
                quality_floor_met: None,
            }),
        });
        assert_eq!(verified_done.decision, StopDecision::Complete(StopReason::SubmittedReport));

        let non_persistent_done = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: None,
        });
        assert_eq!(non_persistent_done.decision, StopDecision::Complete(StopReason::SubmittedReport));

        let cap_hit = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 1,
                min_attempts: 3,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: true,
                verify_passed: Some(false),
                verify_detail: Some("failing"),
                consecutive_non_improving: 2,
                latest_eval_verdict: None,
                eval_stall_streak: 0,
                best_git_sha: None,
                quality_floor_met: None,
            }),
        });
        assert_eq!(cap_hit.decision, StopDecision::Complete(StopReason::SubmittedReport));

        let paused_wait = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Waiting.",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: true,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 1,
                min_attempts: 2,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: true,
                cap_breached: false,
                verify_passed: None,
                verify_detail: None,
                consecutive_non_improving: 0,
                latest_eval_verdict: None,
                eval_stall_streak: 0,
                best_git_sha: None,
                quality_floor_met: None,
            }),
        });
        assert_eq!(paused_wait.decision, StopDecision::Complete(StopReason::YieldedToWait));
    }

    #[test]
    fn persistent_stop_hook_emits_eval_revert_stall_and_floor_guidance() {
        let pipeline = HookPipeline::default_loka(Arc::new(RepeatFailureTracker::new()));
        let task_session = sample_session("task", "active", None);
        let done_report = json!({ "status": "done", "summary": "Finished." });

        let overfit_cont = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Completed round 3.",
            submitted_report: None,
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 3,
                min_attempts: 2,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: false,
                verify_passed: Some(true),
                verify_detail: None,
                consecutive_non_improving: 1,
                latest_eval_verdict: Some("overfit"),
                eval_stall_streak: 2,
                best_git_sha: Some("good222233334444"),
                quality_floor_met: Some(true),
            }),
        });
        assert!(matches!(
            overfit_cont.decision,
            StopDecision::ContinuePersistent { ref feedback, challenge_assumptions: true }
                if feedback.contains("revert to commit good22223333")
                    && feedback.contains("bucket remaining train failures")
        ));

        let below_floor_done = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 3,
                min_attempts: 2,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: false,
                verify_passed: Some(true),
                verify_detail: None,
                consecutive_non_improving: 1,
                latest_eval_verdict: Some("below_floor"),
                eval_stall_streak: 1,
                best_git_sha: None,
                quality_floor_met: Some(false),
            }),
        });
        assert!(matches!(
            below_floor_done.decision,
            StopDecision::ContinuePersistent { ref feedback, .. }
                if feedback.contains("quality_floor")
        ));

        let reverted_clean_done = pipeline.run_stop(&StopCtx {
            kind: "task",
            session: &task_session,
            output: "Done.",
            submitted_report: Some(&done_report),
            submitted_verdict: None,
            yielded_to_wait: false,
            pr_merged: false,
            persistent: Some(PersistentStopState {
                attempt_num: 3,
                min_attempts: 2,
                max_attempts: 10,
                deadline_remaining_secs: Some(3600),
                paused: false,
                cap_breached: false,
                verify_passed: Some(true),
                verify_detail: None,
                consecutive_non_improving: 1,
                latest_eval_verdict: Some("overfit"),
                eval_stall_streak: 1,
                best_git_sha: Some("good222233334444"),
                quality_floor_met: Some(true),
            }),
        });
        assert_eq!(reverted_clean_done.decision, StopDecision::Complete(StopReason::SubmittedReport));
    }
}
