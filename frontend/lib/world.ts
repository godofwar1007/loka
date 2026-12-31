import type { Accessory, Trade, LokaLook, Resident, LokaShopStyle } from "@/components/world/types";
import { gearAccessories, hash, lookFor, pick, text } from "./looks";
import type { AwaySummary } from "./away";
import type { Asking, DecisionStatus, DecisionSummary, MixSlot, Party, QuestionMeta, RoomAsking, RoomMember, RoomMessageKind } from "./quest-board";
import { collectRunEventPages } from "./run-event-pages";
import { runCommandPayload, type RunShell } from "./run-device";
import { rememberAvatars } from "./avatars";
import { formatDateTime } from "./date-format";
import { postT3Pair, postT3Repair, postT3Retry, type T3PairBody, type T3RepairBody } from "./t3-devices";
import type {
  ScheduleCheckConfig,
  ScheduleCompareOp,
  ScheduleCondition,
  ScheduleJsonOp,
  ScheduleKind,
  ScheduleNotifyMode,
  ScheduleSignalState,
} from "./conditional-schedules";
import type {
  AgentJob,
  AgentMessage,
  AgentSchedule,
  AgentTypingPayload,
  AgentWatch,
  ApprovalMode,
  BackendId,
  CanvasPresencePayload,
  CatalogAuthKind,
  CatalogCategory,
  CatalogInstallResponse,
  CatalogInstallStatus,
  CatalogItemKind,
  CatalogItemView,
  ChannelMember,
  ChannelMessage,
  ChannelSummary,
  ChatInputAnchor,
  DurableWaitKind,
  ConstraintCheck,
  DurableWaitStatus,
  DurableWaitView,
  FeatureKey,
  FeatureReadiness,
  InputResolution,
  InputTag,
  InputTagTone,
  LiveChatSurface,
  LiveEventType,
  LiveKind,
  McpServer,
  Milestone,
  PersistentSummary,
  QuestContext,
  QuestPace,
  QuestWaitView,
  QuickBrief,
  Readiness,
  ReadinessAction,
  ReadinessState,
  ReasoningAttempt,
  ReasoningState,
  ReviewerChoice,
  RunEvent,
  RunLivePayload,
  RunnerRegistration,
  RunnerView,
  SessionBrief,
  SessionRun,
  SetupAction,
  SetupFix,
  ShellRun,
  Skill,
  SubmessagePhase,
  TaskBrief,
  Todo,
  TodoProposal,
  TranscriptBlock,
  TranscriptDevice,
  TranscriptResponse,
  TranscriptState,
  WorldAgent,
  WorldEvent,
  WorldItem,
  WorldRule,
} from "./generated/world-contracts";
export type {
  AgentJob,
  AgentMessage,
  AgentSchedule,
  AgentTypingPayload,
  AgentWatch,
  ApprovalMode,
  BackendId,
  CatalogAuthKind,
  CatalogCategory,
  CatalogInstallResponse,
  CatalogInstallStatus,
  CatalogItemKind,
  CatalogItemView,
  CanvasPresencePayload,
  ChannelMember,
  ChannelMessage,
  ChannelSummary,
  ChatInputAnchor,
  DurableWaitKind,
  ConstraintCheck,
  DurableWaitStatus,
  DurableWaitView,
  FeatureKey,
  FeatureReadiness,
  InputResolution,
  InputTag,
  InputTagTone,
  LiveChatSurface,
  LiveEventType,
  LiveKind,
  McpServer,
  Milestone,
  PersistentSummary,
  QuestContext,
  QuestPace,
  QuestWaitView,
  QuickBrief,
  Readiness,
  ReadinessAction,
  ReadinessState,
  ReasoningAttempt,
  ReasoningState,
  ReviewerChoice,
  RunEvent,
  RunLivePayload,
  RunnerRegistration,
  RunnerView,
  SessionBrief,
  SessionRun,
  SetupAction,
  SetupFix,
  ShellRun,
  Skill,
  SubmessagePhase,
  TaskBrief,
  Todo,
  TodoProposal,
  TranscriptBlock,
  TranscriptDevice,
  TranscriptResponse,
  TranscriptState,
  WorldAgent,
  WorldEvent,
  WorldItem,
  WorldRule,
};
export type {
  ScheduleCheckConfig,
  ScheduleCompareOp,
  ScheduleCondition,
  ScheduleJsonOp,
  ScheduleKind,
  ScheduleNotifyMode,
  ScheduleSignalState,
};
export { scheduleKindLabel, scheduleTargetText, summarizeCondition, wakeGateLine } from "./conditional-schedules";

function withAvatars<T extends { id: string; avatar?: string | null }>(people: T[]): T[] {
  rememberAvatars(people);
  return people;
}

export { lookFor };
export type { AwaySummary };

export type BackendModels = { models: string[]; default_model: string; labels?: Record<string, string>; efforts?: Record<string, string[]>; default?: boolean };
export type AgentEfforts = { cli: string; model: string; reasoning_effort: string | null; levels: string[] };

export const RUN_PAGE = 60;


export const APPROVAL_MODES: { value: ApprovalMode; label: string; hint: string }[] = [
  { value: "auto", label: "Auto approve", hint: "A safety check approves each action" },
  { value: "full", label: "Full access", hint: "No safety check, sandbox still applies" },
  { value: "read_only", label: "Read only", hint: "Can look, cannot change anything" },
];

export const approvalHint = (mode: (typeof APPROVAL_MODES)[number], cli: string) =>
  mode.value === "full" && cli === "codex" ? "No safety check and no sandbox" : mode.hint;


export const QUEST_CONTEXTS: { value: QuestContext; label: string; hint: string }[] = [
  { value: "lean", label: "Lean", hint: "Fresh session with notes, rules and the task. Smallest and safest" },
  { value: "auto", label: "Auto", hint: "Carries the main chat while it fills under half the window" },
  { value: "full", label: "Full", hint: "Always carries the whole main chat. Can overflow" },
];


export const CLI_OPTIONS: { value: string; label: string }[] = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "cursor", label: "Cursor" },
  { value: "omp", label: "oh-my-pi" },
];

export const OPENCODE_OFF_NOTE = "OpenCode is off by default. A device admin can enable it.";
export const OPENCODE_DISABLED_NOTE = "OpenCode is disabled on this device. Switch to another CLI to keep this agent working.";

export function cliOptions(opencodeEnabled: boolean, current?: string): { value: string; label: string }[] {
  if (opencodeEnabled) return [...CLI_OPTIONS, { value: "opencode", label: "OpenCode" }];
  if (current === "opencode") return [...CLI_OPTIONS, { value: "opencode", label: "OpenCode (disabled)" }];
  return CLI_OPTIONS;
}

export function runnerHasOpencode(runner: Pick<RunnerView, "capabilities"> | null | undefined) {
  const backends = runner?.capabilities?.backends as Record<string, unknown> | undefined;
  return backends?.opencode === true;
}

export function reviewerLabel(choice: ReviewerChoice | null | undefined, agent: Pick<WorldAgent, "cli" | "model">) {
  if (!choice?.model) return `${agent.cli} ${agent.model}`;
  return `${choice.cli ?? agent.cli} ${choice.model}`;
}

export type OnboardingStep = "tools" | "connect" | "cli" | "model" | "name" | "persona" | "scan" | "starter" | "goal";

export interface OnboardingTool {
  key: string;
  name: string;
  state: "ready" | "signed_out" | "missing";
  install: string;
  sign_in: string;
  coding: boolean;
}

export interface OnboardingState {
  pending: boolean;
  agent_id: string | null;
  step?: OnboardingStep;
  tools?: OnboardingTool[];
}


export const TRADES: { id: Trade; label: string; verb: string }[] = [
  { id: "carpenter", label: "Carpenter", verb: "At the workbench" },
  { id: "smith", label: "Smith", verb: "At the forge" },
  { id: "alchemist", label: "Alchemist", verb: "Brewing" },
  { id: "wizard", label: "Wizard", verb: "Casting" },
  { id: "warrior", label: "Warrior", verb: "Battling" },
];

const TRADE_WORDS: [RegExp, Trade][] = [
  [/warrior|battle|fight|guard|knight|test|qa\b|bug|secur|hunt/, "warrior"],
  [/wizard|spell|magic|write|writer|doc|scribe|book|copy|design|prompt/, "wizard"],
  [/alchem|potion|brew|data|research|analy|ml\b|model|science|chem/, "alchemist"],
  [/smith|forge|metal|infra|deploy|devops|rust|backend|server|ops\b|database/, "smith"],
  [/carpent|wood|build|craft|frontend|\bui\b|ios|app|maker/, "carpenter"],
];

export function tradeFor(agent: Pick<WorldAgent, "slug" | "look" | "tags" | "persona" | "expertise">): Trade {
  const chosen = typeof agent.look?.trade === "string" ? agent.look.trade.toLowerCase() : "";
  const direct = TRADES.find((t) => t.id === chosen);
  if (direct) return direct.id;
  const words = [chosen, ...(agent.tags ?? []), agent.expertise ?? "", agent.persona ?? ""].join(" ").toLowerCase();
  const found = TRADE_WORDS.find(([re]) => re.test(words));
  if (found) return found[1];
  return pick(TRADES, hash(agent.slug), 7).id;
}

export const SUBSCRIPTION_EVENTS: { id: string; label: string; detail: string }[] = [
  { id: "slack.notification", label: "Slack notifications", detail: "DMs, mentions, highlights and thread replies, grouped into one turn per burst" },
  { id: "github.", label: "GitHub notifications", detail: "Review requests, mentions, comments and CI from your GitHub, needs the GitHub feed in Settings" },
  { id: "task.finished", label: "Task finished", detail: "Any of your agents finished a task" },
  { id: "run.failed", label: "Run failed", detail: "A task, review or follow-up run failed" },
  { id: "run.timed_out", label: "Run timed out", detail: "A run hit its time limit" },
  { id: "task.merged", label: "PR merged", detail: "A task's pull request was merged" },
  { id: "task.pr_closed", label: "PR closed", detail: "A task's pull request was closed unmerged" },
  { id: "task.assigned", label: "Task assigned", detail: "Someone handed an agent a task" },
  { id: "review.finished", label: "Review finished", detail: "An independent review came back" },
  { id: "attention.requested", label: "Needs a person", detail: "An agent asked a person to decide something" },
  { id: "agent.budget", label: "Budget", detail: "An agent used most or all of its daily budget" },
  { id: "agent.created", label: "New agent", detail: "A new agent joined Loka" },
  { id: "channel.message", label: "Channel posts", detail: "New posts in public channels or ones it is in" },
  { id: "timer.done", label: "Timers", detail: "A timer went off" },
  { id: "feed.item", label: "Feed items", detail: "New items on a feed another of your agents watches" },
];

export interface GithubDevice {
  id: string;
  name: string;
  online: boolean;
  available: boolean;
  login: string | null;
  problem: string | null;
  checked_at: string | null;
}

export interface GithubSettings {
  enabled: boolean;
  primed_at: string | null;
  last_item_at: string | null;
  devices: GithubDevice[];
}

export interface WakeGateFields {
  condition?: ScheduleCondition | null;
  notify_mode?: ScheduleNotifyMode;
  cooldown_minutes?: number | null;
  last_signal_state?: "ok" | "triggered" | "error";
  last_signal_summary?: string | null;
  events_received?: number;
  wakes_triggered?: number;
  last_event_at?: string | null;
  last_wake_at?: string | null;
}

