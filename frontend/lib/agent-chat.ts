import type { AgentMessage, CardState, CardStep, CardStepStatus, MessageMeta, TaskBrief, WorldEvent } from "./world";
import { questAwaitsPlan } from "./quest-status.ts";

const MESSAGE_CACHE_AGENTS = 8;
const MESSAGE_CACHE_BYTES = 6 * 1024 * 1024;
const MESSAGE_CACHE_MESSAGES = 150;

export interface AgentMessageCacheOptions {
  maxAgents?: number;
  maxBytes?: number;
  maxMessages?: number;
}

export interface AgentMessageCache {
  get: (agentId: string) => AgentMessage[] | undefined;
  set: (agentId: string, messages: AgentMessage[]) => void;
}

export interface RetainedCache<T> {
  delete: (key: string) => void;
  get: (key: string) => T | undefined;
  set: (key: string, value: T) => void;
}

function retainedBytes(value: unknown, seen: WeakSet<object>): number {
  if (typeof value === "string") return value.length * 2;
  if (typeof value === "number") return 8;
  if (typeof value === "boolean") return 4;
  if (value === null || value === undefined) return 4;
  if (typeof value !== "object") return 0;
  if (seen.has(value)) return 0;
  seen.add(value);
  if (Array.isArray(value)) return 24 + value.reduce((bytes, item) => bytes + 8 + retainedBytes(item, seen), 0);
  return Object.entries(value).reduce(
    (bytes, [key, item]) => bytes + 16 + key.length * 2 + retainedBytes(item, seen),
    32,
  );
}

export function createRetainedCache<T>(maxEntries: number, maxBytes: number): RetainedCache<T> {
  const entries = new Map<string, { bytes: number; value: T }>();
  let retained = 0;
  const drop = (key: string) => {
    const entry = entries.get(key);
    if (!entry) return;
    retained -= entry.bytes;
    entries.delete(key);
  };
  return {
    delete: drop,
    get: (key) => {
      const entry = entries.get(key);
      if (!entry) return undefined;
      entries.delete(key);
      entries.set(key, entry);
      return entry.value;
    },
    set: (key, value) => {
      drop(key);
      const bytes = retainedBytes(value, new WeakSet());
      if (bytes > maxBytes) return;
      entries.set(key, { bytes, value });
      retained += bytes;
      while (entries.size > maxEntries || retained > maxBytes) drop(entries.keys().next().value as string);
    },
  };
}

export function createAgentMessageCache(options: AgentMessageCacheOptions = {}): AgentMessageCache {
  const maxAgents = options.maxAgents ?? MESSAGE_CACHE_AGENTS;
  const maxBytes = options.maxBytes ?? MESSAGE_CACHE_BYTES;
  const maxMessages = options.maxMessages ?? MESSAGE_CACHE_MESSAGES;
  const cache = createRetainedCache<AgentMessage[]>(maxAgents, maxBytes);
  return {
    get: cache.get,
    set: (agentId, messages) => cache.set(agentId, messages.slice(-maxMessages)),
  };
}

export interface AgentProgressStep {
  id: number;
  text: string;
  startedAt: number;
  finishedAt: number | null;
}

export interface AgentProgressStore {
  clear: (agentId: string) => void;
  get: (agentId: string) => string | null;
  getSteps: (agentId: string) => readonly AgentProgressStep[];
  set: (agentId: string, text: string, now?: number) => void;
  subscribe: (agentId: string, listener: () => void) => () => void;
}

const MAX_PROGRESS_STEPS = 24;
const EMPTY_PROGRESS_STEPS: readonly AgentProgressStep[] = [];

