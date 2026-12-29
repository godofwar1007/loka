import type { LokaLook } from "@/components/world/types";
import type { CanvasEmbed } from "../canvas-embeds";
import type { ScheduleCheckConfig, ScheduleCondition, ScheduleKind, ScheduleNotifyMode, ScheduleSignalState } from "../conditional-schedules";
import type { DecisionStatus, MixSlot, Party, RoomMessageKind } from "../quest-board";
import type { MessageMeta, ReplyAuthor, RunAsk } from "../world";

export type BackendId = "claude" | "codex" | "cursor" | "opencode" | "omp";
export type ApprovalMode = "auto" | "full" | "read_only";
export type QuestContext = "lean" | "auto" | "full";
export type Asking = "off" | "ask_agent" | "crew";
export type QuestPace = "normal" | "quick" | "urgent";
export type DurableWaitKind = "schedule" | "subscription" | "condition";
export type DurableWaitStatus = "active" | "paused" | "matched" | "expired" | "cancelled";
export type LiveKind = "thinking" | "submessage" | "text";
export type LiveChatSurface = "main" | "aside" | "quick" | "thread";
export type LiveEventType = "agent.typing" | "presence.canvas" | "run.live";
export type TranscriptState = "ok" | "offline" | "missing" | "encrypted" | "unsupported";
export type SubmessagePhase = "commentary" | "final";
export type ReadinessState = "ready" | "needs_setup" | "unavailable";
export type ReadinessAction = "devices" | "keys" | "github" | "storage";
export type FeatureKey = "devices" | "t3code" | "clis" | "signing" | "terminal" | "browser" | "screen" | "apps" | "slack" | "github_feed" | "live_voice" | "keys" | "opencode" | "disk";
export type ReportKind = "doc" | "canvas";
export type PageFormat = "markdown" | "html";
export type CanvasKind = "image" | "video" | "model" | "note" | "sticky" | "ref" | "run" | "frame" | "ink" | "ui" | "embed";
export type StickyColor = "lemon" | "rose" | "mint" | "aqua" | "honey" | "sand";
export type CatalogItemKind = "mcp_server" | "skill";
export type CatalogCategory = "engineering" | "productivity" | "communication" | "data" | "design" | "research" | "automation";
export type CatalogAuthKind = "none" | "oauth" | "api_key";
export type CatalogInstallStatus = "installed" | "already_installed" | "needs_oauth" | "needs_keys";
export type InputResolution = "answered" | "quoted_reply" | "replied" | "dismissed" | "agent_resolved" | "auto_resolved";
export type InputTagTone = "ink" | "amber" | "blue" | "green" | "rose";
export type SetupAction = ReadinessAction | "connections";

export type TranscriptBlock =
  | {
    kind: "thinking";
    id: string;
    seq: number;
    ts?: string | null;
    text: string;
    duration_ms?: number | null;
    truncated?: boolean | null;
    }
  | {
    kind: "submessage";
    id: string;
    seq: number;
    ts?: string | null;
    text: string;
    phase?: SubmessagePhase | null;
    }
  | {
    kind: "tool";
    id: string;
    seq: number;
    ts?: string | null;
    tool: string;
    intent?: string | null;
    input: unknown;
    output?: string | null;
    duration_ms?: number | null;
    is_error?: boolean | null;
    truncated?: boolean | null;
    }
  | {
    kind: "error";
    id: string;
    seq: number;
    ts?: string | null;
    text: string;
    };

export type SetupFix =
  | {
    kind: "switch";
    setting: "app_control" | "screen_access" | "github_feed" | "slack_capture";
    runner_id: string | null;
    label: string;
    }
  | {
    kind: "command";
    command: string;
    runner_id: string;
    runner: string;
    interactive: boolean;
    };

export interface ReviewerChoice {
  cli?: string;
  model: string;
}

export interface AgentJob {
  run_id: string;
  session_id?: string | null;
  task_id: string | null;
  kind: "task" | "review" | "followup" | "publish";
  status: "queued" | "running";
  title: string | null;
  activity: string | null;
  waiting?: "disk" | null;
  started_at: string;
}