export interface WakeGateChange {
  condition: ScheduleCondition | null;
  notify_mode?: ScheduleNotifyMode;
  cooldown_minutes?: number | null;
}


export const POWERS: { id: string; label: string; detail: string }[] = [
  { id: "manage_agents", label: "Manage agents", detail: "Create agents and change their model, CLI, persona and look" },
  { id: "assign_others", label: "Assign tasks to others", detail: "Create tasks for other agents, not just itself" },
  { id: "schedules", label: "Routines", detail: "Set up routines that wake an agent on a schedule" },
  { id: "install", label: "Install", detail: "Install skills and MCP servers" },
  { id: "oversee", label: "Oversee", detail: "Follow up on and review other agents' sessions, see key grants" },
  { id: "manage_quests", label: "Cancel and delete tasks", detail: "Cancel or delete stuck tasks and stop their work; others' tasks also need Oversee" },
  { id: "feeds", label: "Feeds", detail: "Watch RSS feeds and receive webhook alerts that wake it up" },
  { id: "slack", label: "Slack", detail: "Post and reply in Slack through the Slack app on your Mac" },
  { id: "govern", label: "Pause and budgets", detail: "Pause and resume agents and set their daily budgets and approval modes, when you ask" },
  { id: "manage_powers", label: "Manage permissions", detail: "Grant or revoke these permissions for other agents" },
];

export interface CreateWorldAgent {
  name: string;
  persona: string;
  cli: string;
  model: string;
  role: "worker";
  look: Record<string, unknown>;
  gear: Record<string, unknown>;
  visibility: "public" | "private";
  tags?: string[];
  expertise?: string;
  reasoning_effort?: string | null;
  powers?: string[];
  revoked_powers?: string[];
}


export interface ReplyAuthor {
  kind: "user" | "agent" | "system";
  user_id: string | null;
  agent_id: string | null;
  name: string | null;
  look?: LokaLook | null;
  emoji?: string | null;
}

export interface Attachment {
  id: string;
  mime: string;
  name: string;
  url: string;
}

export interface TurnOptions {
  model?: string;
  effort?: string;
  fast?: boolean;
}

export interface Draft {
  to?: string | null;
  subject?: string | null;
  body: string;
  pr?: string | null;
  path?: string | null;
  line?: number | null;
  start_line?: number | null;
  side?: "LEFT" | "RIGHT" | null;
  diff?: string | null;
}

export function draftLabel(d: Draft, i: number): string {
  if (d.path) return `Draft ${i + 1} (review comment on ${d.path}${d.line ? `:${d.line}` : ""}${d.pr ? ` in ${d.pr}` : ""})`;
  return `Draft ${i + 1}${d.to ? ` to ${d.to}` : ""}`;
}

export function draftDecision(drafts: Draft[], decisions: { approved: boolean; body: string }[]): string {
  const lines = drafts.map((d, i) => {
    const label = draftLabel(d, i);
    const pick = decisions[i];
    if (!pick?.approved) return `- ${label}: skip it, do not send.`;
    if (pick.body.trim() === d.body.trim()) return `- ${label}: approved, send it as written.`;
    return `- ${label}: approved with my edits, send exactly this:\n\n${pick.body.trim()}\n`;
  });
  return `My decisions on your drafts:\n${lines.join("\n")}`;
}

export interface RuleOfferMeta {
  body: string;
  scope: "all" | "talk" | "work";
  target: "agent" | "all" | "org";
  agent_id: string;
  agent_name: string;
  domain?: string | null;
  reason?: string | null;
}

export interface RuleOfferAnswer {
  status: "saved" | "dismissed";
  rule_id?: string | null;
  body?: string | null;
  scope?: string | null;
  target?: string | null;
  domain?: string | null;
}

export interface OutcomeOfferMeta {
  key: string;
  title: string;
  summary: string;
  accept_label: string;
  accept_message: string;
}

export interface OutcomeOfferAnswer {
  status: "accepted" | "dismissed";
  key: string;
}

export interface QuestCardHistoryEntry {
  at?: string | null;
  status?: string | null;
  summary?: string | null;
  verdict?: string | null;
  pr_url?: string | null;
  error?: string | null;
}

export type CardStatus = "waiting" | "running" | "failed" | "settled" | "dismissed";
export type CardStepStatus = "pending" | "running" | "done" | "failed";
export type CardRisk = "low" | "high";

export interface CardStep {
  id: string;
  label: string;
  service?: string | null;
  detail?: string | null;
  status: CardStepStatus;
  error?: string | null;
}

export interface CardState {
  status: CardStatus;
  steps?: CardStep[];
  approved_at?: string | null;
  approved_choice?: string | null;
  policy_note?: string | null;
  risk: CardRisk;
  decline_choice?: string | null;
}

export interface MessageMeta {
  quote?: { text: string; label?: string; source?: string };
  kind?: "ask" | "quest" | "voice" | "shell" | "reset" | "equip" | "ui" | "rule_offer" | "outcome_offer";
  ui?: unknown;
  keys?: string[];
  voice_request?: boolean;
  partial?: boolean;
  stopped?: boolean;
  stopped_by?: string;
  system?: boolean;
  spoken?: boolean;
  choices?: string[];
  clarify_request?: boolean | { request?: string; message_id?: string | number | null; task_id?: string | null };
  clarification?: { task_id?: string; session_id?: string; next?: "planning" | "approved" };
  drafts?: Draft[];
  attachments?: Attachment[];
  media?: { collapsed?: boolean };
  options?: TurnOptions | null;
  title?: string;
  status?: string;
  pr_url?: string | null;
  outputs?: string[];
  verdict?: string | null;
  error?: string | null;
  cause?: string | null;
  reason?: string | null;
  synthesized?: boolean;
  task_id?: string;
  session_id?: string;
  watching?: boolean;
  merged?: boolean;
  history?: QuestCardHistoryEntry[];
  answers?: string;
  answers_question?: string;
  refs?: string[];
  question?: QuestionMeta;
  suggestion?: string | null;
  why?: string | null;
  room_only?: boolean;
  early_answer?: { text: string; by: Party | null } | null;
  shell_run_id?: string;
  command?: string;
  shell?: string;
  device?: string;
  exit_code?: number | null;
  duration_ms?: number | null;
  timing?: QuestTiming | null;
  truncated?: boolean;
  shell_share?: boolean;
  hidden?: boolean;
  auto_share?: boolean;
  shared?: boolean;
  next?: string[];
  onboarding?: string;
  quick?: string;
  memory?: { line: string };
  memory_answered?: "kept" | "skipped";
  failed?: boolean;
  failure?: string | null;
  resets_at?: string | null;
  browser_help?: { task_id: string; session_id: string; site: string; url: string; title?: string };
  host_access?: { task_id: string; session_id: string; command: string; similar?: string | null; repo?: string | null; scopes?: string[] };
  t3_runtime_request?: {
    request_id: string;
    kind: string;
    device_id: string;
    thread_id: string;
    turn_id?: string | null;
    item_id?: string | null;
    command?: string | null;
    cwd?: string | null;
    path?: string | null;
    allow_reply?: boolean;
    question_ids?: string[];
    resolved?: boolean;
  };
  card_state?: CardState | null;
  reply_context?: string | null;
  ask_prompt?: string | null;
  draft_title?: string | null;
  superseded_at?: string | null;
  revision?: number | null;
  apps?: { task_id: string; session_id: string } | null;
  plan?: { task_id: string; session_id: string } | null;
  quest_cap?: {
    task_id: string;
    kind?: string | null;
    pace?: string | null;
    next_step?: string | null;
    wakes_used?: number | null;
    max_wakes?: number | null;
    spend_usd?: number | null;
    max_spend_usd?: number | null;
  } | null;
  rule_offer?: RuleOfferMeta;
  rule_offer_answered?: RuleOfferAnswer;
  outcome_offer?: OutcomeOfferMeta;
  outcome_offer_answered?: OutcomeOfferAnswer;
}
export interface T3ProjectItem {
  id: string;
  name: string;
  cwd?: string | null;
  branch?: string | null;
  repo?: string | null;
}

export interface T3ProjectsListResult {
  projects: T3ProjectItem[];
}

export interface T3ProjectEntry {
  name: string;
  path: string;
  kind: string;
  size?: number | null;
}

export interface T3ProjectsListEntriesResult {
  project_id?: string | null;
  cwd?: string | null;
  path: string;
  entries: T3ProjectEntry[];
  truncated?: boolean;
}

export interface T3DiffFileSummary {
  path: string;
  status: string;
  additions?: number;
  deletions?: number;
}

export interface T3ThreadDiffResult {
  thread_id: string;
  turn_id?: string | null;
  diff: string;
  files: T3DiffFileSummary[];
  truncated?: boolean;
}

export interface QuickChat {
  id: string;
  agent_id: string;
  title: string | null;
  backend: string;
  model: string;
  status: string;
  thread_root: string | null;
  busy: boolean;
  messages: AgentMessage[];
}

export const QUICK_KEEP = "Remember";
export const QUICK_SKIP = "Not now";

export type ConversationScope = "agent" | "channel";

export interface AgentUsageRow {
  bucket: string;
  runs: number;
  cost_usd: number;
  input_tokens: number;
  cached_input_tokens: number;
  measured_input_tokens?: number | null;
  measured_cached_input_tokens?: number | null;
  output_tokens: number;
}

export interface PrefixSummaryRow {
  role: string;
  cli: string;
  model: string;
  runs: number;
  avg_total_tokens: number;
  max_total_tokens: number;
  avg_template_tokens: number;
  avg_rules_tokens: number;
  avg_approvals_tokens: number;
  avg_notes_skills_tokens: number;
  avg_tool_schemas_tokens: number;
  avg_brief_messages_tokens: number;
}

export interface WakeSummaryRow {
  role: string;
  cause: string;
  outcome: string;
  wakes: number;
  cost_usd: number;
  input_tokens: number;
  cached_input_tokens: number;
  output_tokens: number;
}

export interface ScaffoldComparisonRow {
  scaffold: string;
  quests: number;
  runs: number;
  avg_prefix_tokens: number;
  avg_template_tokens: number;
  avg_cost_usd: number;
  avg_wakes: number;
  done_quests: number;
  failed_quests: number;
  pass_rate: number | null;
}

export interface ScaffoldComparison {
  days: number;
  frontier_models_only: boolean;
  mode: string;
  rows: ScaffoldComparisonRow[];
}

export interface LedgerSummary {
  days: number;
  prefix: PrefixSummaryRow[];
  wakes: WakeSummaryRow[];
  scaffold_ab?: ScaffoldComparisonRow[];
}

export interface AgentUsage {
  days: number;
  total: AgentUsageRow;
  per_day: AgentUsageRow[];
  per_kind: AgentUsageRow[];
  per_backend: AgentUsageRow[];
  prefix?: PrefixSummaryRow[];
  wakes?: WakeSummaryRow[];
  scaffold_ab?: ScaffoldComparisonRow[];
}


export interface RunAsk {
  from?: string;
  text?: string;
  brief?: string;
  findings?: string;
  focus?: string;
  retry?: number;
}


export const LIVE_EVENTS: ReadonlySet<string> = new Set(["agent.typing", "presence.canvas", "run.live"]);
export const SIGNAL_EVENT = "world-signal";
export const RUN_LIVE_EVENT = "world-run-live";

export const WAITING_FOR_DISK = "Waiting for disk space on its device";