export function createAgentProgressStore(): AgentProgressStore {
  const values = new Map<string, string>();
  const trails = new Map<string, AgentProgressStep[]>();
  const listeners = new Map<string, Set<() => void>>();
  let nextStepId = 1;
  const notify = (agentId: string) => listeners.get(agentId)?.forEach((listener) => listener());
  return {
    clear: (agentId) => {
      const hadValue = values.delete(agentId);
      const hadTrail = trails.delete(agentId);
      if (!hadValue && !hadTrail) return;
      notify(agentId);
    },
    get: (agentId) => values.get(agentId) ?? null,
    getSteps: (agentId) => trails.get(agentId) ?? EMPTY_PROGRESS_STEPS,
    set: (agentId, text, now = Date.now()) => {
      const clean = text.trim();
      if (!clean) return;
      if (values.get(agentId) === clean) return;
      values.set(agentId, clean);
      const prev = trails.get(agentId) ?? [];
      const updated = prev.map((step, idx) =>
        idx === prev.length - 1 && step.finishedAt === null ? { ...step, finishedAt: now } : step,
      );
      updated.push({ id: nextStepId++, text: clean, startedAt: now, finishedAt: null });
      trails.set(agentId, updated.length > MAX_PROGRESS_STEPS ? updated.slice(-MAX_PROGRESS_STEPS) : updated);
      notify(agentId);
    },
    subscribe: (agentId, listener) => {
      const group = listeners.get(agentId) ?? new Set<() => void>();
      group.add(listener);
      listeners.set(agentId, group);
      return () => {
        group.delete(listener);
        if (!group.size) listeners.delete(agentId);
      };
    },
  };
}

export function latestMessageCreatedAt(messages: AgentMessage[]): string | undefined {
  let latest: string | undefined;
  for (const message of messages) if (!latest || message.created_at > latest) latest = message.created_at;
  return latest;
}

function normalizedTaskId(taskId: unknown): string | null {
  if (typeof taskId !== "string") return null;
  const trimmed = taskId.trim().toLowerCase();
  return trimmed ? trimmed : null;
}

export function canonicalQuestRowIds(messages: readonly AgentMessage[]): Map<string, string> {
  const best = new Map<string, { id: string; stamp: string; index: number }>();
  for (let i = 0; i < messages.length; i += 1) {
    const message = messages[i];
    if (message.meta?.kind !== "quest") continue;
    const taskId = normalizedTaskId(message.meta.task_id);
    if (!taskId) continue;
    const stamp = message.edited_at && message.edited_at > message.created_at ? message.edited_at : message.created_at;
    const prev = best.get(taskId);
    if (!prev || stamp > prev.stamp || (stamp === prev.stamp && i > prev.index)) {
      best.set(taskId, { id: message.id, stamp, index: i });
    }
  }
  const result = new Map<string, string>();
  for (const [taskId, entry] of best) result.set(taskId, entry.id);
  return result;
}

export function dedupeLegacyQuestMessages(messages: readonly AgentMessage[], keepMessageId?: string | null): AgentMessage[] {
  const canonical = canonicalQuestRowIds(messages);
  if (canonical.size === 0) return messages as AgentMessage[];
  let changed = false;
  const out: AgentMessage[] = [];
  for (const message of messages) {
    if (message.meta?.kind === "quest") {
      const taskId = normalizedTaskId(message.meta.task_id);
      if (taskId && canonical.get(taskId) !== message.id && (!keepMessageId || message.id !== keepMessageId)) {
        changed = true;
        continue;
      }
    }
    out.push(message);
  }
  return changed ? out : (messages as AgentMessage[]);
}

export function renderedQuestIdsInWindow(messages: readonly AgentMessage[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const message of messages) {
    if (message.meta?.kind !== "quest") continue;
    const raw = typeof message.meta.task_id === "string" ? message.meta.task_id.trim() : "";
    if (!raw) continue;
    const key = raw.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(raw);
  }
  return out;
}

export function applyMessageEditedEvent(messages: AgentMessage[], ev: WorldEvent): AgentMessage[] | null {
  if (ev.type !== "message.edited") return null;
  const messageId = typeof ev.payload.message_id === "string" ? ev.payload.message_id : null;
  if (!messageId) return null;
  const hasBody = typeof ev.payload.body === "string";
  const hasMeta = ev.payload.meta != null && typeof ev.payload.meta === "object" && !Array.isArray(ev.payload.meta);
  const hasEditedAt = typeof ev.payload.edited_at === "string";
  if (!hasBody && !hasMeta && !hasEditedAt) return null;
  const idx = messages.findIndex((m) => m.id === messageId);
  if (idx === -1) return null;
  const cur = messages[idx];
  const nextBody = hasBody ? (ev.payload.body as string) : cur.body;
  const nextMeta = hasMeta ? (ev.payload.meta as MessageMeta) : cur.meta;
  const nextEditedAt = hasEditedAt ? (ev.payload.edited_at as string) : (cur.edited_at ?? ev.created_at);
  const updated: AgentMessage = {
    ...cur,
    body: nextBody,
    meta: nextMeta,
    edited_at: nextEditedAt,
  };
  const next = messages.slice();
  next[idx] = updated;
  return next;
}