export interface WorldAgent {
  id: string;
  slug: string;
  name: string;
  avatar_emoji: string;
  cli: string;
  model: string;
  system_prompt_addendum?: string | null;
  persona: string | null;
  role?: string;
  look: Record<string, unknown>;
  gear: Record<string, unknown>;
  status: "idle" | "thinking" | "away" | "waiting" | "error";
  status_detail: string | null;
  owner_user_id: string | null;
  visibility: string;
  paused_reason?: string | null;
  archived_at?: string | null;
  archive_delete_at?: string | null;
  tags: string[];
  expertise: string | null;
  runner_id: string | null;
  runner_name: string | null;
  created_at?: string;
  revoked_powers: string[];
  approval_mode?: ApprovalMode;
  reviewer?: ReviewerChoice | null;
  daily_budget_usd?: number | null;
  daily_token_budget?: number | null;
  org_id?: string | null;
  quest_context?: QuestContext;
  asking?: Asking;
  crew_variants?: MixSlot[] | null;
  reasoning_effort?: string | null;
  is_main: boolean;
  jobs?: AgentJob[];
  cost_usd: number;
  tokens: number;
  input_tokens?: number | null;
  cached_input_tokens?: number | null;
  pending_switch?: { cli: string; model: string } | null;
}

export interface DecisionSummary {
  open: number;
  answered_by_agent: number;
  answered_by_person: number;
  answered_by_lead?: number | null;
  passed_up: number;
  assumed: number;
  parked: number;
  avg_wait_ms?: number | null;
  tokens?: number | null;
}

export interface QuestWaitView {
  id: string;
  task_id: string;
  session_id: string;
  reason: string;
  kind: string;
  interval_secs: number;
  checks_run: number;
  last_checked_at?: string | null;
  last_signal_state?: ScheduleSignalState;
  last_signal_summary?: string | null;
  condition_summary: string;
  expires_at: string;
  created_at: string;
}