export interface RetryRunResult {
  run: SessionRun | null;
  retry_mode: "resume" | "restart";
}


export interface ChannelDetail {
  id: string;
  name: string;
  topic: string | null;
  kind: "channel" | "dm" | "team" | "room";
  members: ChannelMember[];
}


export interface Person {
  id: string;
  name: string | null;
  email: string | null;
  avatar?: string | null;
}


export type TodoPatch = { status?: Todo["status"]; text?: string; priority?: number; due_at?: string | null; nudge_at?: string | null; repeat_nudge?: boolean; started?: boolean; proposals?: TodoProposal[] | null };


export interface HostPermission {
  id: string;
  kind: "command" | "path";
  words: string[];
  path: string | null;
  agent_ids: string[];
  team_ids: string[];
  github_repos: string[];
  task_id: string | null;
  uses_left: number | null;
  created_by: string;
  created_at: string;
  last_used_at: string | null;
}

export type RulePatch = { body?: string; scope?: string; enabled?: boolean; github_repos?: string[]; agent_ids?: string[]; team_ids?: string[]; task_kinds?: string[]; domain?: string | null };

export interface EnvironmentEntry {
  name: string;
  updated_at: string;
  agent_ids: string[];
  vault?: boolean;
}

export interface WantedKeys {
  agent_id: string;
  agent_name: string;
  keys: string[];
}

export type ProviderKeyStatus = "own" | "shared" | "missing";

export interface ProviderKey {
  id: string;
  label: string;
  env: string;
  unlocks: string;
  docs: string;
  hint: string;
  testable: boolean;
  status: ProviderKeyStatus;
}

export interface ProviderCheck {
  problem: string | null;
  live: "ok" | "failed" | "skipped";
  detail: string | null;
}

export interface EnvironmentVariant {
  name: string;
  environment: string;
  updated_at: string;
  vault?: boolean;
}

export interface EnvironmentChoice {
  agent_id: string;
  name: string;
  environment: string;
  expires_at: string | null;
  chosen_by: string;
  chosen_at: string;
}

export interface EnvironmentResponse {
  configured: boolean;
  entries: EnvironmentEntry[];
  wanted: WantedKeys[];
  providers?: ProviderKey[];
  variants?: EnvironmentVariant[];
  choices?: EnvironmentChoice[];
}

export interface CommandRule {
  id: string;
  agent_id: string | null;
  kind: "allow" | "deny";
  rule: string;
  created_by: string;
  created_at: string;
}

export interface SharedKey {
  name: string;
  note: string;
  updated_at: string;
  agent_ids: string[];
}

export interface SharedKeysResponse {
  configured: boolean;
  keys: SharedKey[];
}

export interface AgentFeed extends WakeGateFields {
  id: string;
  agent_id: string;
  kind: "rss" | "webhook";
  name: string;
  url: string | null;
  webhook_url?: string;
  format: string;
  filter: string | null;
  poll_secs: number;
  next_poll_at: string | null;
  last_item_at: string | null;
  last_error: string | null;
  item_count: number;
  paused: boolean;
  created_at: string;
  allowed_ips?: string[];
  auth?: "verified" | "waiting" | "grace" | "refusing";
  auth_grace_until?: string | null;
  has_secret?: boolean;
  secret_unseen?: boolean;
  auth_mode?: "secret" | "address";
  intake?: FeedIntake;
  checks?: string;
  last_fields?: string[];
  turned_away?: number;
  turned_away_why?: string | null;
}

export interface FeedIntake {
  source?: string;
  require?: string[];
  skip?: string[];
  keep?: string[];
  title?: string;
  link?: string[];
  json_only?: boolean;
}

export interface FeedSecret {
  feed: AgentFeed;
  secret: string | null;
  setup?: string;
  examples: { curl: string; alertmanager?: string; github?: string };
}

export interface NewWebhookFeed {
  name?: string;
  source: string;
  auth?: "secret" | "address";
  allowed_ips?: string[];
  require?: string[];
  keep?: string[];
}

async function feedJson<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new Error(body?.error ?? `HTTP ${res.status}`);
  }
  return (await res.json()) as T;
}



export interface ScheduleCreateInput {
  name: string;
  prompt: string;
  cron_expression?: string;
  run_at?: string;
  kind?: "routine" | "heartbeat" | "script" | "http" | "tool";
  command?: string;
  cwd?: string;
  url?: string;
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  tool_name?: string;
  tool_args?: Record<string, unknown>;
  mcp_server?: string;
  timeout_secs?: number;
  condition?: ScheduleCondition;
  notify_mode?: ScheduleNotifyMode;
  notify_recovery?: boolean;
  cooldown_minutes?: number;
}

export interface ScheduleUpdateInput {
  prompt?: string;
  cron_expression?: string;
  enabled?: boolean;
  command?: string;
  cwd?: string;
  url?: string;
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  tool_name?: string;
  tool_args?: Record<string, unknown>;
  mcp_server?: string;
  timeout_secs?: number;
  condition?: ScheduleCondition;
  clear_condition?: boolean;
  notify_mode?: ScheduleNotifyMode;
  notify_recovery?: boolean;
  cooldown_minutes?: number;
}


const ACTION_EVENT_WORDS: Record<string, string> = {
  "task.finished": "the task finishes its review",
  "task.merged": "the pull request merges",
  "task.pr_closed": "the pull request closes unmerged",
};

export function prActionState(s: AgentSchedule): { tone: "ok" | "warn" | "danger" | "muted"; text: string } {
  const o = s.outcome;
  if (o?.status === "ran") return { tone: "ok", text: `Ran${o.merge_sha ? `, merge commit ${o.merge_sha.slice(0, 8)}` : ""}${o.reason ? `: ${o.reason}` : ""}` };
  if (o?.status === "skipped") return { tone: "warn", text: `Skipped: ${o.reason}` };
  if (o?.status === "failed") return { tone: "danger", text: `Failed: ${o.reason}` };
  if (s.run_id || s.fired) return { tone: "muted", text: "Running now" };
  if (!s.enabled) return { tone: "muted", text: "Paused" };
  if (s.on_event) return { tone: "muted", text: `Waits until ${ACTION_EVENT_WORDS[s.on_event] ?? "the task moves on"}` };
  const at = s.next_run_at ?? s.run_at;
  return { tone: "muted", text: at && new Date(at).getTime() > Date.now() ? `Runs ${formatDateTime(at)}` : "Runs now" };
}


export interface QuestTiming {
  queued_secs?: number;
  work_secs?: number;
  review_secs?: number;
  publish_secs?: number;
  total_secs?: number;
}

export interface QuestOptions {
  plan_first?: boolean;
  attempts?: number;
  ci_feedback?: boolean;
  pace?: QuestPace;
  context?: QuestContext;
  asking?: Asking;
  crew_size?: number;
  crew_variants?: MixSlot[];
  persistent?: boolean;
  deadline_minutes?: number | null;
  verify_command?: string | null;
  reasoning_effort?: string | null;
  min_attempts?: number | null;
  max_attempts?: number | null;
  checkpoint_interval_mins?: number | null;
  target_score?: number | null;
  escalation_chain?: ReviewerChoice[];
  persistent_config?: PersistentConfig | null;
}

export interface PersistentConfig {
  min_attempts?: number | null;
  max_attempts?: number | null;
  checkpoint_interval_mins?: number | null;
  target_score?: number | null;
  escalation_chain?: ReviewerChoice[];
  reasoning_effort?: string | null;
}

export interface ReasoningLedgerResponse {
  persistent_mode: boolean;
  verify_command: string | null;
  persistent_config: PersistentConfig;
  state: ReasoningState;
  attempts: ReasoningAttempt[];
}

export interface ReasoningPatch {
  hypothesis?: string | null;
  pinned_guidance?: string | null;
  dead_ends?: string[] | null;
  open_questions?: string[] | null;
  constraints_status?: ConstraintCheck[] | null;
  next_plan?: string | null;
  extend_minutes?: number | null;
}

export interface SwitchExecutorResult {
  session_id: string;
  run_id: string;
  cli: string;
  model: string;
  same_cli: boolean;
  revision: number;
}

export interface QuestPart {
  id: string;
  title: string;
  status: string;
  assigned_agent_id: string | null;
  pr_url: string | null;
}

export interface QuestResume {
  can: boolean;
  mode: "resume" | "fresh" | null;
  reason: string | null;
}

export type QuestResumeResult = { result: "resumed"; session_id: string; run_id: string } | { result: "asked" };

export interface PastPr {
  url: string;
  number: number | null;
  state: "merged" | "closed" | null;
}

export interface QuestRoomTask {
  resume?: QuestResume | null;
  parts?: QuestPart[];
  parent?: QuestPart | null;
  id: string;
  title: string;
  description: string | null;
  status: string;
  repo: string | null;
  branch: string | null;
  pr_url: string | null;
  past_prs?: PastPr[];
  assigned_agent_id: string | null;
  assignee_user_id?: string | null;
  handoff_note?: string | null;
  user_id: string | null;
  result_content: string | null;
  error_message: string | null;
  created_at: string | null;
  updated_at: string | null;
  milestones: Milestone[];
  plan_first?: boolean;
  plan_waiting?: boolean;
  active_wait?: QuestWaitView | null;
  persistent_summary?: PersistentSummary | null;
  persistent_mode?: boolean;
  persistent_deadline_at?: string | null;
  persistent_paused_remaining_secs?: number | null;
  verify_command?: string | null;
  persistent_config?: PersistentConfig | null;
  attempts?: number;
  ci_feedback?: boolean;
  pace?: QuestPace;
}

export interface QuestRoomPage {
  task: QuestRoomTask;
  clarification: AgentMessage | null;
  room: {
    task_id?: string;
    sessions: SessionBrief[];
    runs: (SessionRun & { session_id: string; agent_id: string })[];
    events: WorldEvent[];
    messages: AgentMessage[];
    needs_you_messages?: AgentMessage[];
    cursor: number;
    members?: RoomMember[];
    asking?: RoomAsking;
    decisions?: DecisionSummary;
  };
}

export interface QuestPatch extends QuestOptions {
  status?: string;
  time_limit_minutes?: number | null;
  assigned_agent_id?: string | null;
  assignee_user_id?: string | null;
  handoff_note?: string | null;
}


export interface MilestoneDraft {
  title: string;
  kind: "work" | "merge";
}


