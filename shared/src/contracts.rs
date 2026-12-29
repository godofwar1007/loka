use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::backends::AGENT_CLIS;
use crate::canvas::{self, Canvas, CanvasPresencePayload, Edge, Embed, Item, Mark};
use crate::channels::{ChannelMember, ChannelMessage, ChannelSummary};
use crate::conditional_schedules::QuestWaitView;
use crate::context::QuestContext;
use crate::durable_wait::{DurableWaitKind, DurableWaitStatus, DurableWaitView};
use crate::items::WorldItem;
use crate::kit_catalog::{
    CatalogAuthKind, CatalogCategory, CatalogInstallResponse, CatalogInstallStatus, CatalogItemKind, CatalogItemView,
};
use crate::live_stream::{self, LiveFrame, LiveKind, LiveTarget, RunLivePayload};
use crate::milestones::Milestone;
use crate::quest_questions::{Asking, DecisionSummary};
use crate::quick::QuickBrief;
use crate::readiness::{self, Action as ReadinessAction, Feature, Fix, Readiness, Signals, State as ReadinessState};
use crate::reports::{Report, ReportBrief};
use crate::runners::{RunnerRegistration, RunnerView};
use crate::shell::ShellRun;
use crate::todos::{Proposal, Todo};
use crate::transcripts::{SubmessagePhase, TranscriptBlock, TranscriptDevice, TranscriptResponse, TranscriptState};
use crate::typing::{self, AgentTypingPayload, Place};
use crate::watches::Watch;
use crate::wake_gates::WakeGateState;
use crate::world::{
    AgentJob, AgentMessage, AgentSchedule, AgentView, ChatInputAnchor, INPUT_TAG_TONES, InputTag, McpServerEntry, ReviewerChoice, RunEvent,
    SessionBrief, SessionRun, SessionRunView, SkillEntry, TaskBrief, WorldAgent, WorldEvent, WorldRule,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    String,
    Number,
    Bool,
    Array,
    Object,
    Any,
    StringEnum(&'static [&'static str]),
}

impl JsonKind {
    fn matches(self, value: &Value) -> bool {
        match self {
            JsonKind::String => value.is_string(),
            JsonKind::Number => value.is_number(),
            JsonKind::Bool => value.is_boolean(),
            JsonKind::Array => value.is_array(),
            JsonKind::Object => value.is_object(),
            JsonKind::Any => !value.is_null(),
            JsonKind::StringEnum(variants) => value.as_str().is_some_and(|s| variants.contains(&s)),
        }
    }

    fn label(self) -> &'static str {
        match self {
            JsonKind::String => "string",
            JsonKind::Number => "number",
            JsonKind::Bool => "boolean",
            JsonKind::Array => "array",
            JsonKind::Object => "object",
            JsonKind::Any => "non-null value",
            JsonKind::StringEnum(_) => "string enum",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldSpec {
    pub name: &'static str,
    pub ts_type: &'static str,
    pub optional: bool,
    pub nullable: bool,
    pub kind: JsonKind,
}

impl FieldSpec {
    pub const fn req(name: &'static str, ts_type: &'static str, kind: JsonKind) -> Self {
        Self { name, ts_type, optional: false, nullable: false, kind }
    }

    pub const fn req_null(name: &'static str, ts_type: &'static str, kind: JsonKind) -> Self {
        Self { name, ts_type, optional: false, nullable: true, kind }
    }

    pub const fn opt(name: &'static str, ts_type: &'static str, kind: JsonKind) -> Self {
        Self { name, ts_type, optional: true, nullable: false, kind }
    }

    pub const fn opt_null(name: &'static str, ts_type: &'static str, kind: JsonKind) -> Self {
        Self { name, ts_type, optional: true, nullable: true, kind }
    }

    fn render_ts(&self) -> String {
        let opt = if self.optional { "?" } else { "" };
        if self.nullable && !self.ts_type.ends_with("| null") && self.ts_type != "unknown" {
            format!("  {}{}: {} | null;", self.name, opt, self.ts_type)
        } else {
            format!("  {}{}: {};", self.name, opt, self.ts_type)
        }
    }
}

#[derive(Debug, Clone)]
pub struct TypeAliasSpec {
    pub name: &'static str,
    pub variants: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct InterfaceSpec {
    pub name: &'static str,
    pub fields: Vec<FieldSpec>,
    pub populated: Value,
    pub minimal: Value,
    pub forbidden_keys: &'static [&'static str],
}

#[derive(Debug, Clone)]
pub struct UnionVariantSpec {
    pub fields: Vec<FieldSpec>,
    pub populated: Value,
    pub minimal: Value,
}

#[derive(Debug, Clone)]
pub struct UnionSpec {
    pub name: &'static str,
    pub variants: Vec<UnionVariantSpec>,
}

#[derive(Debug, Clone)]
pub struct ContractRegistry {
    pub aliases: Vec<TypeAliasSpec>,
    pub unions: Vec<UnionSpec>,
    pub interfaces: Vec<InterfaceSpec>,
    pub fixture_bundle: Value,
}

const APPROVAL_MODES: &[&str] = &["auto", "full", "read_only"];
const QUEST_CONTEXTS: &[&str] = &["lean", "auto", "full"];
const ASKING_MODES: &[&str] = &["off", "ask_agent", "crew"];
const QUEST_PACES: &[&str] = &["normal", "quick", "urgent"];
const AGENT_STATUSES: &[&str] = &["idle", "thinking", "away", "waiting", "error"];
const AGENT_JOB_KINDS: &[&str] = &["task", "review", "followup", "publish"];
const AGENT_JOB_STATUSES: &[&str] = &["queued", "running"];
const SESSION_ROLES: &[&str] = &["main", "task", "aside", "review", "designer", "direct", "action"];
const PLAN_STATES: &[&str] = &["planning", "clarifying", "awaiting", "approved"];
const ATTEMPT_STATES: &[&str] = &["running", "finished", "failed", "won", "lost"];
const RETRY_MODES: &[&str] = &["resume", "restart"];
const WAITING_FOR_VALUES: &[&str] = &["disk"];
const RUN_EVENT_KINDS: &[&str] = &["tool", "result", "text", "error", "tool_timing"];
const AUTHOR_KINDS: &[&str] = &["user", "agent", "system"];
const INPUT_RESOLUTIONS: &[&str] = &["answered", "quoted_reply", "replied", "dismissed", "agent_resolved", "auto_resolved"];
const RUNNER_STATUSES: &[&str] = &["online", "offline", "paused"];
const TODO_STATUSES: &[&str] = &["open", "done", "dismissed"];
const TODO_PROPOSAL_KINDS: &[&str] = &["reply", "message", "task", "other"];
const WORLD_ITEM_KINDS: &[&str] = &["building", "decoration", "critter", "timer", "list", "portal", "npc"];
const WORLD_ITEM_STATUSES: &[&str] = &["active", "done", "archived"];
const RULE_SCOPES: &[&str] = &["all", "talk", "work", "allow", "care"];
const KIT_SCOPES: &[&str] = &["global", "agent"];
const CATALOG_ITEM_KINDS: &[&str] = &["mcp_server", "skill"];
const CATALOG_CATEGORIES: &[&str] = &["engineering", "productivity", "communication", "data", "design", "research", "automation"];
const CATALOG_AUTH_KINDS: &[&str] = &["none", "oauth", "api_key"];
const CATALOG_INSTALL_STATUSES: &[&str] = &["installed", "already_installed", "needs_oauth", "needs_keys"];
const SHELL_STATUSES: &[&str] = &["queued", "running", "done", "failed", "cancelled"];
const CHANNEL_KINDS: &[&str] = &["channel", "dm", "team", "room"];
const CHANNEL_MEMBER_KINDS: &[&str] = &["user", "agent"];
const MILESTONE_KINDS: &[&str] = &["work", "merge"];
const MILESTONE_STATUSES: &[&str] = &["pending", "active", "done", "failed", "skipped"];
const REPORT_KINDS: &[&str] = &["doc", "canvas"];
const PAGE_FORMATS: &[&str] = &["markdown", "html"];
const REPORT_VISIBILITIES: &[&str] = &["private", "public"];
const MARK_KINDS: &[&str] = &["pin", "sticky"];
const MARK_STATUSES: &[&str] = &["open", "resolved"];
const LIVE_CHAT_SURFACES: &[&str] = &["main", "aside", "quick", "thread"];
const SCHEDULE_KINDS: &[&str] = &["routine", "heartbeat", "action", "script", "http", "tool"];
const DURABLE_WAIT_KINDS: &[&str] = &["schedule", "subscription", "condition"];
const DURABLE_WAIT_STATUSES: &[&str] = &["active", "paused", "matched", "expired", "cancelled"];
const SCHEDULE_NOTIFY_MODES: &[&str] = &["on_transition", "every_match"];
const SCHEDULE_SIGNAL_STATES: &[&str] = &["ok", "triggered", "error"];
const PR_ACTION_EVENTS: &[&str] = &["task.finished", "task.merged", "task.pr_closed"];
const SETUP_SWITCH_SETTINGS: &[&str] = &["app_control", "screen_access", "github_feed", "slack_capture"];

fn fixed_uuid(n: u128) -> Uuid {
    Uuid::from_u128(0x11111111_2222_4333_8444_000000000000 + n)
}

fn fixed_time(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_796_980_000 + secs, 0).single().unwrap()
}

fn enum_string<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value).unwrap().as_str().unwrap().to_string()
}

fn verify_object_fields(label: &str, fields: &[FieldSpec], pop: &Value, min: &Value, forbidden: &[&str]) -> Result<(), String> {
    let pop_map = pop.as_object().ok_or_else(|| format!("{label}: populated fixture must serialize to a JSON object"))?;
    let min_map = min.as_object().ok_or_else(|| format!("{label}: minimal fixture must serialize to a JSON object"))?;

    for key in forbidden {
        if pop_map.contains_key(*key) || min_map.contains_key(*key) {
            return Err(format!("{label}: forbidden internal key \"{key}\" leaked into serialized JSON"));
        }
    }

    let mut declared = HashSet::with_capacity(fields.len());
    for field in fields {
        if !declared.insert(field.name) {
            return Err(format!("{label}: duplicate field \"{}\" in contract", field.name));
        }
        let Some(pop_val) = pop_map.get(field.name) else {
            return Err(format!("{label}: contract field \"{}\" missing from Rust populated JSON", field.name));
        };
        if !field.kind.matches(pop_val) {
            return Err(format!(
                "{label}.{}: populated JSON value {:?} does not match expected {}",
                field.name,
                pop_val,
                field.kind.label()
            ));
        }
        match min_map.get(field.name) {
            None => {
                if !field.optional {
                    return Err(format!(
                        "{label}.{}: omitted in Rust minimal JSON, must be optional in TypeScript",
                        field.name
                    ));
                }
            }
            Some(Value::Null) => {
                if !field.nullable {
                    return Err(format!(
                        "{label}.{}: null in Rust minimal JSON, must allow null in TypeScript",
                        field.name
                    ));
                }
            }
            Some(min_val) => {
                if !field.kind.matches(min_val) {
                    return Err(format!(
                        "{label}.{}: minimal JSON value {:?} does not match expected {}",
                        field.name,
                        min_val,
                        field.kind.label()
                    ));
                }
            }
        }
    }

    for key in pop_map.keys() {
        if !declared.contains(key.as_str()) {
            return Err(format!("{label}: Rust serialized key \"{key}\" is not declared in contract"));
        }
    }
    for key in min_map.keys() {
        if !declared.contains(key.as_str()) {
            return Err(format!("{label}: Rust minimal JSON key \"{key}\" is not declared in contract"));
        }
    }
    Ok(())
}