export interface Milestone {
  id: string;
  task_id: string;
  position: number;
  title: string;
  kind: "work" | "merge";
  status: "pending" | "active" | "done" | "failed" | "skipped";
  detail: string | null;
  data?: Record<string, unknown>;
  next_check_at: string | null;
  done_at: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface TaskBrief {
  id: string;
  title: string;
  status: string;
  repo: string | null;
  pr_url: string | null;
  assigned_agent_id: string | null;
  assignee_user_id: string | null;
  result_content: string | null;
  updated_at?: string | null;
  user_id?: string | null;
  plan_first?: boolean;
  attempts?: number | null;
  plan_waiting?: boolean;
  pace?: QuestPace | null;
  handoff_note?: string | null;
  asking?: Asking | null;
  milestones?: Milestone[];
  decisions?: DecisionSummary | null;
  active_wait?: QuestWaitView | null;
  persistent_summary?: PersistentSummary | null;
}

export interface SessionBrief {
  id: string;
  agent_id: string;
  role: "main" | "task" | "aside" | "review" | "designer" | "direct" | "action";
  backend: string;
  model: string;
  status: string;
  task_id: string | null;
  task_title: string | null;
  title: string | null;
  summary: string | null;
  cost_usd: number;
  tokens: number;
  input_tokens: number;
  cached_input_tokens: number;
  runs: number;
  running: boolean;
  created_at: string;
  updated_at: string;
  working_dir?: string | null;
  base_branch?: string | null;
  plan_state?: "planning" | "clarifying" | "awaiting" | "approved" | null;
  attempt?: number | null;
  attempt_state?: "running" | "finished" | "failed" | "won" | "lost" | null;
}

export interface SessionRun {
  id: string;
  session_id?: string;
  agent_id?: string;
  task_id?: string | null;
  kind: string;
  status: string;
  fork_from?: string | null;
  prompt: string;
  output: string | null;
  error: string | null;
  timeout_secs?: number;
  cost_usd: number;
  input_tokens: number;
  cached_input_tokens: number;
  cache_usage_measured?: boolean;
  cache_write_input_tokens?: number | null;
  output_tokens: number;
  created_at: string;
  started_at?: string | null;
  finished_at: string | null;
  request?: RunAsk | null;
  cli_backend?: string | null;
  cli_session_id?: string | null;
  transcript_span?: Record<string, unknown> | null;
  retryable: boolean;
  retry_mode: "resume" | "restart" | null;
  steered_into?: string | null;
  interrupt?: boolean;
  waiting_for?: "disk" | null;
}

export interface RunEvent {
  id: number;
  run_id?: string;
  kind: "tool" | "result" | "text" | "error" | "tool_timing";
  tool: string | null;
  body: string;
  created_at: string;
}

export interface AgentMessage {
  id: string;
  agent_id: string;
  session_id: string | null;
  run_id?: string | null;
  author_kind: "user" | "agent" | "system";
  author_user_id: string | null;
  author_agent_id: string | null;
  body: string;
  created_at: string;
  session_role: string | null;
  meta: MessageMeta | null;
  edited_at?: string | null;
  reply_to?: string | null;
  reply_count?: number;
  last_reply_at?: string | null;
  reply_authors?: ReplyAuthor[] | null;
  seen_at?: string | null;
  kind?: RoomMessageKind | null;
  asked_by_session?: string | null;
  answered_by?: Party | null;
  routes_to?: Party | null;
  decision_status?: DecisionStatus | null;
  needs_input?: boolean;
  input_label?: string | null;
  input_tag?: string | null;
  input_resolved_at?: string | null;
  input_resolution?: InputResolution | null;
}

export interface InputTag {
  id: string;
  owner_user_id: string;
  org_id?: string | null;
  slug: string;
  label: string;
  tone: InputTagTone;
  position: number;
  created_at: string;
}

export interface ChatInputAnchor {
  id: string;
  agent_id: string;
  agent_name?: string | null;
  author_kind: "user" | "agent" | "system";
  input_label: string;
  input_tag?: string | null;
  excerpt: string;
  created_at: string;
  kind?: RoomMessageKind | null;
  has_choices: boolean;
  has_drafts: boolean;
  task_id?: string | null;
}

export interface WorldEvent {
  seq: number;
  type: string;
  agent_id: string | null;
  session_id?: string | null;
  run_id?: string | null;
  task_id: string | null;
  actor_user_id?: string | null;
  payload: Record<string, unknown>;
  created_at: string;
  org_id?: string | null;
  replayed?: boolean;
}

export interface RunnerView {
  id: string;
  name: string;
  platform: string;
  status: "online" | "offline" | "paused";
  last_seen_at: string | null;
  owner_user_id: string;
  capabilities: Record<string, unknown>;
  created_at: string;
  shared?: boolean;
  screen_access?: boolean;
  app_control?: boolean;
  org_id?: string | null;
  bridge_runner_id?: string | null;
  remote_url?: string | null;
  remote_environment_id?: string | null;
}

export interface RunnerRegistration {
  runner: RunnerView;
  token: string;
}

export interface TodoProposal {
  kind: "reply" | "message" | "task" | "other";
  label: string;
  to?: string | null;
  via?: string | null;
  title?: string | null;
  agent?: string | null;
  repo?: string | null;
  body: string;
}

export interface Todo {
  id: string;
  owner_user_id: string;
  org_id: string;
  text: string;
  priority: number;
  position: number | null;
  added_by_agent: string | null;
  added_by_user: string | null;
  source: { url?: string; label?: string | null; suggested?: boolean } | null;
  due_at: string | null;
  nudge_at: string | null;
  nudge_count: number;
  repeat_nudge: boolean;
  last_nudged_at: string | null;
  status: "open" | "done" | "dismissed";
  done_at: string | null;
  started_at: string | null;
  added_at: string;
  updated_at: string;
  proposals?: TodoProposal[];
  decision?: { index: number; kind: string; label: string; edited: boolean; agent_id: string; at: string; picked?: { index: number; kind: string; label: string; edited: boolean }[] } | null;
}

export interface WorldItem {
  id: string;
  kind: "building" | "decoration" | "critter" | "timer" | "list" | "portal" | "npc";
  name: string;
  owner_user_id: string | null;
  created_by_agent: string | null;
  data: Record<string, unknown>;
  status: "active" | "done" | "archived";
  fires_at: string | null;
  created_at: string;
  updated_at: string;
  org_id?: string | null;
  region_id?: string | null;
  done_count?: number;
}

export interface WorldRule {
  id: string;
  user_id: string | null;
  scope: "all" | "talk" | "work" | "allow" | "care";
  body: string;
  enabled: boolean;
  position: number;
  created_at?: string;
  updated_at?: string;
  github_repos?: string[];
  agent_ids?: string[];
  team_ids?: string[];
  task_kinds?: string[];
  default_key?: string | null;
  stock?: boolean;
  model?: Record<string, unknown> | null;
  domain?: string | null;
}

export interface DurableWaitView {
  id: string;
  kind: DurableWaitKind;
  status: DurableWaitStatus;
  agent_id: string;
  task_id?: string | null;
  session_id?: string | null;
  name: string;
  trigger: string;
  next_check_at?: string | null;
  expires_at?: string | null;
  last_checked_at?: string | null;
  checks_run: number;
  wakes_triggered: number;
  last_signal_state?: string | null;
  last_signal_summary?: string | null;
  created_at: string;
}

export interface AgentSchedule {
  id: string;
  agent_id: string;
  name: string;
  prompt: string;
  cron_expression: string | null;
  run_at: string | null;
  next_run_at: string | null;
  enabled: boolean;
  kind?: ScheduleKind;
  task_id?: string | null;
  expires_at?: string | null;
  action?: { kind: "merge" | "delete_branch" | "close" | "rerun_checks"; repo: string; number: number; sha: string; check?: string };
  on_event?: "task.finished" | "task.merged" | "task.pr_closed";
  fired?: { type: string; at?: string };
  outcome?: { status: "ran" | "skipped" | "failed"; reason: string; merge_sha?: string | null; at?: string };
  run_id?: string | null;
  script?: { command: string; cwd?: string | null; timeout_secs?: number; label?: string | null } | null;
  last_output_hash?: string | null;
  consecutive_unchanged?: number;
  check_config?: ScheduleCheckConfig | null;
  condition?: ScheduleCondition | null;
  notify_mode?: ScheduleNotifyMode;
  notify_recovery?: boolean;
  cooldown_minutes?: number | null;
  last_checked_at?: string | null;
  last_signal_state?: ScheduleSignalState;
  last_signal_at?: string | null;
  last_signal_summary?: string | null;
  checks_run?: number;
  wakes_triggered?: number;
  target_session_id?: string | null;
  wait_reason?: string | null;
  wait_interval_secs?: number | null;
  one_shot?: boolean;
  wait_state?: string | null;
  created_at?: string | null;
}

export interface McpServer {
  id: string;
  name: string;
  definition: Record<string, unknown>;
  scope: "global" | "agent";
  enabled: boolean;
  created_at?: string;
  duplicate_of?: string;
}

export interface Skill {
  id: string;
  name: string;
  description: string;
  body?: string;
  source_url: string | null;
  scope: "global" | "agent";
  enabled: boolean;
  created_at?: string;
}

export interface CatalogItemView {
  slug: string;
  name: string;
  kind: CatalogItemKind;
  category: CatalogCategory;
  summary: string;
  tags: string[];
  auth_kind: CatalogAuthKind;
  required_keys: string[];
  connector_provider?: string;
  install_spec: Record<string, unknown>;
  installed: boolean;
  installed_id?: string;
  missing_keys: string[];
}

export interface CatalogInstallResponse {
  status: CatalogInstallStatus;
  slug: string;
  kind: CatalogItemKind;
  name: string;
  installed_id?: string;
  attached_agent_id?: string;
  connector_provider?: string;
  missing_keys: string[];
  message: string;
}

export interface QuickBrief {
  id: string;
  agent_id: string;
  title: string | null;
  backend: string;
  model: string;
  status: string;
  thread_root: string | null;
  busy: boolean;
  created_at: string;
  updated_at: string;
}

export interface ShellRun {
  id: string;
  agent_id: string;
  owner_user_id: string;
  runner_id: string | null;
  message_id: string | null;
  command: string;
  status: "queued" | "running" | "done" | "failed" | "cancelled";
  output: string;
  truncated: boolean;
  total_bytes: number;
  exit_code: number | null;
  duration_ms: number | null;
  error: string | null;
  cancel_requested: boolean;
  started_at: string | null;
  finished_at: string | null;
  created_at: string;
}

export interface ChannelSummary {
  id: string;
  name: string;
  topic: string | null;
  kind: "channel" | "dm" | "team" | "room";
  member: boolean;
  unread: number;
  last_message_at: string | null;
  peers?: string | null;
  peer_id?: string | null;
}

export interface ChannelMember {
  member_kind: "user" | "agent";
  member_id: string;
  name: string;
  emoji: string | null;
  look?: LokaLook | null;
}

export interface ChannelMessage {
  id: number;
  channel_id: string;
  author_kind: "user" | "agent" | "system";
  author_user_id: string | null;
  author_agent_id: string | null;
  author_name: string | null;
  author_emoji: string | null;
  author_look?: LokaLook | null;
  body: string;
  mentions?: string[];
  created_at: string;
  meta: MessageMeta | null;
  edited_at?: string | null;
  reply_to?: number | null;
  reply_count?: number;
  last_reply_at?: string | null;
  reply_authors?: ReplyAuthor[] | null;
  seen_by?: string[];
}

export interface CanvasItem {
  id: string;
  kind: CanvasKind;
  x: number;
  y: number;
  w: number;
  h: number;
  text?: string;
  caption?: string;
  upload_id?: string;
  target?: string;
  command?: string;
  color?: StickyColor;
  locked?: boolean;
  points?: [number, number][];
  spec?: unknown;
  embed?: CanvasEmbed;
  by?: string;
}

export interface CanvasEdge {
  id: string;
  from: string;
  to: string;
  label?: string;
}

export interface CanvasDoc {
  items: CanvasItem[];
  edges: CanvasEdge[];
}

export interface CanvasMark {
  id: string;
  report_id: string;
  item_id: string | null;
  x: number;
  y: number;
  kind: "pin" | "sticky";
  body: string;
  status: "open" | "resolved";
  reply: string | null;
  author_user_id: string | null;
  resolved_by_agent_id: string | null;
  resolved_by_user_id: string | null;
  created_at: string;
  resolved_at: string | null;
}

export interface ReportBrief {
  id: string;
  owner_user_id: string;
  author_agent_id: string | null;
  author_user_id: string | null;
  title: string;
  slug: string;
  tags: string[];
  folder: string;
  pinned: boolean;
  visibility: "private" | "public";
  revision: number;
  task_id: string | null;
  created_at: string;
  updated_at: string;
  excerpt: string;
  size: number;
  kind: ReportKind;
  open_marks: number;
  item_count: number;
  practice?: { subject: string; coach_agent_id?: string | null } | null;
  challenge_id?: string | null;
  shared?: boolean;
  format?: PageFormat;
  link_shared?: boolean;
}

export interface Report {
  id: string;
  owner_user_id: string;
  author_agent_id: string | null;
  author_user_id: string | null;
  title: string;
  slug: string;
  body: string;
  tags: string[];
  folder: string;
  pinned: boolean;
  visibility: "private" | "public";
  links: string[];
  revision: number;
  task_id: string | null;
  created_at: string;
  updated_at: string;
  org_id?: string | null;
  kind: ReportKind;
  canvas: CanvasDoc | null;
  practice?: { subject: string; coach_agent_id?: string | null } | null;
  challenge_id?: string | null;
  channel_id?: string | null;
  format?: PageFormat;
}

export interface TranscriptDevice {
  id: string;
  name: string;
  platform: string;
}

export interface TranscriptResponse {
  state: TranscriptState;
  device?: TranscriptDevice | null;
  items: TranscriptBlock[];
  next_cursor?: string | null;
  prev_cursor?: string | null;
  has_more: boolean;
}

export interface FeatureReadiness {
  key: FeatureKey;
  label: string;
  state: ReadinessState;
  reason: string;
  step: string | null;
  action: SetupAction | null;
  fix?: SetupFix | null;
}

export interface Readiness {
  features: FeatureReadiness[];
  clis: string[];
}

export interface AgentWatch {
  id: string;
  event_type: string;
  match: Record<string, string | number | boolean>;
  task_id: string | null;
  expires_at: string | null;
  note: string | null;
  created_at: string;
  change_only?: boolean;
  last_digest?: string | null;
  suppressed_count?: number;
  last_suppressed_at?: string | null;
  condition?: ScheduleCondition | null;
  notify_mode?: ScheduleNotifyMode;
  cooldown_minutes?: number | null;
  last_signal_state?: ScheduleSignalState;
  last_signal_at?: string | null;
  last_signal_summary?: string | null;
  events_received?: number;
  wakes_triggered?: number;
  last_event_at?: string | null;
  last_wake_at?: string | null;
}

export interface RunLivePayload {
  kind: LiveKind;
  run_kind: string;
  block_id: number;
  seq: number;
  delta: string;
  done: boolean;
  started_at_ms: number;
  chat: boolean;
  chat_surface?: LiveChatSurface | null;
  duration_ms?: number | null;
  quick_session_id?: string | null;
  reply_to?: string | null;
}

export interface AgentTypingPayload {
  typing: boolean;
  agent: string;
  quiet: boolean;
  thread_user_id?: string | null;
  channel_id?: string | null;
  reply_to?: number | null;
}

export interface CanvasPresencePayload {
  report_id: string;
  org_id: string | null;
  owner_user_id: string;
  visibility: string;
  user_id: string;
  name: string;
  x: number | null;
  y: number | null;
  item_id: string | null;
  leaving: boolean;
  tab: string | null;
  here: boolean;
  members: string[];
  quiet: boolean;
  image?: string | null;
}

export interface ConstraintCheck {
  name: string;
  status: string;
  detail?: string | null;
}

export interface PersistentSummary {
  attempt_num: number;
  deadline_at: string | null;
  paused_remaining_secs: number | null;
  best_score: number | null;
  best_git_sha: string | null;
  checks_passed: number;
  checks_total: number;
  active_cli: string | null;
  active_model: string | null;
  best_train_score?: number | null;
  best_test_score?: number | null;
  noise_band?: number | null;
  quality_floor?: number | null;
  eval_verdict?: string | null;
}

export interface ReasoningState {
  task_id: string;
  session_id: string | null;
  revision: number;
  deadline_at: string | null;
  paused_remaining_secs: number | null;
  best_attempt_id: string | null;
  best_score: number | null;
  best_git_sha: string | null;
  hypothesis: string;
  pinned_guidance: string;
  open_questions: string[];
  dead_ends: string[];
  constraints_status: ConstraintCheck[];
  next_plan: string;
  updated_by_cli: string | null;
  updated_by_model: string | null;
  updated_at: string;
  best_train_score?: number | null;
  best_test_score?: number | null;
  noise_band?: number | null;
  quality_floor?: number | null;
  latest_eval_verdict?: string | null;
}

export interface ReasoningAttempt {
  id: string;
  task_id: string;
  session_id: string | null;
  run_id: string | null;
  attempt_num: number;
  cli: string;
  model: string;
  hypothesis: string;
  approach: string;
  outcome: string;
  score: number | null;
  checks_summary: ConstraintCheck[];
  git_sha: string | null;
  key_learning: string;
  cost_usd: number;
  duration_secs: number;
  created_at: string;
  train_score?: number | null;
  test_score?: number | null;
  noise_band?: number | null;
  quality_floor?: number | null;
  eval_verdict?: string | null;
}