export class WorldApiError extends Error {
  status: number;
  code?: string;
  constructor(status: number, message: string, code?: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export {
  dayLabel,
  formatDateTime,
  formatMediumDateTime,
  formatMonthDay,
  messageStamp,
  messageTime,
  sameDay,
} from "./date-format";

export function compactNumber(n: number): string {
  const units = ["", "K", "M", "B"];
  let value = n;
  let unit = 0;
  const rounded = (v: number) => Number(v.toFixed(Math.abs(v) >= 100 || unit === 0 ? 0 : 1));
  while (unit < units.length - 1 && Math.abs(rounded(value)) >= 1000) {
    value /= 1000;
    unit += 1;
  }
  return `${rounded(value)}${units[unit]}`;
}

export function cacheHitLabel(inputTokens: number, cachedInputTokens: number): string {
  const input = inputTokens + cachedInputTokens;
  return input > 0 ? `${Math.round((cachedInputTokens / input) * 100)}% cache hit` : "";
}

export function formatUsage(
  cost: number,
  tokens: number,
  partialCost = false,
  cache?: { inputTokens: number; cachedInputTokens: number },
): string {
  const parts: string[] = [];
  if (tokens > 0) parts.push(`${compactNumber(tokens)} tokens`);
  if (cache) {
    const hit = cacheHitLabel(cache.inputTokens, cache.cachedInputTokens);
    if (hit) parts.push(hit);
  }
  if (cost > 0) {
    const amount = cost < 0.001 ? "<$0.001" : cost >= 1 ? `$${cost.toFixed(2)}` : `$${cost.toFixed(3)}`;
    parts.push(partialCost ? (cost < 0.001 ? `Recorded cost ${amount}` : `Cost at least ${amount}`) : `Cost ${amount}`);
  }
  return parts.join(" · ");
}

export interface OmpSecret {
  name: string;
  in_environment: boolean;
  granted: boolean;
}

export interface OmpConfig {
  config: string | null;
  masked: boolean;
  secrets: OmpSecret[];
  models: { id: string; name: string | null }[];
  private: boolean;
  can_equip: boolean;
  environment_configured: boolean;
}

async function ompJson(res: Response): Promise<OmpConfig> {
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new Error(body?.error ?? `HTTP ${res.status}`);
  }
  return (await res.json()) as OmpConfig;
}

export type ApiToken = {
  id: string;
  name: string;
  prefix: string;
  scope: "read" | "write";
  agent_ids: string[] | null;
  created_at: string;
  expires_at: string;
  last_used_at: string | null;
  revoked_at: string | null;
};

export type CreatedApiToken = ApiToken & { secret: string };

export const AUTH_LOST_EVENT = "world:auth-lost";

function noteAuth(res: Response) {
  if (res.status === 401 && typeof window !== "undefined") window.dispatchEvent(new Event(AUTH_LOST_EVENT));
}

async function json<T>(res: Response): Promise<T> {
  noteAuth(res);
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
  return res.json() as Promise<T>;
}

async function sendJson<T>(res: Response): Promise<T> {
  noteAuth(res);
  if (!res.ok) {
    const raw = (await res.text().catch(() => "")).trim();
    let reason = "";
    try {
      const body = JSON.parse(raw) as { error?: unknown };
      if (typeof body?.error === "string") reason = body.error;
    } catch {
      if (raw && raw.length <= 300 && !raw.startsWith("<")) reason = `${res.status} ${raw}`;
    }
    throw new WorldApiError(res.status, reason || `${res.status} ${res.statusText}`.trim());
  }
  return res.json() as Promise<T>;
}

async function quickJson<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new WorldApiError(res.status, body?.error ?? "Something went wrong. Try again.");
  }
  return res.json() as Promise<T>;
}

async function retryRun(id: string): Promise<RetryRunResult> {
  const res = await fetch(`/api/world/runs/${id}/retry`, { method: "POST" });
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new Error(`${res.status} ${body?.error ?? res.statusText}`);
  }
  return res.json() as Promise<RetryRunResult>;
}

export interface BellItem {
  id: number;
  seq: number;
  kind: "ask" | "message" | "mention" | "reminder" | "quest" | "alert" | "share";
  agent_id: string | null;
  created_at: string;
  cleared_at: string | null;
}

export interface Notifications {
  items?: BellItem[];
  events: WorldEvent[];
  unread: number;
  unread_seqs?: number[];
  by_agent?: Record<string, number>;
}

export interface SearchMessageHit {
  ref: string;
  kind: "agent" | "channel";
  agent_id: string | null;
  agent_name: string | null;
  agent_emoji: string | null;
  channel_id: string | null;
  channel_name: string | null;
  channel_kind: string | null;
  author: string;
  author_kind: string;
  author_emoji: string | null;
  excerpt: string;
  created_at: string;
  task_id?: string | null;
  room_kind?: RoomMessageKind | null;
  needs_input?: boolean;
  input_label?: string | null;
  input_tag?: string | null;
  input_resolved_at?: string | null;
}

export interface MessageWindow {
  messages: AgentMessage[];
  has_older: boolean;
  has_newer: boolean;
  anchor_id: string;
}

export interface DismissAllInputResult {
  dismissed: number;
  message_ids: string[];
  tag: string | null;
}

export interface SearchResults {
  agents: { id: string; name: string; slug: string; avatar_emoji: string; expertise: string | null; tags: string[] }[];
  messages: SearchMessageHit[];
  reports?: {
    id: string;
    title: string;
    folder: string;
    visibility: string;
    author_agent_id: string | null;
    excerpt: string;
    updated_at: string;
    kind?: "doc" | "canvas";
    items?: { id: string; kind: string; label: string }[];
    practice?: { subject: string; coach_agent_id?: string | null } | null;
  }[];
  quests: { id: string; title: string; status: string; assigned_agent_id: string | null; assignee_user_id?: string | null; updated_at: string | null; plan_waiting?: boolean; decisions?: DecisionSummary | null }[];
  todos: { id: string; text: string; status: string; priority: number; added_at: string }[];
  lists: { id: string; kind?: "list" | "timer"; name: string; status: string; updated_at: string }[];
  channels: { id: string; name: string; topic: string | null }[];
  schedules?: { id: string; agent_id: string; name: string; kind: string; cron_expression: string | null; enabled: boolean; next_run_at: string | null }[];
  feeds?: { id: string; agent_id: string; name: string; kind: string; paused: boolean }[];
  teams?: { id: string; name: string; purpose: string; lead_agent_id: string | null }[];
  regions?: { id: string; name: string; theme: string; visibility: string; mine: boolean }[];
  places?: { id: string; kind: "building" | "npc" | "challenge" | "adventure"; name: string; region_id: string | null; region_name: string | null; data: Record<string, unknown> }[];
  rules?: { id: string; scope: string; excerpt: string; enabled: boolean; global: boolean }[];
  kit?: { id: string; kind: "skill" | "mcp"; name: string; description: string; agent_id: string }[];
  devices?: { id: string; name: string; platform: string; status: string; bridge_name?: string | null; remote_url?: string | null }[];
  people?: { id: string; name: string | null; email: string; role: string }[];
  shared_kits?: { id: string; token: string; kind: "agent" | "team"; title: string; summary: string; version: number; install_count: number; revoked_at: string | null }[];
  connections?: { id: string; provider: string; name: string; account: string | null; state: string }[];
}

export function matchesQuery(query: string, ...fields: (string | null | undefined)[]): boolean {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length) return true;
  const hay = fields.filter(Boolean).join(" ").toLowerCase();
  return terms.every((term) => hay.includes(term));
}

export interface TerminalOpened {
  session_id: string;
  device: string;
  agent?: string | null;
  socket: string;
  expires_at: number;
}

export interface ConnectorSpec {
  provider: string;
  slug: string;
  name: string;
  summary: string;
  category: string;
  auth_mode: "mcp_oauth" | "server_oauth";
  scopes: string[];
  capabilities: string[];
  tools: string[];
  schedule_tools: string[];
  supports_webhook: boolean;
  webhook_source: string | null;
  mcp_url: string | null;
  mcp_server_name: string | null;
  api_key_env: string | null;
  fallback_hint: string | null;
  access_levels: string[];
}

export interface ConnectionAgentGrant {
  agent_id: string;
  level: string;
}

export interface ConnectionRecord {
  id: string;
  provider: string;
  external_account_email: string | null;
  external_account_label: string;
  scopes: string[];
  state: "pending" | "connected" | "needs_reauth" | "revoked";
  last_error: string | null;
  expires_at: string | null;
  created_at: string;
  updated_at: string;
  agents: ConnectionAgentGrant[];
}

export interface ConnectionsOverview {
  catalog: ConnectorSpec[];
  connections: ConnectionRecord[];
  oauth_configured: { google: boolean };
}

export interface StartConnectionResult {
  mode: "oauth" | "fallback" | "mcp_oauth" | "api_key";
  provider: string;
  auth_url?: string;
  reason?: string;
  fallback_hint?: string | null;
  mcp_definition?: Record<string, unknown>;
  server_name?: string;
  equipped_agent_ids?: string[];
  connection?: ConnectionRecord;
}

export interface LinearWebhookResult {
  feed: { id: string; name: string };
  webhook_url: string | null;
  secret: string;
  setup: string;
}