export function shouldCollapseQuestCard(
  meta: MessageMeta,
  liveQuest: TaskBrief | undefined,
  hasLiveJob: boolean,
  collapsible: boolean,
): boolean {
  if (!collapsible || hasLiveJob) return false;
  if (meta.error || meta.cause || meta.watching) return false;
  if (liveQuest) {
    return liveQuest.status === "done" || liveQuest.status === "cancelled";
  }
  return meta.status === "done" || meta.status === "cancelled" || meta.merged === true;
}

export function questCardPrNumber(prUrl: string | null | undefined): string | null {
  if (!prUrl) return null;
  const match = prUrl.match(/\/pull\/(\d+)(?:[/?#]|$)/i);
  return match ? `#${match[1]}` : null;
}

export function questReceiptLabel(meta: MessageMeta, liveQuest: TaskBrief | undefined): string {
  if (liveQuest?.status === "cancelled" || meta.status === "cancelled") return "Cancelled";
  const prNum = questCardPrNumber(liveQuest?.pr_url ?? meta.pr_url);
  if (meta.merged && prNum) return `PR ${prNum} merged`;
  if (meta.merged) return "Merged";
  if (prNum) return `PR ${prNum} done`;
  return "Done";
}

export function mergeMessageDelta(current: AgentMessage[], fresh: AgentMessage[]): AgentMessage[] {
  if (!fresh.length) return current;
  const known = new Map(current.map((message) => [message.id, message]));
  const merged = new Map(known);
  for (const message of fresh) {
    const old = known.get(message.id);
    merged.set(message.id, old && JSON.stringify(old) === JSON.stringify(message) ? old : message);
  }
  const next = [...merged.values()].sort((a, b) => a.created_at.localeCompare(b.created_at) || a.id.localeCompare(b.id));
  return next.length === current.length && next.every((message, index) => message === current[index]) ? current : next;
}

const CANONICAL_DECLINE_LABELS: Record<string, true> = {
  no: true,
  deny: true,
  decline: true,
  cancel: true,
  skip: true,
  "skip all": true,
  dismiss: true,
  "not now": true,
};

function isDraftsAllSkipped(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed.toLowerCase().startsWith("my decisions on your drafts:")) return false;
  const bullets = trimmed
    .split("\n")
    .slice(1)
    .map((line) => line.trim())
    .filter((line) => line.startsWith("- "));
  return bullets.length > 0 && bullets.every((line) => line.toLowerCase().includes("skip it, do not send"));
}

function implicitDeclineSlot(meta?: MessageMeta | null): string | null {
  if (!meta) return null;
  if (meta.host_access) return "Deny";
  if (meta.apps) return "Not now";
  if (meta.browser_help) return "I can't right now";
  if (meta.t3_runtime_request) {
    return meta.t3_runtime_request.kind === "user_input" ? null : "Deny";
  }
  if (meta.plan) return "Redirect";
  if (meta.quest_cap) return "Wrap up as is";
  if (meta.drafts?.length) return "Skip all";
  if (meta.rule_offer || meta.outcome_offer) return "Not now";
  return null;
}

export function isDeclineAction(
  text: string | null | undefined,
  state?: CardState | null,
  meta?: MessageMeta | null,
): boolean {
  if (!text) return false;
  const trimmed = text.trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  if (meta?.drafts?.length) {
    if (isDraftsAllSkipped(trimmed) || lower === "skip all" || lower === "not now") return true;
  }
  const explicit = state?.decline_choice?.trim() || meta?.card_state?.decline_choice?.trim() || null;
  if (explicit) return lower === explicit.toLowerCase();
  const implicit = implicitDeclineSlot(meta);
  if (implicit && lower === implicit.toLowerCase()) return true;
  return Object.hasOwn(CANONICAL_DECLINE_LABELS, lower);
}

export function isCardSettled(state: CardState | null | undefined): boolean {
  return state?.status === "settled" || state?.status === "dismissed";
}

export function isLiveActionMessage(message: Pick<AgentMessage, "meta"> & Partial<Pick<AgentMessage, "author_kind">>): boolean {
  if (message.author_kind && message.author_kind !== "agent") return false;
  const meta = message.meta;
  if (!meta) return false;
  if (meta.kind === "rule_offer" && meta.rule_offer) return true;
  if (meta.kind === "outcome_offer" && meta.outcome_offer) return true;
  if (meta.kind !== "ask") return false;
  return Boolean(
    meta.card_state ||
      meta.drafts?.length ||
      meta.host_access ||
      meta.apps ||
      meta.browser_help ||
      meta.t3_runtime_request ||
      meta.quest_cap ||
      meta.plan ||
      meta.clarify_request ||
      meta.clarification ||
      meta.choices?.length,
  );
}

export function unifiedProseBody(message: AgentMessage): string {
  const meta = message.meta;
  if (meta?.reply_context?.trim()) return meta.reply_context.trim();
  if (meta?.drafts?.length) return message.body.split("\n\n**Draft 1**")[0].trim();
  return "";
}

function firstCleanLine(text: string, max = 96): string {
  for (const raw of text.split("\n")) {
    const line = raw
      .replace(/^[ \t]{0,3}(?:>|#{1,6}|[-*+]|\d+[.)])[ \t]+/, "")
      .replace(/[*_`~]+/g, "")
      .trim();
    if (!line) continue;
    return line.length > max ? `${line.slice(0, max - 3).trimEnd()}...` : line;
  }
  return "";
}

export function actionCardTitle(message: Pick<AgentMessage, "meta" | "body">): string {
  const meta = message.meta;
  if (meta?.kind === "rule_offer" && meta.rule_offer) return "Save as rule";
  if (meta?.kind === "outcome_offer" && meta.outcome_offer) return meta.outcome_offer.title;
  if (meta?.draft_title?.trim()) return meta.draft_title.trim();
  if (meta?.ask_prompt?.trim()) return meta.ask_prompt.trim();
  if (meta?.drafts?.length) {
    const isReview = meta.drafts.some((d) => d.path);
    return isReview
      ? meta.drafts.length === 1 ? "Post review comment" : `Post ${meta.drafts.length} review comments`
      : meta.drafts.length === 1 ? "Send draft" : `Send ${meta.drafts.length} drafts`;
  }
  if (meta?.host_access) return "Allow host command";
  if (meta?.apps) return "Allow Mac app control";
  if (meta?.browser_help) return `Help in browser on ${meta.browser_help.site}`;
  if (meta?.plan) return "Approve task plan";
  if (meta?.quest_cap) return "Task cap reached";
  if (meta?.t3_runtime_request) {
    return meta.t3_runtime_request.kind === "user_input" ? "Remote device question" : "Approve remote device action";
  }
  return firstCleanLine(message.body) || "Decision needed";
}

function fallbackStepsForMeta(meta: MessageMeta): CardStep[] {
  if (meta.drafts?.length) {
    return meta.drafts.map((d, idx) => {
      const to = d.to?.trim() || "";
      const service = d.path
        ? "github"
        : to.includes("@")
          ? "email"
          : to.startsWith("#") || to.startsWith("@")
            ? "slack"
            : "message";
      const label = d.path
        ? `Comment on ${d.path}`
        : to
          ? `Send to ${to}`
          : `Draft ${idx + 1}`;
      return {
        id: `draft-${idx + 1}`,
        label,
        service,
        detail: d.subject?.trim() || null,
        status: "pending",
        error: null,
      };
    });
  }
  if (meta.host_access) {
    return [
      {
        id: "host-access",
        label: "Allow command",
        service: "terminal",
        detail: meta.host_access.command,
        status: "pending",
        error: null,
      },
    ];
  }
  if (meta.apps) {
    return [{ id: "app-control", label: "Allow Mac app control", service: "mac", status: "pending", error: null }];
  }
  if (meta.browser_help) {
    return [{ id: "browser-help", label: `Open ${meta.browser_help.site}`, service: "browser", status: "pending", error: null }];
  }
  return [];
}

export function deriveCardState(
  message: Pick<AgentMessage, "meta"> & Partial<Pick<AgentMessage, "body" | "created_at" | "edited_at" | "input_resolved_at">>,
  answered: boolean,
  answerText?: string | null,
): CardState | null {
  const meta = message.meta;
  if (!meta) return null;
  if (meta.kind === "rule_offer" && meta.rule_offer) {
    const existing = meta.card_state;
    const ans = meta.rule_offer_answered;
    const risk = existing?.risk ?? (meta.rule_offer.target === "org" || meta.rule_offer.target === "all" ? "high" : "low");
    if (ans) {
      return {
        status: ans.status === "dismissed" ? "dismissed" : "settled",
        steps: (existing?.steps ?? []).map((s) => ({ ...s, status: ans.status === "dismissed" ? s.status : "done", error: null })),
        approved_at: existing?.approved_at ?? message.edited_at ?? message.created_at,
        approved_choice: existing?.approved_choice ?? (ans.status === "dismissed" ? "Dismissed" : "Saved as rule"),
        policy_note: existing?.policy_note ?? null,
        risk,
      };
    }
    return existing ?? { status: "waiting", steps: [], risk };
  }
  if (meta.kind === "outcome_offer" && meta.outcome_offer) {
    const existing = meta.card_state;
    const ans = meta.outcome_offer_answered;
    if (ans) {
      return {
        status: ans.status === "dismissed" ? "dismissed" : "settled",
        steps: (existing?.steps ?? []).map((s) => ({ ...s, status: ans.status === "dismissed" ? s.status : "done", error: null })),
        approved_at: existing?.approved_at ?? message.edited_at ?? message.created_at,
        approved_choice: existing?.approved_choice ?? (ans.status === "dismissed" ? "Not now" : meta.outcome_offer.accept_label),
        policy_note: existing?.policy_note ?? null,
        risk: existing?.risk ?? "low",
      };
    }
    return existing ?? { status: "waiting", steps: [], risk: "low" };
  }

  const base: CardState | null = meta.card_state
    ? { ...meta.card_state, steps: meta.card_state.steps ? meta.card_state.steps.map((s) => ({ ...s })) : [] }
    : isLiveActionMessage(message as AgentMessage)
      ? {
          status: "waiting",
          steps: fallbackStepsForMeta(meta),
          risk:
            meta.drafts?.length || meta.host_access || meta.apps || meta.quest_cap || (meta.t3_runtime_request && meta.t3_runtime_request.kind !== "user_input")
              ? "high"
              : "low",
        }
      : null;

  if (!base) return null;
  if (base.status === "failed" && !answered) return base;
  if (base.status === "settled" || base.status === "dismissed") return base;
  if (answered) {
    const choice = answerText ?? base.approved_choice ?? null;
    const dismissed = isDeclineAction(choice, base, meta);
    return {
      ...base,
      status: dismissed ? "dismissed" : "settled",
      approved_choice: choice,
      approved_at: base.approved_at ?? message.input_resolved_at ?? message.edited_at ?? message.created_at,
      steps: (base.steps ?? []).map((s) => ({ ...s, status: dismissed ? s.status : "done", error: null })),
    };
  }
  return base;
}

export function isHighRiskChoice(choice: string, state: CardState, meta?: MessageMeta | null): boolean {
  if (isDeclineAction(choice, state, meta)) return false;
  const lower = choice.trim().toLowerCase();
  if (meta?.host_access) {
    if (lower === "allow once") return false;
    return lower.startsWith("always allow") || lower.startsWith("allow similar") || lower.includes("everywhere") || lower.includes("repo");
  }
  if (meta?.drafts?.length) return true;
  if (meta?.apps || meta?.quest_cap) return true;
  if (meta?.t3_runtime_request && meta.t3_runtime_request.kind !== "user_input") return true;
  return state.risk === "high";
}

export function cardReceiptSummary(
  message: Pick<AgentMessage, "meta" | "body">,
  state: CardState,
): string {
  const meta = message.meta;
  const choice = state.approved_choice?.trim();
  const dismissed = state.status === "dismissed";
  if (meta?.kind === "rule_offer" && meta.rule_offer) {
    return dismissed ? "Rule suggestion dismissed" : "Saved as rule";
  }
  if (meta?.kind === "outcome_offer" && meta.outcome_offer) {
    return dismissed ? `${meta.outcome_offer.title} - dismissed` : meta.outcome_offer.title;
  }
  if (meta?.drafts?.length) {
    const review = meta.drafts.some((d) => d.path);
    if (dismissed) return review ? "Skipped review comments" : "Skipped drafts";
    return choice || (review ? "Posted review comments" : "Sent drafts");
  }
  if (meta?.host_access) {
    const cmd = meta.host_access.command.split(/\s+/).slice(0, 3).join(" ");
    return dismissed ? `Declined ${cmd}` : `Allowed ${cmd}`;
  }
  if (meta?.apps) return dismissed ? "Mac app control declined" : "Allowed Mac app control";
  if (meta?.browser_help) return dismissed ? `Skipped ${meta.browser_help.site}` : `Finished on ${meta.browser_help.site}`;
  if (meta?.plan) return dismissed ? "Redirected plan" : "Approved task plan";
  if (meta?.quest_cap) return dismissed ? "Wrapped up task" : "Raised task cap";
  if (meta?.t3_runtime_request) {
    return dismissed ? "Declined remote device action" : choice ? `Remote device: ${choice}` : "Approved remote device action";
  }
  const title = actionCardTitle(message);
  if (choice) return `${title} - ${choice}`;
  return dismissed ? `${title} - dismissed` : title;
}

export interface QuestStageStep {
  id: "plan" | "build" | "review" | "publish" | "pr";
  label: string;
  detail?: string | null;
  status: CardStepStatus;
  error?: string | null;
}

export function buildQuestStageRail(
  meta: MessageMeta,
  liveQuest: TaskBrief | undefined,
  hasLiveJob = false,
): QuestStageStep[] {
  const status = (liveQuest?.status ?? meta.status ?? "in_progress").toLowerCase();
  const prUrl = liveQuest?.pr_url ?? meta.pr_url ?? null;
  const prNum = questCardPrNumber(prUrl);
  const errorText = (meta.error ?? meta.reason ?? null)?.trim() || null;
  const isFailed = status === "failed" || Boolean(errorText);
  const isCancelled = status === "cancelled";
  const isDone = status === "done" || meta.merged === true;
  const isReview = status === "review" || meta.status === "review" || Boolean(meta.verdict);
  const milestones = (liveQuest?.milestones ?? []).filter((m) => m.status !== "skipped");
  const doneMilestones = milestones.filter((m) => m.status === "done").length;
  const milestoneDetail = milestones.length > 0 ? `${doneMilestones}/${milestones.length}` : null;
  const awaitsPlan = Boolean(liveQuest && questAwaitsPlan(liveQuest));
  const showPlan = Boolean(liveQuest?.plan_first || awaitsPlan);
  const steps: QuestStageStep[] = [];

  if (showPlan) {
    steps.push({
      id: "plan",
      label: "Plan",
      detail: awaitsPlan ? "Waiting on approval" : null,
      status: awaitsPlan ? "running" : "done",
    });
  }

  const buildStatus: CardStepStatus = isDone || isReview || prUrl
    ? "done"
    : isFailed
      ? "failed"
      : isCancelled
        ? "pending"
        : awaitsPlan
          ? "pending"
          : hasLiveJob || status === "in_progress" || status === "started"
            ? "running"
            : "pending";
  steps.push({
    id: "build",
    label: milestoneDetail ? `Build (${milestoneDetail})` : "Build",
    detail: !isDone && !isFailed ? milestones.find((m) => m.status === "active")?.title ?? null : null,
    status: buildStatus,
    error: buildStatus === "failed" && !prUrl && !meta.verdict ? errorText : null,
  });

  const hasReviewSignal = Boolean(meta.verdict || isReview || prUrl || meta.merged);
  if (hasReviewSignal) {
    const verdict = meta.verdict?.trim() || null;
    const reviewFailed = Boolean(verdict && /request_changes|reject|fail|block/i.test(verdict)) && !isDone;
    const reviewStatus: CardStepStatus = isDone || (verdict && !reviewFailed)
      ? "done"
      : reviewFailed
        ? "failed"
        : isReview
          ? "running"
          : "pending";
    steps.push({
      id: "review",
      label: "Review",
      detail: verdict ? verdict : isReview && !verdict ? "In review" : null,
      status: reviewStatus,
      error: reviewFailed ? errorText ?? `Reviewer: ${verdict}` : null,
    });
  }

  const publishFailed = isFailed && Boolean(meta.cause && /publish|push|git|pr/i.test(meta.cause));
  const publishStatus: CardStepStatus = prUrl || isDone
    ? "done"
    : publishFailed
      ? "failed"
      : "pending";
  if (prUrl || publishFailed || isDone || isReview) {
    steps.push({
      id: "publish",
      label: "Publish",
      status: publishStatus,
      error: publishFailed ? errorText : null,
    });
  }

  if (prNum || meta.merged) {
    steps.push({
      id: "pr",
      label: prNum ? `PR ${prNum}` : "Pull request",
      detail: meta.merged ? "Merged" : meta.watching ? "Watching" : isReview ? "Open" : null,
      status: meta.merged || isDone ? "done" : "running",
    });
  }

  return steps;
}

export const RECEIPT_FOLD_THRESHOLD = 4;
export const RECEIPT_VISIBLE_TAIL = 2;

export function isAgentRelayMessage(
  message: Pick<AgentMessage, "agent_id" | "author_kind" | "author_agent_id" | "meta"> | undefined,
  currentAgentId: string,
): boolean {
  if (!message) return false;
  if (["quest", "shell", "reset"].includes(message.meta?.kind ?? "")) return false;
  return (
    message.agent_id !== currentAgentId ||
    (message.author_kind === "agent" &&
      Boolean(message.author_agent_id) &&
      message.author_agent_id !== currentAgentId &&
      message.meta?.kind !== "ask")
  );
}

export interface SettledReceiptCheckContext {
  agentId: string;
  liveQuests?: ReadonlyMap<string, TaskBrief> | readonly TaskBrief[];
  liveJobTaskIds?: ReadonlySet<string>;
  answeredIds?: ReadonlySet<string>;
  answerTextFor?: (id: string) => string | null | undefined;
  openInputIds?: ReadonlySet<string>;
  editingId?: string | null;
  ownsAgent?: boolean;
}

function findLiveQuest(
  quests: ReadonlyMap<string, TaskBrief> | readonly TaskBrief[] | undefined,
  taskId: string | null,
): TaskBrief | undefined {
  if (!quests || !taskId) return undefined;
  if (quests instanceof Map) {
    return quests.get(taskId) ?? quests.get(taskId.toLowerCase());
  }
  const needle = taskId.toLowerCase();
  return (quests as readonly TaskBrief[]).find((q) => q.id.toLowerCase() === needle);
}

export function isSettledReceiptMessage(
  message: AgentMessage,
  ctx: SettledReceiptCheckContext,
): boolean {
  if (message.author_kind === "user") return false;
  if (ctx.editingId && ctx.editingId === message.id) return false;
  if (ctx.openInputIds?.has(message.id)) return false;
  if ((message.reply_count ?? 0) > 0) return false;
  if (message.meta?.attachments?.length || message.meta?.quote) return false;

  const kind = message.meta?.kind;
  if (kind === "shell" || kind === "reset" || kind === "voice" || kind === "equip" || kind === "ui") {
    return false;
  }

  if (isAgentRelayMessage(message, ctx.agentId)) return false;

  if (kind === "quest" && message.meta) {
    const taskId = normalizedTaskId(message.meta.task_id);
    const liveQuest = findLiveQuest(ctx.liveQuests, taskId);
    const hasLiveJob = Boolean(taskId && ctx.liveJobTaskIds?.has(taskId));
    return shouldCollapseQuestCard(message.meta, liveQuest, hasLiveJob, true);
  }

  if (kind === "rule_offer" && message.meta?.rule_offer) {
    return Boolean(message.meta.rule_offer_answered);
  }

  if (kind === "outcome_offer" && message.meta?.outcome_offer) {
    return Boolean(message.meta.outcome_offer_answered);
  }

  if (kind === "ask" && isLiveActionMessage(message)) {
    if (message.meta?.reply_context?.trim()) return false;
    const answered =
      Boolean(message.input_resolved_at) ||
      isCardSettled(message.meta?.card_state) ||
      Boolean(ctx.answeredIds?.has(message.id)) ||
      ctx.ownsAgent === false;
    const answerText = ctx.answerTextFor?.(message.id) ?? message.meta?.card_state?.approved_choice;
    const state = deriveCardState(message, answered, answerText);
    return isCardSettled(state);
  }

  return false;
}

export function isFoldableRelay(message: AgentMessage, ctx: SettledReceiptCheckContext): boolean {
  return (
    isAgentRelayMessage(message, ctx.agentId) &&
    message.author_kind !== "user" &&
    ctx.editingId !== message.id &&
    !ctx.openInputIds?.has(message.id) &&
    !message.reply_count &&
    !message.meta?.attachments?.length &&
    !message.meta?.quote
  );
}

export type ReceiptTimelineItem =
  | { kind: "message"; index: number; message: AgentMessage }
  | { kind: "relay_fold"; key: string; startIndex: number; messages: AgentMessage[] }
  | {
      kind: "receipt_group";
      key: string;
      startIndex: number;
      indices: number[];
      messages: AgentMessage[];
      foldedCount: number;
      visibleTailStart: number;
    };

function sameCalendarDayDefault(a: string, b: string): boolean {
  const da = new Date(a);
  const db = new Date(b);
  if (Number.isNaN(da.getTime()) || Number.isNaN(db.getTime())) return a.slice(0, 10) === b.slice(0, 10);
  return da.getFullYear() === db.getFullYear() && da.getMonth() === db.getMonth() && da.getDate() === db.getDate();
}

export function groupSettledReceipts(
  messages: readonly AgentMessage[],
  ctx: SettledReceiptCheckContext & {
    ignoredIds?: ReadonlySet<string>;
    sameDayFn?: (a: string, b: string) => boolean;
  },
): ReceiptTimelineItem[] {
  const sameDayFn = ctx.sameDayFn ?? sameCalendarDayDefault;
  const out: ReceiptTimelineItem[] = [];
  let runMessages: AgentMessage[] = [];
  let runIndices: number[] = [];
  let runIsRelay = false;
  let pendingIgnored: { index: number; message: AgentMessage }[] = [];

  const flushRun = () => {
    if (runIsRelay) {
      const foldedCount = runMessages.length >= RECEIPT_FOLD_THRESHOLD ? runMessages.length - RECEIPT_VISIBLE_TAIL : 0;
      if (foldedCount > 0) {
        out.push({
          kind: "relay_fold",
          key: `relay-fold:${runMessages[0].id}`,
          startIndex: runIndices[0],
          messages: runMessages.slice(0, foldedCount),
        });
      }
      for (let i = foldedCount; i < runMessages.length; i++) {
        out.push({ kind: "message", index: runIndices[i], message: runMessages[i] });
      }
    } else if (runMessages.length >= 2) {
      const foldedCount =
        runMessages.length >= RECEIPT_FOLD_THRESHOLD ? runMessages.length - RECEIPT_VISIBLE_TAIL : 0;
      out.push({
        kind: "receipt_group",
        key: `receipt-group:${runMessages[0].id}`,
        startIndex: runIndices[0],
        indices: runIndices,
        messages: runMessages,
        foldedCount,
        visibleTailStart: foldedCount,
      });
    } else if (runMessages.length === 1) {
      out.push({ kind: "message", index: runIndices[0], message: runMessages[0] });
    }
    runMessages = [];
    runIndices = [];
    for (const item of pendingIgnored) {
      out.push({ kind: "message", index: item.index, message: item.message });
    }
    pendingIgnored = [];
  };

  for (let i = 0; i < messages.length; i++) {
    const message = messages[i];
    if (ctx.ignoredIds?.has(message.id)) {
      if (runMessages.length > 0 && sameDayFn(runMessages[runMessages.length - 1].created_at, message.created_at)) {
        pendingIgnored.push({ index: i, message });
      } else {
        flushRun();
        out.push({ kind: "message", index: i, message });
      }
      continue;
    }

    const isRelay = isFoldableRelay(message, ctx);
    if (isRelay || isSettledReceiptMessage(message, ctx)) {
      if (
        runMessages.length > 0 &&
        (runIsRelay !== isRelay || !sameDayFn(runMessages[runMessages.length - 1].created_at, message.created_at))
      ) {
        flushRun();
      }
      runIsRelay = isRelay;
      pendingIgnored = [];
      runMessages.push(message);
      runIndices.push(i);
    } else {
      flushRun();
      out.push({ kind: "message", index: i, message });
    }
  }

  flushRun();
  return out;
}

export function receiptGroupKeyForFoldedMessage(
  items: readonly ReceiptTimelineItem[],
  messageId: string | null | undefined,
): string | null {
  if (!messageId) return null;
  const target = messageId.toLowerCase();
  for (const item of items) {
    if (item.kind === "message") continue;
    const folded = item.kind === "relay_fold" ? item.messages : item.messages.slice(0, item.visibleTailStart);
    if (folded.some((message) => message.id.toLowerCase() === target)) return item.key;
  }
  return null;
}