pub fn build_registry() -> ContractRegistry {
    let org_id = fixed_uuid(1);
    let user_id = fixed_uuid(2);
    let agent_id = fixed_uuid(3);
    let runner_id = fixed_uuid(4);
    let task_id = fixed_uuid(5);
    let session_id = fixed_uuid(6);
    let run_id = fixed_uuid(7);
    let message_id = fixed_uuid(8);
    let report_id = fixed_uuid(9);
    let todo_id = fixed_uuid(10);
    let wait_id = fixed_uuid(11);
    let channel_id = fixed_uuid(12);
    let milestone_id = fixed_uuid(13);
    let schedule_id = fixed_uuid(14);
    let rule_id = fixed_uuid(15);
    let mcp_id = fixed_uuid(16);
    let skill_id = fixed_uuid(17);
    let quick_id = fixed_uuid(18);
    let shell_id = fixed_uuid(19);
    let item_id = fixed_uuid(20);
    let mark_id = fixed_uuid(21);
    let watch_id = fixed_uuid(22);
    let reply_id = fixed_uuid(23);
    let other_agent_id = fixed_uuid(24);
    let team_id = fixed_uuid(25);
    let upload_id = fixed_uuid(26);
    let challenge_id = fixed_uuid(27);
    let steered_run_id = fixed_uuid(28);
    let fork_run_id = fixed_uuid(29);
    let region_id = fixed_uuid(30);

    let created = fixed_time(0);
    let updated = fixed_time(120);
    let expires = fixed_time(900);

    let live_event_types = vec![
        typing::EVENT.to_string(),
        canvas::PRESENCE_EVENT.to_string(),
        live_stream::EVENT.to_string(),
    ];

    let feature_keys: Vec<String> = readiness::evaluate(&Signals::default())
        .features
        .into_iter()
        .map(|f| f.key.to_string())
        .collect();

    let aliases = vec![
        TypeAliasSpec { name: "BackendId", variants: AGENT_CLIS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "ApprovalMode", variants: APPROVAL_MODES.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec {
            name: "QuestContext",
            variants: vec![
                QuestContext::Lean.as_str().to_string(),
                QuestContext::Auto.as_str().to_string(),
                QuestContext::Full.as_str().to_string(),
            ],
        },
        TypeAliasSpec {
            name: "Asking",
            variants: vec![
                Asking::Off.as_str().to_string(),
                Asking::AskAgent.as_str().to_string(),
                Asking::Crew.as_str().to_string(),
            ],
        },
        TypeAliasSpec { name: "QuestPace", variants: QUEST_PACES.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec {
            name: "DurableWaitKind",
            variants: vec![
                DurableWaitKind::Schedule.as_str().to_string(),
                DurableWaitKind::Subscription.as_str().to_string(),
                DurableWaitKind::Condition.as_str().to_string(),
            ],
        },
        TypeAliasSpec {
            name: "DurableWaitStatus",
            variants: vec![
                DurableWaitStatus::Active.as_str().to_string(),
                DurableWaitStatus::Paused.as_str().to_string(),
                DurableWaitStatus::Matched.as_str().to_string(),
                DurableWaitStatus::Expired.as_str().to_string(),
                DurableWaitStatus::Cancelled.as_str().to_string(),
            ],
        },
        TypeAliasSpec {
            name: "LiveKind",
            variants: vec![
                enum_string(LiveKind::Thinking),
                enum_string(LiveKind::Submessage),
                enum_string(LiveKind::Text),
            ],
        },
        TypeAliasSpec { name: "LiveChatSurface", variants: LIVE_CHAT_SURFACES.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "LiveEventType", variants: live_event_types },
        TypeAliasSpec {
            name: "TranscriptState",
            variants: vec![
                enum_string(TranscriptState::Ok),
                enum_string(TranscriptState::Offline),
                enum_string(TranscriptState::Missing),
                enum_string(TranscriptState::Encrypted),
                enum_string(TranscriptState::Unsupported),
            ],
        },
        TypeAliasSpec {
            name: "SubmessagePhase",
            variants: vec![
                enum_string(SubmessagePhase::Commentary),
                enum_string(SubmessagePhase::Final),
            ],
        },
        TypeAliasSpec {
            name: "ReadinessState",
            variants: vec![
                enum_string(ReadinessState::Ready),
                enum_string(ReadinessState::NeedsSetup),
                enum_string(ReadinessState::Unavailable),
            ],
        },
        TypeAliasSpec {
            name: "ReadinessAction",
            variants: vec![
                enum_string(ReadinessAction::Devices),
                enum_string(ReadinessAction::Keys),
                enum_string(ReadinessAction::Github),
                enum_string(ReadinessAction::Storage),
            ],
        },
        TypeAliasSpec { name: "FeatureKey", variants: feature_keys },
        TypeAliasSpec { name: "ReportKind", variants: REPORT_KINDS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "PageFormat", variants: PAGE_FORMATS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "CanvasKind", variants: canvas::KINDS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "StickyColor", variants: canvas::COLORS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "CatalogItemKind", variants: CATALOG_ITEM_KINDS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "CatalogCategory", variants: CATALOG_CATEGORIES.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "CatalogAuthKind", variants: CATALOG_AUTH_KINDS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "CatalogInstallStatus", variants: CATALOG_INSTALL_STATUSES.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "InputResolution", variants: INPUT_RESOLUTIONS.iter().map(|s| (*s).to_string()).collect() },
        TypeAliasSpec { name: "InputTagTone", variants: INPUT_TAG_TONES.iter().map(|s| (*s).to_string()).collect() },
    ];

    let agent_job_pop = AgentJob {
        run_id,
        session_id: Some(session_id),
        task_id: Some(task_id),
        kind: "task".into(),
        status: "running".into(),
        title: Some("Verify DTO contracts".into()),
        activity: Some("Running verification".into()),
        waiting: Some("disk".into()),
        started_at: created,
    };
    let agent_job_min = AgentJob {
        run_id,
        session_id: None,
        task_id: None,
        kind: "review".into(),
        status: "queued".into(),
        title: None,
        activity: None,
        waiting: None,
        started_at: created,
    };

    let reviewer_pop = ReviewerChoice { cli: Some("claude".into()), model: "claude-sonnet-5-5".into() };
    let reviewer_min = ReviewerChoice { cli: None, model: "sonnet".into() };

    let agent_pop = AgentView {
        agent: WorldAgent {
            id: agent_id,
            slug: "abhi".into(),
            name: "Abhi".into(),
            avatar_emoji: "A".into(),
            cli: "claude".into(),
            model: "sonnet".into(),
            system_prompt_addendum: Some("Stay concise.".into()),
            persona: Some("Calm builder".into()),
            role: "coder".into(),
            look: json!({ "trade": "smith", "palette": "amber" }),
            gear: json!({ "hat": "cap" }),
            status: "thinking".into(),
            status_detail: Some("Running verification".into()),
            owner_user_id: Some(user_id),
            visibility: "private".into(),
            paused_reason: Some("Paused by owner".into()),
            archived_at: Some(updated),
            archive_delete_at: Some(expires),
            tags: vec!["rust".into(), "contracts".into()],
            expertise: Some("Rust and TypeScript".into()),
            runner_id: Some(runner_id),
            runner_name: Some("Studio Mac".into()),
            created_at: created,
            revoked_powers: vec!["slack".into()],
            approval_mode: "auto".into(),
            reviewer: Some(serde_json::to_value(&reviewer_pop).unwrap()),
            daily_budget_usd: Some(25.0),
            daily_token_budget: Some(500_000),
            org_id: Some(org_id),
            quest_context: "lean".into(),
            asking: "crew".into(),
            crew_variants: json!([{ "cli": "claude", "model": "sonnet" }]),
            reasoning_effort: Some("medium".into()),
            is_main: true,
            jobs: json!([agent_job_pop]),
        },
        cost_usd: 1.25,
        tokens: 42_000,
        measured_input_tokens: Some(30_000),
        measured_cached_input_tokens: Some(24_000),
        pending_switch: Some(json!({ "cli": "omp", "model": "google-vertex/gemini-4-neon" })),
    };
    let agent_min = AgentView {
        agent: WorldAgent {
            id: agent_id,
            slug: "abhi".into(),
            name: "Abhi".into(),
            avatar_emoji: "A".into(),
            cli: "claude".into(),
            model: "sonnet".into(),
            system_prompt_addendum: None,
            persona: None,
            role: "worker".into(),
            look: json!({}),
            gear: json!({}),
            status: "idle".into(),
            status_detail: None,
            owner_user_id: None,
            visibility: "public".into(),
            paused_reason: None,
            archived_at: None,
            archive_delete_at: None,
            tags: vec![],
            expertise: None,
            runner_id: None,
            runner_name: None,
            created_at: created,
            revoked_powers: vec![],
            approval_mode: "auto".into(),
            reviewer: None,
            daily_budget_usd: None,
            daily_token_budget: None,
            org_id: None,
            quest_context: "lean".into(),
            asking: "off".into(),
            crew_variants: json!([]),
            reasoning_effort: None,
            is_main: false,
            jobs: json!([]),
        },
        cost_usd: 0.0,
        tokens: 0,
        measured_input_tokens: None,
        measured_cached_input_tokens: None,
        pending_switch: None,
    };

    let decision_summary_pop = DecisionSummary {
        open: 1,
        answered_by_agent: 2,
        answered_by_person: 1,
        answered_by_lead: 1,
        passed_up: 1,
        assumed: 0,
        parked: 0,
        avg_wait_ms: 1450,
        tokens: 3200,
    };
    let decision_summary_min = DecisionSummary::default();

    let quest_wait_pop = QuestWaitView {
        id: wait_id,
        task_id,
        session_id,
        reason: "Waiting for deploy rollout".into(),
        kind: "http".into(),
        interval_secs: 60,
        checks_run: 3,
        last_checked_at: Some(updated),
        last_signal_state: "ok".into(),
        last_signal_summary: Some("200 OK".into()),
        condition_summary: "status_code == 200".into(),
        expires_at: expires,
        created_at: created,
    };
    let quest_wait_min = QuestWaitView {
        id: wait_id,
        task_id,
        session_id,
        reason: "Waiting for build".into(),
        kind: "script".into(),
        interval_secs: 120,
        checks_run: 0,
        last_checked_at: None,
        last_signal_state: "ok".into(),
        last_signal_summary: None,
        condition_summary: "exit code == 0".into(),
        expires_at: expires,
        created_at: created,
    };

    let milestone_pop = Milestone {
        id: milestone_id,
        task_id,
        position: 1,
        title: "Emit canonical contracts".into(),
        kind: "work".into(),
        status: "done".into(),
        detail: Some("Verified across Rust, TS, and Swift".into()),
        data: json!({ "sha": "31406ee7" }),
        next_check_at: Some(expires),
        done_at: Some(updated),
        created_at: created,
        updated_at: updated,
    };
    let milestone_min = Milestone {
        id: milestone_id,
        task_id,
        position: 1,
        title: "Open PR".into(),
        kind: "merge".into(),
        status: "pending".into(),
        detail: None,
        data: json!({}),
        next_check_at: None,
        done_at: None,
        created_at: created,
        updated_at: created,
    };

    let constraint_check_pop = crate::persistent_reasoning::ConstraintCheck {
        name: "cargo test".into(),
        status: "pass".into(),
        detail: Some("42 passed".into()),
    };
    let constraint_check_min = crate::persistent_reasoning::ConstraintCheck {
        name: "verify".into(),
        status: "unknown".into(),
        detail: None,
    };
    let persistent_summary_pop = crate::persistent_reasoning::PersistentSummary {
        attempt_num: 3,
        deadline_at: Some(updated),
        paused_remaining_secs: Some(3600),
        best_score: Some(0.92),
        best_git_sha: Some("abcdef123456".into()),
        checks_passed: 4,
        checks_total: 5,
        active_cli: Some("claude".into()),
        active_model: Some("sonnet".into()),
        best_train_score: Some(0.94),
        best_test_score: Some(0.92),
        noise_band: Some(0.02),
        quality_floor: Some(0.85),
        eval_verdict: Some("improved".into()),
    };
    let persistent_summary_min = crate::persistent_reasoning::PersistentSummary {
        attempt_num: 0,
        deadline_at: None,
        paused_remaining_secs: None,
        best_score: None,
        best_git_sha: None,
        checks_passed: 0,
        checks_total: 0,
        active_cli: None,
        active_model: None,
        best_train_score: None,
        best_test_score: None,
        noise_band: None,
        quality_floor: None,
        eval_verdict: None,
    };
    let reasoning_state_pop = crate::persistent_reasoning::ReasoningState {
        task_id,
        session_id: Some(session_id),
        revision: 4,
        deadline_at: Some(updated),
        paused_remaining_secs: Some(3600),
        best_attempt_id: Some(fixed_uuid(91)),
        best_score: Some(0.92),
        best_git_sha: Some("abcdef123456".into()),
        hypothesis: "Retry with bounded cache invalidation".into(),
        pinned_guidance: "Preserve backwards compatibility".into(),
        open_questions: vec!["Check empty cache case".into()],
        dead_ends: vec!["Global lock caused deadlock".into()],
        constraints_status: vec![constraint_check_pop.clone()],
        next_plan: "Run full verify command".into(),
        updated_by_cli: Some("claude".into()),
        updated_by_model: Some("sonnet".into()),
        updated_at: updated,
        best_train_score: Some(0.94),
        best_test_score: Some(0.92),
        noise_band: Some(0.02),
        quality_floor: Some(0.85),
        latest_eval_verdict: Some("improved".into()),
    };
    let reasoning_state_min = crate::persistent_reasoning::ReasoningState {
        task_id,
        session_id: None,
        revision: 0,
        deadline_at: None,
        paused_remaining_secs: None,
        best_attempt_id: None,
        best_score: None,
        best_git_sha: None,
        hypothesis: String::new(),
        pinned_guidance: String::new(),
        open_questions: vec![],
        dead_ends: vec![],
        constraints_status: vec![],
        next_plan: String::new(),
        updated_by_cli: None,
        updated_by_model: None,
        updated_at: created,
        best_train_score: None,
        best_test_score: None,
        noise_band: None,
        quality_floor: None,
        latest_eval_verdict: None,
    };
    let reasoning_attempt_pop = crate::persistent_reasoning::ReasoningAttempt {
        id: fixed_uuid(91),
        task_id,
        session_id: Some(session_id),
        run_id: Some(run_id),
        attempt_num: 1,
        cli: "claude".into(),
        model: "sonnet".into(),
        hypothesis: "Retry with bounded cache invalidation".into(),
        approach: "Updated invalidation trigger".into(),
        outcome: "improved".into(),
        score: Some(0.92),
        checks_summary: vec![constraint_check_pop.clone()],
        git_sha: Some("abcdef123456".into()),
        key_learning: "Targeted invalidation avoids contention".into(),
        cost_usd: 0.42,
        duration_secs: 95,
        created_at: updated,
        train_score: Some(0.94),
        test_score: Some(0.92),
        noise_band: Some(0.02),
        quality_floor: Some(0.85),
        eval_verdict: Some("improved".into()),
    };
    let reasoning_attempt_min = crate::persistent_reasoning::ReasoningAttempt {
        id: fixed_uuid(92),
        task_id,
        session_id: None,
        run_id: None,
        attempt_num: 1,
        cli: String::new(),
        model: String::new(),
        hypothesis: String::new(),
        approach: String::new(),
        outcome: "inconclusive".into(),
        score: None,
        checks_summary: vec![],
        git_sha: None,
        key_learning: String::new(),
        cost_usd: 0.0,
        duration_secs: 0,
        created_at: created,
        train_score: None,
        test_score: None,
        noise_band: None,
        quality_floor: None,
        eval_verdict: None,
    };
    let task_pop = TaskBrief {
        id: task_id,
        title: "Verify DTO contracts".into(),
        status: "in_progress".into(),
        repo: Some("acme/castle".into()),
        pr_url: Some("https://github.com/acme/castle/pull/370".into()),
        assigned_agent_id: Some(agent_id),
        assignee_user_id: Some(user_id),
        result_content: Some("Contracts synchronized across Rust, TypeScript, and Swift.".into()),
        updated_at: Some(updated),
        user_id: Some(user_id),
        plan_first: true,
        attempts: Some(2),
        plan_waiting: false,
        pace: Some("normal".into()),
        handoff_note: Some("Check iOS parity output".into()),
        asking: Some("crew".into()),
        milestones: vec![milestone_pop.clone()],
        decisions: Some(decision_summary_pop.clone()),
        active_wait: Some(quest_wait_pop.clone()),
        persistent_summary: Some(persistent_summary_pop.clone()),
    };
    let task_min = TaskBrief {
        id: task_id,
        title: "Quick check".into(),
        status: "todo".into(),
        repo: None,
        pr_url: None,
        assigned_agent_id: None,
        assignee_user_id: None,
        result_content: None,
        updated_at: None,
        user_id: None,
        plan_first: false,
        attempts: None,
        plan_waiting: false,
        pace: None,
        handoff_note: None,
        asking: None,
        milestones: vec![],
        decisions: None,
        active_wait: None,
        persistent_summary: None,
    };

    let session_brief_pop = SessionBrief {
        id: session_id,
        agent_id,
        role: "task".into(),
        backend: "claude".into(),
        model: "sonnet".into(),
        status: "active".into(),
        task_id: Some(task_id),
        task_title: Some("Verify DTO contracts".into()),
        title: Some("Contract codegen".into()),
        summary: Some("Generating TS and Swift fixtures".into()),
        cost_usd: 0.42,
        tokens: 15_000,
        input_tokens: 12_000,
        cached_input_tokens: 9_000,
        runs: 3,
        running: true,
        created_at: created,
        updated_at: updated,
        working_dir: Some("tasks/contract-codegen/world".into()),
        base_branch: Some("main".into()),
        plan_state: Some("approved".into()),
        attempt: Some(1),
        attempt_state: Some("running".into()),
    };
    let session_brief_min = SessionBrief {
        id: session_id,
        agent_id,
        role: "main".into(),
        backend: "claude".into(),
        model: "sonnet".into(),
        status: "active".into(),
        task_id: None,
        task_title: None,
        title: None,
        summary: None,
        cost_usd: 0.0,
        tokens: 0,
        input_tokens: 0,
        cached_input_tokens: 0,
        runs: 0,
        running: false,
        created_at: created,
        updated_at: created,
        working_dir: None,
        base_branch: None,
        plan_state: None,
        attempt: None,
        attempt_state: None,
    };

    let run_pop = SessionRunView {
        run: SessionRun {
            id: run_id,
            session_id,
            agent_id,
            task_id: Some(task_id),
            kind: "task".into(),
            status: "completed".into(),
            fork_from: Some(fork_run_id),
            prompt: "Verify DTO contracts".into(),
            output: Some("All contracts pass.".into()),
            error: Some("Transient timeout recovered".into()),
            timeout_secs: 3600,
            cost_usd: 0.42,
            input_tokens: 12_000,
            cached_input_tokens: 9_000,
            cache_usage_measured: true,
            cache_write_input_tokens: Some(1_500),
            output_tokens: 1_200,
            stable_head_fingerprint: Some("secret-internal-fingerprint".into()),
            created_at: created,
            started_at: Some(created),
            finished_at: Some(updated),
            request: Some(json!({ "from": "Ana", "text": "Verify contracts" })),
            cli_backend: Some("claude".into()),
            cli_session_id: Some("cli-session-001".into()),
            transcript_span: Some(json!({ "start_byte": 0, "end_byte": 2048 })),
        },
        retryable: true,
        retry_mode: Some("resume".into()),
        steered_into: Some(steered_run_id),
        interrupt: false,
        waiting_for: Some("disk".into()),
    };
    let run_min = SessionRunView {
        run: SessionRun {
            id: run_id,
            session_id,
            agent_id,
            task_id: None,
            kind: "turn".into(),
            status: "queued".into(),
            fork_from: None,
            prompt: "Hi".into(),
            output: None,
            error: None,
            timeout_secs: 600,
            cost_usd: 0.0,
            input_tokens: 0,
            cached_input_tokens: 0,
            cache_usage_measured: false,
            cache_write_input_tokens: None,
            output_tokens: 0,
            stable_head_fingerprint: None,
            created_at: created,
            started_at: None,
            finished_at: None,
            request: None,
            cli_backend: None,
            cli_session_id: None,
            transcript_span: None,
        },
        retryable: false,
        retry_mode: None,
        steered_into: None,
        interrupt: false,
        waiting_for: None,
    };

    let run_event_pop = RunEvent {
        id: 17,
        run_id,
        kind: "tool".into(),
        tool: Some("bash".into()),
        body: "cargo test --locked".into(),
        created_at: created,
    };
    let run_event_min = RunEvent {
        id: 18,
        run_id,
        kind: "text".into(),
        tool: None,
        body: "Done".into(),
        created_at: created,
    };

    let ui_card = json!({
        "root": "root",
        "elements": {
            "root": {
                "type": "Card",
                "props": { "title": "Verification summary" },
                "children": ["m1"]
            },
            "m1": {
                "type": "Metric",
                "props": { "label": "Status", "value": "Green" }
            }
        }
    });

    let message_pop = AgentMessage {
        id: message_id,
        agent_id,
        session_id: Some(session_id),
        run_id: Some(run_id),
        author_kind: "agent".into(),
        author_user_id: Some(user_id),
        author_agent_id: Some(agent_id),
        body: "Verification card ready.".into(),
        created_at: created,
        session_role: Some("main".into()),
        meta: json!({
            "kind": "ui",
            "ui": ui_card,
            "refs": [format!("quest:{task_id}")],
        }),
        edited_at: Some(updated),
        reply_to: Some(reply_id),
        reply_count: 1,
        last_reply_at: Some(updated),
        reply_authors: Some(json!([
            { "kind": "user", "user_id": user_id, "agent_id": null, "name": "Ana", "emoji": null }
        ])),
        seen_at: Some(updated),
        kind: "chat".into(),
        asked_by_session: Some(session_id),
        answered_by: Some(json!({ "kind": "agent", "id": agent_id, "name": "Abhi" })),
        routes_to: Some(json!({ "kind": "person", "id": user_id, "name": "Ana" })),
        decision_status: Some("answered".into()),
        needs_input: true,
        input_label: Some("Approve deploy plan".into()),
        input_tag: Some("decision".into()),
        input_resolved_at: Some(updated),
        input_resolution: Some("answered".into()),
    };
    let message_min = AgentMessage {
        id: message_id,
        agent_id,
        session_id: None,
        run_id: None,
        author_kind: "user".into(),
        author_user_id: None,
        author_agent_id: None,
        body: "Hello".into(),
        created_at: created,
        session_role: None,
        meta: Value::Null,
        edited_at: None,
        reply_to: None,
        reply_count: 0,
        last_reply_at: None,
        reply_authors: None,
        seen_at: None,
        kind: String::new(),
        asked_by_session: None,
        answered_by: None,
        routes_to: None,
        decision_status: None,
        needs_input: false,
        input_label: None,
        input_tag: None,
        input_resolved_at: None,
        input_resolution: None,
    };
    let input_tag_pop = InputTag {
        id: message_id,
        owner_user_id: user_id,
        org_id: Some(org_id),
        slug: "decision".into(),
        label: "Decision".into(),
        tone: "amber".into(),
        position: 0,
        created_at: created,
    };
    let input_tag_min = InputTag {
        id: message_id,
        owner_user_id: user_id,
        org_id: None,
        slug: "review".into(),
        label: "Review".into(),
        tone: "ink".into(),
        position: 4,
        created_at: created,
    };
    let chat_input_anchor_pop = ChatInputAnchor {
        id: message_id,
        agent_id,
        agent_name: Some("Abhi".into()),
        author_kind: "agent".into(),
        input_label: "Approve deploy plan".into(),
        input_tag: Some("decision".into()),
        excerpt: "Should we roll out to staging first or go straight to prod?".into(),
        created_at: created,
        kind: "chat".into(),
        has_choices: true,
        has_drafts: false,
        task_id: Some(task_id),
    };
    let chat_input_anchor_min = ChatInputAnchor {
        id: message_id,
        agent_id,
        agent_name: None,
        author_kind: "agent".into(),
        input_label: "Needs your input".into(),
        input_tag: None,
        excerpt: "Check this before I proceed.".into(),
        created_at: created,
        kind: String::new(),
        has_choices: false,
        has_drafts: false,
        task_id: None,
    };
    let event_struct_pop = WorldEvent {
        seq: 101,
        event_type: "task.updated".into(),
        agent_id: Some(agent_id),
        session_id: Some(session_id),
        run_id: Some(run_id),
        task_id: Some(task_id),
        actor_user_id: Some(user_id),
        payload: json!({ "status": "in_progress", "task_id": task_id }),
        created_at: created,
        org_id: Some(org_id),
        quest_scope: Some(json!({ "private": true })),
    };
    let mut event_pop_val = serde_json::to_value(&event_struct_pop).unwrap();
    event_pop_val["replayed"] = json!(true);
    let event_struct_min = WorldEvent {
        seq: 102,
        event_type: "agent.status".into(),
        agent_id: None,
        session_id: None,
        run_id: None,
        task_id: None,
        actor_user_id: None,
        payload: json!({}),
        created_at: created,
        org_id: None,
        quest_scope: None,
    };
    let event_min_val = serde_json::to_value(&event_struct_min).unwrap();

    let runner_pop = RunnerView {
        id: runner_id,
        name: "Studio Mac".into(),
        platform: "macos".into(),
        status: "online".into(),
        last_seen_at: Some(updated),
        owner_user_id: user_id,
        capabilities: json!({ "clis": ["claude", "codex", "omp"], "terminal": true, "browser": true }),
        created_at: created,
        shared: false,
        screen_access: true,
        app_control: false,
        org_id: Some(org_id),
        bridge_runner_id: Some(runner_id),
        remote_url: Some("https://box.tailnet.ts.net".into()),
        remote_environment_id: Some("env-studio".into()),
    };
    let runner_min = RunnerView {
        id: runner_id,
        name: "Cloud Runner".into(),
        platform: "linux".into(),
        status: "offline".into(),
        last_seen_at: None,
        owner_user_id: user_id,
        capabilities: json!({}),
        created_at: created,
        shared: false,
        screen_access: false,
        app_control: false,
        org_id: None,
        bridge_runner_id: None,
        remote_url: None,
        remote_environment_id: None,
    };

    let runner_reg_pop = RunnerRegistration {
        runner: runner_pop.clone(),
        token: "loka-runner-token-sample".into(),
    };

    let proposal_pop = Proposal {
        kind: "reply".into(),
        label: "Send update".into(),
        to: Some("Ana".into()),
        via: Some("slack".into()),
        title: Some("Contract pipeline".into()),
        agent: Some("abhi".into()),
        repo: Some("acme/castle".into()),
        body: "All contracts pass.".into(),
    };
    let proposal_min = Proposal {
        kind: "other".into(),
        label: "Do this".into(),
        to: None,
        via: None,
        title: None,
        agent: None,
        repo: None,
        body: "Check logs".into(),
    };

    let todo_pop = Todo {
        id: todo_id,
        owner_user_id: user_id,
        org_id,
        text: "Review generated contracts".into(),
        priority: 1,
        position: Some(1.0),
        added_by_agent: Some(agent_id),
        added_by_user: Some(user_id),
        source: Some(json!({ "url": "https://github.com/acme/castle/pull/370", "label": "PR #370", "suggested": false })),
        due_at: Some(expires),
        nudge_at: Some(updated),
        nudge_count: 1,
        repeat_nudge: false,
        last_nudged_at: Some(updated),
        status: "open".into(),
        done_at: Some(updated),
        started_at: Some(created),
        added_at: created,
        updated_at: updated,
        proposals: json!([proposal_pop]),
        decision: None,
    };
    let todo_min = Todo {
        id: todo_id,
        owner_user_id: user_id,
        org_id,
        text: "Simple task".into(),
        priority: 2,
        position: None,
        added_by_agent: None,
        added_by_user: None,
        source: None,
        due_at: None,
        nudge_at: None,
        nudge_count: 0,
        repeat_nudge: false,
        last_nudged_at: None,
        status: "open".into(),
        done_at: None,
        started_at: None,
        added_at: created,
        updated_at: created,
        proposals: json!([]),
        decision: None,
    };

    let todo_with_decision = Todo {
        decision: Some(json!({
            "index": 0,
            "kind": "reply",
            "label": "Send update",
            "edited": false,
            "agent_id": agent_id,
            "at": updated,
        })),
        ..todo_pop.clone()
    };

    let world_item_pop = WorldItem {
        id: item_id,
        kind: "list".into(),
        name: "Release checks".into(),
        owner_user_id: Some(user_id),
        created_by_agent: Some(agent_id),
        data: json!({ "items": [{ "text": "Run verify.sh", "done": true }] }),
        status: "active".into(),
        fires_at: Some(expires),
        created_at: created,
        updated_at: updated,
        org_id: Some(org_id),
        region_id: Some(region_id),
        done_count: Some(1),
    };
    let world_item_min = WorldItem {
        id: item_id,
        kind: "timer".into(),
        name: "Standup".into(),
        owner_user_id: None,
        created_by_agent: None,
        data: json!({}),
        status: "active".into(),
        fires_at: None,
        created_at: created,
        updated_at: created,
        org_id: None,
        region_id: None,
        done_count: None,
    };

    let world_rule_pop = WorldRule {
        id: rule_id,
        user_id: Some(user_id),
        scope: "work".into(),
        body: "Run verify.sh before merging.".into(),
        enabled: true,
        position: 1,
        created_at: created,
        updated_at: updated,
        github_repos: vec!["acme/castle".into()],
        agent_ids: vec![agent_id],
        team_ids: vec![team_id],
        task_kinds: vec!["task".into()],
        default_key: Some("verify_before_merge".into()),
        stock: false,
        model: Some(json!({ "cli": "claude" })),
        domain: Some("ops-fleet".into()),
    };
    let world_rule_min = WorldRule {
        id: rule_id,
        user_id: None,
        scope: "all".into(),
        body: "Write plainly.".into(),
        enabled: true,
        position: 0,
        created_at: created,
        updated_at: created,
        github_repos: vec![],
        agent_ids: vec![],
        team_ids: vec![],
        task_kinds: vec![],
        default_key: None,
        stock: true,
        model: None,
        domain: None,
    };
    let durable_wait_pop = DurableWaitView {
        id: wait_id,
        kind: DurableWaitKind::Condition,
        status: DurableWaitStatus::Active,
        agent_id,
        task_id: Some(task_id),
        session_id: Some(session_id),
        name: "Quest wait: deploy rollout".into(),
        trigger: "condition (every 60s): HTTP 200".into(),
        next_check_at: Some(updated),
        expires_at: Some(updated),
        last_checked_at: Some(updated),
        checks_run: 3,
        wakes_triggered: 1,
        last_signal_state: Some("ok".into()),
        last_signal_summary: Some("status 200".into()),
        created_at: created,
    };
    let durable_wait_min = DurableWaitView {
        id: schedule_id,
        kind: DurableWaitKind::Schedule,
        status: DurableWaitStatus::Paused,
        agent_id,
        task_id: None,
        session_id: None,
        name: "Morning check".into(),
        trigger: "cron 0 9 * * *".into(),
        next_check_at: None,
        expires_at: None,
        last_checked_at: None,
        checks_run: 0,
        wakes_triggered: 0,
        last_signal_state: None,
        last_signal_summary: None,
        created_at: created,
    };

    let schedule_pop = AgentSchedule {
        id: schedule_id,
        agent_id,
        name: "Deploy health check".into(),
        prompt: "Check production readiness".into(),
        cron_expression: Some("*/15 * * * *".into()),
        run_at: Some(expires),
        next_run_at: Some(expires),
        enabled: true,
        kind: "http".into(),
        task_id: Some(task_id),
        expires_at: Some(expires),
        action: Some(json!({ "kind": "merge", "repo": "acme/castle", "number": 370, "sha": "31406ee7" })),
        on_event: Some("task.finished".into()),
        fired: Some(json!({ "type": "task.finished", "at": updated })),
        outcome: Some(json!({ "status": "ran", "reason": "Merged cleanly", "merge_sha": "31406ee7", "at": updated })),
        run_id: Some(run_id),
        script: Some(json!({ "command": "./scripts/verify.sh --quick", "cwd": ".", "timeout_secs": 300, "label": "Quick verify" })),
        last_output_hash: Some("deadbeef".into()),
        consecutive_unchanged: 2,
        check_config: Some(json!({ "source": "http", "url": "https://api.loka.example/health", "method": "GET", "timeout_secs": 15 })),
        condition: Some(json!({ "type": "status_code", "op": "eq", "value": 200 })),
        notify_mode: "on_transition".into(),
        notify_recovery: true,
        cooldown_minutes: Some(30),
        last_checked_at: Some(updated),
        last_signal_state: "ok".into(),
        last_signal_at: Some(updated),
        last_signal_summary: Some("200 OK".into()),
        checks_run: 5,
        wakes_triggered: 1,
        target_session_id: Some(session_id),
        wait_reason: Some("Waiting for deploy".into()),
        wait_interval_secs: Some(60),
        one_shot: false,
        wait_state: Some("waiting".into()),
        created_at: Some(created),
    };
    let schedule_min = AgentSchedule {
        id: schedule_id,
        agent_id,
        name: "Morning check".into(),
        prompt: "Summarize overnight activity".into(),
        cron_expression: None,
        run_at: None,
        next_run_at: None,
        enabled: false,
        kind: "routine".into(),
        task_id: None,
        expires_at: None,
        action: None,
        on_event: None,
        fired: None,
        outcome: None,
        run_id: None,
        script: None,
        last_output_hash: None,
        consecutive_unchanged: 0,
        check_config: None,
        condition: None,
        notify_mode: "on_transition".into(),
        notify_recovery: false,
        cooldown_minutes: None,
        last_checked_at: None,
        last_signal_state: "ok".into(),
        last_signal_at: None,
        last_signal_summary: None,
        checks_run: 0,
        wakes_triggered: 0,
        target_session_id: None,
        wait_reason: None,
        wait_interval_secs: None,
        one_shot: false,
        wait_state: None,
        created_at: None,
    };

    let mcp_pop = McpServerEntry {
        id: mcp_id,
        name: "slack".into(),
        definition: json!({ "command": "npx", "args": ["-y", "slack-mcp"] }),
        scope: "global".into(),
        enabled: true,
        created_at: created,
        duplicate_of: Some("slack-global".into()),
    };
    let mcp_min = McpServerEntry {
        id: mcp_id,
        name: "slack".into(),
        definition: json!({}),
        scope: "agent".into(),
        enabled: false,
        created_at: created,
        duplicate_of: None,
    };

    let skill_pop = SkillEntry {
        id: skill_id,
        name: "world-review-lessons".into(),
        description: "Checklist of recurring review patterns".into(),
        body: "# Review Lessons".into(),
        source_url: Some("https://github.com/acme/castle".into()),
        scope: "global".into(),
        enabled: true,
        created_at: created,
    };
    let skill_min = SkillEntry {
        id: skill_id,
        name: "local-skill".into(),
        description: "Local workflow".into(),
        body: String::new(),
        source_url: None,
        scope: "agent".into(),
        enabled: false,
        created_at: created,
    };
    let catalog_item_pop = CatalogItemView {
        slug: "sentry".into(),
        name: "Sentry".into(),
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Inspect error logs, stack traces, release regressions and live production issues in Sentry.".into(),
        tags: vec!["errors".into(), "monitoring".into()],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: vec!["SENTRY_AUTH_TOKEN".into()],
        connector_provider: Some("linear".into()),
        install_spec: json!({
            "command": "npx",
            "args": ["-y", "@sentry/mcp-server"],
            "env": { "SENTRY_AUTH_TOKEN": "${secret:SENTRY_AUTH_TOKEN}" }
        }),
        installed: true,
        installed_id: Some(mcp_id),
        missing_keys: vec!["SENTRY_AUTH_TOKEN".into()],
    };
    let catalog_item_min = CatalogItemView {
        slug: "playwright".into(),
        name: "Playwright Browser".into(),
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Automate real browser flows.".into(),
        tags: vec![],
        auth_kind: CatalogAuthKind::None,
        required_keys: vec![],
        connector_provider: None,
        install_spec: json!({}),
        installed: false,
        installed_id: None,
        missing_keys: vec![],
    };

    let catalog_install_pop = CatalogInstallResponse {
        status: CatalogInstallStatus::Installed,
        slug: "sentry".into(),
        kind: CatalogItemKind::McpServer,
        name: "Sentry".into(),
        installed_id: Some(mcp_id),
        attached_agent_id: Some(agent_id),
        connector_provider: Some("linear".into()),
        missing_keys: vec!["SENTRY_AUTH_TOKEN".into()],
        message: "Installed Sentry MCP server.".into(),
    };
    let catalog_install_min = CatalogInstallResponse {
        status: CatalogInstallStatus::NeedsOauth,
        slug: "google-calendar".into(),
        kind: CatalogItemKind::McpServer,
        name: "Google Calendar".into(),
        installed_id: None,
        attached_agent_id: None,
        connector_provider: None,
        missing_keys: vec![],
        message: "Connect Google Calendar with OAuth.".into(),
    };

    let quick_pop = QuickBrief {
        id: quick_id,
        agent_id,
        title: Some("Quick contract question".into()),
        backend: "claude".into(),
        model: "sonnet".into(),
        status: "active".into(),
        thread_root: Some(message_id.to_string()),
        busy: true,
        created_at: created,
        updated_at: updated,
    };
    let quick_min = QuickBrief {
        id: quick_id,
        agent_id,
        title: None,
        backend: "claude".into(),
        model: "sonnet".into(),
        status: "archived".into(),
        thread_root: None,
        busy: false,
        created_at: created,
        updated_at: created,
    };

    let shell_pop = ShellRun {
        id: shell_id,
        agent_id,
        owner_user_id: user_id,
        runner_id: Some(runner_id),
        message_id: Some(message_id),
        command: "git status".into(),
        status: "done".into(),
        output: "On branch main".into(),
        truncated: false,
        total_bytes: 14,
        exit_code: Some(0),
        duration_ms: Some(45),
        error: Some("none".into()),
        cancel_requested: false,
        started_at: Some(created),
        finished_at: Some(updated),
        created_at: created,
    };
    let shell_min = ShellRun {
        id: shell_id,
        agent_id,
        owner_user_id: user_id,
        runner_id: None,
        message_id: None,
        command: "pwd".into(),
        status: "queued".into(),
        output: String::new(),
        truncated: false,
        total_bytes: 0,
        exit_code: None,
        duration_ms: None,
        error: None,
        cancel_requested: false,
        started_at: None,
        finished_at: None,
        created_at: created,
    };

    let channel_summary_pop = ChannelSummary {
        id: channel_id,
        name: "gamedev".into(),
        topic: Some("Games and art".into()),
        kind: "team".into(),
        member: true,
        unread: 3,
        last_message_at: Some(updated),
        peers: Some("Abhi, Polly".into()),
        peer_id: Some(other_agent_id),
    };
    let channel_summary_min = ChannelSummary {
        id: channel_id,
        name: "general".into(),
        topic: None,
        kind: "channel".into(),
        member: false,
        unread: 0,
        last_message_at: None,
        peers: None,
        peer_id: None,
    };

    let channel_member_pop = ChannelMember {
        member_kind: "agent".into(),
        member_id: agent_id,
        name: "Abhi".into(),
        emoji: Some("A".into()),
        look: Some(json!({ "trade": "smith" })),
    };
    let channel_member_min = ChannelMember {
        member_kind: "user".into(),
        member_id: user_id,
        name: "Ana".into(),
        emoji: None,
        look: None,
    };

    let channel_message_pop = ChannelMessage {
        id: 42,
        channel_id,
        author_kind: "agent".into(),
        author_user_id: Some(user_id),
        author_agent_id: Some(agent_id),
        author_name: Some("Abhi".into()),
        author_emoji: Some("A".into()),
        author_look: Some(json!({ "trade": "smith" })),
        body: "Contracts look clean.".into(),
        mentions: json!([agent_id]),
        created_at: created,
        meta: json!({ "kind": "ui", "ui": ui_card }),
        edited_at: Some(updated),
        reply_to: Some(41),
        reply_count: 2,
        last_reply_at: Some(updated),
        reply_authors: Some(json!([
            { "kind": "user", "user_id": user_id, "agent_id": null, "name": "Ana", "emoji": null }
        ])),
        seen_by: json!([other_agent_id]),
    };
    let channel_message_min = ChannelMessage {
        id: 43,
        channel_id,
        author_kind: "user".into(),
        author_user_id: None,
        author_agent_id: None,
        author_name: None,
        author_emoji: None,
        author_look: None,
        body: "Ship it".into(),
        mentions: json!([]),
        created_at: created,
        meta: Value::Null,
        edited_at: None,
        reply_to: None,
        reply_count: 0,
        last_reply_at: None,
        reply_authors: None,
        seen_by: json!([]),
    };

    let canvas_embed_pop = Embed { kind: "web".into(), target: "https://loka.example".into() };
    let canvas_item_pop = Item {
        id: "n1".into(),
        kind: "note".into(),
        x: 40.0,
        y: 80.0,
        w: 320.0,
        h: 180.0,
        text: Some("Parity check".into()),
        caption: Some("Contract board".into()),
        upload_id: Some(upload_id),
        target: Some(format!("quest:{task_id}")),
        command: Some("./scripts/verify.sh".into()),
        color: Some("lemon".into()),
        locked: true,
        points: Some(vec![[0.0, 0.0], [12.0, 18.0]]),
        spec: Some(ui_card.clone()),
        embed: Some(canvas_embed_pop.clone()),
        by: "abhi".into(),
    };
    let canvas_item_min = Item {
        id: "n2".into(),
        kind: "sticky".into(),
        x: 0.0,
        y: 0.0,
        w: 200.0,
        h: 120.0,
        text: None,
        caption: None,
        upload_id: None,
        target: None,
        command: None,
        color: None,
        locked: false,
        points: None,
        spec: None,
        embed: None,
        by: String::new(),
    };
    let canvas_edge_pop = Edge {
        id: "e1".into(),
        from: "n1".into(),
        to: "n1".into(),
        label: Some("verifies".into()),
    };
    let canvas_edge_min = Edge {
        id: "e2".into(),
        from: "n1".into(),
        to: "n2".into(),
        label: None,
    };
    let canvas_doc_pop = Canvas {
        items: vec![canvas_item_pop.clone()],
        edges: vec![canvas_edge_pop.clone()],
    };
    let canvas_doc_min = Canvas::default();

    let canvas_mark_pop = Mark {
        id: mark_id,
        report_id,
        item_id: Some("n1".into()),
        x: 120.0,
        y: 64.0,
        kind: "pin".into(),
        body: "Looks sharp".into(),
        status: "resolved".into(),
        reply: Some("Done".into()),
        author_user_id: Some(user_id),
        resolved_by_agent_id: Some(agent_id),
        resolved_by_user_id: Some(user_id),
        created_at: created,
        resolved_at: Some(updated),
    };
    let canvas_mark_min = Mark {
        id: mark_id,
        report_id,
        item_id: None,
        x: 10.0,
        y: 20.0,
        kind: "sticky".into(),
        body: "Check spacing".into(),
        status: "open".into(),
        reply: None,
        author_user_id: None,
        resolved_by_agent_id: None,
        resolved_by_user_id: None,
        created_at: created,
        resolved_at: None,
    };

    let report_brief_pop = ReportBrief {
        id: report_id,
        owner_user_id: user_id,
        author_agent_id: Some(agent_id),
        author_user_id: Some(user_id),
        title: "Architecture Workspace".into(),
        slug: "architecture-workspace".into(),
        tags: vec!["phase-2".into()],
        folder: "plans".into(),
        pinned: true,
        visibility: "private".into(),
        revision: 2,
        task_id: Some(task_id),
        created_at: created,
        updated_at: updated,
        excerpt: "# Workspace".into(),
        size: 11,
        kind: "canvas".into(),
        open_marks: 1,
        item_count: 1,
        practice: Some(json!({ "subject": "rust", "coach_agent_id": agent_id })),
        challenge_id: Some(challenge_id),
        shared: true,
        format: "markdown".into(),
        link_shared: true,
    };
    let report_brief_min = ReportBrief {
        id: report_id,
        owner_user_id: user_id,
        author_agent_id: None,
        author_user_id: None,
        title: "Notes".into(),
        slug: "notes".into(),
        tags: vec![],
        folder: String::new(),
        pinned: false,
        visibility: "public".into(),
        revision: 1,
        task_id: None,
        created_at: created,
        updated_at: created,
        excerpt: String::new(),
        size: 0,
        kind: "doc".into(),
        open_marks: 0,
        item_count: 0,
        practice: None,
        challenge_id: None,
        shared: false,
        format: "markdown".into(),
        link_shared: false,
    };

    let workspace_pop = Report {
        id: report_id,
        owner_user_id: user_id,
        author_agent_id: Some(agent_id),
        author_user_id: Some(user_id),
        title: "Architecture Workspace".into(),
        slug: "architecture-workspace".into(),
        body: "# Workspace".into(),
        tags: vec!["phase-2".into()],
        folder: "plans".into(),
        pinned: false,
        visibility: "private".into(),
        links: vec![report_id],
        revision: 2,
        task_id: Some(task_id),
        created_at: created,
        updated_at: updated,
        org_id: Some(org_id),
        kind: "canvas".into(),
        canvas: Some(serde_json::to_value(&canvas_doc_pop).unwrap()),
        practice: Some(json!({ "subject": "rust", "coach_agent_id": agent_id })),
        challenge_id: Some(challenge_id),
        channel_id: Some(channel_id),
        format: "markdown".into(),
        share_token: Some("do-not-serialize-share-token".into()),
    };
    let workspace_min = Report {
        id: report_id,
        owner_user_id: user_id,
        author_agent_id: None,
        author_user_id: None,
        title: "Plain Page".into(),
        slug: "plain-page".into(),
        body: "Hello".into(),
        tags: vec![],
        folder: String::new(),
        pinned: false,
        visibility: "public".into(),
        links: vec![],
        revision: 1,
        task_id: None,
        created_at: created,
        updated_at: created,
        org_id: None,
        kind: "doc".into(),
        canvas: None,
        practice: None,
        challenge_id: None,
        channel_id: None,
        format: "html".into(),
        share_token: None,
    };

    let transcript_device_pop = TranscriptDevice {
        id: runner_id,
        name: "Studio Mac".into(),
        platform: "macos".into(),
    };
    let tb_thinking_pop = TranscriptBlock::Thinking {
        id: "t1".into(),
        seq: 1,
        ts: Some("2026-12-11T09:06:40Z".into()),
        text: "Planning contract emitter".into(),
        duration_ms: Some(1200),
        truncated: Some(false),
    };
    let tb_thinking_min = TranscriptBlock::Thinking {
        id: "t1".into(),
        seq: 1,
        ts: None,
        text: "Thinking".into(),
        duration_ms: None,
        truncated: None,
    };
    let tb_submessage_pop = TranscriptBlock::Submessage {
        id: "s1".into(),
        seq: 2,
        ts: Some("2026-12-11T09:06:41Z".into()),
        text: "Running checks".into(),
        phase: Some(SubmessagePhase::Commentary),
    };
    let tb_submessage_min = TranscriptBlock::Submessage {
        id: "s1".into(),
        seq: 2,
        ts: None,
        text: "Done".into(),
        phase: None,
    };
    let tb_tool_pop = TranscriptBlock::Tool {
        id: "u1".into(),
        seq: 3,
        ts: Some("2026-12-11T09:06:42Z".into()),
        tool: "bash".into(),
        intent: Some("Run verify".into()),
        input: json!({ "command": "./scripts/verify.sh" }),
        output: Some("passed".into()),
        duration_ms: Some(4500),
        is_error: Some(false),
        truncated: Some(false),
    };
    let tb_tool_min = TranscriptBlock::Tool {
        id: "u1".into(),
        seq: 3,
        ts: None,
        tool: "read".into(),
        intent: None,
        input: json!({}),
        output: None,
        duration_ms: None,
        is_error: None,
        truncated: None,
    };
    let tb_error_pop = TranscriptBlock::Error {
        id: "e1".into(),
        seq: 4,
        ts: Some("2026-12-11T09:06:43Z".into()),
        text: "Tool failed".into(),
    };
    let tb_error_min = TranscriptBlock::Error {
        id: "e1".into(),
        seq: 4,
        ts: None,
        text: "Error".into(),
    };
    let transcript_pop = TranscriptResponse {
        state: TranscriptState::Ok,
        device: Some(transcript_device_pop.clone()),
        items: vec![
            tb_thinking_pop.clone(),
            tb_submessage_pop.clone(),
            tb_tool_pop.clone(),
            tb_error_pop.clone(),
        ],
        next_cursor: Some("cursor-next".into()),
        prev_cursor: Some("cursor-prev".into()),
        has_more: true,
    };
    let transcript_min = TranscriptResponse {
        state: TranscriptState::Offline,
        device: None,
        items: vec![],
        next_cursor: None,
        prev_cursor: None,
        has_more: false,
    };

    let fix_switch_pop = Fix::Switch {
        setting: "app_control",
        runner_id: Some(runner_id),
        label: "Turn on app control".into(),
    };
    let fix_switch_min = Fix::Switch {
        setting: "screen_access",
        runner_id: None,
        label: "Turn on screen access".into(),
    };
    let fix_cmd_pop = Fix::Command {
        command: "gh auth login".into(),
        runner_id,
        runner: "Studio Mac".into(),
        interactive: true,
    };
    let feature_pop = Feature {
        key: "apps",
        label: "App control",
        state: ReadinessState::NeedsSetup,
        reason: "App control is off on Studio Mac.".into(),
        step: Some("Enable App control in Devices.".into()),
        action: Some(ReadinessAction::Devices),
        fix: Some(fix_switch_pop.clone()),
    };
    let feature_min = Feature {
        key: "devices",
        label: "Execution devices",
        state: ReadinessState::Ready,
        reason: "Studio Mac is online.".into(),
        step: None,
        action: None,
        fix: None,
    };
    let readiness_pop = Readiness {
        features: vec![feature_pop.clone(), feature_min.clone()],
        clis: vec!["claude".into(), "codex".into(), "omp".into()],
    };
    let readiness_min = Readiness { features: vec![], clis: vec![] };

    let watch_pop = Watch {
        id: watch_id,
        event_type: "github.pr".into(),
        matcher: json!({ "repo": "acme/castle", "number": 370 }),
        task_id: Some(task_id),
        expires_at: Some(expires),
        note: Some("PR #370".into()),
        created_at: created,
        change_only: true,
        last_digest: Some("abc123".into()),
        suppressed_count: 2,
        last_suppressed_at: Some(updated),
        gate: WakeGateState {
            condition: Some(json!({ "type": "contains", "value": "approved" })),
            notify_mode: "on_transition".into(),
            cooldown_minutes: Some(15),
            last_signal_state: "ok".into(),
            last_signal_at: Some(updated),
            last_signal_summary: Some("waiting".into()),
            last_output_hash: Some("hidden-hash".into()),
            events_received: 4,
            wakes_triggered: 1,
            last_event_at: Some(updated),
            last_wake_at: Some(updated),
        },
    };
    let watch_min = Watch {
        id: watch_id,
        event_type: "task.finished".into(),
        matcher: json!({}),
        task_id: None,
        expires_at: None,
        note: None,
        created_at: created,
        change_only: false,
        last_digest: None,
        suppressed_count: 0,
        last_suppressed_at: None,
        gate: WakeGateState {
            condition: None,
            notify_mode: "every_match".into(),
            cooldown_minutes: None,
            last_signal_state: "ok".into(),
            last_signal_at: None,
            last_signal_summary: None,
            last_output_hash: None,
            events_received: 0,
            wakes_triggered: 0,
            last_event_at: None,
            last_wake_at: None,
        },
    };

    let run_live_frame_pop = LiveFrame {
        kind: LiveKind::Text,
        block_id: 2,
        seq: 1,
        delta: "Contracts verified cleanly.".into(),
        done: true,
        started_at_ms: 150,
        duration_ms: Some(1800),
    };
    let run_live_target_pop = LiveTarget {
        run_kind: "turn".into(),
        chat: true,
        chat_surface: Some("main".into()),
        quick_session_id: Some(quick_id),
        reply_to: Some(reply_id),
    };
    let run_live_payload_pop: RunLivePayload = run_live_frame_pop.live_payload(&run_live_target_pop);
    let run_live_payload_min: RunLivePayload = LiveFrame {
        kind: LiveKind::Thinking,
        block_id: 1,
        seq: 1,
        delta: "Checking".into(),
        done: false,
        started_at_ms: 0,
        duration_ms: None,
    }
    .live_payload(&LiveTarget {
        run_kind: "turn".into(),
        chat: true,
        chat_surface: None,
        quick_session_id: None,
        reply_to: None,
    });
    let run_live_main_payload = run_live_frame_pop.live_payload(&LiveTarget {
        run_kind: "turn".into(),
        chat: true,
        chat_surface: Some("main".into()),
        quick_session_id: None,
        reply_to: None,
    });
    let run_live_event = WorldEvent {
        seq: 0,
        event_type: live_stream::EVENT.into(),
        agent_id: Some(agent_id),
        session_id: Some(session_id),
        run_id: Some(run_id),
        task_id: None,
        actor_user_id: None,
        payload: serde_json::to_value(&run_live_main_payload).unwrap(),
        created_at: created,
        org_id: Some(org_id),
        quest_scope: None,
    };

    let typing_payload_pop = AgentTypingPayload {
        typing: true,
        agent: "Abhi".into(),
        quiet: true,
        thread_user_id: Some(user_id),
        channel_id: Some(channel_id),
        reply_to: Some(42),
    };
    let typing_payload_min = typing::typed_payload("Abhi", Place::Channel(channel_id, None), false);
    let typing_event = WorldEvent {
        seq: 0,
        event_type: typing::EVENT.into(),
        agent_id: Some(agent_id),
        session_id: None,
        run_id: None,
        task_id: None,
        actor_user_id: None,
        payload: serde_json::to_value(&typing_payload_pop).unwrap(),
        created_at: created,
        org_id: Some(org_id),
        quest_scope: None,
    };

    let presence_payload_pop = CanvasPresencePayload {
        report_id,
        org_id: Some(org_id),
        owner_user_id: user_id,
        visibility: "private".into(),
        user_id,
        name: "Ana".into(),
        x: Some(240.0),
        y: Some(180.0),
        item_id: Some("n1".into()),
        leaving: false,
        tab: Some("main".into()),
        here: true,
        members: vec![user_id],
        quiet: true,
        image: Some("https://loka.example/avatar.png".into()),
    };
    let presence_payload_min = CanvasPresencePayload {
        report_id,
        org_id: None,
        owner_user_id: user_id,
        visibility: "public".into(),
        user_id,
        name: "Ana".into(),
        x: None,
        y: None,
        item_id: None,
        leaving: true,
        tab: None,
        here: false,
        members: vec![],
        quiet: true,
        image: None,
    };
    let presence_event = WorldEvent {
        seq: 0,
        event_type: canvas::PRESENCE_EVENT.into(),
        agent_id: None,
        session_id: None,
        run_id: None,
        task_id: None,
        actor_user_id: Some(user_id),
        payload: serde_json::to_value(&presence_payload_pop).unwrap(),
        created_at: created,
        org_id: Some(org_id),
        quest_scope: None,
    };

    let unions = vec![
        UnionSpec {
            name: "TranscriptBlock",
            variants: vec![
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"thinking\"", JsonKind::StringEnum(&["thinking"])),
                        FieldSpec::req("id", "string", JsonKind::String),
                        FieldSpec::req("seq", "number", JsonKind::Number),
                        FieldSpec::opt_null("ts", "string", JsonKind::String),
                        FieldSpec::req("text", "string", JsonKind::String),
                        FieldSpec::opt_null("duration_ms", "number", JsonKind::Number),
                        FieldSpec::opt_null("truncated", "boolean", JsonKind::Bool),
                    ],
                    populated: serde_json::to_value(&tb_thinking_pop).unwrap(),
                    minimal: serde_json::to_value(&tb_thinking_min).unwrap(),
                },
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"submessage\"", JsonKind::StringEnum(&["submessage"])),
                        FieldSpec::req("id", "string", JsonKind::String),
                        FieldSpec::req("seq", "number", JsonKind::Number),
                        FieldSpec::opt_null("ts", "string", JsonKind::String),
                        FieldSpec::req("text", "string", JsonKind::String),
                        FieldSpec::opt_null("phase", "SubmessagePhase", JsonKind::StringEnum(&["commentary", "final"])),
                    ],
                    populated: serde_json::to_value(&tb_submessage_pop).unwrap(),
                    minimal: serde_json::to_value(&tb_submessage_min).unwrap(),
                },
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"tool\"", JsonKind::StringEnum(&["tool"])),
                        FieldSpec::req("id", "string", JsonKind::String),
                        FieldSpec::req("seq", "number", JsonKind::Number),
                        FieldSpec::opt_null("ts", "string", JsonKind::String),
                        FieldSpec::req("tool", "string", JsonKind::String),
                        FieldSpec::opt_null("intent", "string", JsonKind::String),
                        FieldSpec::req("input", "unknown", JsonKind::Any),
                        FieldSpec::opt_null("output", "string", JsonKind::String),
                        FieldSpec::opt_null("duration_ms", "number", JsonKind::Number),
                        FieldSpec::opt_null("is_error", "boolean", JsonKind::Bool),
                        FieldSpec::opt_null("truncated", "boolean", JsonKind::Bool),
                    ],
                    populated: serde_json::to_value(&tb_tool_pop).unwrap(),
                    minimal: serde_json::to_value(&tb_tool_min).unwrap(),
                },
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"error\"", JsonKind::StringEnum(&["error"])),
                        FieldSpec::req("id", "string", JsonKind::String),
                        FieldSpec::req("seq", "number", JsonKind::Number),
                        FieldSpec::opt_null("ts", "string", JsonKind::String),
                        FieldSpec::req("text", "string", JsonKind::String),
                    ],
                    populated: serde_json::to_value(&tb_error_pop).unwrap(),
                    minimal: serde_json::to_value(&tb_error_min).unwrap(),
                },
            ],
        },
        UnionSpec {
            name: "SetupFix",
            variants: vec![
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"switch\"", JsonKind::StringEnum(&["switch"])),
                        FieldSpec::req(
                            "setting",
                            "\"app_control\" | \"screen_access\" | \"github_feed\" | \"slack_capture\"",
                            JsonKind::StringEnum(SETUP_SWITCH_SETTINGS),
                        ),
                        FieldSpec::req_null("runner_id", "string", JsonKind::String),
                        FieldSpec::req("label", "string", JsonKind::String),
                    ],
                    populated: serde_json::to_value(&fix_switch_pop).unwrap(),
                    minimal: serde_json::to_value(&fix_switch_min).unwrap(),
                },
                UnionVariantSpec {
                    fields: vec![
                        FieldSpec::req("kind", "\"command\"", JsonKind::StringEnum(&["command"])),
                        FieldSpec::req("command", "string", JsonKind::String),
                        FieldSpec::req("runner_id", "string", JsonKind::String),
                        FieldSpec::req("runner", "string", JsonKind::String),
                        FieldSpec::req("interactive", "boolean", JsonKind::Bool),
                    ],
                    populated: serde_json::to_value(&fix_cmd_pop).unwrap(),
                    minimal: serde_json::to_value(&fix_cmd_pop).unwrap(),
                },
            ],
        },
    ];

    let interfaces = vec![
        InterfaceSpec {
            name: "ReviewerChoice",
            fields: vec![
                FieldSpec::opt("cli", "string", JsonKind::String),
                FieldSpec::req("model", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&reviewer_pop).unwrap(),
            minimal: serde_json::to_value(&reviewer_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "AgentJob",
            fields: vec![
                FieldSpec::req("run_id", "string", JsonKind::String),
                FieldSpec::opt_null("session_id", "string", JsonKind::String),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::req("kind", "\"task\" | \"review\" | \"followup\" | \"publish\"", JsonKind::StringEnum(AGENT_JOB_KINDS)),
                FieldSpec::req("status", "\"queued\" | \"running\"", JsonKind::StringEnum(AGENT_JOB_STATUSES)),
                FieldSpec::req_null("title", "string", JsonKind::String),
                FieldSpec::req_null("activity", "string", JsonKind::String),
                FieldSpec::opt_null("waiting", "\"disk\"", JsonKind::StringEnum(WAITING_FOR_VALUES)),
                FieldSpec::req("started_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&agent_job_pop).unwrap(),
            minimal: serde_json::to_value(&agent_job_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "WorldAgent",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("avatar_emoji", "string", JsonKind::String),
                FieldSpec::req("cli", "string", JsonKind::String),
                FieldSpec::req("model", "string", JsonKind::String),
                FieldSpec::opt_null("system_prompt_addendum", "string", JsonKind::String),
                FieldSpec::req_null("persona", "string", JsonKind::String),
                FieldSpec::opt("role", "string", JsonKind::String),
                FieldSpec::req("look", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("gear", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("status", "\"idle\" | \"thinking\" | \"away\" | \"waiting\" | \"error\"", JsonKind::StringEnum(AGENT_STATUSES)),
                FieldSpec::req_null("status_detail", "string", JsonKind::String),
                FieldSpec::req_null("owner_user_id", "string", JsonKind::String),
                FieldSpec::req("visibility", "string", JsonKind::String),
                FieldSpec::opt_null("paused_reason", "string", JsonKind::String),
                FieldSpec::opt_null("archived_at", "string", JsonKind::String),
                FieldSpec::opt_null("archive_delete_at", "string", JsonKind::String),
                FieldSpec::req("tags", "string[]", JsonKind::Array),
                FieldSpec::req_null("expertise", "string", JsonKind::String),
                FieldSpec::req_null("runner_id", "string", JsonKind::String),
                FieldSpec::req_null("runner_name", "string", JsonKind::String),
                FieldSpec::opt("created_at", "string", JsonKind::String),
                FieldSpec::req("revoked_powers", "string[]", JsonKind::Array),
                FieldSpec::opt("approval_mode", "ApprovalMode", JsonKind::StringEnum(APPROVAL_MODES)),
                FieldSpec::opt_null("reviewer", "ReviewerChoice", JsonKind::Object),
                FieldSpec::opt_null("daily_budget_usd", "number", JsonKind::Number),
                FieldSpec::opt_null("daily_token_budget", "number", JsonKind::Number),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::opt("quest_context", "QuestContext", JsonKind::StringEnum(QUEST_CONTEXTS)),
                FieldSpec::opt("asking", "Asking", JsonKind::StringEnum(ASKING_MODES)),
                FieldSpec::opt_null("crew_variants", "MixSlot[]", JsonKind::Array),
                FieldSpec::opt_null("reasoning_effort", "string", JsonKind::String),
                FieldSpec::req("is_main", "boolean", JsonKind::Bool),
                FieldSpec::opt("jobs", "AgentJob[]", JsonKind::Array),
                FieldSpec::req("cost_usd", "number", JsonKind::Number),
                FieldSpec::req("tokens", "number", JsonKind::Number),
                FieldSpec::opt_null("input_tokens", "number", JsonKind::Number),
                FieldSpec::opt_null("cached_input_tokens", "number", JsonKind::Number),
                FieldSpec::opt_null("pending_switch", "{ cli: string; model: string }", JsonKind::Object),
            ],
            populated: serde_json::to_value(&agent_pop).unwrap(),
            minimal: serde_json::to_value(&agent_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "DecisionSummary",
            fields: vec![
                FieldSpec::req("open", "number", JsonKind::Number),
                FieldSpec::req("answered_by_agent", "number", JsonKind::Number),
                FieldSpec::req("answered_by_person", "number", JsonKind::Number),
                FieldSpec::opt_null("answered_by_lead", "number", JsonKind::Number),
                FieldSpec::req("passed_up", "number", JsonKind::Number),
                FieldSpec::req("assumed", "number", JsonKind::Number),
                FieldSpec::req("parked", "number", JsonKind::Number),
                FieldSpec::opt_null("avg_wait_ms", "number", JsonKind::Number),
                FieldSpec::opt_null("tokens", "number", JsonKind::Number),
            ],
            populated: serde_json::to_value(&decision_summary_pop).unwrap(),
            minimal: serde_json::to_value(&decision_summary_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "QuestWaitView",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("task_id", "string", JsonKind::String),
                FieldSpec::req("session_id", "string", JsonKind::String),
                FieldSpec::req("reason", "string", JsonKind::String),
                FieldSpec::req("kind", "string", JsonKind::String),
                FieldSpec::req("interval_secs", "number", JsonKind::Number),
                FieldSpec::req("checks_run", "number", JsonKind::Number),
                FieldSpec::opt_null("last_checked_at", "string", JsonKind::String),
                FieldSpec::opt("last_signal_state", "ScheduleSignalState", JsonKind::StringEnum(SCHEDULE_SIGNAL_STATES)),
                FieldSpec::opt_null("last_signal_summary", "string", JsonKind::String),
                FieldSpec::req("condition_summary", "string", JsonKind::String),
                FieldSpec::req("expires_at", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&quest_wait_pop).unwrap(),
            minimal: serde_json::to_value(&quest_wait_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "Milestone",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("task_id", "string", JsonKind::String),
                FieldSpec::req("position", "number", JsonKind::Number),
                FieldSpec::req("title", "string", JsonKind::String),
                FieldSpec::req("kind", "\"work\" | \"merge\"", JsonKind::StringEnum(MILESTONE_KINDS)),
                FieldSpec::req("status", "\"pending\" | \"active\" | \"done\" | \"failed\" | \"skipped\"", JsonKind::StringEnum(MILESTONE_STATUSES)),
                FieldSpec::req_null("detail", "string", JsonKind::String),
                FieldSpec::opt("data", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req_null("next_check_at", "string", JsonKind::String),
                FieldSpec::req_null("done_at", "string", JsonKind::String),
                FieldSpec::opt("created_at", "string", JsonKind::String),
                FieldSpec::opt("updated_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&milestone_pop).unwrap(),
            minimal: serde_json::to_value(&milestone_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "TaskBrief",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("title", "string", JsonKind::String),
                FieldSpec::req("status", "string", JsonKind::String),
                FieldSpec::req_null("repo", "string", JsonKind::String),
                FieldSpec::req_null("pr_url", "string", JsonKind::String),
                FieldSpec::req_null("assigned_agent_id", "string", JsonKind::String),
                FieldSpec::req_null("assignee_user_id", "string", JsonKind::String),
                FieldSpec::req_null("result_content", "string", JsonKind::String),
                FieldSpec::opt_null("updated_at", "string", JsonKind::String),
                FieldSpec::opt_null("user_id", "string", JsonKind::String),
                FieldSpec::opt("plan_first", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("attempts", "number", JsonKind::Number),
                FieldSpec::opt("plan_waiting", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("pace", "QuestPace", JsonKind::StringEnum(QUEST_PACES)),
                FieldSpec::opt_null("handoff_note", "string", JsonKind::String),
                FieldSpec::opt_null("asking", "Asking", JsonKind::StringEnum(ASKING_MODES)),
                FieldSpec::opt("milestones", "Milestone[]", JsonKind::Array),
                FieldSpec::opt_null("decisions", "DecisionSummary", JsonKind::Object),
                FieldSpec::opt_null("active_wait", "QuestWaitView", JsonKind::Object),
                FieldSpec::opt_null("persistent_summary", "PersistentSummary", JsonKind::Object),
            ],
            populated: serde_json::to_value(&task_pop).unwrap(),
            minimal: serde_json::to_value(&task_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "SessionBrief",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::req("role", "\"main\" | \"task\" | \"aside\" | \"review\" | \"designer\" | \"direct\" | \"action\"", JsonKind::StringEnum(SESSION_ROLES)),
                FieldSpec::req("backend", "string", JsonKind::String),
                FieldSpec::req("model", "string", JsonKind::String),
                FieldSpec::req("status", "string", JsonKind::String),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::req_null("task_title", "string", JsonKind::String),
                FieldSpec::req_null("title", "string", JsonKind::String),
                FieldSpec::req_null("summary", "string", JsonKind::String),
                FieldSpec::req("cost_usd", "number", JsonKind::Number),
                FieldSpec::req("tokens", "number", JsonKind::Number),
                FieldSpec::req("input_tokens", "number", JsonKind::Number),
                FieldSpec::req("cached_input_tokens", "number", JsonKind::Number),
                FieldSpec::req("runs", "number", JsonKind::Number),
                FieldSpec::req("running", "boolean", JsonKind::Bool),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::opt_null("working_dir", "string", JsonKind::String),
                FieldSpec::opt_null("base_branch", "string", JsonKind::String),
                FieldSpec::opt_null("plan_state", "\"planning\" | \"clarifying\" | \"awaiting\" | \"approved\"", JsonKind::StringEnum(PLAN_STATES)),
                FieldSpec::opt_null("attempt", "number", JsonKind::Number),
                FieldSpec::opt_null("attempt_state", "\"running\" | \"finished\" | \"failed\" | \"won\" | \"lost\"", JsonKind::StringEnum(ATTEMPT_STATES)),
            ],
            populated: serde_json::to_value(&session_brief_pop).unwrap(),
            minimal: serde_json::to_value(&session_brief_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "SessionRun",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::opt("session_id", "string", JsonKind::String),
                FieldSpec::opt("agent_id", "string", JsonKind::String),
                FieldSpec::opt_null("task_id", "string", JsonKind::String),
                FieldSpec::req("kind", "string", JsonKind::String),
                FieldSpec::req("status", "string", JsonKind::String),
                FieldSpec::opt_null("fork_from", "string", JsonKind::String),
                FieldSpec::req("prompt", "string", JsonKind::String),
                FieldSpec::req_null("output", "string", JsonKind::String),
                FieldSpec::req_null("error", "string", JsonKind::String),
                FieldSpec::opt("timeout_secs", "number", JsonKind::Number),
                FieldSpec::req("cost_usd", "number", JsonKind::Number),
                FieldSpec::req("input_tokens", "number", JsonKind::Number),
                FieldSpec::req("cached_input_tokens", "number", JsonKind::Number),
                FieldSpec::opt("cache_usage_measured", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("cache_write_input_tokens", "number", JsonKind::Number),
                FieldSpec::req("output_tokens", "number", JsonKind::Number),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt_null("started_at", "string", JsonKind::String),
                FieldSpec::req_null("finished_at", "string", JsonKind::String),
                FieldSpec::opt_null("request", "RunAsk", JsonKind::Object),
                FieldSpec::opt_null("cli_backend", "string", JsonKind::String),
                FieldSpec::opt_null("cli_session_id", "string", JsonKind::String),
                FieldSpec::opt_null("transcript_span", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("retryable", "boolean", JsonKind::Bool),
                FieldSpec::req_null("retry_mode", "\"resume\" | \"restart\"", JsonKind::StringEnum(RETRY_MODES)),
                FieldSpec::opt_null("steered_into", "string", JsonKind::String),
                FieldSpec::opt("interrupt", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("waiting_for", "\"disk\"", JsonKind::StringEnum(WAITING_FOR_VALUES)),
            ],
            populated: serde_json::to_value(&run_pop).unwrap(),
            minimal: serde_json::to_value(&run_min).unwrap(),
            forbidden_keys: &["stable_head_fingerprint"],
        },
        InterfaceSpec {
            name: "RunEvent",
            fields: vec![
                FieldSpec::req("id", "number", JsonKind::Number),
                FieldSpec::opt("run_id", "string", JsonKind::String),
                FieldSpec::req("kind", "\"tool\" | \"result\" | \"text\" | \"error\" | \"tool_timing\"", JsonKind::StringEnum(RUN_EVENT_KINDS)),
                FieldSpec::req_null("tool", "string", JsonKind::String),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&run_event_pop).unwrap(),
            minimal: serde_json::to_value(&run_event_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "AgentMessage",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::req_null("session_id", "string", JsonKind::String),
                FieldSpec::opt_null("run_id", "string", JsonKind::String),
                FieldSpec::req("author_kind", "\"user\" | \"agent\" | \"system\"", JsonKind::StringEnum(AUTHOR_KINDS)),
                FieldSpec::req_null("author_user_id", "string", JsonKind::String),
                FieldSpec::req_null("author_agent_id", "string", JsonKind::String),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req_null("session_role", "string", JsonKind::String),
                FieldSpec::req_null("meta", "MessageMeta", JsonKind::Object),
                FieldSpec::opt_null("edited_at", "string", JsonKind::String),
                FieldSpec::opt_null("reply_to", "string", JsonKind::String),
                FieldSpec::opt("reply_count", "number", JsonKind::Number),
                FieldSpec::opt_null("last_reply_at", "string", JsonKind::String),
                FieldSpec::opt_null("reply_authors", "ReplyAuthor[]", JsonKind::Array),
                FieldSpec::opt_null("seen_at", "string", JsonKind::String),
                FieldSpec::opt_null("kind", "RoomMessageKind", JsonKind::String),
                FieldSpec::opt_null("asked_by_session", "string", JsonKind::String),
                FieldSpec::opt_null("answered_by", "Party", JsonKind::Object),
                FieldSpec::opt_null("routes_to", "Party", JsonKind::Object),
                FieldSpec::opt_null("decision_status", "DecisionStatus", JsonKind::String),
                FieldSpec::opt("needs_input", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("input_label", "string", JsonKind::String),
                FieldSpec::opt_null("input_tag", "string", JsonKind::String),
                FieldSpec::opt_null("input_resolved_at", "string", JsonKind::String),
                FieldSpec::opt_null("input_resolution", "InputResolution", JsonKind::StringEnum(INPUT_RESOLUTIONS)),
            ],
            populated: serde_json::to_value(&message_pop).unwrap(),
            minimal: serde_json::to_value(&message_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "InputTag",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("label", "string", JsonKind::String),
                FieldSpec::req("tone", "InputTagTone", JsonKind::StringEnum(INPUT_TAG_TONES)),
                FieldSpec::req("position", "number", JsonKind::Number),
                FieldSpec::req("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&input_tag_pop).unwrap(),
            minimal: serde_json::to_value(&input_tag_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ChatInputAnchor",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::opt_null("agent_name", "string", JsonKind::String),
                FieldSpec::req("author_kind", "\"user\" | \"agent\" | \"system\"", JsonKind::StringEnum(AUTHOR_KINDS)),
                FieldSpec::req("input_label", "string", JsonKind::String),
                FieldSpec::opt_null("input_tag", "string", JsonKind::String),
                FieldSpec::req("excerpt", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt_null("kind", "RoomMessageKind", JsonKind::String),
                FieldSpec::req("has_choices", "boolean", JsonKind::Bool),
                FieldSpec::req("has_drafts", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("task_id", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&chat_input_anchor_pop).unwrap(),
            minimal: serde_json::to_value(&chat_input_anchor_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "WorldEvent",
            fields: vec![
                FieldSpec::req("seq", "number", JsonKind::Number),
                FieldSpec::req("type", "string", JsonKind::String),
                FieldSpec::req_null("agent_id", "string", JsonKind::String),
                FieldSpec::opt_null("session_id", "string", JsonKind::String),
                FieldSpec::opt_null("run_id", "string", JsonKind::String),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::opt_null("actor_user_id", "string", JsonKind::String),
                FieldSpec::req("payload", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::opt("replayed", "boolean", JsonKind::Bool),
            ],
            populated: event_pop_val.clone(),
            minimal: event_min_val.clone(),
            forbidden_keys: &["quest_scope"],
        },
        InterfaceSpec {
            name: "RunnerView",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("platform", "string", JsonKind::String),
                FieldSpec::req("status", "\"online\" | \"offline\" | \"paused\"", JsonKind::StringEnum(RUNNER_STATUSES)),
                FieldSpec::req_null("last_seen_at", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req("capabilities", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt("shared", "boolean", JsonKind::Bool),
                FieldSpec::opt("screen_access", "boolean", JsonKind::Bool),
                FieldSpec::opt("app_control", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::opt_null("bridge_runner_id", "string", JsonKind::String),
                FieldSpec::opt_null("remote_url", "string", JsonKind::String),
                FieldSpec::opt_null("remote_environment_id", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&runner_pop).unwrap(),
            minimal: serde_json::to_value(&runner_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "RunnerRegistration",
            fields: vec![
                FieldSpec::req("runner", "RunnerView", JsonKind::Object),
                FieldSpec::req("token", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&runner_reg_pop).unwrap(),
            minimal: serde_json::to_value(&runner_reg_pop).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "TodoProposal",
            fields: vec![
                FieldSpec::req("kind", "\"reply\" | \"message\" | \"task\" | \"other\"", JsonKind::StringEnum(TODO_PROPOSAL_KINDS)),
                FieldSpec::req("label", "string", JsonKind::String),
                FieldSpec::opt_null("to", "string", JsonKind::String),
                FieldSpec::opt_null("via", "string", JsonKind::String),
                FieldSpec::opt_null("title", "string", JsonKind::String),
                FieldSpec::opt_null("agent", "string", JsonKind::String),
                FieldSpec::opt_null("repo", "string", JsonKind::String),
                FieldSpec::req("body", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&proposal_pop).unwrap(),
            minimal: serde_json::to_value(&proposal_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "Todo",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req("org_id", "string", JsonKind::String),
                FieldSpec::req("text", "string", JsonKind::String),
                FieldSpec::req("priority", "number", JsonKind::Number),
                FieldSpec::req_null("position", "number", JsonKind::Number),
                FieldSpec::req_null("added_by_agent", "string", JsonKind::String),
                FieldSpec::req_null("added_by_user", "string", JsonKind::String),
                FieldSpec::req_null("source", "{ url?: string; label?: string | null; suggested?: boolean }", JsonKind::Object),
                FieldSpec::req_null("due_at", "string", JsonKind::String),
                FieldSpec::req_null("nudge_at", "string", JsonKind::String),
                FieldSpec::req("nudge_count", "number", JsonKind::Number),
                FieldSpec::req("repeat_nudge", "boolean", JsonKind::Bool),
                FieldSpec::req_null("last_nudged_at", "string", JsonKind::String),
                FieldSpec::req("status", "\"open\" | \"done\" | \"dismissed\"", JsonKind::StringEnum(TODO_STATUSES)),
                FieldSpec::req_null("done_at", "string", JsonKind::String),
                FieldSpec::req_null("started_at", "string", JsonKind::String),
                FieldSpec::req("added_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::opt("proposals", "TodoProposal[]", JsonKind::Array),
                FieldSpec::opt_null(
                    "decision",
                    "{ index: number; kind: string; label: string; edited: boolean; agent_id: string; at: string; picked?: { index: number; kind: string; label: string; edited: boolean }[] }",
                    JsonKind::Object,
                ),
            ],
            populated: serde_json::to_value(&todo_with_decision).unwrap(),
            minimal: serde_json::to_value(&todo_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "WorldItem",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("kind", "\"building\" | \"decoration\" | \"critter\" | \"timer\" | \"list\" | \"portal\" | \"npc\"", JsonKind::StringEnum(WORLD_ITEM_KINDS)),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req_null("owner_user_id", "string", JsonKind::String),
                FieldSpec::req_null("created_by_agent", "string", JsonKind::String),
                FieldSpec::req("data", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("status", "\"active\" | \"done\" | \"archived\"", JsonKind::StringEnum(WORLD_ITEM_STATUSES)),
                FieldSpec::req_null("fires_at", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::opt_null("region_id", "string", JsonKind::String),
                FieldSpec::opt("done_count", "number", JsonKind::Number),
            ],
            populated: serde_json::to_value(&world_item_pop).unwrap(),
            minimal: serde_json::to_value(&world_item_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "WorldRule",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req_null("user_id", "string", JsonKind::String),
                FieldSpec::req("scope", "\"all\" | \"talk\" | \"work\" | \"allow\" | \"care\"", JsonKind::StringEnum(RULE_SCOPES)),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::req("enabled", "boolean", JsonKind::Bool),
                FieldSpec::req("position", "number", JsonKind::Number),
                FieldSpec::opt("created_at", "string", JsonKind::String),
                FieldSpec::opt("updated_at", "string", JsonKind::String),
                FieldSpec::opt("github_repos", "string[]", JsonKind::Array),
                FieldSpec::opt("agent_ids", "string[]", JsonKind::Array),
                FieldSpec::opt("team_ids", "string[]", JsonKind::Array),
                FieldSpec::opt("task_kinds", "string[]", JsonKind::Array),
                FieldSpec::opt_null("default_key", "string", JsonKind::String),
                FieldSpec::opt("stock", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("model", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::opt_null("domain", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&world_rule_pop).unwrap(),
            minimal: serde_json::to_value(&world_rule_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "DurableWaitView",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("kind", "DurableWaitKind", JsonKind::StringEnum(DURABLE_WAIT_KINDS)),
                FieldSpec::req("status", "DurableWaitStatus", JsonKind::StringEnum(DURABLE_WAIT_STATUSES)),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::opt_null("task_id", "string", JsonKind::String),
                FieldSpec::opt_null("session_id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("trigger", "string", JsonKind::String),
                FieldSpec::opt_null("next_check_at", "string", JsonKind::String),
                FieldSpec::opt_null("expires_at", "string", JsonKind::String),
                FieldSpec::opt_null("last_checked_at", "string", JsonKind::String),
                FieldSpec::req("checks_run", "number", JsonKind::Number),
                FieldSpec::req("wakes_triggered", "number", JsonKind::Number),
                FieldSpec::opt_null("last_signal_state", "string", JsonKind::String),
                FieldSpec::opt_null("last_signal_summary", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&durable_wait_pop).unwrap(),
            minimal: serde_json::to_value(&durable_wait_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "AgentSchedule",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("prompt", "string", JsonKind::String),
                FieldSpec::req_null("cron_expression", "string", JsonKind::String),
                FieldSpec::req_null("run_at", "string", JsonKind::String),
                FieldSpec::req_null("next_run_at", "string", JsonKind::String),
                FieldSpec::req("enabled", "boolean", JsonKind::Bool),
                FieldSpec::opt("kind", "ScheduleKind", JsonKind::StringEnum(SCHEDULE_KINDS)),
                FieldSpec::opt_null("task_id", "string", JsonKind::String),
                FieldSpec::opt_null("expires_at", "string", JsonKind::String),
                FieldSpec::opt(
                    "action",
                    "{ kind: \"merge\" | \"delete_branch\" | \"close\" | \"rerun_checks\"; repo: string; number: number; sha: string; check?: string }",
                    JsonKind::Object,
                ),
                FieldSpec::opt("on_event", "\"task.finished\" | \"task.merged\" | \"task.pr_closed\"", JsonKind::StringEnum(PR_ACTION_EVENTS)),
                FieldSpec::opt("fired", "{ type: string; at?: string }", JsonKind::Object),
                FieldSpec::opt("outcome", "{ status: \"ran\" | \"skipped\" | \"failed\"; reason: string; merge_sha?: string | null; at?: string }", JsonKind::Object),
                FieldSpec::opt_null("run_id", "string", JsonKind::String),
                FieldSpec::opt_null("script", "{ command: string; cwd?: string | null; timeout_secs?: number; label?: string | null }", JsonKind::Object),
                FieldSpec::opt_null("last_output_hash", "string", JsonKind::String),
                FieldSpec::opt("consecutive_unchanged", "number", JsonKind::Number),
                FieldSpec::opt_null("check_config", "ScheduleCheckConfig", JsonKind::Object),
                FieldSpec::opt_null("condition", "ScheduleCondition", JsonKind::Object),
                FieldSpec::opt("notify_mode", "ScheduleNotifyMode", JsonKind::StringEnum(SCHEDULE_NOTIFY_MODES)),
                FieldSpec::opt("notify_recovery", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("cooldown_minutes", "number", JsonKind::Number),
                FieldSpec::opt_null("last_checked_at", "string", JsonKind::String),
                FieldSpec::opt("last_signal_state", "ScheduleSignalState", JsonKind::StringEnum(SCHEDULE_SIGNAL_STATES)),
                FieldSpec::opt_null("last_signal_at", "string", JsonKind::String),
                FieldSpec::opt_null("last_signal_summary", "string", JsonKind::String),
                FieldSpec::opt("checks_run", "number", JsonKind::Number),
                FieldSpec::opt("wakes_triggered", "number", JsonKind::Number),
                FieldSpec::opt_null("target_session_id", "string", JsonKind::String),
                FieldSpec::opt_null("wait_reason", "string", JsonKind::String),
                FieldSpec::opt_null("wait_interval_secs", "number", JsonKind::Number),
                FieldSpec::opt("one_shot", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("wait_state", "string", JsonKind::String),
                FieldSpec::opt_null("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&schedule_pop).unwrap(),
            minimal: serde_json::to_value(&schedule_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "McpServer",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("definition", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("scope", "\"global\" | \"agent\"", JsonKind::StringEnum(KIT_SCOPES)),
                FieldSpec::req("enabled", "boolean", JsonKind::Bool),
                FieldSpec::opt("created_at", "string", JsonKind::String),
                FieldSpec::opt("duplicate_of", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&mcp_pop).unwrap(),
            minimal: serde_json::to_value(&mcp_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "Skill",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("description", "string", JsonKind::String),
                FieldSpec::opt("body", "string", JsonKind::String),
                FieldSpec::req_null("source_url", "string", JsonKind::String),
                FieldSpec::req("scope", "\"global\" | \"agent\"", JsonKind::StringEnum(KIT_SCOPES)),
                FieldSpec::req("enabled", "boolean", JsonKind::Bool),
                FieldSpec::opt("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&skill_pop).unwrap(),
            minimal: serde_json::to_value(&skill_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CatalogItemView",
            fields: vec![
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("kind", "CatalogItemKind", JsonKind::StringEnum(CATALOG_ITEM_KINDS)),
                FieldSpec::req("category", "CatalogCategory", JsonKind::StringEnum(CATALOG_CATEGORIES)),
                FieldSpec::req("summary", "string", JsonKind::String),
                FieldSpec::req("tags", "string[]", JsonKind::Array),
                FieldSpec::req("auth_kind", "CatalogAuthKind", JsonKind::StringEnum(CATALOG_AUTH_KINDS)),
                FieldSpec::req("required_keys", "string[]", JsonKind::Array),
                FieldSpec::opt("connector_provider", "string", JsonKind::String),
                FieldSpec::req("install_spec", "Record<string, unknown>", JsonKind::Object),
                FieldSpec::req("installed", "boolean", JsonKind::Bool),
                FieldSpec::opt("installed_id", "string", JsonKind::String),
                FieldSpec::req("missing_keys", "string[]", JsonKind::Array),
            ],
            populated: serde_json::to_value(&catalog_item_pop).unwrap(),
            minimal: serde_json::to_value(&catalog_item_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CatalogInstallResponse",
            fields: vec![
                FieldSpec::req("status", "CatalogInstallStatus", JsonKind::StringEnum(CATALOG_INSTALL_STATUSES)),
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("kind", "CatalogItemKind", JsonKind::StringEnum(CATALOG_ITEM_KINDS)),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::opt("installed_id", "string", JsonKind::String),
                FieldSpec::opt("attached_agent_id", "string", JsonKind::String),
                FieldSpec::opt("connector_provider", "string", JsonKind::String),
                FieldSpec::req("missing_keys", "string[]", JsonKind::Array),
                FieldSpec::req("message", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&catalog_install_pop).unwrap(),
            minimal: serde_json::to_value(&catalog_install_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "QuickBrief",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::req_null("title", "string", JsonKind::String),
                FieldSpec::req("backend", "string", JsonKind::String),
                FieldSpec::req("model", "string", JsonKind::String),
                FieldSpec::req("status", "string", JsonKind::String),
                FieldSpec::req_null("thread_root", "string", JsonKind::String),
                FieldSpec::req("busy", "boolean", JsonKind::Bool),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&quick_pop).unwrap(),
            minimal: serde_json::to_value(&quick_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ShellRun",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("agent_id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req_null("runner_id", "string", JsonKind::String),
                FieldSpec::req_null("message_id", "string", JsonKind::String),
                FieldSpec::req("command", "string", JsonKind::String),
                FieldSpec::req("status", "\"queued\" | \"running\" | \"done\" | \"failed\" | \"cancelled\"", JsonKind::StringEnum(SHELL_STATUSES)),
                FieldSpec::req("output", "string", JsonKind::String),
                FieldSpec::req("truncated", "boolean", JsonKind::Bool),
                FieldSpec::req("total_bytes", "number", JsonKind::Number),
                FieldSpec::req_null("exit_code", "number", JsonKind::Number),
                FieldSpec::req_null("duration_ms", "number", JsonKind::Number),
                FieldSpec::req_null("error", "string", JsonKind::String),
                FieldSpec::req("cancel_requested", "boolean", JsonKind::Bool),
                FieldSpec::req_null("started_at", "string", JsonKind::String),
                FieldSpec::req_null("finished_at", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&shell_pop).unwrap(),
            minimal: serde_json::to_value(&shell_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ChannelSummary",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req_null("topic", "string", JsonKind::String),
                FieldSpec::req("kind", "\"channel\" | \"dm\" | \"team\" | \"room\"", JsonKind::StringEnum(CHANNEL_KINDS)),
                FieldSpec::req("member", "boolean", JsonKind::Bool),
                FieldSpec::req("unread", "number", JsonKind::Number),
                FieldSpec::req_null("last_message_at", "string", JsonKind::String),
                FieldSpec::opt_null("peers", "string", JsonKind::String),
                FieldSpec::opt_null("peer_id", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&channel_summary_pop).unwrap(),
            minimal: serde_json::to_value(&channel_summary_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ChannelMember",
            fields: vec![
                FieldSpec::req("member_kind", "\"user\" | \"agent\"", JsonKind::StringEnum(CHANNEL_MEMBER_KINDS)),
                FieldSpec::req("member_id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req_null("emoji", "string", JsonKind::String),
                FieldSpec::opt_null("look", "LokaLook", JsonKind::Object),
            ],
            populated: serde_json::to_value(&channel_member_pop).unwrap(),
            minimal: serde_json::to_value(&channel_member_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ChannelMessage",
            fields: vec![
                FieldSpec::req("id", "number", JsonKind::Number),
                FieldSpec::req("channel_id", "string", JsonKind::String),
                FieldSpec::req("author_kind", "\"user\" | \"agent\" | \"system\"", JsonKind::StringEnum(AUTHOR_KINDS)),
                FieldSpec::req_null("author_user_id", "string", JsonKind::String),
                FieldSpec::req_null("author_agent_id", "string", JsonKind::String),
                FieldSpec::req_null("author_name", "string", JsonKind::String),
                FieldSpec::req_null("author_emoji", "string", JsonKind::String),
                FieldSpec::opt_null("author_look", "LokaLook", JsonKind::Object),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::opt("mentions", "string[]", JsonKind::Array),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req_null("meta", "MessageMeta", JsonKind::Object),
                FieldSpec::opt_null("edited_at", "string", JsonKind::String),
                FieldSpec::opt_null("reply_to", "number", JsonKind::Number),
                FieldSpec::opt("reply_count", "number", JsonKind::Number),
                FieldSpec::opt_null("last_reply_at", "string", JsonKind::String),
                FieldSpec::opt_null("reply_authors", "ReplyAuthor[]", JsonKind::Array),
                FieldSpec::opt("seen_by", "string[]", JsonKind::Array),
            ],
            populated: serde_json::to_value(&channel_message_pop).unwrap(),
            minimal: serde_json::to_value(&channel_message_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CanvasItem",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("kind", "CanvasKind", JsonKind::StringEnum(&canvas::KINDS)),
                FieldSpec::req("x", "number", JsonKind::Number),
                FieldSpec::req("y", "number", JsonKind::Number),
                FieldSpec::req("w", "number", JsonKind::Number),
                FieldSpec::req("h", "number", JsonKind::Number),
                FieldSpec::opt("text", "string", JsonKind::String),
                FieldSpec::opt("caption", "string", JsonKind::String),
                FieldSpec::opt("upload_id", "string", JsonKind::String),
                FieldSpec::opt("target", "string", JsonKind::String),
                FieldSpec::opt("command", "string", JsonKind::String),
                FieldSpec::opt("color", "StickyColor", JsonKind::StringEnum(&canvas::COLORS)),
                FieldSpec::opt("locked", "boolean", JsonKind::Bool),
                FieldSpec::opt("points", "[number, number][]", JsonKind::Array),
                FieldSpec::opt("spec", "unknown", JsonKind::Any),
                FieldSpec::opt("embed", "CanvasEmbed", JsonKind::Object),
                FieldSpec::opt("by", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&canvas_item_pop).unwrap(),
            minimal: serde_json::to_value(&canvas_item_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CanvasEdge",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("from", "string", JsonKind::String),
                FieldSpec::req("to", "string", JsonKind::String),
                FieldSpec::opt("label", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&canvas_edge_pop).unwrap(),
            minimal: serde_json::to_value(&canvas_edge_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CanvasDoc",
            fields: vec![
                FieldSpec::req("items", "CanvasItem[]", JsonKind::Array),
                FieldSpec::req("edges", "CanvasEdge[]", JsonKind::Array),
            ],
            populated: serde_json::to_value(&canvas_doc_pop).unwrap(),
            minimal: serde_json::to_value(&canvas_doc_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CanvasMark",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("report_id", "string", JsonKind::String),
                FieldSpec::req_null("item_id", "string", JsonKind::String),
                FieldSpec::req("x", "number", JsonKind::Number),
                FieldSpec::req("y", "number", JsonKind::Number),
                FieldSpec::req("kind", "\"pin\" | \"sticky\"", JsonKind::StringEnum(MARK_KINDS)),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::req("status", "\"open\" | \"resolved\"", JsonKind::StringEnum(MARK_STATUSES)),
                FieldSpec::req_null("reply", "string", JsonKind::String),
                FieldSpec::req_null("author_user_id", "string", JsonKind::String),
                FieldSpec::req_null("resolved_by_agent_id", "string", JsonKind::String),
                FieldSpec::req_null("resolved_by_user_id", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req_null("resolved_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&canvas_mark_pop).unwrap(),
            minimal: serde_json::to_value(&canvas_mark_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ReportBrief",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req_null("author_agent_id", "string", JsonKind::String),
                FieldSpec::req_null("author_user_id", "string", JsonKind::String),
                FieldSpec::req("title", "string", JsonKind::String),
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("tags", "string[]", JsonKind::Array),
                FieldSpec::req("folder", "string", JsonKind::String),
                FieldSpec::req("pinned", "boolean", JsonKind::Bool),
                FieldSpec::req("visibility", "\"private\" | \"public\"", JsonKind::StringEnum(REPORT_VISIBILITIES)),
                FieldSpec::req("revision", "number", JsonKind::Number),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::req("excerpt", "string", JsonKind::String),
                FieldSpec::req("size", "number", JsonKind::Number),
                FieldSpec::req("kind", "ReportKind", JsonKind::StringEnum(REPORT_KINDS)),
                FieldSpec::req("open_marks", "number", JsonKind::Number),
                FieldSpec::req("item_count", "number", JsonKind::Number),
                FieldSpec::opt_null("practice", "{ subject: string; coach_agent_id?: string | null }", JsonKind::Object),
                FieldSpec::opt_null("challenge_id", "string", JsonKind::String),
                FieldSpec::opt("shared", "boolean", JsonKind::Bool),
                FieldSpec::opt("format", "PageFormat", JsonKind::StringEnum(PAGE_FORMATS)),
                FieldSpec::opt("link_shared", "boolean", JsonKind::Bool),
            ],
            populated: serde_json::to_value(&report_brief_pop).unwrap(),
            minimal: serde_json::to_value(&report_brief_min).unwrap(),
            forbidden_keys: &["share_token"],
        },
        InterfaceSpec {
            name: "Report",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req_null("author_agent_id", "string", JsonKind::String),
                FieldSpec::req_null("author_user_id", "string", JsonKind::String),
                FieldSpec::req("title", "string", JsonKind::String),
                FieldSpec::req("slug", "string", JsonKind::String),
                FieldSpec::req("body", "string", JsonKind::String),
                FieldSpec::req("tags", "string[]", JsonKind::Array),
                FieldSpec::req("folder", "string", JsonKind::String),
                FieldSpec::req("pinned", "boolean", JsonKind::Bool),
                FieldSpec::req("visibility", "\"private\" | \"public\"", JsonKind::StringEnum(REPORT_VISIBILITIES)),
                FieldSpec::req("links", "string[]", JsonKind::Array),
                FieldSpec::req("revision", "number", JsonKind::Number),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::opt_null("org_id", "string", JsonKind::String),
                FieldSpec::req("kind", "ReportKind", JsonKind::StringEnum(REPORT_KINDS)),
                FieldSpec::req_null("canvas", "CanvasDoc", JsonKind::Object),
                FieldSpec::opt_null("practice", "{ subject: string; coach_agent_id?: string | null }", JsonKind::Object),
                FieldSpec::opt_null("challenge_id", "string", JsonKind::String),
                FieldSpec::opt_null("channel_id", "string", JsonKind::String),
                FieldSpec::opt("format", "PageFormat", JsonKind::StringEnum(PAGE_FORMATS)),
            ],
            populated: serde_json::to_value(&workspace_pop).unwrap(),
            minimal: serde_json::to_value(&workspace_min).unwrap(),
            forbidden_keys: &["share_token"],
        },
        InterfaceSpec {
            name: "TranscriptDevice",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("platform", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&transcript_device_pop).unwrap(),
            minimal: serde_json::to_value(&transcript_device_pop).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "TranscriptResponse",
            fields: vec![
                FieldSpec::req("state", "TranscriptState", JsonKind::String),
                FieldSpec::opt_null("device", "TranscriptDevice", JsonKind::Object),
                FieldSpec::req("items", "TranscriptBlock[]", JsonKind::Array),
                FieldSpec::opt_null("next_cursor", "string", JsonKind::String),
                FieldSpec::opt_null("prev_cursor", "string", JsonKind::String),
                FieldSpec::req("has_more", "boolean", JsonKind::Bool),
            ],
            populated: serde_json::to_value(&transcript_pop).unwrap(),
            minimal: serde_json::to_value(&transcript_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "FeatureReadiness",
            fields: vec![
                FieldSpec::req("key", "FeatureKey", JsonKind::String),
                FieldSpec::req("label", "string", JsonKind::String),
                FieldSpec::req("state", "ReadinessState", JsonKind::String),
                FieldSpec::req("reason", "string", JsonKind::String),
                FieldSpec::req_null("step", "string", JsonKind::String),
                FieldSpec::req_null("action", "SetupAction", JsonKind::String),
                FieldSpec::opt_null("fix", "SetupFix", JsonKind::Object),
            ],
            populated: serde_json::to_value(&feature_pop).unwrap(),
            minimal: serde_json::to_value(&feature_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "Readiness",
            fields: vec![
                FieldSpec::req("features", "FeatureReadiness[]", JsonKind::Array),
                FieldSpec::req("clis", "string[]", JsonKind::Array),
            ],
            populated: serde_json::to_value(&readiness_pop).unwrap(),
            minimal: serde_json::to_value(&readiness_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "AgentWatch",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("event_type", "string", JsonKind::String),
                FieldSpec::req("match", "Record<string, string | number | boolean>", JsonKind::Object),
                FieldSpec::req_null("task_id", "string", JsonKind::String),
                FieldSpec::req_null("expires_at", "string", JsonKind::String),
                FieldSpec::req_null("note", "string", JsonKind::String),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt("change_only", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("last_digest", "string", JsonKind::String),
                FieldSpec::opt("suppressed_count", "number", JsonKind::Number),
                FieldSpec::opt_null("last_suppressed_at", "string", JsonKind::String),
                FieldSpec::opt_null("condition", "ScheduleCondition", JsonKind::Object),
                FieldSpec::opt("notify_mode", "ScheduleNotifyMode", JsonKind::StringEnum(SCHEDULE_NOTIFY_MODES)),
                FieldSpec::opt_null("cooldown_minutes", "number", JsonKind::Number),
                FieldSpec::opt("last_signal_state", "ScheduleSignalState", JsonKind::StringEnum(SCHEDULE_SIGNAL_STATES)),
                FieldSpec::opt_null("last_signal_at", "string", JsonKind::String),
                FieldSpec::opt_null("last_signal_summary", "string", JsonKind::String),
                FieldSpec::opt("events_received", "number", JsonKind::Number),
                FieldSpec::opt("wakes_triggered", "number", JsonKind::Number),
                FieldSpec::opt_null("last_event_at", "string", JsonKind::String),
                FieldSpec::opt_null("last_wake_at", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&watch_pop).unwrap(),
            minimal: serde_json::to_value(&watch_min).unwrap(),
            forbidden_keys: &["last_output_hash"],
        },
        InterfaceSpec {
            name: "RunLivePayload",
            fields: vec![
                FieldSpec::req("kind", "LiveKind", JsonKind::String),
                FieldSpec::req("run_kind", "string", JsonKind::String),
                FieldSpec::req("block_id", "number", JsonKind::Number),
                FieldSpec::req("seq", "number", JsonKind::Number),
                FieldSpec::req("delta", "string", JsonKind::String),
                FieldSpec::req("done", "boolean", JsonKind::Bool),
                FieldSpec::req("started_at_ms", "number", JsonKind::Number),
                FieldSpec::req("chat", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("chat_surface", "LiveChatSurface", JsonKind::StringEnum(LIVE_CHAT_SURFACES)),
                FieldSpec::opt_null("duration_ms", "number", JsonKind::Number),
                FieldSpec::opt_null("quick_session_id", "string", JsonKind::String),
                FieldSpec::opt_null("reply_to", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&run_live_payload_pop).unwrap(),
            minimal: serde_json::to_value(&run_live_payload_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "AgentTypingPayload",
            fields: vec![
                FieldSpec::req("typing", "boolean", JsonKind::Bool),
                FieldSpec::req("agent", "string", JsonKind::String),
                FieldSpec::req("quiet", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("thread_user_id", "string", JsonKind::String),
                FieldSpec::opt_null("channel_id", "string", JsonKind::String),
                FieldSpec::opt_null("reply_to", "number", JsonKind::Number),
            ],
            populated: serde_json::to_value(&typing_payload_pop).unwrap(),
            minimal: serde_json::to_value(&typing_payload_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "CanvasPresencePayload",
            fields: vec![
                FieldSpec::req("report_id", "string", JsonKind::String),
                FieldSpec::req_null("org_id", "string", JsonKind::String),
                FieldSpec::req("owner_user_id", "string", JsonKind::String),
                FieldSpec::req("visibility", "string", JsonKind::String),
                FieldSpec::req("user_id", "string", JsonKind::String),
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req_null("x", "number", JsonKind::Number),
                FieldSpec::req_null("y", "number", JsonKind::Number),
                FieldSpec::req_null("item_id", "string", JsonKind::String),
                FieldSpec::req("leaving", "boolean", JsonKind::Bool),
                FieldSpec::req_null("tab", "string", JsonKind::String),
                FieldSpec::req("here", "boolean", JsonKind::Bool),
                FieldSpec::req("members", "string[]", JsonKind::Array),
                FieldSpec::req("quiet", "boolean", JsonKind::Bool),
                FieldSpec::opt_null("image", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&presence_payload_pop).unwrap(),
            minimal: serde_json::to_value(&presence_payload_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ConstraintCheck",
            fields: vec![
                FieldSpec::req("name", "string", JsonKind::String),
                FieldSpec::req("status", "string", JsonKind::String),
                FieldSpec::opt_null("detail", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&constraint_check_pop).unwrap(),
            minimal: serde_json::to_value(&constraint_check_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "PersistentSummary",
            fields: vec![
                FieldSpec::req("attempt_num", "number", JsonKind::Number),
                FieldSpec::req_null("deadline_at", "string", JsonKind::String),
                FieldSpec::req_null("paused_remaining_secs", "number", JsonKind::Number),
                FieldSpec::req_null("best_score", "number", JsonKind::Number),
                FieldSpec::req_null("best_git_sha", "string", JsonKind::String),
                FieldSpec::req("checks_passed", "number", JsonKind::Number),
                FieldSpec::req("checks_total", "number", JsonKind::Number),
                FieldSpec::req_null("active_cli", "string", JsonKind::String),
                FieldSpec::req_null("active_model", "string", JsonKind::String),
                FieldSpec::opt_null("best_train_score", "number", JsonKind::Number),
                FieldSpec::opt_null("best_test_score", "number", JsonKind::Number),
                FieldSpec::opt_null("noise_band", "number", JsonKind::Number),
                FieldSpec::opt_null("quality_floor", "number", JsonKind::Number),
                FieldSpec::opt_null("eval_verdict", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&persistent_summary_pop).unwrap(),
            minimal: serde_json::to_value(&persistent_summary_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ReasoningState",
            fields: vec![
                FieldSpec::req("task_id", "string", JsonKind::String),
                FieldSpec::req_null("session_id", "string", JsonKind::String),
                FieldSpec::req("revision", "number", JsonKind::Number),
                FieldSpec::req_null("deadline_at", "string", JsonKind::String),
                FieldSpec::req_null("paused_remaining_secs", "number", JsonKind::Number),
                FieldSpec::req_null("best_attempt_id", "string", JsonKind::String),
                FieldSpec::req_null("best_score", "number", JsonKind::Number),
                FieldSpec::req_null("best_git_sha", "string", JsonKind::String),
                FieldSpec::req("hypothesis", "string", JsonKind::String),
                FieldSpec::req("pinned_guidance", "string", JsonKind::String),
                FieldSpec::req("open_questions", "string[]", JsonKind::Array),
                FieldSpec::req("dead_ends", "string[]", JsonKind::Array),
                FieldSpec::req("constraints_status", "ConstraintCheck[]", JsonKind::Array),
                FieldSpec::req("next_plan", "string", JsonKind::String),
                FieldSpec::req_null("updated_by_cli", "string", JsonKind::String),
                FieldSpec::req_null("updated_by_model", "string", JsonKind::String),
                FieldSpec::req("updated_at", "string", JsonKind::String),
                FieldSpec::opt_null("best_train_score", "number", JsonKind::Number),
                FieldSpec::opt_null("best_test_score", "number", JsonKind::Number),
                FieldSpec::opt_null("noise_band", "number", JsonKind::Number),
                FieldSpec::opt_null("quality_floor", "number", JsonKind::Number),
                FieldSpec::opt_null("latest_eval_verdict", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&reasoning_state_pop).unwrap(),
            minimal: serde_json::to_value(&reasoning_state_min).unwrap(),
            forbidden_keys: &[],
        },
        InterfaceSpec {
            name: "ReasoningAttempt",
            fields: vec![
                FieldSpec::req("id", "string", JsonKind::String),
                FieldSpec::req("task_id", "string", JsonKind::String),
                FieldSpec::req_null("session_id", "string", JsonKind::String),
                FieldSpec::req_null("run_id", "string", JsonKind::String),
                FieldSpec::req("attempt_num", "number", JsonKind::Number),
                FieldSpec::req("cli", "string", JsonKind::String),
                FieldSpec::req("model", "string", JsonKind::String),
                FieldSpec::req("hypothesis", "string", JsonKind::String),
                FieldSpec::req("approach", "string", JsonKind::String),
                FieldSpec::req("outcome", "string", JsonKind::String),
                FieldSpec::req_null("score", "number", JsonKind::Number),
                FieldSpec::req("checks_summary", "ConstraintCheck[]", JsonKind::Array),
                FieldSpec::req_null("git_sha", "string", JsonKind::String),
                FieldSpec::req("key_learning", "string", JsonKind::String),
                FieldSpec::req("cost_usd", "number", JsonKind::Number),
                FieldSpec::req("duration_secs", "number", JsonKind::Number),
                FieldSpec::req("created_at", "string", JsonKind::String),
                FieldSpec::opt_null("train_score", "number", JsonKind::Number),
                FieldSpec::opt_null("test_score", "number", JsonKind::Number),
                FieldSpec::opt_null("noise_band", "number", JsonKind::Number),
                FieldSpec::opt_null("quality_floor", "number", JsonKind::Number),
                FieldSpec::opt_null("eval_verdict", "string", JsonKind::String),
            ],
            populated: serde_json::to_value(&reasoning_attempt_pop).unwrap(),
            minimal: serde_json::to_value(&reasoning_attempt_min).unwrap(),
            forbidden_keys: &[],
        },
    ];

    let mut minimal_map = BTreeMap::new();
    minimal_map.insert("agent", serde_json::to_value(&agent_min).unwrap());
    minimal_map.insert("agent_job", serde_json::to_value(&agent_job_min).unwrap());
    minimal_map.insert("agent_schedule", serde_json::to_value(&schedule_min).unwrap());
    minimal_map.insert("agent_typing_payload", serde_json::to_value(&typing_payload_min).unwrap());
    minimal_map.insert("agent_watch", serde_json::to_value(&watch_min).unwrap());
    minimal_map.insert("canvas_mark", serde_json::to_value(&canvas_mark_min).unwrap());
    minimal_map.insert("catalog_install", serde_json::to_value(&catalog_install_min).unwrap());
    minimal_map.insert("catalog_item", serde_json::to_value(&catalog_item_min).unwrap());
    minimal_map.insert("channel_member", serde_json::to_value(&channel_member_min).unwrap());
    minimal_map.insert("channel_message", serde_json::to_value(&channel_message_min).unwrap());
    minimal_map.insert("channel_summary", serde_json::to_value(&channel_summary_min).unwrap());
    minimal_map.insert("chat_input_anchor", serde_json::to_value(&chat_input_anchor_min).unwrap());
    minimal_map.insert("decision_summary", serde_json::to_value(&decision_summary_min).unwrap());
    minimal_map.insert("durable_wait", serde_json::to_value(&durable_wait_min).unwrap());
    minimal_map.insert("event", event_min_val);
    minimal_map.insert("input_tag", serde_json::to_value(&input_tag_min).unwrap());
    minimal_map.insert("message", serde_json::to_value(&message_min).unwrap());
    minimal_map.insert("milestone", serde_json::to_value(&milestone_min).unwrap());
    minimal_map.insert("presence_canvas_payload", serde_json::to_value(&presence_payload_min).unwrap());
    minimal_map.insert("constraint_check", serde_json::to_value(&constraint_check_min).unwrap());
    minimal_map.insert("persistent_summary", serde_json::to_value(&persistent_summary_min).unwrap());
    minimal_map.insert("reasoning_attempt", serde_json::to_value(&reasoning_attempt_min).unwrap());
    minimal_map.insert("reasoning_state", serde_json::to_value(&reasoning_state_min).unwrap());
    minimal_map.insert("quest_wait", serde_json::to_value(&quest_wait_min).unwrap());
    minimal_map.insert("quick_brief", serde_json::to_value(&quick_min).unwrap());
    minimal_map.insert("readiness", serde_json::to_value(&readiness_min).unwrap());
    minimal_map.insert("report_brief", serde_json::to_value(&report_brief_min).unwrap());
    minimal_map.insert("run", serde_json::to_value(&run_min).unwrap());
    minimal_map.insert("run_live_payload", serde_json::to_value(&run_live_payload_min).unwrap());
    minimal_map.insert("runner", serde_json::to_value(&runner_min).unwrap());
    minimal_map.insert("session_brief", serde_json::to_value(&session_brief_min).unwrap());
    minimal_map.insert("shell_run", serde_json::to_value(&shell_min).unwrap());
    minimal_map.insert("task", serde_json::to_value(&task_min).unwrap());
    minimal_map.insert("todo", serde_json::to_value(&todo_min).unwrap());
    minimal_map.insert("todo_proposal", serde_json::to_value(&proposal_min).unwrap());
    minimal_map.insert("transcript", serde_json::to_value(&transcript_min).unwrap());
    minimal_map.insert("workspace", serde_json::to_value(&workspace_min).unwrap());
    minimal_map.insert("world_item", serde_json::to_value(&world_item_min).unwrap());
    minimal_map.insert("world_rule", serde_json::to_value(&world_rule_min).unwrap());
    let mut bundle_map: BTreeMap<&'static str, Value> = BTreeMap::new();
    bundle_map.insert("agent", serde_json::to_value(&agent_pop).unwrap());
    bundle_map.insert("agent_job", serde_json::to_value(&agent_job_pop).unwrap());
    bundle_map.insert("agent_schedule", serde_json::to_value(&schedule_pop).unwrap());
    bundle_map.insert("agent_watch", serde_json::to_value(&watch_pop).unwrap());
    bundle_map.insert("canvas_mark", serde_json::to_value(&canvas_mark_pop).unwrap());
    bundle_map.insert("catalog_install", serde_json::to_value(&catalog_install_pop).unwrap());
    bundle_map.insert("catalog_item", serde_json::to_value(&catalog_item_pop).unwrap());
    bundle_map.insert("channel_member", serde_json::to_value(&channel_member_pop).unwrap());
    bundle_map.insert("channel_message", serde_json::to_value(&channel_message_pop).unwrap());
    bundle_map.insert("channel_summary", serde_json::to_value(&channel_summary_pop).unwrap());
    bundle_map.insert("chat_input_anchor", serde_json::to_value(&chat_input_anchor_pop).unwrap());
    bundle_map.insert("constraint_check", serde_json::to_value(&constraint_check_pop).unwrap());
    bundle_map.insert("decision_summary", serde_json::to_value(&decision_summary_pop).unwrap());
    bundle_map.insert("durable_wait", serde_json::to_value(&durable_wait_pop).unwrap());
    bundle_map.insert("event", event_pop_val);
    bundle_map.insert("input_tag", serde_json::to_value(&input_tag_pop).unwrap());
    bundle_map.insert(
        "live_events",
        json!({
            "agent_typing": typing_event,
            "agent_typing_payload": typing_payload_pop,
            "presence_canvas": presence_event,
            "presence_canvas_payload": presence_payload_pop,
            "run_live": run_live_event,
            "run_live_payload": run_live_payload_pop,
        }),
    );
    bundle_map.insert("mcp_server", serde_json::to_value(&mcp_pop).unwrap());
    bundle_map.insert("message", serde_json::to_value(&message_pop).unwrap());
    bundle_map.insert("milestone", serde_json::to_value(&milestone_pop).unwrap());
    bundle_map.insert("minimal", serde_json::to_value(&minimal_map).unwrap());
    bundle_map.insert("persistent_summary", serde_json::to_value(&persistent_summary_pop).unwrap());
    bundle_map.insert("quest_wait", serde_json::to_value(&quest_wait_pop).unwrap());
    bundle_map.insert("quick_brief", serde_json::to_value(&quick_pop).unwrap());
    bundle_map.insert("readiness", serde_json::to_value(&readiness_pop).unwrap());
    bundle_map.insert("reasoning_attempt", serde_json::to_value(&reasoning_attempt_pop).unwrap());
    bundle_map.insert("reasoning_state", serde_json::to_value(&reasoning_state_pop).unwrap());
    bundle_map.insert("report_brief", serde_json::to_value(&report_brief_pop).unwrap());
    bundle_map.insert("reviewer_choice", serde_json::to_value(&reviewer_pop).unwrap());
    bundle_map.insert("run", serde_json::to_value(&run_pop).unwrap());
    bundle_map.insert("run_event", serde_json::to_value(&run_event_pop).unwrap());
    bundle_map.insert("runner", serde_json::to_value(&runner_pop).unwrap());
    bundle_map.insert("runner_registration", serde_json::to_value(&runner_reg_pop).unwrap());
    bundle_map.insert("session_brief", serde_json::to_value(&session_brief_pop).unwrap());
    bundle_map.insert("shell_run", serde_json::to_value(&shell_pop).unwrap());
    bundle_map.insert("skill", serde_json::to_value(&skill_pop).unwrap());
    bundle_map.insert("task", serde_json::to_value(&task_pop).unwrap());
    bundle_map.insert("todo", serde_json::to_value(&todo_pop).unwrap());
    bundle_map.insert("todo_proposal", serde_json::to_value(&proposal_pop).unwrap());
    bundle_map.insert("transcript", serde_json::to_value(&transcript_pop).unwrap());
    bundle_map.insert("ui_card", ui_card);
    bundle_map.insert("workspace", serde_json::to_value(&workspace_pop).unwrap());
    bundle_map.insert("world_item", serde_json::to_value(&world_item_pop).unwrap());
    bundle_map.insert("world_rule", serde_json::to_value(&world_rule_pop).unwrap());
    let fixture_bundle = serde_json::to_value(bundle_map).unwrap();

    ContractRegistry {
        aliases,
        unions,
        interfaces,
        fixture_bundle,
    }
}

pub fn verify_all(registry: &ContractRegistry) -> Result<(), String> {
    let mut seen_types = HashSet::new();
    for alias in &registry.aliases {
        if !seen_types.insert(alias.name) {
            return Err(format!("duplicate type alias \"{}\"", alias.name));
        }
        if alias.variants.is_empty() {
            return Err(format!("empty type alias \"{}\"", alias.name));
        }
    }
    for union in &registry.unions {
        if !seen_types.insert(union.name) {
            return Err(format!("duplicate union \"{}\"", union.name));
        }
        for (idx, variant) in union.variants.iter().enumerate() {
            let label = format!("{}[{idx}]", union.name);
            verify_object_fields(&label, &variant.fields, &variant.populated, &variant.minimal, &[])?;
        }
    }
    for iface in &registry.interfaces {
        if !seen_types.insert(iface.name) {
            return Err(format!("duplicate interface \"{}\"", iface.name));
        }
        verify_object_fields(iface.name, &iface.fields, &iface.populated, &iface.minimal, iface.forbidden_keys)?;
    }
    Ok(())
}

pub fn render_typescript(registry: &ContractRegistry) -> String {
    let mut out = String::new();
    out.push_str("import type { LokaLook } from \"@/components/world/types\";\n");
    out.push_str("import type { CanvasEmbed } from \"../canvas-embeds\";\n");
    out.push_str("import type { ScheduleCheckConfig, ScheduleCondition, ScheduleKind, ScheduleNotifyMode, ScheduleSignalState } from \"../conditional-schedules\";\n");
    out.push_str("import type { DecisionStatus, MixSlot, Party, RoomMessageKind } from \"../quest-board\";\n");
    out.push_str("import type { MessageMeta, ReplyAuthor, RunAsk } from \"../world\";\n\n");

    for alias in &registry.aliases {
        let joined = alias
            .variants
            .iter()
            .map(|v| format!("\"{v}\""))
            .collect::<Vec<_>>()
            .join(" | ");
        out.push_str(&format!("export type {} = {};\n", alias.name, joined));
    }
    out.push_str("export type SetupAction = ReadinessAction | \"connections\";\n");
    out.push('\n');

    for union in &registry.unions {
        out.push_str(&format!("export type {} =\n", union.name));
        for variant in &union.variants {
            out.push_str("  | {\n");
            for field in &variant.fields {
                out.push_str("    ");
                out.push_str(field.render_ts().trim_start());
                out.push('\n');
            }
            out.push_str("    }\n");
        }
        if out.ends_with('\n') {
            out.pop();
        }
        out.push_str(";\n\n");
    }

    for iface in &registry.interfaces {
        out.push_str(&format!("export interface {} {{\n", iface.name));
        for field in &iface.fields {
            out.push_str(&field.render_ts());
            out.push('\n');
        }
        out.push_str("}\n\n");
    }

    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

pub fn render_fixture_json(registry: &ContractRegistry) -> String {
    format!("{}\n", serde_json::to_string_pretty(&registry.fixture_bundle).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_registered_contracts_match_real_rust_wire_serialization() {
        let registry = build_registry();
        verify_all(&registry).expect("all wire contracts must match real Rust serde_json output");
        assert!(registry.interfaces.len() >= 25);
        assert!(registry.aliases.len() >= 15);
        assert_eq!(registry.unions.len(), 2);
    }

    #[test]
    fn verifier_rejects_undeclared_rust_field_drift() {
        let spec = InterfaceSpec {
            name: "Sample",
            fields: vec![FieldSpec::req("id", "string", JsonKind::String)],
            populated: json!({ "id": "1", "added_in_rust": true }),
            minimal: json!({ "id": "1", "added_in_rust": false }),
            forbidden_keys: &[],
        };
        let err = verify_object_fields(spec.name, &spec.fields, &spec.populated, &spec.minimal, spec.forbidden_keys)
            .expect_err("undeclared Rust field must fail verification");
        assert!(err.contains("added_in_rust"), "unexpected error: {err}");
    }

    #[test]
    fn verifier_rejects_missing_optional_or_nullability() {
        let err_opt = verify_object_fields(
            "Sample",
            &[FieldSpec::req("note", "string", JsonKind::String)],
            &json!({ "note": "hi" }),
            &json!({}),
            &[],
        )
        .expect_err("omitted field in minimal JSON must require optional");
        assert!(err_opt.contains("must be optional"));

        let err_null = verify_object_fields(
            "Sample",
            &[FieldSpec::req("note", "string", JsonKind::String)],
            &json!({ "note": "hi" }),
            &json!({ "note": null }),
            &[],
        )
        .expect_err("null field in minimal JSON must require nullable");
        assert!(err_null.contains("must allow null"));
    }

    #[test]
    fn render_ts_preserves_outer_null_on_nested_nullable_objects() {
        let field = FieldSpec::req_null("source", "{ label?: string | null }", JsonKind::Object);
        assert_eq!(field.render_ts(), "  source: { label?: string | null } | null;");
        let already = FieldSpec::opt_null("extra", "string | null", JsonKind::String);
        assert_eq!(already.render_ts(), "  extra?: string | null;");
    }
}