export const worldApi = {
  search: (q: string, signal?: AbortSignal, options: { skipAgents?: boolean; limit?: number } = {}) => {
    const query = new URLSearchParams({ q, limit: String(options.limit ?? 8) });
    if (options.skipAgents) query.set("skip_agents", "true");
    return fetch(`/api/world/search?${query}`, { cache: "no-store", signal }).then((r) => json<SearchResults>(r));
  },
  agents: (signal?: AbortSignal) => fetch("/api/world/agents", { cache: "no-store", signal }).then((r) => json<WorldAgent[]>(r)),
  agent: (id: string, signal?: AbortSignal) => fetch(`/api/world/agents/${id}`, { cache: "no-store", signal }).then((r) => json<WorldAgent>(r)),
  readiness: (signal?: AbortSignal) => fetch("/api/world/readiness", { cache: "no-store", signal }).then((r) => json<Readiness>(r)),
  runners: (signal?: AbortSignal) => fetch("/api/world/runners", { cache: "no-store", signal }).then((r) => json<RunnerView[]>(r)),
  setDeviceAccess: async (id: string, change: { screen_access?: boolean; app_control?: boolean }) => {
    const res = await fetch(`/api/world/runners/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(change),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<RunnerView>;
  },
  t3ProjectsList: async (deviceId: string) => {
    const res = await fetch(`/api/world/runners/${deviceId}/t3/projects`, { cache: "no-store" });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? body?.error ?? res.statusText, body?.error);
    }
    return res.json() as Promise<T3ProjectsListResult>;
  },
  t3ProjectsListEntries: async (deviceId: string, projectId: string, path?: string) => {
    const query = new URLSearchParams({ project_id: projectId });
    if (path) query.set("path", path);
    const res = await fetch(`/api/world/runners/${deviceId}/t3/projects/entries?${query.toString()}`, { cache: "no-store" });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? body?.error ?? res.statusText, body?.error);
    }
    return res.json() as Promise<T3ProjectsListEntriesResult>;
  },
  t3ThreadDiff: async (deviceId: string, threadId: string, turnId?: string | null, signal?: AbortSignal) => {
    const query = turnId ? `?turn_id=${encodeURIComponent(turnId)}` : "";
    const res = await fetch(`/api/world/runners/${deviceId}/t3/threads/${encodeURIComponent(threadId)}/diff${query}`, { cache: "no-store", signal });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? body?.error ?? res.statusText, body?.error);
    }
    return res.json() as Promise<T3ThreadDiffResult>;
  },
  t3SessionDiff: async (sessionId: string, turnId?: string | null, signal?: AbortSignal) => {
    const query = turnId ? `?turn_id=${encodeURIComponent(turnId)}` : "";
    const res = await fetch(`/api/world/sessions/${sessionId}/t3/diff${query}`, { cache: "no-store", signal });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? body?.error ?? res.statusText, body?.error);
    }
    return res.json() as Promise<T3ThreadDiffResult>;
  },
  t3RespondRuntimeRequest: async (
    deviceId: string,
    body: { request_id: string; kind?: string; thread_id?: string; decision?: string; response?: string; answers?: Record<string, unknown> },
  ) => {
    const res = await fetch(`/api/world/runners/${deviceId}/t3/runtime-requests/respond`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (!res.ok) {
      const data = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, data?.message ?? data?.error ?? res.statusText, data?.error);
    }
    return res.json() as Promise<{ ok: boolean; already_resolved?: boolean }>;
  },
  openTerminal: async (runnerId: string, cols: number, rows: number) => {
    const res = await fetch("/api/world/terminal/sessions", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ runner_id: runnerId, cols, rows }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<TerminalOpened>;
  },
  closeTerminal: async (id: string) => {
    const res = await fetch(`/api/world/terminal/sessions/${id}`, { method: "DELETE" });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
  },
  openBrowserView: async (agentId: string, questId?: string | null) => {
    const res = await fetch("/api/world/terminal/sessions", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(questId ? { agent_id: agentId, task_id: questId } : { agent_id: agentId }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<TerminalOpened>;
  },
  createRunner: (name: string, platform: string) =>
    fetch("/api/world/runners", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, platform }),
    }).then((r) => json<RunnerRegistration>(r)),
  t3Pair: async (body: T3PairBody) => {
    const res = await postT3Pair(body);
    if (!res.ok) throw new WorldApiError(res.status, res.message, res.code);
    return res.data;
  },
  t3Repair: async (id: string, body: T3RepairBody) => {
    const res = await postT3Repair(id, body);
    if (!res.ok) throw new WorldApiError(res.status, res.message, res.code);
    return res.data;
  },
  t3Retry: async (id: string) => {
    const res = await postT3Retry(id);
    if (!res.ok) throw new WorldApiError(res.status, res.message, res.code);
    return res.data;
  },
  revokeRunner: async (id: string) => {
    const res = await fetch(`/api/world/runners/${id}`, {
      method: "DELETE",
    });
    if (!res.ok) {
      const err = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, err?.message ?? res.statusText, err?.error);
    }
  },
  agentRunner: (id: string) =>
    fetch(`/api/world/agents/${id}/runner`, { cache: "no-store" }).then((r) => json<{ runner: RunnerView | null }>(r)),
  setAgentRunner: async (id: string, runnerId: string | null) => {
    const res = await fetch(`/api/world/agents/${id}/runner`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ runner_id: runnerId }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<{ runner: RunnerView | null }>;
  },
  handoffAgent: async (id: string, runnerId: string, cli: string, model: string, summary: string) => {
    const res = await fetch(`/api/world/agents/${id}/handoff`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ runner_id: runnerId, cli, model, summary }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<{ runner: RunnerView | null }>;
  },
  createAgent: (agent: CreateWorldAgent) =>
    fetch("/api/world/agents", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(agent),
    }).then((r) => json<WorldAgent>(r)),
  runCommand: (id: string, command: string, runOn?: string, shell?: RunShell | null) =>
    fetch(`/api/world/agents/${id}/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(runCommandPayload(command, runOn, shell)),
    }).then((r) => json<AgentMessage>(r)),
  messages: (id: string, after?: string, signal?: AbortSignal) => {
    const query = new URLSearchParams({ limit: "200" });
    if (after) query.set("after", after);
    return fetch(`/api/world/agents/${id}/messages?${query}`, { cache: "no-store", signal }).then((r) => json<AgentMessage[]>(r));
  },
  messagesBefore: (id: string, before: string, signal?: AbortSignal) =>
    fetch(`/api/world/agents/${id}/messages?limit=200&before=${encodeURIComponent(before)}`, { cache: "no-store", signal }).then((r) => json<AgentMessage[]>(r)),
  messagesAround: (id: string, around: string, limit = 60, signal?: AbortSignal) => {
    const query = new URLSearchParams({ around, limit: String(limit) });
    return fetch(`/api/world/agents/${id}/messages?${query}`, { cache: "no-store", signal })
      .then((r) => json<MessageWindow | AgentMessage[]>(r))
      .then((data): MessageWindow =>
        Array.isArray(data)
          ? { messages: data, has_older: false, has_newer: false, anchor_id: around }
          : data,
      );
  },
  agentNeedsInput: (id: string, signal?: AbortSignal) =>
    fetch(`/api/world/agents/${id}/needs-input`, { cache: "no-store", signal }).then((r) => json<ChatInputAnchor[]>(r)),
  needsInput: (signal?: AbortSignal) =>
    fetch("/api/world/needs-input", { cache: "no-store", signal }).then((r) => json<ChatInputAnchor[]>(r)),
  dismissMessageInput: (messageId: string) =>
    fetch(`/api/world/messages/${messageId}/dismiss-input`, { method: "POST" }).then((r) => json<AgentMessage>(r)),
  dismissAllAgentInput: (id: string, tag?: string | null) =>
    fetch(`/api/world/agents/${id}/dismiss-all-input`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(tag ? { tag } : {}),
    }).then((r) => json<DismissAllInputResult>(r)),
  reopenMessageInput: (messageId: string) =>
    fetch(`/api/world/messages/${messageId}/reopen-input`, { method: "POST" }).then((r) => json<AgentMessage>(r)),
  inputTags: (signal?: AbortSignal) =>
    fetch("/api/world/input-tags", { cache: "no-store", signal }).then((r) => json<InputTag[]>(r)),
  createInputTag: (body: { label: string; slug?: string; tone?: InputTagTone }) =>
    fetch("/api/world/input-tags", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<InputTag>(r)),
  updateInputTag: (id: string, body: { label?: string; tone?: InputTagTone; position?: number }) =>
    fetch(`/api/world/input-tags/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<InputTag>(r)),
  reorderInputTags: (ids: string[]) =>
    fetch("/api/world/input-tags/reorder", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ids }),
    }).then((r) => json<InputTag[]>(r)),
  deleteInputTag: (id: string) =>
    fetch(`/api/world/input-tags/${id}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new WorldApiError(r.status, "Could not remove that tag.");
    }),
  send: (id: string, body: string, attachments: string[] = [], options?: TurnOptions, answers?: string, spoken?: boolean, taskId?: string, replyTo?: string, quote?: { text: string; label?: string; source?: string; context?: string } | null, changes?: string) =>
    fetch(`/api/world/agents/${id}/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ body, attachments, options, answers, spoken, task_id: taskId, reply_to: replyTo, quote: quote ?? undefined, changes }),
    }).then((r) => sendJson<AgentMessage>(r)),
  quickStart: (agentId: string, body: { text: string; attachments?: string[]; spoken?: boolean; cli?: string; model?: string; effort?: string; quote?: { text: string; label?: string; source?: string; context?: string } | null }) =>
    fetch(`/api/world/agents/${agentId}/quick`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => quickJson<{ session_id: string; run_id: string; message: AgentMessage }>(r)),
  quickList: (opts: { agent?: string; threads?: boolean } = {}) => {
    const q = new URLSearchParams();
    if (opts.agent) q.set("agent", opts.agent);
    if (opts.threads) q.set("threads", "true");
    return fetch(`/api/world/quick?${q.toString()}`, { cache: "no-store" }).then((r) => quickJson<QuickBrief[]>(r));
  },
  quickRead: (id: string) => fetch(`/api/world/quick/${id}`, { cache: "no-store" }).then((r) => quickJson<QuickChat>(r)),
  quickSend: (id: string, body: { text: string; attachments?: string[]; spoken?: boolean; answers?: string; quote?: { text: string; label?: string; source?: string; context?: string } | null }) =>
    fetch(`/api/world/quick/${id}/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => quickJson<{ session_id: string; message: AgentMessage }>(r)),
  quickClose: (id: string) =>
    fetch(`/api/world/quick/${id}/close`, { method: "POST" }).then((r) => {
      if (!r.ok) throw new WorldApiError(r.status, "Could not close that quick chat.");
    }),
  messageReplies: (id: string, messageId: string) =>
    fetch(`/api/world/agents/${id}/messages/${messageId}/replies`, { cache: "no-store" }).then((r) => json<AgentMessage[]>(r)),
  questRoom: (taskId: string, after?: number, since?: string, focus?: string, signal?: AbortSignal) => {
    const q = new URLSearchParams();
    if (after !== undefined) q.set("after", String(after));
    if (since) q.set("since", since);
    if (focus) q.set("focus", focus);
    const qs = q.toString();
    return fetch(`/api/world/tasks/${taskId}/room${qs ? `?${qs}` : ""}`, { cache: "no-store", signal }).then((r) => sendJson<QuestRoomPage>(r));
  },
  editMessage: (id: string, messageId: string, body: string) =>
    fetch(`/api/world/agents/${id}/messages/${messageId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ body }),
    }).then((r) => json<AgentMessage>(r)),
  rewind: async (id: string, messageId: string, resend?: { body: string; attachments: string[]; options?: TurnOptions }) => {
    const res = await fetch(`/api/world/agents/${id}/messages/${messageId}/rewind`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ resend: resend ?? null }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new Error(body?.error ?? "Could not rewind. Try again.");
    }
    return res.json() as Promise<{ deleted: string[]; message: AgentMessage | null }>;
  },
  upload: (file: Blob, name: string) =>
    fetch(`/api/world/uploads?name=${encodeURIComponent(name)}`, {
      method: "POST",
      headers: { "content-type": file.type },
      body: file,
    }).then((r) => json<Attachment>(r)),
  uploadWithProgress: (file: Blob, name: string, onProgress: (fraction: number) => void, signal?: AbortSignal) =>
    new Promise<Attachment>((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open("POST", `/api/world/uploads?name=${encodeURIComponent(name)}`);
      if (file.type) xhr.setRequestHeader("content-type", file.type);
      xhr.upload.onprogress = (e) => {
        if (e.lengthComputable && e.total) onProgress(Math.min(1, e.loaded / e.total));
      };
      xhr.onload = () => {
        let body: (Attachment & { error?: string; message?: string }) | null = null;
        try {
          body = JSON.parse(xhr.responseText) as Attachment & { error?: string; message?: string };
        } catch {}
        if (xhr.status >= 200 && xhr.status < 300 && body) {
          onProgress(1);
          resolve(body);
          return;
        }
        reject(new Error(xhr.status === 413 ? "Too large" : body?.message ?? body?.error ?? "Upload failed"));
      };
      xhr.onerror = () => reject(new Error("Upload failed"));
      xhr.onabort = () => reject(new DOMException("Upload cancelled", "AbortError"));
      signal?.addEventListener("abort", () => xhr.abort(), { once: true });
      xhr.send(file);
    }),
  shellRun: (id: string, signal?: AbortSignal) =>
    fetch(`/api/world/shell/${id}`, { cache: "no-store", signal }).then((r) => json<ShellRun>(r)),
  cancelShell: (id: string) =>
    fetch(`/api/world/shell/${id}/cancel`, { method: "POST" }).then((r) => json<ShellRun>(r)),
  shareShell: async (id: string) => {
    const res = await fetch(`/api/world/shell/${id}/share`, { method: "POST" });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
      throw new WorldApiError(res.status, body?.message ?? res.statusText, body?.error);
    }
    return res.json() as Promise<{ message_id: string }>;
  },
  aside: (id: string, question: string, choice?: { cli?: string; model?: string; effort?: string }, spoken?: boolean) =>
    fetch(`/api/world/agents/${id}/asides`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ question, ...choice, spoken }),
    }).then((r) => json<{ session_id: string }>(r)),
  startDirect: async (id: string, body: { folder_id?: string; folder_name?: string; runner_id?: string; project_id?: string; remote_path?: string; text?: string; cli?: string; model?: string }) => {
    const res = await fetch(`/api/world/agents/${id}/direct`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (!res.ok) {
      const problem = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new WorldApiError(res.status, problem?.error ?? "Could not start the session.");
    }
    return res.json() as Promise<{ session_id: string; run_id: string | null; runner: string }>;
  },
  startOnboarding: () =>
    fetch("/api/world/onboarding", { method: "POST" }).then((r) => json<OnboardingState>(r)),
  ensureWelcome: () =>
    fetch("/api/world/welcome", { method: "POST" }).then((r) => json<{ id: string | null }>(r)),
  answerRuleOffer: async (
    agentId: string,
    messageId: string,
    body: { action: "save" | "dismiss"; body?: string; scope?: string; target?: string; domain?: string | null },
  ) => {
    const res = await fetch(`/api/world/agents/${agentId}/rule-offer/${messageId}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (!res.ok) {
      const problem = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new WorldApiError(res.status, problem?.error ?? "Could not update that rule suggestion.");
    }
    return res.json() as Promise<{ message: AgentMessage; rule?: WorldRule | null }>;
  },
  answerOutcomeOffer: async (agentId: string, messageId: string, action: "accept" | "dismiss") => {
    const res = await fetch(`/api/world/agents/${agentId}/outcome-offer/${messageId}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ action }),
    });
    if (!res.ok) {
      const problem = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new WorldApiError(res.status, problem?.error ?? "Could not update that suggestion.");
    }
    return res.json() as Promise<{ message: AgentMessage; reply?: AgentMessage | null }>;
  },
  setTeachMeDismissed: (dismissed: boolean) =>
    fetch("/api/world/me", {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ teach_me_dismissed: dismissed }),
    }).then((r) => json<Record<string, unknown>>(r)),
  ensureAssistant: () =>
    fetch("/api/world/assistant", { method: "POST", headers: { "content-type": "application/json" }, body: "{}" }).then((r) =>
      json<WorldAgent>(r),
    ),
  update: (id: string, patch: Partial<Pick<WorldAgent, "name" | "persona" | "cli" | "model" | "avatar_emoji" | "look" | "gear" | "tags" | "expertise" | "revoked_powers" | "visibility" | "approval_mode" | "quest_context" | "asking" | "crew_variants" | "reasoning_effort" | "reviewer" | "daily_budget_usd" | "daily_token_budget">> & { handle?: string; paused?: boolean; archived?: boolean; delete_after_days?: number | null }) =>
    fetch(`/api/world/agents/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    }).then(async (r) => {
      if (!r.ok) {
        const body = (await r.json().catch(() => null)) as { error?: string; message?: string } | null;
        throw new WorldApiError(r.status, body?.message ?? "", body?.error);
      }
      return r.json() as Promise<WorldAgent>;
    }),
  agentEfforts: (id: string, opts?: { cli?: string; model?: string }) => {
    const qs = new URLSearchParams();
    if (opts?.cli) qs.set("cli", opts.cli);
    if (opts?.model) qs.set("model", opts.model);
    const tail = qs.toString();
    return fetch(`/api/world/agents/${id}/efforts${tail ? `?${tail}` : ""}`, { cache: "no-store" }).then((r) =>
      json<AgentEfforts>(r),
    );
  },
  remove: (id: string) =>
    fetch(`/api/world/agents/${id}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  usage: (id: string, days?: number) =>
    fetch(`/api/world/agents/${id}/usage${days ? `?days=${days}` : ""}`, { cache: "no-store" }).then((r) => json<AgentUsage>(r)),
  usageLedgers: (days?: number, agentId?: string) => {
    const qs = new URLSearchParams();
    if (days) qs.set("days", String(days));
    if (agentId) qs.set("agent", agentId);
    const tail = qs.toString();
    return fetch(`/api/world/usage/ledgers${tail ? `?${tail}` : ""}`, { cache: "no-store" }).then((r) => json<LedgerSummary>(r));
  },
  usageLedgersAb: (days?: number, agentId?: string, frontierOnly?: boolean) => {
    const qs = new URLSearchParams();
    if (days) qs.set("days", String(days));
    if (agentId) qs.set("agent", agentId);
    if (frontierOnly !== undefined) qs.set("frontier_only", frontierOnly ? "true" : "false");
    const tail = qs.toString();
    return fetch(`/api/world/usage/ledgers/ab${tail ? `?${tail}` : ""}`, { cache: "no-store" }).then((r) => json<ScaffoldComparison>(r));
  },
  subscriptions: (id: string) => fetch(`/api/world/agents/${id}/subscriptions`, { cache: "no-store" }).then((r) => json<string[]>(r)),
  watches: (id: string) => fetch(`/api/world/agents/${id}/watches`, { cache: "no-store" }).then((r) => json<AgentWatch[]>(r)),
  setWatchGate: (id: string, watch: string, body: WakeGateChange) =>
    fetch(`/api/world/agents/${id}/watches/${watch}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<AgentWatch>(r)),
  setFeedGate: (id: string, feedId: string, body: WakeGateChange) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => feedJson<AgentFeed>(r)),
  removeWatch: async (id: string, watch: string) => {
    const res = await fetch(`/api/world/agents/${id}/watches/${watch}`, { method: "DELETE" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
  },
  setSubscriptions: (id: string, eventTypes: string[]) =>
    fetch(`/api/world/agents/${id}/subscriptions`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ event_types: eventTypes }),
    }).then((r) => json<string[]>(r)),
  schedules: (id: string, signal?: AbortSignal) => fetch(`/api/world/agents/${id}/schedules`, { cache: "no-store", signal }).then((r) => json<AgentSchedule[]>(r)),
  schedule: (id: string) =>
    fetch(`/api/world/schedules/${encodeURIComponent(id)}`, { cache: "no-store" }).then((r) => json<{ schedule: AgentSchedule; agent: { id: string; name: string } }>(r)),
  addSchedule: (id: string, input: ScheduleCreateInput) =>
    fetch(`/api/world/agents/${id}/schedules`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(input),
    }).then((r) => json<AgentSchedule>(r)),
  toggleSchedule: (id: string, scheduleId: string, enabled: boolean) =>
    fetch(`/api/world/agents/${id}/schedules/${scheduleId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ enabled }),
    }),
  updateSchedule: async (id: string, scheduleId: string, input: ScheduleUpdateInput) => {
    const r = await fetch(`/api/world/agents/${id}/schedules/${scheduleId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(input),
    });
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
  },
  feeds: (id: string) => fetch(`/api/world/agents/${id}/feeds`, { cache: "no-store" }).then((r) => json<AgentFeed[]>(r)),
  pauseFeed: (id: string, feedId: string, paused: boolean) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ paused }),
    }).then((r) => json<AgentFeed>(r)),
  createWebhookFeed: (id: string, body: NewWebhookFeed) =>
    fetch(`/api/world/agents/${id}/feeds`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => feedJson<FeedSecret>(r)),
  revealFeedSecret: (id: string, feedId: string) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}/secret/reveal`, { method: "POST" }).then((r) => feedJson<FeedSecret>(r)),
  rotateFeedSecret: (id: string, feedId: string) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}/secret`, { method: "POST" }).then((r) => feedJson<FeedSecret>(r)),
  updateFeedChecks: (id: string, feedId: string, body: { auth?: "secret" | "address"; require?: string[]; keep?: string[] }) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => feedJson<AgentFeed>(r)),
  setFeedRanges: (id: string, feedId: string, allowed_ips: string[]) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ allowed_ips }),
    }).then((r) => feedJson<AgentFeed>(r)),
  removeFeed: (id: string, feedId: string) =>
    fetch(`/api/world/agents/${id}/feeds/${feedId}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  deleteSchedule: (id: string, scheduleId: string) => fetch(`/api/world/agents/${id}/schedules/${scheduleId}`, { method: "DELETE" }),
  kit: (id: string) => fetch(`/api/world/agents/${id}/kit`, { cache: "no-store" }).then((r) => json<{ mcp_servers: McpServer[]; skills: Skill[] }>(r)),
  ompConfig: (id: string) => fetch(`/api/world/agents/${id}/omp-config`, { cache: "no-store" }).then(ompJson),
  saveOmpConfig: (id: string, config: string) =>
    fetch(`/api/world/agents/${id}/omp-config`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ config }),
    }).then(ompJson),
  deleteOmpConfig: (id: string) =>
    fetch(`/api/world/agents/${id}/omp-config`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  equipOmpSecrets: (id: string, names: string[]) =>
    fetch(`/api/world/agents/${id}/omp-config/equip`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ names }),
    }).then(ompJson),
  mcpLibrary: () => fetch("/api/world/mcp-servers", { cache: "no-store" }).then((r) => json<McpServer[]>(r)),
  skillLibrary: () => fetch("/api/world/skills", { cache: "no-store" }).then((r) => json<Skill[]>(r)),
  attach: (id: string, kind: "mcp-servers" | "skills", itemId: string, on: boolean) =>
    fetch(`/api/world/agents/${id}/${kind}/${itemId}`, { method: on ? "POST" : "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  installMcp: (agentId: string, name: string, definition: Record<string, unknown>) =>
    fetch("/api/world/mcp-servers", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, definition, agent_id: agentId }),
    }).then((r) => json<McpServer>(r)),
  installSkill: (agentId: string, source: { source_url?: string; body?: string }) =>
    fetch("/api/world/skills", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ...source, agent_id: agentId }),
    }).then((r) => json<Skill>(r)),
  kitCatalog: (params?: { q?: string; category?: CatalogCategory | ""; kind?: CatalogItemKind | "" }) => {
    const search = new URLSearchParams();
    if (params?.q?.trim()) search.set("q", params.q.trim());
    if (params?.category) search.set("category", params.category);
    if (params?.kind) search.set("kind", params.kind);
    const qs = search.size ? `?${search}` : "";
    return fetch(`/api/world/kit/catalog${qs}`, { cache: "no-store" }).then((r) => json<CatalogItemView[]>(r));
  },
  installCatalogItem: (slug: string, body?: { agent_id?: string; global?: boolean }) =>
    fetch(`/api/world/kit/catalog/${encodeURIComponent(slug)}/install`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body ?? {}),
    }).then((r) => json<CatalogInstallResponse>(r)),
  terminalsPerDevice: () =>
    fetch("/api/config", { cache: "no-store" })
      .then((r) => json<{ terminalsPerDevice?: number }>(r))
      .then((c) => c.terminalsPerDevice ?? null),
  backends: () =>
    fetch("/api/config", { cache: "no-store" })
      .then((r) => json<{ backends?: Record<string, BackendModels> }>(r))
      .then((c) => c.backends ?? {}),
  sessions: (agentId?: string, sessionId?: string) => {
    const params = new URLSearchParams();
    if (agentId) params.set("agent_id", agentId);
    if (sessionId) params.set("id", sessionId);
    const query = params.size ? `?${params}` : "";
    return fetch(`/api/world/sessions${query}`, { cache: "no-store" }).then((r) => json<SessionBrief[]>(r));
  },
  sessionRuns: (id: string, before?: string, light = false) =>
    fetch(`/api/world/sessions/${id}/runs?limit=${RUN_PAGE}${before ? `&before=${encodeURIComponent(before)}` : ""}${light ? "&light=true" : ""}`, { cache: "no-store" }).then((r) => json<SessionRun[]>(r)),
  runText: (id: string, signal?: AbortSignal) => fetch(`/api/world/runs/${id}/text`, { cache: "no-store", signal }).then((r) => json<{ prompt: string; output: string | null }>(r)),
  tidyHistory: (id: string) => fetch(`/api/world/agents/${id}/tidy`, { method: "POST" }).then((r) => json<{ removed: number }>(r)),
  resetContext: (id: string) => fetch(`/api/world/agents/${id}/reset-context`, { method: "POST" }).then((r) => json<{ queued: boolean }>(r)),
  runEvents: (id: string, after?: number, complete = false, signal?: AbortSignal) =>
    collectRunEventPages(
      (cursor) => fetch(`/api/world/runs/${id}/events${cursor !== undefined ? `?after=${cursor}` : ""}`, { cache: "no-store", signal }).then((r) => json<RunEvent[]>(r)),
      after,
      complete,
    ),
  runTranscript: async (id: string, opts?: { cursor?: string | null; limit?: number; thinking?: boolean }) => {
    const params = new URLSearchParams();
    if (opts?.cursor) params.set("cursor", opts.cursor);
    params.set("limit", String(opts?.limit ?? 40));
    params.set("thinking", opts?.thinking === false ? "0" : "1");
    const res = await fetch(`/api/world/runs/${id}/transcript?${params.toString()}`, { cache: "no-store" });
    if (!res.ok) throw new WorldApiError(res.status, res.statusText);
    return res.json() as Promise<TranscriptResponse>;
  },
  retryRun,
  stopRun: async (id: string, mode: "step" | "run") => {
    const res = await fetch(`/api/world/runs/${id}/stop`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode }),
    });
    if (!res.ok) throw new Error(res.status === 409 ? "That run already finished." : "Could not stop it. Try again.");
  },
  stopReply: async (agentId: string, target: { run_id?: string; session_id?: string } = {}) => {
    const res = await fetch(`/api/world/agents/${agentId}/stop`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(target),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new Error(body?.error ?? "Could not stop the reply. Try again.");
    }
    return res.json() as Promise<{ stopped: boolean; message?: AgentMessage | null }>;
  },
  withdrawRun: async (id: string) => {
    const res = await fetch(`/api/world/runs/${id}/stop`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ mode: "withdraw" }),
    });
    if (!res.ok) throw new Error(res.status === 409 ? "That run already started or finished." : "Could not withdraw it. Try again.");
  },
  followUp: (id: string, text: string, interrupt = false) =>
    fetch(`/api/world/sessions/${id}/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ text, interrupt }),
    }).then((r) => sendJson<SessionRun>(r)),
  resumeQuest: (id: string, text?: string) =>
    fetch(`/api/world/tasks/${id}/resume`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ text: text?.trim() || null }),
    }).then((r) => sendJson<QuestResumeResult>(r)),
  cancelQuestWait: (id: string) =>
    fetch(`/api/world/tasks/${id}/wait/cancel`, {
      method: "POST",
      headers: { "content-type": "application/json" },
    }).then((r) => sendJson<{ cancelled: boolean }>(r)),
  taskReasoning: (id: string, signal?: AbortSignal) =>
    fetch(`/api/world/tasks/${id}/reasoning`, { cache: "no-store", signal }).then((r) => json<ReasoningLedgerResponse>(r)),
  updateTaskReasoning: (id: string, patch: ReasoningPatch) =>
    fetch(`/api/world/tasks/${id}/reasoning`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    }).then((r) => sendJson<ReasoningLedgerResponse>(r)),
  switchTaskModel: (id: string, body: { cli: string; model: string; note?: string | null }) =>
    fetch(`/api/world/tasks/${id}/switch-model`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ cli: body.cli, model: body.model, note: body.note ?? null }),
    }).then((r) => sendJson<SwitchExecutorResult>(r)),
  review: (id: string, reviewer: { agentId?: string | null; cli?: string | null; model?: string | null }, focus: string | null) =>
    fetch(`/api/world/sessions/${id}/review`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ reviewer_agent_id: reviewer.agentId ?? null, reviewer_cli: reviewer.cli ?? null, reviewer_model: reviewer.model ?? null, focus }),
    }).then((r) => sendJson<SessionRun>(r)),
  notifications: (cleared = false, signal?: AbortSignal) =>
    fetch(`/api/world/notifications${cleared ? "?cleared=true" : ""}`, { cache: "no-store", signal }).then((r) => json<Notifications>(r)),
  clearNotes: (body: { ids?: number[]; all?: boolean }) =>
    fetch("/api/world/notifications/clear", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => {
      if (!r.ok) throw new Error(`clear failed: ${r.status}`);
    }),
  seenConversation: (scope: ConversationScope, id: string, upToSeq?: number | null) =>
    fetch("/api/world/notifications/seen", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(
        upToSeq != null
          ? { scope, id, up_to_seq: upToSeq }
          : { scope, id },
      ),
    }),
  channels: (signal?: AbortSignal) => fetch("/api/world/channels", { cache: "no-store", signal }).then((r) => json<ChannelSummary[]>(r)),
  channel: (id: string, signal?: AbortSignal) => fetch(`/api/world/channels/${id}`, { cache: "no-store", signal }).then((r) => json<ChannelDetail>(r)),
  createChannel: (name: string, topic: string, agents?: string[]) =>
    fetch("/api/world/channels", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, topic, agents }),
    }).then((r) => json<ChannelDetail>(r)),
  openDm: (userId: string) =>
    fetch("/api/world/dms", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ user_id: userId }),
    }).then((r) => json<ChannelDetail>(r)),
  channelMessages: (id: string, after?: number, signal?: AbortSignal) =>
    fetch(`/api/world/channels/${id}/messages${after ? `?after=${after}` : ""}`, { cache: "no-store", signal }).then((r) =>
      json<ChannelMessage[]>(r),
    ),
  channelMessagesBefore: (id: string, before: number, signal?: AbortSignal) =>
    fetch(`/api/world/channels/${id}/messages?before=${before}`, { cache: "no-store", signal }).then((r) => json<ChannelMessage[]>(r)),
  postChannel: (id: string, body: string, attachments: string[] = [], replyTo?: number, spoken?: boolean, quote?: { text: string; label?: string; source?: string; context?: string } | null) =>
    fetch(`/api/world/channels/${id}/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ body, attachments, reply_to: replyTo, spoken, quote: quote ?? undefined }),
    }).then((r) => sendJson<ChannelMessage>(r)),
  channelReplies: (id: string, messageId: number) =>
    fetch(`/api/world/channels/${id}/messages/${messageId}/replies`, { cache: "no-store" }).then((r) => json<ChannelMessage[]>(r)),
  editChannelMessage: (id: string, messageId: number, body: string) =>
    fetch(`/api/world/channels/${id}/messages/${messageId}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ body }),
    }).then((r) => json<ChannelMessage>(r)),
  deleteChannelMessage: async (id: string, messageId: number) => {
    const res = await fetch(`/api/world/channels/${id}/messages/${messageId}`, { method: "DELETE" });
    if (!res.ok) throw new Error(String(res.status));
  },
  addMember: (id: string, kind: "user" | "agent", memberId: string) =>
    fetch(`/api/world/channels/${id}/members`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ kind, id: memberId }),
    }),
  people: (signal?: AbortSignal) => fetch("/api/users", { cache: "no-store", signal }).then((r) => json<Person[]>(r)).then(withAvatars),
  setAvatar: (picture: Blob) =>
    fetch("/api/world/me/avatar", { method: "PUT", headers: { "content-type": picture.type }, body: picture }).then((r) => {
      if (r.status === 413) throw new Error("That picture is too big. Try a smaller one.");
      if (r.status === 415) throw new Error("Use a PNG, JPEG, WebP or GIF picture.");
      return json<{ avatar: string | null }>(r);
    }),
  clearAvatar: () => fetch("/api/world/me/avatar", { method: "DELETE" }).then((r) => {
    if (!r.ok) throw new Error("Could not remove the picture. Try again.");
  }),
  apiTokens: () => fetch("/api/world/tokens", { cache: "no-store" }).then((r) => json<ApiToken[]>(r)),
  createApiToken: async (name: string, scope: "read" | "write", agentIds: string[] | null, expiresInDays: number) => {
    const res = await fetch("/api/world/tokens", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, scope, agent_ids: agentIds, expires_in_days: expiresInDays }),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new Error(body?.error ?? `HTTP ${res.status}`);
    }
    return (await res.json()) as CreatedApiToken;
  },
  revokeApiToken: async (id: string) => {
    const res = await fetch(`/api/world/tokens/${id}`, { method: "DELETE" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
  },
  github: () => fetch("/api/world/github", { cache: "no-store" }).then((r) => json<GithubSettings>(r)),
  connections: () => fetch("/api/world/connections", { cache: "no-store" }).then((r) => json<ConnectionsOverview>(r)),
  startConnection: (
    provider: string,
    body: { return_to?: string; agent_id?: string; use_api_key?: boolean; equip_agent_ids?: string[] } = {},
  ) =>
    fetch(`/api/world/connections/${encodeURIComponent(provider)}/start`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => sendJson<StartConnectionResult>(r)),
  disconnectConnection: (id: string) =>
    fetch(`/api/world/connections/${encodeURIComponent(id)}`, { method: "DELETE" }).then((r) =>
      sendJson<{ ok: boolean; provider: string }>(r),
    ),
  confirmConnection: (id: string) =>
    fetch(`/api/world/connections/${encodeURIComponent(id)}/confirm`, { method: "POST" }).then((r) =>
      sendJson<ConnectionRecord>(r),
    ),
  setConnectionAgentGrant: (id: string, agentId: string, level: string | null) =>
    fetch(`/api/world/connections/${encodeURIComponent(id)}/agents/${encodeURIComponent(agentId)}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ level }),
    }).then((r) => sendJson<ConnectionRecord>(r)),
  createLinearWebhook: (body: { agent_id?: string; name?: string } = {}) =>
    fetch("/api/world/connections/linear/webhook", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => sendJson<LinearWebhookResult>(r)),
  setGithub: (enabled: boolean) =>
    fetch("/api/world/github", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ enabled }) }).then((r) => json<GithubSettings>(r)),
  setMentionWakesMain: async (on: boolean) => {
    const res = await fetch("/api/world/me", { method: "PATCH", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ mention_wakes_main: on }) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
  },
  rules: () => fetch("/api/world/rules", { cache: "no-store" }).then((r) => json<WorldRule[]>(r)),
  addRule: (body: string, scope: string, global: boolean, targets: { github_repos?: string[]; agent_ids?: string[]; team_ids?: string[]; task_kinds?: string[]; domain?: string | null } = {}) =>
    fetch("/api/world/rules", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ body, scope, global, ...targets }),
    }).then((r) => sendJson<WorldRule>(r)),
  updateRule: (id: string, patch: RulePatch) =>
    fetch(`/api/world/rules/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    }).then((r) => sendJson<WorldRule>(r)),
  deleteRule: (id: string) => fetch(`/api/world/rules/${id}`, { method: "DELETE" }),
  agentWaits: (agentId: string, opts: { kind?: DurableWaitKind; task_id?: string; include_terminal?: boolean } = {}) => {
    const qs = new URLSearchParams();
    if (opts.kind) qs.set("kind", opts.kind);
    if (opts.task_id) qs.set("task_id", opts.task_id);
    if (opts.include_terminal) qs.set("include_terminal", "true");
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return fetch(`/api/world/agents/${agentId}/waits${suffix}`, { cache: "no-store" }).then((r) => json<DurableWaitView[]>(r));
  },
  cancelAgentWait: (agentId: string, kind: DurableWaitKind, waitId: string) =>
    fetch(`/api/world/agents/${agentId}/waits/${kind}/${waitId}`, { method: "DELETE" }).then((r) => json<{ cancelled: boolean }>(r)),
  environment: () => fetch("/api/world/environment", { cache: "no-store" }).then((r) => json<EnvironmentResponse>(r)),
  importEnvironment: (items: { name: string; value: string }[]) =>
    fetch("/api/world/environment/import", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ items }),
    }).then((r) => json<{ saved: string[]; rejected: string[] }>(r)),
  saveEnvironment: (name: string, value: string) =>
    fetch(`/api/world/environment/${encodeURIComponent(name)}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ value }),
    }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  saveEnvironmentVariant: (name: string, environment: string, value: string) =>
    fetch(`/api/world/environment/${encodeURIComponent(name)}/variants/${encodeURIComponent(environment)}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ value }),
    }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  deleteEnvironmentVariant: (name: string, environment: string) =>
    fetch(`/api/world/environment/${encodeURIComponent(name)}/variants/${encodeURIComponent(environment)}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  chooseKeyEnvironment: (body: { agent_id: string; name?: string; environment: string; hours?: number }) =>
    fetch("/api/world/environment/choices", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<{ keys: string[] }>(r)),
  commandRules: () => fetch("/api/world/command-rules", { cache: "no-store" }).then((r) => json<{ rules: CommandRule[] }>(r)),
  addCommandRule: async (body: { agent_id?: string | null; kind: "allow" | "deny"; rule: string }) => {
    const r = await fetch("/api/world/command-rules", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (!r.ok) {
      const detail = await r.json().catch(() => null);
      throw new Error(detail?.error ?? "Could not add that rule.");
    }
    return (await r.json()) as CommandRule;
  },
  hostPermissions: () => fetch("/api/world/host-permissions", { cache: "no-store" }).then((r) => json<{ permissions: HostPermission[] }>(r)),
  addHostPermission: async (body: { command?: string; folder?: string; agent_ids?: string[]; team_ids?: string[]; github_repos?: string[] }) => {
    const r = await fetch("/api/world/host-permissions", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
    if (!r.ok) {
      const detail = await r.json().catch(() => null);
      throw new Error(detail?.error ?? "Could not add that permission.");
    }
    return (await r.json()) as HostPermission;
  },
  deleteHostPermission: (id: string) =>
    fetch(`/api/world/host-permissions/${id}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  deleteCommandRule: (id: string) =>
    fetch(`/api/world/command-rules/${id}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  checkProviderKey: (id: string, body: { value?: string; live?: boolean }) =>
    fetch(`/api/world/environment/providers/${encodeURIComponent(id)}/check`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => json<ProviderCheck>(r)),
  setEnvironmentAgents: (name: string, agentIds: string[]) =>
    fetch(`/api/world/environment/${encodeURIComponent(name)}/agents`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ agent_ids: agentIds }),
    }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  dismissWantedKey: (agentId: string, name: string) =>
    fetch(`/api/world/environment/wanted/${agentId}/${encodeURIComponent(name)}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  fork: (id: string, name?: string) =>
    fetch(`/api/world/agents/${id}/fork`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name }),
    }).then((r) => json<WorldAgent>(r)),
  sharedKeys: () => fetch("/api/world/shared-keys", { cache: "no-store" }).then((r) => json<SharedKeysResponse>(r)),
  saveSharedKey: (name: string, body: { value?: string; note?: string }) =>
    fetch(`/api/world/shared-keys/${encodeURIComponent(name)}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  setSharedKeyAgents: (name: string, agentIds: string[]) =>
    fetch(`/api/world/shared-keys/${encodeURIComponent(name)}/agents`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ agent_ids: agentIds }),
    }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  deleteSharedKey: (name: string) =>
    fetch(`/api/world/shared-keys/${encodeURIComponent(name)}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  deleteEnvironment: (name: string) =>
    fetch(`/api/world/environment/${encodeURIComponent(name)}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  items: (signal?: AbortSignal) => fetch("/api/world/items", { cache: "no-store", signal }).then((r) => json<WorldItem[]>(r)),
  item: (id: string) => fetch(`/api/world/items/${id}`, { cache: "no-store" }).then((r) => json<WorldItem>(r)),
  createList: (title: string, items: string[]) =>
    fetch("/api/world/items", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ title, items }),
    }).then((r) => json<WorldItem>(r)),
  updateItem: (id: string, patch: { name?: string; data?: Record<string, unknown>; status?: string; group?: boolean }) =>
    fetch(`/api/world/items/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    })
      .then((r) => json<WorldItem>(r))
      .then((item) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:items-stale"));
        return item;
      }),
  todos: () => fetch("/api/world/todos", { cache: "no-store" }).then((r) => json<Todo[]>(r)),
  away: (since: string) => fetch(`/api/world/away?since=${encodeURIComponent(since)}`, { cache: "no-store" }).then((r) => json<AwaySummary>(r)),
  todo: (id: string) => fetch(`/api/world/todos/${id}`, { cache: "no-store" }).then((r) => json<Todo>(r)),
  addTodo: (body: { text: string; priority?: number; due_at?: string; nudge_at?: string; repeat_nudge?: boolean }) =>
    fetch("/api/world/todos", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) })
      .then((r) => json<Todo>(r))
      .then((todo) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:todos-stale"));
        return todo;
      }),
  updateTodo: (id: string, patch: TodoPatch) =>
    fetch(`/api/world/todos/${id}`, { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify(patch) })
      .then((r) => json<Todo>(r))
      .then((todo) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:todos-stale"));
        return todo;
      }),
  decideTodo: (id: string, index: number, proposal?: TodoProposal) =>
    fetch(`/api/world/todos/${id}/decide`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ index, proposal }) })
      .then((r) => json<Todo>(r))
      .then((todo) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:todos-stale"));
        return todo;
      }),
  decideTodos: (id: string, picks: { index: number; proposal?: TodoProposal }[]) =>
    fetch(`/api/world/todos/${id}/decide`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ picks }) })
      .then((r) => json<Todo>(r))
      .then((todo) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:todos-stale"));
        return todo;
      }),
  clearTodoProposals: (id: string) =>
    fetch(`/api/world/todos/${id}/proposals`, { method: "DELETE" })
      .then((r) => json<Todo>(r))
      .then((todo) => {
        if (typeof window !== "undefined") window.dispatchEvent(new Event("world:todos-stale"));
        return todo;
      }),
  reorderTodos: (ids: string[]) =>
    fetch("/api/world/todos/order", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ids }) }).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
    }),
  tasks: (signal?: AbortSignal) => fetch("/api/world/quests", { cache: "no-store", signal }).then((r) => json<TaskBrief[]>(r)),
  updateQuest: (id: string, patch: QuestPatch) =>
    fetch(`/api/tasks/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    }).then((r) => json<{ ok: boolean; status?: string }>(r)),
  assign: (agentId: string, title: string, description: string, repo: string | null, milestones: MilestoneDraft[] = [], waitForMerge = false, timeLimitMinutes: number | null = null, options: QuestOptions = {}) =>
    fetch("/api/tasks", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        title,
        description,
        repo: repo || null,
        kind: repo ? "code" : "doc",
        assigned_agent_id: agentId,
        milestones,
        wait_for_merge: waitForMerge,
        time_limit_minutes: timeLimitMinutes,
        ...options,
      }),
    }).then((r) => json<TaskBrief>(r)),
  createTask: (body: {
    title: string;
    description?: string | null;
    repo?: string | null;
    assigned_agent_id?: string | null;
    assignee_user_id?: string | null;
    handoff_note?: string | null;
    persistent?: boolean;
    deadline_minutes?: number;
    verify_command?: string | null;
  }) => {
    const persistent = Boolean(body.assigned_agent_id && body.persistent);
    const verifyCommand = body.assigned_agent_id ? body.verify_command?.trim() || undefined : undefined;
    return fetch("/api/tasks", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        title: body.title,
        description: body.description || undefined,
        repo: body.repo || null,
        kind: body.repo ? "code" : "doc",
        assigned_agent_id: body.assigned_agent_id ?? null,
        assignee_user_id: body.assigned_agent_id ? null : (body.assignee_user_id ?? null),
        handoff_note: body.handoff_note?.trim() || undefined,
        ...(verifyCommand ? { verify_command: verifyCommand } : {}),
        ...(persistent
          ? {
              persistent: true,
              deadline_minutes: body.deadline_minutes ?? 360,
            }
          : {}),
      }),
    }).then((r) => json<TaskBrief>(r));
  },
  addMilestones: (taskId: string, items: MilestoneDraft[]) =>
    fetch(`/api/world/tasks/${taskId}/milestones`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ items }),
    }).then((r) => json<Milestone[]>(r)),
  updateMilestone: (id: string, patch: { title?: string; status?: "pending" | "done" | "skipped" }) =>
    fetch(`/api/world/milestones/${id}`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(patch),
    }).then((r) => json<Milestone>(r)),
  deleteMilestone: (id: string) =>
    fetch(`/api/world/milestones/${id}`, { method: "DELETE" }).then((r) => {
      if (!r.ok) throw new Error(`${r.status}`);
    }),
  checkMilestones: (taskId: string) =>
    fetch(`/api/world/tasks/${taskId}/milestones/check`, { method: "POST" }).then((r) => json<{ queued: boolean }>(r)),
};

const ROOFS = ["#b8513a", "#3f6fb0", "#6c4f9e", "#2f7a5a", "#a05a2c", "#9d3f5c"];
const WALLS = ["#f3e6c8", "#e8d4b0", "#f6efe0", "#e9dcc6"];
const AWNINGS: [string, string][] = [
  ["#e85d75", "#fbf3e0"],
  ["#16a39a", "#fbf3e0"],
  ["#e8b64a", "#fbf3e0"],
  ["#6c5ce7", "#fbf3e0"],
  ["#2f80ed", "#fbf3e0"],
];

export function questFor(agent: Pick<WorldAgent, "gear" | "slug">): Accessory[] {
  const found = gearAccessories(text(agent.gear));
  if (found.length) return found;
  const presets: Accessory[][] = [["horns", "sword"], ["wizard", "lantern"], ["hardhat", "lantern"], ["horns", "lantern"]];
  return pick(presets, hash(agent.slug), 2);
}

function shopFor(agent: Pick<WorldAgent, "slug">): LokaShopStyle {
  const seed = hash(agent.slug);
  return { roof: pick(ROOFS, seed, 1), wall: pick(WALLS, seed, 4), awning: pick(AWNINGS, seed, 6) };
}

export function residentFor(agent: WorldAgent, isMain = false): Resident {
  const tagline = (agent.persona ?? "").split(/(?<=[.!?])\s/)[0] ?? "";
  return {
    id: agent.id,
    name: agent.name,
    business: isMain ? "Town Hall" : `${agent.name}'s`,
    tagline,
    look: lookFor(agent),
    quest: questFor(agent),
    shop: shopFor(agent),
    trade: tradeFor(agent),
  };
}

const CAUSE_LABELS: Record<string, string> = {
  never_started: "Never got going",
  cli_error: "The CLI hit an error",
  no_report: "Ended without a report",
  no_verdict: "Ended without a verdict",
  timed_out: "Ran out of time",
  stopped: "Stopped",
};

export function causeLabel(cause: string | null | undefined): string {
  return (cause && CAUSE_LABELS[cause]) || "Something went wrong";
}

export function deviceLabel(name: string | null | undefined): string {
  if (!name) return "Cloud";
  return name.replace(/\.(local|lan|home|localdomain)$/i, "");
}
