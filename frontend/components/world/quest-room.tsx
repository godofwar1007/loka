"use client";

import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { ArrowLeft, ArrowRight, ArrowSquareOut, Article, CaretDown, CaretRight, Check, CheckCircle, Clock, ClockCounterClockwise, GitMerge, GitPullRequest, HandPalm, Hourglass, Info, Link as LinkIcon, ListChecks, Note, Play, Robot, Scales, SidebarSimple, SquaresFour, TerminalWindow, UsersThree, WarningCircle, type Icon } from "@phosphor-icons/react";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { AgentProfileAvatar } from "./profile-card";
import { CliMark } from "./runtime-controls";
import { runtimeName } from "@/lib/model-names";
import { RelativeTime } from "./relative-time";
import { qk } from "@/lib/query-keys";
import { persistentSummaryFromLedger } from "@/lib/persistent-reasoning";
import { cn } from "@/lib/utils";
import {
  appendUniqueDelta,
  markOptimisticSendConfirmed,
  nextClientMutationId,
  reconcileOptimisticSends,
  removeOptimisticSend,
  type OptimisticSend,
} from "@/lib/world-cache-guard";
import { getWorldScopeTag, runTextQueryOptions, seedQuestRoomCache, usePeopleQuery, useSwitchTaskModel, useTaskReasoningQuery, useUpdateTaskReasoning, useWorldScopeTag } from "@/lib/world-queries";
import { causeLabel, compactNumber, formatUsage, WAITING_FOR_DISK, worldApi, WorldApiError, type AgentMessage, type QuestPart, type QuestRoomPage, type QuestRoomTask, type QuestTiming, type RunEvent, type SessionBrief, type SessionRun, type WorldAgent, type WorldEvent } from "@/lib/world";
import { APP_HIDE, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS, ICON_BTN, PILL_DANGER, PILL_INFO, PILL_NEUTRAL, PILL_OK, PILL_WARN, WINDOW } from "./styles";
import { AskChoices, AttachButton, AttachmentGrid, CornerCopy, DropHint, DayDivider, DayPill, MessageStamp, NewMessagesPill, PendingStrip, PrChip, QuestCard, RichText, SendButton, useAgentHandles, useAttachments, useFollowBottom } from "./chat-kit";
import { ReportCard, ROLE_LABEL, RunTurn, runIsLive, StatusLine, useEscape, useWorldRefresh, type Progress } from "./panels";
import { formatTiming, paceLabel, personName, StatusBadge, StatusIcon, statusLabel } from "./quest-ui";
import { TaskContextSummary, useAgentContext } from "./context-control";
import { Shimmer } from "./work-ui";
import { stripControlBlocks, useLiveRun } from "@/lib/live-stream";
import { extractSourceChips, parseThoughtSteps } from "@/lib/thought-steps";
import { PhaseText, RaySpinner } from "./agentic-ui";
import { ThoughtMatrix } from "./thought-matrix";
import { useThinkingPref } from "./live-thinking";
import { ChatSkeleton, StateReveal } from "./skeleton";
import { VoiceField } from "./voice-ui";
import { CollapsibleContent, CollapsibleDisclosure, MENU, ProgressBar, WSelect, Checkbox } from "./controls";
import { takeEscape } from "@/lib/escape";
import { useDraft } from "./drafts";
import { OpenWorkshop } from "./workbench/open-workshop";
import { OpenT3DiffButton } from "./ui-patch";
import { WatchBrowserButton } from "./browser-view";
import { useFeature } from "./setup-hint";
import { openInTerminal } from "./run-command";
import { MilestoneList } from "./milestones-ui";
import { CloseButton, EmptyState, ListEmpty } from "./settings-shell";
import { StatusNotice } from "./error-ui";
import { MessageToolbar } from "./message-row";
import { worldUrl } from "./message-links";
import { useCopy } from "@/lib/copy";
import { githubLine, githubLink, isGithubEvent } from "./github-ui";
import { guardedDetailLoader } from "@/lib/exact-world-navigation";
import { navigationDetails } from "@/lib/navigation-details";
import { reportsApi } from "@/lib/reports";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import { acknowledgeRoomSettlements, applyRoomEvent, applyRoomSettlements, buildBoard, cardChoices, crewOf, crewStateText, crewStats, decisionTarget, kindOf, LIVE_STATES, mergeRoomMessages, pairQuote, roomEventMatches, roomEventNeedsRefresh, roomEventSettlement, roomMentionHandles, roomScope, ROOM_EVENTS, threadOf, whyLabel, type Asking, type CrewEntry, type DecisionStatus, type DecisionSummary, type RoomMember, type Thread } from "@/lib/quest-board";
import { roomApi, roomServes } from "@/lib/quest-room-api";
import { scrollWithin } from "@/lib/scroll";
import { AddMember, CrewCard, DecisionsList, MembersBar, NeedsYouStrip, QuestionThread } from "./quest-board-ui";
import { mentionHandle, useMentionPicker, type MentionCandidate } from "./mention-picker";
import {
  attachmentKeysAfterQuestSend,
  cardAfterSettlement,
  draftAfterQuestSend,
  interruptAfterQuestSend,
  questCardKey,
  retainedQuestCard,
  visibleQuestCard,
  type HeldQuestCard,
  type QuestCardIdentity,
  type QuestSendSnapshot,
} from "@/lib/quest-room-state";
import { questAwaitsPlan, questEventTaskId, questNeedsYou, sessionAwaitsPlan } from "@/lib/quest-status";
import { withTaskVerifyCommand } from "@/lib/report-checks";
import { confirmAction } from "./confirm-dialog";
import { ReasoningInspector, ReasoningModelSwitch, ReasoningSummaryControl } from "./reasoning-inspector";
import { useTabTitle } from "./tab-title";

type RoomRun = QuestRoomPage["room"]["runs"][number];

function TaskSpendSummary({
  cost,
  tokens,
  inputTokens,
  cachedInputTokens,
  runCount,
  summary,
}: {
  cost: number;
  tokens: number;
  inputTokens: number;
  cachedInputTokens: number;
  runCount: number;
  summary: string;
}) {
  const [open, setOpen] = useState(false);
  const closeTimer = useRef<number | null>(null);
  const cancelClose = () => {
    if (closeTimer.current) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };
  const scheduleClose = () => {
    cancelClose();
    closeTimer.current = window.setTimeout(() => setOpen(false), 130);
  };
  useEffect(() => () => cancelClose(), []);

  const totalInput = inputTokens + cachedInputTokens;
  const cachePct = totalInput > 0 ? Math.round((cachedInputTokens / totalInput) * 100) : null;
  const costLabel = cost > 0 ? `$${cost >= 10 ? cost.toFixed(2) : cost >= 0.1 ? cost.toFixed(2) : cost.toFixed(3)}` : null;
  const tokenLabel = tokens > 0 ? compactNumber(tokens) : null;

  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button
          type="button"
          onMouseEnter={() => {
            cancelClose();
            setOpen(true);
          }}
          onMouseLeave={scheduleClose}
          className="inline-flex max-w-full items-center gap-1.5 rounded-lg border-2 border-w-sky/45 bg-w-sky/10 px-2 py-1 text-w-xs tabular-nums text-w-text shadow-[0_1px_0_rgb(var(--w-ink)/0.14)] hover:border-w-sky/70 hover:bg-w-sky/15 hover:text-w-strong active:translate-y-px active:shadow-none"
        >
          {costLabel && <span className="font-semibold text-w-strong">{costLabel}</span>}
          {costLabel && tokenLabel && <span aria-hidden className="text-w-faint">·</span>}
          {tokenLabel ? <span className="text-w-muted">{tokenLabel}</span> : !costLabel && <span className="truncate">{summary}</span>}
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          side="bottom"
          align="end"
          sideOffset={6}
          collisionPadding={10}
          onMouseEnter={cancelClose}
          onMouseLeave={scheduleClose}
          onOpenAutoFocus={(event) => event.preventDefault()}
          onEscapeKeyDown={(event) => {
            takeEscape(event);
            setOpen(false);
          }}
          className={cn(MENU, "w-[min(16.5rem,calc(100vw-1rem),var(--radix-popover-content-available-width))] space-y-2 p-3 text-left")}
        >
          <p className="text-w-xs font-semibold text-w-strong">Task spend</p>
          <dl className="space-y-1.5 text-w-xs">
            {costLabel && (
              <div className="flex items-center justify-between gap-2">
                <dt className="text-w-muted">Cost so far</dt>
                <dd className="font-semibold tabular-nums text-w-strong">{costLabel}</dd>
              </div>
            )}
            {tokens > 0 && (
              <div className="flex items-center justify-between gap-2">
                <dt className="text-w-muted">Total tokens</dt>
                <dd className="tabular-nums text-w-text">{compactNumber(tokens)}</dd>
              </div>
            )}
            {cachePct !== null && (
              <div className="flex items-center justify-between gap-2">
                <dt className="text-w-muted">Cache hit</dt>
                <dd className="tabular-nums text-w-ok">{cachePct}%</dd>
              </div>
            )}
            {runCount > 0 && (
              <div className="flex items-center justify-between gap-2">
                <dt className="text-w-muted">Runs</dt>
                <dd className="tabular-nums text-w-text">{runCount}</dd>
              </div>
            )}
          </dl>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

function timelineEventMeta(e: WorldEvent) {
  const p = e.payload ?? {};
  const failed = e.type === "run.failed" || e.type === "run.timed_out" || e.type === "task.ci_failed" || e.type === "task.pr_closed" || e.type === "action.failed" || e.type === "task.cancelled" || (e.type === "task.finished" && Boolean(str(p.cause) || str(p.error)));
  if (failed) return { icon: WarningCircle, tile: "border-w-danger/45 bg-w-rose text-w-danger" };
  if (e.type === "attention.requested") return { icon: HandPalm, tile: "border-w-warn/55 bg-w-lemon text-w-alert" };
  if (e.type === "task.merged") return { icon: GitMerge, tile: "border-w-ok/45 bg-w-mint text-w-ok" };
  if (e.type === "task.finished" || e.type === "task.plan_approved" || e.type === "action.ran") return { icon: CheckCircle, tile: "border-w-ok/45 bg-w-mint text-w-ok" };
  if (e.type === "review.started" || e.type === "review.finished" || e.type === "task.review_feedback" || e.type === "action.scheduled" || e.type === "action.skipped" || isGithubEvent(e.type)) {
    return { icon: GitPullRequest, tile: "border-w-teal/45 bg-w-aqua text-w-link" };
  }
  if (e.type === "task.plan_ready" || e.type === "task.plan_redirected") return { icon: ListChecks, tile: "border-w-warn/45 bg-w-lemon text-w-warn" };
  if (e.type === "quest.waiting" || e.type === "run.waiting") return { icon: Hourglass, tile: "border-w-line2 bg-w-sand text-w-text2" };
  if (e.type === "task.started" || e.type === "quest.wait_resumed") return { icon: Play, tile: "border-w-teal/45 bg-w-aqua text-w-link" };
  if (e.type === "milestones.updated") return { icon: ListChecks, tile: "border-w-warn/45 bg-w-lemon text-w-warn" };
  if (e.type === "harness.issue") return { icon: WarningCircle, tile: "border-w-danger/45 bg-w-rose text-w-danger" };
  return { icon: ClockCounterClockwise, tile: "border-w-line2 bg-w-sand text-w-muted" };
}

const TimelineEventRow = memo(function TimelineEventRow({
  event,
  who,
  agent,
  pendingCard,
  pendingThread,
  canAnswer,
  parking,
  handles,
  onAnswer,
  onPark,
  onOpenAgent,
}: {
  event: WorldEvent;
  who: string;
  agent?: WorldAgent;
  pendingCard?: AgentMessage | null;
  pendingThread?: Thread<AgentMessage> | null;
  canAnswer: boolean;
  parking?: boolean;
  handles: Map<string, WorldAgent>;
  onAnswer?: (card: AgentMessage, text: string) => Promise<boolean>;
  onPark?: (questionId: string) => Promise<string | null>;
  onOpenAgent: (id: string) => void;
}) {
  const [sending, setSending] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const meta = timelineEventMeta(event);
  const Icon = meta.icon;
  const gh = githubLink(event);

  if (event.type === "attention.requested") {
    const prompt = str(event.payload?.text) || pendingCard?.body || eventLine(event, who);
    const bodyText = pendingThread?.question.body || pendingCard?.body || prompt;
    const choices = pendingCard ? cardChoices(pendingCard.meta) : [];
    const why = pendingCard ? whyLabel(pendingThread?.about ?? pendingCard.meta?.why ?? null) ?? (pendingCard.meta?.clarification ? "Before it starts" : null) : null;
    const suggestion = pendingCard?.meta?.suggestion?.trim() || null;
    const settled = !pendingCard;

    if (settled) {
      return (
        <div className="flex w-full items-center gap-2.5 rounded-lg border border-w-line bg-w-card/60 px-3 py-2 text-w-xs text-w-text2">
          <span className="grid size-6 shrink-0 place-items-center rounded-lg border border-w-ok/40 bg-w-mint text-w-ok">
            <CheckCircle size={13} weight="bold" aria-hidden />
          </span>
          <span className="min-w-0 flex-1 leading-snug">
            <span className="font-semibold text-w-strong">{who}</span> asked: {prompt}
          </span>
          <span className={cn(PILL_OK, "shrink-0")}>Decided</span>
          <MessageStamp createdAt={event.created_at} />
        </div>
      );
    }

    return (
      <section aria-label="Needs your decision" className="w-full rounded-lg border border-w-warn/60 bg-w-lemon/60 px-3.5 py-3">
        <div className="flex flex-wrap items-center gap-2 text-w-xs">
          {agent ? (
            <button
              type="button"
              onClick={() => onOpenAgent(agent.id)}
              className={cn("inline-flex items-center gap-1.5 rounded-lg font-semibold text-w-strong hover:text-w-link", FOCUS)}
            >
              <AgentFace agent={agent} size={20} />
              <span>{who}</span>
            </button>
          ) : (
            <span className="inline-flex items-center gap-1.5 font-semibold text-w-strong">
              <span className={cn("grid size-5 shrink-0 place-items-center rounded-md border", meta.tile)}>
                <Icon size={11} weight="bold" aria-hidden />
              </span>
              {who}
            </span>
          )}
          <span className={PILL_WARN}>
            <HandPalm size={11} weight="bold" aria-hidden />
            Needs your decision
          </span>
          {why && <span className={PILL_NEUTRAL}>{why}</span>}
          {canAnswer && pendingThread && onPark && (
            <button
              type="button"
              disabled={parking}
              onClick={() => void onPark(pendingThread.question.id).then((todo) => setNote(todo ? `Parked as a to-do. ${who} goes on with its assumption.` : "Could not park it."))}
              className={cn("ml-auto inline-flex items-center gap-1 rounded-md border border-w-line2 bg-w-paper/70 px-2 py-0.5 text-w-2xs font-medium text-w-text2 hover:border-w-ink/50 hover:bg-w-paper hover:text-w-strong disabled:cursor-wait disabled:opacity-60", FOCUS)}
            >
              <ListChecks size={12} weight="bold" />
              {parking ? <Shimmer>Parking</Shimmer> : "Park as to-do"}
            </button>
          )}
          <span className={cn(!(canAnswer && pendingThread && onPark) && "ml-auto")}>
            <MessageStamp createdAt={event.created_at} />
          </span>
        </div>
        <div className="mt-2 select-text text-w-sm leading-relaxed text-w-text">
          <RichText text={bodyText} handles={handles} onOpenAgent={onOpenAgent} />
        </div>
        {suggestion && !choices.includes(suggestion) && (
          <p className="mt-2 inline-flex max-w-full items-center gap-1.5 rounded-lg border border-w-line bg-w-paper/70 px-2.5 py-1 text-w-xs text-w-text2">
            <ArrowRight size={12} weight="bold" className="shrink-0 text-w-link" />
            <span className="truncate">
              {who} suggests: <span className="font-semibold text-w-strong">{suggestion}</span>
            </span>
          </p>
        )}
        {canAnswer && onAnswer ? (
          <div aria-busy={sending} className={cn(sending && "pointer-events-none opacity-60")}>
            {sending && (
              <p className="mt-2 text-w-xs" role="status">
                <Shimmer>Sending your decision</Shimmer>
              </p>
            )}
            <AskChoices
              key={`ev-${event.created_at}-${pendingCard.id}`}
              choices={choices}
              answered={false}
              allowReply
              recommended={suggestion}
              onAnswer={(text) => {
                setSending(true);
                setNote(null);
                void onAnswer(pendingCard, text).then((ok) => {
                  setSending(false);
                  if (!ok) setNote("Not sent. You seem to be offline or it was already answered.");
                });
              }}
            />
          </div>
        ) : (
          <p className="mt-1.5 text-w-xs text-w-text2">Waiting for {who}&apos;s owner to decide.</p>
        )}
        {note && <p role="alert" className="mt-1.5 text-w-xs text-w-danger">{note}</p>}
      </section>
    );
  }

  return (
    <div className="flex w-full items-center gap-2.5 rounded-lg border border-w-line bg-w-card/60 px-2.5 py-1.5 text-w-xs text-w-text2">
      <span className={cn("grid size-6 shrink-0 place-items-center rounded-lg border", meta.tile)}>
        <Icon size={12} weight="bold" aria-hidden />
      </span>
      <span className="min-w-0 flex-1 leading-snug">
        {eventLine(event, who)}
        {gh && (
          <a
            href={gh}
            target="_blank"
            rel="noopener noreferrer"
            className="ml-2 inline-flex items-center gap-1 rounded-md border border-w-line2 bg-w-paper px-1.5 py-0.5 text-w-2xs font-semibold text-w-link hover:border-w-ink/50 hover:bg-w-sand"
          >
            GitHub
            <ArrowSquareOut size={10} weight="bold" aria-hidden />
          </a>
        )}
      </span>
      <MessageStamp createdAt={event.created_at} />
    </div>
  );
});

const RAIL_CARD = "rounded-lg border border-w-line bg-w-card/60 p-3.5";

type RoomView = "timeline" | "reasoning" | "changes" | "outputs" | "sessions";

type Entry =
  | { kind: "message"; at: string; key: string; message: AgentMessage }
  | { kind: "thread"; at: string; key: string; thread: Thread<AgentMessage> }
  | { kind: "event"; at: string; key: string; event: WorldEvent; deliveredSummary: boolean }
  | { kind: "run"; at: string; key: string; run: RoomRun };

export type QuestRailTab = "room" | "decisions" | "people" | "summary";

export interface QuestRail {
  tab: QuestRailTab;
  onTab: (tab: QuestRailTab) => void;
  readOnly: boolean;
  canAnswer: boolean;
  onOpenFull: () => void;
}

const KEEP_OPEN = () => {};

export const QUIET_EVENTS = /^(room\.part_added$|quest\.wait_checked$|run\.(?!failed$|timed_out$|retrying$)|session\.|agent\.)/;

const RUN_LABEL: Record<string, string> = {
  task: "worked on the task",
  followup: "took a follow-up",
  review: "reviewed the work",
  publish: "published the work",
  turn: "thought it over",
};

const LIVE_RUN_LABEL: Record<string, string> = {
  task: "is building",
  followup: "is applying a follow-up",
  review: "is reviewing",
  publish: "is publishing",
  turn: "is thinking",
};

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function openQuest(part: QuestPart) {
  window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: part.id, agentId: part.assigned_agent_id, loaded: true } }));
}

function questLink(taskId: string): string {
  return `quest:${taskId}`;
}

function runAnchor(run: RoomRun, marks: { agentId: string | null; at: string }[]): string {
  const queued = Date.parse(run.created_at);
  if (!Number.isFinite(queued)) return run.created_at;
  const started = run.started_at ? Date.parse(run.started_at) : NaN;
  const until = (Number.isFinite(started) ? Math.max(started, queued) : queued) + 15_000;
  let anchor = queued;
  for (const mark of marks) {
    if (mark.agentId && mark.agentId !== run.agent_id) continue;
    const at = Date.parse(mark.at);
    if (Number.isFinite(at) && at >= queued - 2_000 && at <= until && at >= anchor) anchor = at + 1;
  }
  return anchor === queued ? run.created_at : new Date(anchor).toISOString();
}

function withoutQuestLink(body: string, taskId: string): string {
  return body.replace(new RegExp(`\\s*${questLink(taskId)}\\s*$`), "").trim();
}

function newestMessageAt(messages: AgentMessage[]): string | undefined {
  return messages.reduce((newest, message) => {
    const at = message.edited_at && message.edited_at > message.created_at ? message.edited_at : message.created_at;
    return at > newest ? at : newest;
  }, "") || undefined;
}

function reviewMiss(review: unknown): string {
  const cause = str(((review ?? {}) as Record<string, unknown>).cause);
  return cause ? causeLabel(cause).toLowerCase() : "";
}

export function eventLine(e: WorldEvent, who: string): string {
  const p = e.payload ?? {};
  if (e.type === "task.finished") {
    const timing = formatTiming(p.timing as QuestTiming | undefined);
    const why = str(p.cause) ? `${causeLabel(str(p.cause))}. ${str(p.reason)}` : str(p.error);
    const miss = reviewMiss(p.review);
    const done = str(p.pr_url) ? `${who} finished and opened a PR` : `${who} finished the task`;
    const line = why ? `The task needs attention. ${why}` : miss ? `${done}, but the review ${miss}` : done;
    return timing ? `${line}. Took ${timing}` : line;
  }
  if (isGithubEvent(e.type)) return githubLine(e);
  switch (e.type) {
    case "run.retrying":
      return `${who} hit a snag (${str(p.reason) || causeLabel(str(p.cause))}), so Loka is trying again by itself`;
    case "run.waiting":
      return p.waiting === false ? `There is room on the device again, so ${who}'s work can start` : `The device is low on disk space, so ${who}'s work waits and starts by itself once there is room`;
    case "run.failed":
    case "run.timed_out":
      return `${who}'s run stopped. ${str(p.cause) ? `${causeLabel(str(p.cause))}. ${str(p.reason)}` : str(p.error)}${p.auto_retried ? " Loka had already tried again once." : ""}`;
    case "task.started":
      return p.resumed ? `${who} picked the task back up` : `${who} started the task`;
    case "task.merged":
      return "The PR was merged. Task done.";
    case "action.scheduled":
      return `${who} set up a pull request action: ${str(p.line)}`;
    case "action.ran":
    case "action.skipped":
    case "action.failed":
      return str(p.line);
    case "task.pr_closed":
      return "The PR was closed without merging";
    case "task.cancelled":
      return `Task cancelled${str(p.by) ? ` by ${str(p.by)}` : ""}${str(p.reason) ? `: ${str(p.reason)}` : ""}`;
    case "task.updated":
      return str(p.status) ? `Status changed to ${statusLabel(str(p.status))}` : "Task details changed";
    case "task.assigned":
      return `${who} was given the task`;
    case "task.review_feedback":
      return "New review comments on the PR went back to the task lead";
    case "task.ci_failed": {
      const checks = Array.isArray(p.checks) ? (p.checks as string[]) : [];
      return `Checks failed${checks.length ? ` (${checks.slice(0, 3).join(", ")})` : ""}, sent back to the task lead`;
    }
    case "task.plan_ready":
      return `${who} sent a plan, waiting for approval in chat`;
    case "task.plan_approved":
      return `${str(p.by) || "Someone"} approved the plan`;
    case "task.plan_redirected":
      return `${str(p.by) || "Someone"} redirected the plan${str(p.text) && str(p.text) !== "Redirect" ? `: ${str(p.text)}` : ""}`;
    case "task.attempts_settled": {
      const lost = Array.isArray(p.lost) ? p.lost.length : 0;
      const spent = typeof p.lost_cost_usd === "number" && p.lost_cost_usd > 0 ? `, $${p.lost_cost_usd.toFixed(2)} spent on the others` : "";
      return `Attempt ${String(p.winner_attempt ?? "?")} (${str(p.winner_cli)} ${str(p.winner_model)}) won over ${lost} other${lost === 1 ? "" : "s"}${spent}${str(p.why) ? `. ${str(p.why)}` : ""}`;
    }
    case "review.started":
      return `Review started${str(p.reviewer) ? ` (${str(p.reviewer)})` : ""}`;
    case "review.finished": {
      const r = (p.review ?? {}) as Record<string, unknown>;
      const miss = reviewMiss(r);
      if (miss) return `The review ${miss}`;
      return `Review finished${str(r.verdict) ? `: ${str(r.verdict)}` : ""}`;
    }
    case "milestones.updated":
      return "Milestones updated";
    case "attention.requested":
      return `${who} needs your decision: ${str(p.text)}`;
    case "quest.waiting":
      return `${who} paused to wait: ${str(p.reason) || "condition"}`;
    case "quest.wait_resumed":
      return p.matched
        ? `Condition matched (${str(p.reason) || "wait"}), resuming quest`
        : `Wait timed out (${str(p.reason) || "wait"}), resuming quest`;
    case "quest.wait_cancelled":
      return `Condition wait cancelled${str(p.cancelled_reason) ? `: ${str(p.cancelled_reason)}` : ""}`;
    case "reasoning.updated":
      return p.switched ? `${str(p.by) || who} switched the task from ${str(p.from_cli)}/${str(p.from_model)} to ${str(p.cli)}/${str(p.model)} and continued with a handoff` : `${who} updated the Reasoning Ledger`;
    default:
      return `${who}: ${e.type.replace(/[._]/g, " ")}`;
  }
}

function plainDashes(text: string): string {
  return text.replaceAll(" \u2014 ", " - ").replaceAll("\u2014", " - ").replaceAll(" \u2013 ", " - ");
}

function deliveredCompletionEvents(messages: AgentMessage[], events: WorldEvent[], taskId: string): Set<number> {
  const cards = messages.filter((message) => {
    const meta = message.meta;
    return message.author_kind === "system" && meta?.kind === "quest" && meta.status !== "started" && !meta.hidden && meta.task_id === taskId && !!meta.session_id && !!message.body;
  });
  const completions = events.filter((event) => {
    const payload = event.payload ?? {};
    const report = payload.report;
    const eventTaskId = event.task_id || str(payload.task_id);
    const eventSessionId = event.session_id || str(payload.session_id);
    return event.type === "task.finished" && eventTaskId === taskId && !!eventSessionId && !!report && typeof report === "object" && !!str((report as Record<string, unknown>).summary);
  });
  const candidates = cards.flatMap((message) =>
    completions.flatMap((event) => {
      const payload = event.payload ?? {};
      const report = payload.report as Record<string, unknown>;
      const eventSessionId = event.session_id || str(payload.session_id);
      if (message.meta?.session_id !== eventSessionId || message.body !== plainDashes(str(report.summary))) return [];
      const messageAt = message.edited_at && message.edited_at > message.created_at ? message.edited_at : message.created_at;
      return [{ messageId: message.id, eventSeq: event.seq, distance: Math.abs(Date.parse(messageAt) - Date.parse(event.created_at)) }];
    }),
  ).sort((a, b) => a.distance - b.distance || a.eventSeq - b.eventSeq || a.messageId.localeCompare(b.messageId));
  const matchedMessages = new Set<string>();
  const matchedEvents = new Set<number>();
  for (const candidate of candidates) {
    if (matchedMessages.has(candidate.messageId) || matchedEvents.has(candidate.eventSeq)) continue;
    matchedMessages.add(candidate.messageId);
    matchedEvents.add(candidate.eventSeq);
  }
  return matchedEvents;
}

function eventCards(e: WorldEvent, deliveredSummary = false): { kind: string; data: Record<string, unknown> | null }[] {
  const p = e.payload ?? {};
  const cards: { kind: string; data: Record<string, unknown> | null }[] = [];
  if (e.type === "task.finished" && p.report && typeof p.report === "object") {
    const report = p.report as Record<string, unknown>;
    cards.push({ kind: "report", data: deliveredSummary ? { ...report, summary: "" } : report });
  }
  const review = p.review;
  if ((e.type === "task.finished" || e.type === "review.finished") && review && typeof review === "object") cards.push({ kind: "verdict", data: review as Record<string, unknown> });
  return cards;
}

function span(from: number, to: number): string {
  const secs = Math.max(0, Math.round((to - from) / 1000));
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m`;
  return `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
}

function duration(run: SessionRun): string {
  const end = run.finished_at ? Date.parse(run.finished_at) : Date.now();
  const queued = Date.parse(run.created_at);
  if (!run.started_at) return `queued ${span(queued, end)}`;
  const started = Date.parse(run.started_at);
  return started - queued >= 60_000 ? `${span(started, end)} after ${span(queued, started)} queued` : span(started, end);
}

const LIVE_STEPS_MS = 15_000;

function LiveRunPreview({
  runId,
  queued,
  waitingFor,
  progress,
  fallback,
}: {
  runId: string;
  queued?: boolean;
  waitingFor?: string | null;
  progress: Progress | null;
  fallback: string | null;
}) {
  const [showThinking] = useThinkingPref();
  const live = useLiveRun(runId);
  const latestThinking = live?.blocks.findLast((block) => block.kind === "thinking" && block.text.trim().length > 0);
  const latestText = live?.blocks.findLast(
    (block) => block.text.trim() && (block.kind === "text" || block.kind === "submessage" || (showThinking && block.kind === "thinking")),
  );
  const text = stripControlBlocks(latestText?.text ?? "").trim() || fallback;
  const thoughtSteps = useMemo(
    () => (latestThinking ? parseThoughtSteps(latestThinking.text).slice(-3) : []),
    [latestThinking?.text],
  );
  const sources = useMemo(
    () => (latestThinking ? extractSourceChips(latestThinking.text, 4) : []),
    [latestThinking?.text],
  );

  if (queued) {
    return (
      <div className="flex min-w-0 items-center gap-2 border-t border-w-line/70 bg-w-lemon/25 px-3 py-2 text-w-xs text-w-warn">
        <span aria-hidden className="grid size-5 shrink-0 place-items-center overflow-hidden rounded-[0.375rem] border-[1.5px] border-dashed border-w-warn bg-w-lemon/80">
          <Hourglass size={10} weight="bold" />
        </span>
        <span className="min-w-0 flex-1 truncate font-medium">
          {waitingFor === "disk" ? WAITING_FOR_DISK : "Waiting for a free workbench"}
        </span>
      </div>
    );
  }

  const headline = progress?.text || thoughtSteps[thoughtSteps.length - 1]?.title || null;
  if (!headline && !text && thoughtSteps.length === 0) return null;

  return (
    <div className="min-w-0 space-y-2 overflow-hidden border-t border-w-line/70 bg-w-paper/55 px-3 py-2.5">
      <div className="flex min-w-0 items-center gap-2.5">
        <ThoughtMatrix mode="badge" badgeVariant="wave" className="size-3.5 shrink-0 @xs/run:hidden" />
        <ThoughtMatrix mode="live" seed={runId} className="hidden h-5 w-20 shrink-0 @xs/run:block @md/run:w-28" />
        {headline && <PhaseText text={headline} live className="min-w-0 flex-1 text-w-xs font-medium text-w-strong" />}
      </div>
      {thoughtSteps.length > 1 ? (
        <ol className="min-w-0">
          {thoughtSteps.map((step, index) => {
            const active = index === thoughtSteps.length - 1;
            const hasPrev = index > 0;
            const hasNext = index + 1 < thoughtSteps.length;
            return (
              <li key={step.id} className="grid min-w-0 grid-cols-[1.25rem_minmax(0,1fr)] items-stretch gap-x-2 text-w-xs">
                <span aria-hidden className="relative self-stretch">
                  {hasPrev && <span className="absolute left-[0.5625rem] top-0 h-3 w-0.5 bg-w-line2" />}
                  {hasNext && <span className="absolute bottom-0 left-[0.5625rem] top-3 w-0.5 bg-w-line2" />}
                  <span
                    className={cn(
                      "absolute left-0.5 top-1 grid size-4 place-items-center overflow-hidden rounded-[0.3125rem] border-[1.5px] shadow-[0_1px_0_rgb(var(--w-ink)/0.1)]",
                      active ? "border-w-teal bg-w-aqua/75" : "border-w-ok bg-w-mint text-w-ok",
                    )}
                  >
                    {active ? <RaySpinner size={10} variant="scan" className="size-2.5" /> : <Check size={9} weight="bold" />}
                  </span>
                </span>
                <span className={cn("min-w-0 truncate py-0.5", active ? "font-medium text-w-strong" : "text-w-muted")}>
                  {active ? <Shimmer className="truncate">{step.title}</Shimmer> : step.title}
                </span>
              </li>
            );
          })}
        </ol>
      ) : text ? (
        <div className="relative min-w-0 pl-5">
          <span aria-hidden className="absolute bottom-0.5 left-2 top-0.5 w-0.5 bg-w-teal/35" />
          <p className="line-clamp-2 wrap-break-word text-w-xs leading-relaxed text-w-text2">{text}</p>
        </div>
      ) : null}
      {sources.length > 0 && (
        <div className="flex min-w-0 flex-wrap gap-1">
          {sources.map((src) => (
            <span key={src} className="max-w-full truncate rounded-[0.3125rem] border border-w-line bg-w-field px-1.5 py-px font-mono text-w-3xs text-w-muted">
              {src}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

function RunCard({
  run,
  session,
  agent,
  handles,
  onOpenAgent,
  progress,
  tick,
  onWithdraw,
  withdrawing,
  onStopStep,
  onStopRun,
  stopping,
}: {
  run: RoomRun;
  session: SessionBrief;
  agent: WorldAgent | undefined;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  progress: Progress | null;
  tick: number;
  onWithdraw?: () => void;
  withdrawing: boolean;
  onStopStep?: () => void;
  onStopRun?: () => void;
  stopping?: "step" | "run" | null;
}) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const [open, setOpen] = useState(false);
  const [text, setText] = useState<{ prompt: string; output: string | null } | null>(
    () => queryClient.getQueryData<{ prompt: string; output: string | null }>(qk.scoped(scopeTag).runText(run.id)) ?? null,
  );
  const [events, setEvents] = useState<RunEvent[] | undefined>(undefined);
  const lastId = useRef<number | undefined>(undefined);
  const live = runIsLive(run);
  const name = agent?.name ?? "The agent";
  const textDone = useRef(Boolean(text && !live));

  useEffect(() => {
    if (!open) return;
    if (textDone.current && !live) return;
    let gone = false;
    const opts = runTextQueryOptions(scopeTag, run.id);
    const fetcher = live ? queryClient.fetchQuery({ ...opts, staleTime: 0 }) : queryClient.ensureQueryData(opts);
    fetcher
      .then((t) => {
        if (gone) return;
        setText(t);
        textDone.current = !live;
      })
      .catch(() => {});
    return () => {
      gone = true;
    };
  }, [queryClient, scopeTag, run.id, open, live, run.status]);

  const settled = useRef(false);
  useEffect(() => {
    if (!open || (settled.current && !live)) return;
    const controller = new AbortController();
    const after = lastId.current;
    worldApi
      .runEvents(run.id, after, !live, controller.signal)
      .then((fresh) => {
        if (controller.signal.aborted) return;
        if (!live) settled.current = true;
        if (fresh.length) lastId.current = fresh[fresh.length - 1].id;
        setEvents((prev) => {
          if (after === undefined) return fresh;
          if (!fresh.length) return prev ?? [];
          return appendUniqueDelta(prev ?? [], fresh, (e: RunEvent) => e.id);
        });
      })
      .catch(() => {});
    return () => {
      controller.abort();
    };
  }, [open, run.id, tick, live]);
  const asked = run.kind === "followup" && run.request?.from ? (run.request.text ?? null) : null;
  const usage = formatUsage(
    run.cost_usd,
    run.input_tokens + run.cached_input_tokens + run.output_tokens,
    false,
    run.cache_usage_measured ? { inputTokens: run.input_tokens, cachedInputTokens: run.cached_input_tokens } : undefined,
  );
  const role = ROLE_LABEL[session.role] ?? session.role;
  const statusText = live ? (run.status === "queued" ? (run.waiting_for === "disk" ? WAITING_FOR_DISK.toLowerCase() : "waiting to start") : "working now") : run.status === "completed" ? "done" : run.status.replace("_", " ");
  const fullRun: SessionRun = { ...run, prompt: text?.prompt ?? "", output: text?.output ?? null };
  const latestStep = events?.length ? [...events].reverse().find((event) => event.kind === "text") ?? null : null;

  const runDurationText = duration(run);
  const isCompleted = !live && run.status === "completed";
  const isQueued = live && run.status === "queued";

  return (
    <div className="@container/run space-y-2">
      <div
        className={cn(
          "overflow-hidden rounded-lg border bg-w-card/70 transition-[border-color] duration-200 ease-w-out",
          live
            ? "border-w-teal/70"
            : isCompleted
              ? "border-w-line hover:border-w-line2"
              : "border-w-danger/50",
        )}
      >
        <div
          className={cn(
            "group flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-1.5 px-3 py-2.5 text-left text-w-sm transition-colors duration-150",
            live ? "bg-w-aqua/25 hover:bg-w-aqua/40" : isCompleted ? "hover:bg-w-sand/45" : "bg-w-rose/20 hover:bg-w-rose/35",
          )}
        >
          {agent ? (
            <AgentProfileAvatar agent={agent} size={24} rounded="rounded-[0.375rem]" onOpen={() => onOpenAgent(agent.id)} />
          ) : (
            <span className="grid size-6 shrink-0 place-items-center rounded-[0.375rem] bg-w-sand text-w-muted">
              <Robot size={15} weight="duotone" />
            </span>
          )}
          <button
            type="button"
            onClick={() => setOpen((o) => !o)}
            aria-expanded={open}
            className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2.5 gap-y-1.5 text-left"
          >
            <span className="flex min-w-0 flex-1 items-center gap-2">
              <span className="min-w-0 flex-1 truncate">
                <span className="font-semibold text-w-strong">{name}</span>{" "}
                <span className="text-w-text2">{(live ? LIVE_RUN_LABEL : RUN_LABEL)[run.kind] ?? run.kind}</span>
              </span>
            </span>
            <span className="flex shrink-0 flex-wrap items-center gap-1.5">
              {session.backend && (
                <span className="hidden items-center gap-1 rounded-[0.3125rem] border border-w-line bg-w-field/90 px-1.5 py-0.5 text-w-3xs font-medium text-w-text2 @md/run:inline-flex">
                  <CliMark cli={session.backend} size={11} />
                  <span className="max-w-28 truncate">{runtimeName(session.backend, session.model)}</span>
                </span>
              )}
              <span className="inline-flex items-center rounded-[0.3125rem] border border-w-line bg-w-field/90 px-1.5 py-0.5 text-w-3xs font-semibold text-w-text2">
                {role}
              </span>
              <span
                className={cn(
                  "inline-flex items-center gap-1 rounded-[0.3125rem] border px-1.5 py-0.5 text-w-3xs font-semibold",
                  live
                    ? isQueued
                      ? "border-w-warn/40 bg-w-lemon/80 text-w-warn"
                      : "border-w-teal/45 bg-w-aqua/85 text-w-link"
                    : isCompleted
                      ? "border-w-ok/35 bg-w-mint/75 text-w-ok"
                      : "border-w-danger/40 bg-w-rose/80 text-w-danger",
                )}
              >
                {live ? (
                  isQueued ? <Hourglass size={10} weight="bold" /> : <RaySpinner size={10} />
                ) : isCompleted ? (
                  <CheckCircle size={11} weight="fill" />
                ) : (
                  <WarningCircle size={11} weight="fill" />
                )}
                <span>{live ? <Shimmer>{statusText}</Shimmer> : statusText}</span>
              </span>
              {(runDurationText || usage) && (
                <span className="inline-flex items-center gap-1.5 rounded-[0.3125rem] border border-w-line/80 bg-w-field/70 px-1.5 py-0.5 text-w-2xs tabular-nums text-w-muted">
                  {runDurationText && (
                    <span className="inline-flex items-center gap-1">
                      <Clock size={10} weight="bold" aria-hidden className="text-w-faint" />
                      {runDurationText}
                    </span>
                  )}
                  {runDurationText && usage && <span aria-hidden className="hidden text-w-line2 @lg/run:inline">·</span>}
                  {usage && <span className="hidden @lg/run:inline">{usage}</span>}
                </span>
              )}
              <span
                className={cn(
                  "grid size-5 shrink-0 place-items-center rounded-[0.375rem] text-w-muted transition-[transform,color,background-color] duration-200 ease-w-out group-hover:bg-w-sand/70 group-hover:text-w-strong motion-reduce:transition-none",
                  open && "rotate-90 text-w-strong",
                )}
              >
                <CaretRight size={11} weight="bold" />
              </span>
            </span>
          </button>
        </div>
        {asked && (
          <div className="border-t border-w-line/70 bg-w-aqua/20 px-3 py-2 text-w-sm">
            <p className="mb-0.5 text-w-xs font-semibold text-w-link">Request for {name}</p>
            <RichText text={asked} handles={handles} onOpenAgent={onOpenAgent} />
          </div>
        )}
        {!open && live && <LiveRunPreview runId={run.id} queued={isQueued} waitingFor={run.waiting_for} progress={progress} fallback={latestStep?.body ?? null} />}
        {live && (onStopStep || onStopRun) && (
          <div className="flex items-center justify-end gap-2 border-t border-w-line/70 px-3 py-2">
            {onStopStep && (
              <button type="button" onClick={onStopStep} disabled={!!stopping} className={BTN_SECONDARY_SM}>
                {stopping === "step" ? <Shimmer>Stopping</Shimmer> : "Stop step"}
              </button>
            )}
            {onStopRun && (
              <details className="relative shrink-0">
                <summary className="cursor-pointer list-none text-w-xs font-semibold text-w-muted hover:text-w-strong">More</summary>
                <div className="absolute bottom-full right-0 z-20 mb-2 rounded-lg border-2 border-w-ink bg-w-paper p-1.5 shadow-[0_3px_0_rgb(var(--w-ink))]">
                  <button type="button" onClick={onStopRun} disabled={!!stopping} className={cn(BTN_SECONDARY_SM, "text-w-danger")}>
                    {stopping === "run" ? <Shimmer>Stopping</Shimmer> : "Stop run"}
                  </button>
                </div>
              </details>
            )}
          </div>
        )}
        {!open && !live && run.error && <p className="border-t border-w-danger/25 bg-w-rose/20 px-3 py-2 line-clamp-2 text-w-xs text-w-danger">{run.error}</p>}
        {onWithdraw && (
          <div className="flex justify-end border-t border-w-line/70 px-3 py-2">
            <button type="button" onClick={onWithdraw} disabled={withdrawing} title="Withdraw this run before it starts" className={BTN_SECONDARY_SM}>
              {withdrawing ? <Shimmer>Withdrawing</Shimmer> : "Withdraw"}
            </button>
          </div>
        )}
        <CollapsibleContent open={open}>
          <div className="space-y-2.5 border-t border-w-line bg-w-paper/35 px-3 py-3">
            {!text && !events ? (
              <p className="text-w-sm">
                <Shimmer>Loading the steps</Shimmer>
              </p>
            ) : (
              <RunTurn run={fullRun} session={session} agent={agent} agentName={name} events={events} handles={handles} onOpenAgent={onOpenAgent} progress={progress} />
            )}
          </div>
        </CollapsibleContent>
      </div>
    </div>
  );
}

const MessageRow = memo(function MessageRow({ message, taskId, meId, byId, members, handles, onOpenAgent, onOpenSession }: {
  message: AgentMessage;
  taskId: string;
  meId: string | null;
  byId: Map<string, WorldAgent>;
  members?: RoomMember[];
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  onOpenSession: (sessionId: string) => void;
}) {
  const meta = message.meta ?? {};
  if (meta.kind === "quest") return <QuestCard meta={meta} body={message.body} handles={handles} onOpenAgent={onOpenAgent} onOpenSession={onOpenSession} roomTaskId={taskId} fullWidth />;
  const human = message.author_kind === "user";
  const mine = human && !!meId && message.author_user_id === meId;
  const agent = byId.get(message.author_agent_id ?? message.agent_id);
  const person = human ? members?.find((member) => member.member_kind === "person" && member.member_id === message.author_user_id) : undefined;
  const who = human ? (mine ? "You" : person?.name ?? "Someone") : message.author_kind === "system" ? "Loka" : agent?.name ?? "Agent";
  const body = withoutQuestLink(message.body, taskId);
  const said = message.kind === "answer" && !human ? `${who} answered` : who;
  return (
    <div data-message-id={message.id} className={cn("group relative w-full select-text rounded-lg border border-w-line px-3 py-2 text-w-base leading-relaxed", mine ? "bg-w-teal/10" : "bg-w-card/70")}>
      <MessageToolbar actions={{ copy: body, link: message.id }} className="right-2" />
      <p className={cn("mb-0.5 text-w-xs font-semibold", mine ? "text-w-link" : "text-w-muted")}>
        {human ? (meta.room_only ? `${who} in the room` : `${who} to ${byId.get(message.agent_id)?.name ?? "the agent"}`) : said}
      </p>
      {body && <RichText text={body} handles={handles} onOpenAgent={onOpenAgent} />}
      {meta.attachments && meta.attachments.length > 0 && <AttachmentGrid items={meta.attachments} collapsed={meta.media?.collapsed} />}
      <div className="mt-0.5 flex justify-end">
        <MessageStamp createdAt={message.created_at} editedAt={message.edited_at} />
      </div>
    </div>
  );
});

type ComposerTarget = { value: string; label: string; hint?: string };
type ComposerFocus = { value: string; nonce: number };

function targetName(value: string, targets: ComposerTarget[]): string {
  return targets.find((target) => target.value === value)?.label.replace(/^(Steer|Continue with|Ask|Message) /, "") ?? "the agent";
}

function CrewStrip({ crew, byId, selected, canSteer, onFocus, onSteer, modelSwitch }: { crew: CrewEntry[]; byId: Map<string, WorldAgent>; selected: string | null; canSteer: (entry: CrewEntry) => boolean; onFocus: (key: string) => void; onSteer: (entry: CrewEntry) => void; modelSwitch?: { entryKey: string; content: React.ReactNode } }) {
  return (
    <div className="flex min-w-0 items-center gap-1.5 overflow-x-auto py-1.5 scrollbar-none [&::-webkit-scrollbar]:hidden">
      {crew.map((entry) => {
        const agent = entry.agentId ? byId.get(entry.agentId) : undefined;
        const live = LIVE_STATES.includes(entry.state);
        return (
          <div key={entry.key} className={cn("flex h-8 shrink-0 items-center rounded-md border bg-w-card/70 transition-colors", selected === entry.key ? "border-w-teal" : "border-w-line hover:border-w-line2")}>
            <button type="button" aria-pressed={selected === entry.key} onClick={() => onFocus(entry.key)} title={`${entry.name} · ${entry.detail}`} className={cn("flex h-full items-center gap-1.5 rounded-l-md pl-1 pr-2 text-left", FOCUS)}>
              {agent ? <AgentFace agent={agent} size={20} /> : entry.kind === "person" ? <PersonAvatar id={entry.id} name={entry.name} size={20} soft /> : <Robot size={16} className="text-w-muted" />}
              <span className="max-w-28 truncate text-w-xs font-medium text-w-strong">{entry.name}</span>
              {live && <Shimmer className="hidden text-w-2xs text-w-link @3xl/room:inline">{entry.detail}</Shimmer>}
            </button>
            {modelSwitch?.entryKey === entry.key && modelSwitch.content}
            {canSteer(entry) && (
              <button type="button" onClick={() => onSteer(entry)} className={cn(FOCUS, "mr-0.5 inline-flex h-6 items-center gap-1 rounded-sm px-1.5 text-w-2xs font-medium text-w-link transition-colors hover:bg-w-aqua/60")}>
                <HandPalm size={11} weight="bold" aria-hidden />
                {entry.sessionId && live ? "Steer" : "Message"}
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

function ClarificationComposer({ taskId, card, onSettled }: { taskId: string; card: AgentMessage; onSettled: (identity: QuestCardIdentity) => void }) {
  const [text, setText] = useDraft(`quest-room-answer:${taskId}:${card.id}`);
  const files = useAttachments();
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const [note, setNote] = useState<string | null>(null);

  const send = async (event: React.FormEvent) => {
    event.preventDefault();
    const answer = text.trim();
    if ((!answer && !files.ready.length) || files.uploading || sendingRef.current) return;
    const draft = text;
    const attachmentKeys = files.pending.filter((pending) => pending.attachment).map((pending) => pending.key);
    const attachments = [...files.ready];
    const identity = { taskId, cardId: card.id };
    sendingRef.current = true;
    setSending(true);
    setNote(null);
    try {
      await worldApi.send(card.agent_id, answer, attachments, undefined, card.id, undefined, taskId);
      setText((current) => current === draft ? "" : current);
      attachmentKeys.forEach(files.remove);
      onSettled(identity);
    } catch (error) {
      if (error instanceof WorldApiError && error.status === 409) {
        onSettled(identity);
      } else {
        setNote(error instanceof WorldApiError ? error.message : "Could not save that answer. Try again.");
      }
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  return (
    <div className="space-y-2">
      <p className="text-w-xs font-semibold text-w-muted">Answer the question above</p>
      <fieldset disabled={sending} className="disabled:opacity-60">
        <AskChoices choices={card.meta?.choices ?? []} answered={false} onAnswer={setText} />
      </fieldset>
      <div className="@container/composer relative rounded-xl border-2 border-w-line2 bg-w-card shadow-[0_1px_0_rgb(var(--w-ink)/0.12)] has-[textarea:focus]:border-w-ink has-[textarea:focus]:shadow-[0_2px_0_rgb(var(--w-ink))]" {...files.dropProps}>
        <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />
        <DropHint show={files.dragging} />
        <form onSubmit={send} className="flex">
          <VoiceField
            composer
            placeholder="Type your answer"
            ariaLabel="Answer for the task"
            value={text}
            onChange={setText}
            tools={{
              start: <AttachButton onFiles={files.add} />,
              end: <SendButton label="Answer" busy={sending} disabled={(!text.trim() && !files.ready.length) || sending || files.uploading} />,
            }}
          />
        </form>
      </div>
      {note && <p className="text-w-xs text-w-text2">{note}</p>}
    </div>
  );
}

function QuestComposer({
  taskId,
  canonicalTaskId,
  targets,
  executor,
  main,
  roomReady,
  crew,
  byId,
  hidden,
  ready,
  focusTarget,
  refresh,
  stick,
  onOptimisticSend,
  onConfirmOptimisticSend,
  onRollbackOptimisticSend,
}: {
  taskId: string;
  canonicalTaskId: string;
  targets: ComposerTarget[];
  executor: SessionBrief | null;
  main: WorldAgent | undefined;
  roomReady: boolean;
  crew: ReturnType<typeof crewOf>;
  byId: Map<string, WorldAgent>;
  hidden: boolean;
  ready: boolean;
  focusTarget: ComposerFocus | null;
  refresh: () => void;
  stick: () => void;
  onOptimisticSend?: (clientId: string, body: string, targetAgentId: string, roomOnly: boolean) => void;
  onConfirmOptimisticSend?: (clientId: string, confirmedId: string | null) => void;
  onRollbackOptimisticSend?: (clientId: string) => void;
}) {
  const [target, setTarget] = useState("");
  const chosen = targets.find((item) => item.value === target) ? target : roomReady ? "room" : (targets.find((item) => item.value === executor?.id && executor?.running)?.value ?? targets.find((item) => item.value === "main")?.value ?? targets[0]?.value ?? "");
  const [text, setText] = useDraft(`quest-room:${taskId}`);
  const [interrupt, setInterrupt] = useState(false);
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const files = useAttachments();
  const [note, setNote] = useState<string | null>(null);
  const steering = chosen !== "" && chosen === executor?.id && executor.running;
  const quickAgents = useMemo(() => crew.filter((entry) => entry.kind === "agent").map((entry) => byId.get(entry.id)).filter((agent): agent is WorldAgent => !!agent), [crew, byId]);
  const candidates = useMemo<MentionCandidate[]>(() => {
    const bases = crew.map((entry) => {
      const agent = entry.agentId ? byId.get(entry.agentId) : undefined;
      return (entry.kind === "agent" && agent?.slug) || `${mentionHandle(entry.name) || entry.kind}${entry.kind === "session" ? "helper" : ""}`;
    });
    const unique = roomMentionHandles(bases);
    return crew.map((entry, index) => {
      const agent = entry.agentId ? byId.get(entry.agentId) : undefined;
      const helper = entry.kind === "session" ? entry.detail.split(" · ")[0] : null;
      return {
        key: entry.key,
        handle: unique[index],
        label: helper ? `${entry.name} (${helper})` : entry.name,
        hint: entry.role === "lead" ? "Lead" : entry.kind === "session" ? "Helper" : "",
        icon: agent ? <AgentFace agent={agent} size={24} /> : entry.kind === "person" ? <PersonAvatar id={entry.id} name={entry.name} size={24} soft /> : <span className="grid h-6 w-6 place-items-center rounded-md bg-w-sand"><Robot size={15} weight="duotone" className="text-w-muted" /></span>,
        member: true,
        section: entry.kind === "person" ? "People" : "Swarm",
      };
    });
  }, [crew, byId]);
  const inputRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!focusTarget || !targets.some((item) => item.value === focusTarget.value)) return;
    setTarget(focusTarget.value);
    inputRef.current?.focus();
  }, [focusTarget, targets]);
  const picker = useMentionPicker({ value: text, onChange: setText, inputRef, candidates });

  const send = async (event: React.FormEvent) => {
    event.preventDefault();
    const body = text.trim();
    const destination = chosen;
    const toRoom = destination === "room";
    const toMain = chosen === "main" && !!main;
    const quick = destination.startsWith("ask:") ? quickAgents.find((agent) => agent.id === destination.slice(4)) : undefined;
    const attachments = toMain ? [...files.ready] : [];
    if ((!body && !attachments.length) || sendingRef.current || !chosen || files.uploading) return;
    const snapshot: QuestSendSnapshot = {
      taskId,
      draft: text,
      attachmentKeys: toMain ? files.pending.filter((pending) => pending.attachment).map((pending) => pending.key) : [],
      interrupt,
    };
    const clientId = nextClientMutationId("qmsg");
    const showOptimistic = Boolean(body && ((toRoom && roomReady) || quick || (toMain && main)));
    const optimisticAgentId = quick?.id ?? main?.id ?? "";
    if (showOptimistic) {
      onOptimisticSend?.(clientId, body, optimisticAgentId, toRoom && roomReady);
    }
    sendingRef.current = true;
    setSending(true);
    stick();
    try {
      if (toRoom && roomReady && body) {
        const posted = await roomApi.post(canonicalTaskId, body);
        if (showOptimistic) onConfirmOptimisticSend?.(clientId, posted.message ?? null);
      } else if (quick && body) {
        const posted = await roomApi.post(canonicalTaskId, body, [quick.id]);
        if (showOptimistic) onConfirmOptimisticSend?.(clientId, posted.message ?? null);
      } else if (toMain && main) {
        const sent = await worldApi.send(main.id, `${body}\n\n${questLink(taskId)}`.trim(), attachments, undefined, undefined, undefined, taskId);
        if (showOptimistic) onConfirmOptimisticSend?.(clientId, sent.id);
      } else if (body) {
        await worldApi.followUp(destination, body, steering && interrupt);
      }
      setText((current) => draftAfterQuestSend(snapshot, taskId, current));
      attachmentKeysAfterQuestSend(snapshot, taskId).forEach(files.remove);
      setInterrupt((current) => interruptAfterQuestSend(snapshot, taskId, current));
      const sessionAgent = targetName(destination, targets);
      setNote(quick ? `Asked ${quick.name}. The answer shows here.` : toRoom ? "Posted to the room." : destination === "main" ? null : steering ? `${sessionAgent} has it and will apply it to the running work.` : `Sent to ${sessionAgent}.`);
      refresh();
    } catch (error) {
      if (showOptimistic) onRollbackOptimisticSend?.(clientId);
      setNote(error instanceof WorldApiError ? error.message : error instanceof Error && /^4\d\d /.test(error.message) ? error.message.slice(4) : "Could not send that.");
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  return (
    <div hidden={hidden} className="space-y-2">
      {targets.length > 0 ? (
        <>
          {steering && (
            <label className="flex items-center gap-1.5 text-w-xs text-w-text2">
              <Checkbox tone="alert" checked={interrupt} onChange={(event) => setInterrupt(event.target.checked)} />
              Stop the current step first
            </label>
          )}
          <div className="@container/composer relative rounded-xl border-2 border-w-line2 bg-w-card shadow-[0_1px_0_rgb(var(--w-ink)/0.12)] has-[textarea:focus]:border-w-ink has-[textarea:focus]:shadow-[0_2px_0_rgb(var(--w-ink))]" {...(chosen === "main" ? files.dropProps : {})}>
          {chosen === "main" && <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />}
          {chosen === "main" && <DropHint show={files.dragging} />}
          {picker.popover}
          <form onSubmit={send} className="flex">
            <VoiceField
              composer
              tools={{
                start: (
                  <>
                    {chosen === "main" && <AttachButton onFiles={files.add} />}
                    {targets.length > 1 && (
                      <WSelect
                        ariaLabel="Who gets your message"
                        size="sm"
                        className="max-w-48 border-transparent! bg-transparent! shadow-none! hover:bg-w-sand!"
                        value={chosen}
                        onChange={setTarget}
                        options={targets}
                      />
                    )}
                  </>
                ),
                end: <SendButton busy={sending} disabled={(!text.trim() && !(chosen === "main" && files.ready.length)) || sending || files.uploading} />,
              }}
              placeholder={
                chosen === "room"
                  ? "Message room"
                  : chosen === "main"
                    ? `Message ${main?.name ?? "agent"}`
                    : chosen.startsWith("ask:")
                      ? `Message ${quickAgents.find((agent) => agent.id === chosen.slice(4))?.name ?? "agent"}`
                      : `Message ${targetName(chosen, targets)}`
              }
              ariaLabel="Message for the task"
              value={text}
              onChange={setText}
              inputRef={inputRef}
              mention={picker}
            />
          </form>
          </div>
        </>
      ) : ready ? (
        <p className="text-w-xs text-w-muted">No agent holds this task yet, so there is no one to talk to here.</p>
      ) : null}
      {note && <p className="text-w-xs text-w-text2">{note}</p>}
    </div>
  );
}

export function QuestRoom({
  taskId,
  initial,
  initialRequest,
  agents,
  meId,
  viewerRole = null,
  onClose,
  onOpenAgent,
  onOpenSession,
  sideToggle,
  focus,
  rail,
  pane = false,
  backLabel,
  onTitle,
}: {
  taskId: string;
  initial?: QuestRoomPage;
  initialRequest?: number;
  agents: WorldAgent[];
  meId: string | null;
  viewerRole?: "view" | "read" | "write" | "admin" | null;
  onClose: () => void;
  onOpenAgent: (id: string) => void;
  onOpenSession: (sessionId: string, agentId: string) => void;
  sideToggle?: React.ReactNode;
  focus?: string | null;
  pane?: boolean;
  backLabel?: string;
  rail?: QuestRail;
  onTitle?: (title: string) => void;
}) {
  useEscape(rail || pane ? KEEP_OPEN : onClose);
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const cachedInitial = queryClient.getQueryData<QuestRoomPage>(qk.scoped(scopeTag).questRoom(taskId));
  const currentInitial = initial?.task.id === taskId ? initial : cachedInitial?.task.id === taskId ? cachedInitial : undefined;
  const [task, setTask] = useState<QuestRoomTask | null>(currentInitial?.task ?? null);
  useTabTitle(task?.title ?? null);
  const persistentEnabled = Boolean(task?.persistent_mode || task?.persistent_summary);
  const reasoningQuery = useTaskReasoningQuery(taskId, persistentEnabled && !rail);
  const updateReasoning = useUpdateTaskReasoning(taskId);
  const switchTaskModel = useSwitchTaskModel(taskId);
  const personAssigneeId = task?.assignee_user_id ?? null;
  const people = usePeopleQuery(Boolean(personAssigneeId));
  const personAssignee = useMemo(
    () => (personAssigneeId ? people.find((p) => p.id === personAssigneeId) ?? null : null),
    [personAssigneeId, people],
  );
  const questTitle = task?.id === taskId ? task.title : null;
  useEffect(() => {
    if (questTitle) onTitle?.(questTitle);
  }, [questTitle, onTitle]);
  const [sessions, setSessions] = useState<SessionBrief[]>(currentInitial?.room.sessions ?? []);
  const [runs, setRuns] = useState<RoomRun[]>(currentInitial?.room.runs ?? []);
  const [events, setEvents] = useState<WorldEvent[]>(currentInitial?.room.events ?? []);
  const [messages, setMessages] = useState<AgentMessage[]>(currentInitial?.room.messages ?? []);
  const messagesRef = useRef<AgentMessage[]>(messages);
  messagesRef.current = messages;
  const [optimisticMessages, setOptimisticMessages] = useState<(OptimisticSend<string> & { message: AgentMessage })[]>([]);
  const [needsYouMessages, setNeedsYouMessages] = useState<AgentMessage[] | undefined>(currentInitial?.room.needs_you_messages);
  const [decisionSummary, setDecisionSummary] = useState<DecisionSummary | undefined>(currentInitial?.room.decisions);
  const [members, setMembers] = useState<RoomMember[] | undefined>(currentInitial?.room.members);
  const [canonicalTask, setCanonicalTask] = useState<string | undefined>(currentInitial?.room.task_id);
  const [asking, setAsking] = useState<Asking | null>(currentInitial?.room.asking?.mode ?? null);
  const [clarification, setClarification] = useState<AgentMessage | null>(currentInitial?.clarification ?? null);
  const [answerCard, setAnswerCard] = useState<HeldQuestCard<AgentMessage> | null>(
    currentInitial?.clarification ? { taskId, card: currentInitial.clarification } : null,
  );
  const settledCards = useRef(new Set<string>());
  const [failed, setFailed] = useState<string | null>(null);
  const [gone, setGone] = useState(false);
  const [tick, setTick] = useState(0);
  const cursor = useRef(currentInitial?.room.cursor);
  const since = useRef(newestMessageAt(currentInitial?.room.messages ?? []));
  const loadRequest = useRef(0);
  const detailLoader = useRef(guardedDetailLoader()).current;
  const loading = useRef<number | null>(null);
  const again = useRef(false);
  const pending = useRef<number | null>(null);
  const catchUp = useRef<number | null>(null);
  const refreshRef = useRef<() => void>(() => {});
  const goneRef = useRef(false);
  const activeTask = useRef(taskId);
  activeTask.current = taskId;
  const activeInitialRequest = useRef(initialRequest);
  activeInitialRequest.current = initialRequest;
  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const handles = useAgentHandles(agents);
  const localSettlements = useRef(new Map<string, DecisionStatus>());
  const settlementTask = useRef(taskId);

  const applyPage = useCallback(({ task: nextTask, clarification: nextClarification, room }: QuestRoomPage) => {
    if (nextTask.id !== activeTask.current) return;
    goneRef.current = false;
    setGone(false);
    acknowledgeRoomSettlements(localSettlements.current, room.messages, room.needs_you_messages);
    setTask(nextTask);
    setClarification((current) => visibleQuestCard(activeTask.current, nextTask.id, nextClarification, current, settledCards.current));
    setAnswerCard((current) => retainedQuestCard(activeTask.current, nextTask.id, nextClarification, current, settledCards.current));
    setSessions(room.sessions);
    setRuns(room.runs);
    setEvents(room.events);
    const settledRoomMessages = applyRoomSettlements(room.messages, localSettlements.current);
    setMessages(settledRoomMessages);
    setOptimisticMessages((prev) =>
      reconcileOptimisticSends(prev, settledRoomMessages, {
        meId,
        normalizeBody: (body) => withoutQuestLink(body, nextTask.id),
        nowMs: Date.now(),
      }),
    );
    setNeedsYouMessages(room.needs_you_messages ? applyRoomSettlements(room.needs_you_messages, localSettlements.current) : undefined);
    setDecisionSummary(room.decisions);
    setMembers(room.members);
    setCanonicalTask(room.task_id);
    setAsking(room.asking?.mode ?? null);
    setFailed(null);
    cursor.current = room.cursor;
    since.current = newestMessageAt(room.messages);
    setTick((n) => n + 1);
  }, [meId]);

  const clearUnavailableRoom = useCallback((message: string, terminal: boolean) => {
    goneRef.current = terminal;
    setGone(true);
    setTask(null);
    setSessions([]);
    setRuns([]);
    setEvents([]);
    setMessages([]);
    setNeedsYouMessages(undefined);
    setDecisionSummary(undefined);
    setMembers(undefined);
    setCanonicalTask(undefined);
    setAsking(null);
    setClarification(null);
    setAnswerCard(null);
    setFailed(message);
    cursor.current = undefined;
    since.current = undefined;
    if (terminal) {
      again.current = false;
      if (pending.current !== null) window.clearTimeout(pending.current);
      pending.current = null;
      if (catchUp.current !== null) window.clearTimeout(catchUp.current);
      catchUp.current = null;
    }
    setTick((n) => n + 1);
  }, []);

  const refresh = useCallback(() => {
    if (activeTask.current !== taskId || goneRef.current) return;
    if (pending.current !== null) window.clearTimeout(pending.current);
    pending.current = null;
    if (catchUp.current !== null) window.clearTimeout(catchUp.current);
    catchUp.current = null;
    if (loading.current !== null) {
      again.current = true;
      return;
    }
    const request = ++loadRequest.current;
    const refreshStartedAt = Date.now();
    const navigationRequest = activeInitialRequest.current;
    const requestedCursor = cursor.current;
    const requestedSince = since.current;
    loading.current = request;
    const intent = detailLoader.begin(() => loading.current === request && activeInitialRequest.current === navigationRequest && activeTask.current === taskId);
    navigationDetails
      .quest(intent, taskId, requestedCursor, requestedSince)
      .then((page) => {
        if (!page || !intent.current()) return;
        const { task: t, clarification: nextClarification, room } = page;
        if (t.id !== activeTask.current) return;
        if (requestedCursor !== undefined && room.cursor < requestedCursor) return;
        goneRef.current = false;
        setGone(false);
        acknowledgeRoomSettlements(localSettlements.current, room.messages, room.needs_you_messages);
        setTask(t);
        setClarification((current) => visibleQuestCard(activeTask.current, t.id, nextClarification, current, settledCards.current));
        setAnswerCard((current) => retainedQuestCard(activeTask.current, t.id, nextClarification, current, settledCards.current));
        setSessions(room.sessions);
        setRuns(room.runs);
        setMembers(room.members);
        const freshMessages = applyRoomSettlements(room.messages, localSettlements.current);
        setNeedsYouMessages(room.needs_you_messages ? applyRoomSettlements(room.needs_you_messages, localSettlements.current) : undefined);
        setDecisionSummary(room.decisions);
        setCanonicalTask(room.task_id);
        setAsking(room.asking?.mode ?? null);
        setFailed(null);
        const first = requestedCursor === undefined;
        cursor.current = room.cursor;
        if (first) {
          setEvents(room.events);
          seedQuestRoomCache(queryClient, getWorldScopeTag(), page);
        } else if (room.events.length) {
          setEvents((prev) => appendUniqueDelta(prev, room.events, (e: WorldEvent) => e.seq));
        }
        const nextMessages = room.messages.length ? mergeRoomMessages(messagesRef.current, freshMessages) : messagesRef.current;
        if (room.messages.length) {
          const newest = newestMessageAt(room.messages);
          if (newest && (!since.current || newest > since.current)) since.current = newest;
          setMessages(nextMessages);
        }
        setOptimisticMessages((prev) =>
          reconcileOptimisticSends(prev, nextMessages, {
            meId,
            normalizeBody: (body) => withoutQuestLink(body, taskId),
            refreshStartedAt,
            nowMs: Date.now(),
          }),
        );
        setTick((n) => n + 1);
      })
      .catch((error: unknown) => {
        if (!intent.current()) return;
        if (error instanceof WorldApiError && (error.status === 403 || error.status === 404)) {
          clearUnavailableRoom(error.status === 403 ? "You cannot open this task's room." : "This task no longer exists.", error.status === 404);
          return;
        }
        setFailed("Could not load the room. It will retry on the next update.");
      })
      .finally(() => {
        if (!intent.current()) return;
        loading.current = null;
        if (again.current && !goneRef.current) {
          again.current = false;
          if (pending.current === null) {
            pending.current = window.setTimeout(() => {
              pending.current = null;
              refreshRef.current();
            }, 100);
          }
        }
      });
  }, [taskId, clearUnavailableRoom, detailLoader, meId, queryClient]);
  refreshRef.current = refresh;

  const settleClarification = useCallback((identity: QuestCardIdentity) => {
    settledCards.current.add(questCardKey(identity));
    if (activeTask.current !== identity.taskId) return;
    setAnswerCard((current) => {
      if (!current) return null;
      return cardAfterSettlement({ taskId: current.taskId, cardId: current.card.id }, identity) ? current : null;
    });
    setClarification((current) => {
      if (!current) return null;
      return cardAfterSettlement({ taskId: activeTask.current, cardId: current.id }, identity) ? current : null;
    });
    refresh();
  }, [refresh]);

  const initialRef = useRef(initial);
  initialRef.current = initial;

  const refreshSoon = useCallback(() => {
    if (activeTask.current !== taskId || goneRef.current || pending.current !== null) return;
    if (catchUp.current !== null) window.clearTimeout(catchUp.current);
    catchUp.current = null;
    pending.current = window.setTimeout(() => {
      pending.current = null;
      refreshRef.current();
    }, 100);
  }, [taskId]);

  const settleQuestion = useCallback((questionId: string, status: DecisionStatus) => {
    localSettlements.current.set(questionId, status);
    setMessages((current) => applyRoomSettlements(current, localSettlements.current));
    setNeedsYouMessages((current) => current ? applyRoomSettlements(current, localSettlements.current) : current);
  }, []);

  const serves = roomServes({ members });
  const visibleSessions = useMemo(() => {
    const exact = sessions.filter((session) => session.task_id === taskId);
    return exact.length ? exact : sessions.filter((session) => !session.task_id);
  }, [sessions, taskId]);
  const executor = useMemo(() => {
    const tasks = [...visibleSessions].reverse().filter((session) => session.role === "task");
    const assigned = tasks.filter((session) => session.agent_id === task?.assigned_agent_id);
    const current = assigned.filter((session) => session.status !== "archived");
    const preferred = current.length ? current : assigned;
    const lead = preferred.find((session) => session.title === task?.title) ?? (preferred.length === 1 ? preferred[0] : preferred.find((session) => !session.attempt && !session.title)) ?? preferred[0];
    return lead ?? tasks.find((session) => session.status !== "archived") ?? tasks[0] ?? null;
  }, [visibleSessions, task?.assigned_agent_id, task?.title]);
  const reviewer = useMemo(() => [...visibleSessions].reverse().find((session) => session.role === "review") ?? null, [visibleSessions]);
  const visibleSessionIds = useMemo(() => new Set(visibleSessions.map((session) => session.id)), [visibleSessions]);
  const liveRun = useMemo(() => [...runs].reverse().find((run) => visibleSessionIds.has(run.session_id) && runIsLive(run)) ?? null, [runs, visibleSessionIds]);
  const scope = useMemo(
    () => roomScope(taskId, canonicalTask, members, task?.parts?.map((part) => part.id) ?? [], sessions),
    [taskId, canonicalTask, members, task?.parts, sessions],
  );
  const match = useCallback(
    (event: WorldEvent) =>
      roomEventNeedsRefresh(event) &&
      (roomEventMatches(scope, event) ||
        questEventTaskId(event) === taskId ||
        (!serves && !event.task_id && !event.session_id && event.agent_id === task?.assigned_agent_id && (event.type === "message.created" || event.type.startsWith("run.") || event.type.startsWith("session.")))),
    [scope, taskId, serves, task?.assigned_agent_id],
  );
  useWorldRefresh(refreshSoon, match);
  useEffect(() => {
    if (settlementTask.current !== taskId) {
      settlementTask.current = taskId;
      localSettlements.current.clear();
    }
    loadRequest.current++;
    detailLoader.invalidate();
    loading.current = null;
    again.current = false;
    if (pending.current !== null) window.clearTimeout(pending.current);
    pending.current = null;
    if (catchUp.current !== null) window.clearTimeout(catchUp.current);
    catchUp.current = null;
    goneRef.current = false;
    setGone(false);
    setFailed(null);
    setOptimisticMessages([]);
    const cachedPage = queryClient.getQueryData<QuestRoomPage>(qk.scoped(getWorldScopeTag()).questRoom(taskId));
    if (initialRef.current?.task.id === taskId) {
      applyPage(initialRef.current);
      seedQuestRoomCache(queryClient, getWorldScopeTag(), initialRef.current);
      catchUp.current = window.setTimeout(() => {
        catchUp.current = null;
        refreshRef.current();
      }, 2500);
    } else if (cachedPage?.task.id === taskId) {
      applyPage(cachedPage);
      refreshRef.current();
    } else {
      cursor.current = undefined;
      since.current = undefined;
      setClarification(null);
      setAnswerCard(null);
      refreshRef.current();
    }
    return () => {
      detailLoader.invalidate();
      loading.current = null;
      again.current = false;
      if (pending.current !== null) window.clearTimeout(pending.current);
      pending.current = null;
      if (catchUp.current !== null) window.clearTimeout(catchUp.current);
      catchUp.current = null;
    };
  }, [taskId, initialRequest, applyPage, detailLoader, queryClient]);

  useEffect(() => {
    const onEvent = (ev: Event) => {
      const e = (ev as CustomEvent<WorldEvent>).detail;
      if (!e || !ROOM_EVENTS.includes(e.type)) return;
      const settlement = roomEventSettlement(e, scope.canonicalTaskId);
      if (settlement) settleQuestion(settlement.questionId, settlement.status);
      setMessages((prev) => applyRoomSettlements(applyRoomEvent({ messages: prev, members: null }, e, scope.canonicalTaskId).messages, localSettlements.current));
      setMembers((prev) => applyRoomEvent<AgentMessage>({ messages: [], members: prev }, e, scope.canonicalTaskId).members ?? undefined);
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [scope.canonicalTaskId, settleQuestion]);

  const [steps, setSteps] = useState<Map<string, string>>(() => new Map());
  useEffect(() => {
    const ids = new Set(sessions.map((s) => s.id));
    const onEvent = (ev: Event) => {
      const e = (ev as CustomEvent<WorldEvent>).detail;
      const text = typeof e?.payload?.text === "string" ? e.payload.text.trim() : "";
      if (e?.type !== "agent.progress" || !e.session_id || !ids.has(e.session_id) || !text) return;
      setSteps((prev) => (prev.get(e.session_id!) === text ? prev : new Map(prev).set(e.session_id!, text)));
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [sessions]);

  const [progress, setProgress] = useState<(Progress & { runId: string }) | null>(null);
  const progressTick = useRef(0);
  const liveRunId = liveRun?.id ?? null;
  const liveRunSessionId = liveRun?.session_id ?? null;
  const liveRunKind = liveRun?.kind ?? null;
  useEffect(() => {
    if (!liveRunId || !liveRunSessionId || !liveRunKind) {
      setProgress(null);
      return;
    }
    setProgress((current) => current?.runId === liveRunId ? current : null);
    const onEvent = (ev: Event) => {
      const e = (ev as CustomEvent<WorldEvent>).detail;
      if (e.run_id ? e.run_id !== liveRunId : e.session_id !== liveRunSessionId) return;
      const p = e.payload ?? {};
      const stepText = (e.type === "agent.progress" || e.type === "run.activity") && typeof p.text === "string" ? p.text.trim() : "";
      if (stepText && (!p.run_kind || p.run_kind === liveRunKind)) {
        setProgress({ runId: liveRunId, text: stepText, at: Date.now() });
        if (Date.now() - progressTick.current > 3000) {
          progressTick.current = Date.now();
          setTick((n) => n + 1);
        }
      }
    };
    window.addEventListener("world-event", onEvent);
    const poll = window.setInterval(() => {
      if (!document.hidden) setTick((n) => n + 1);
    }, LIVE_STEPS_MS);
    return () => {
      window.removeEventListener("world-event", onEvent);
      window.clearInterval(poll);
    };
  }, [liveRunId, liveRunSessionId, liveRunKind]);

  const stopReason = useMemo(() => {
    if (task?.status !== "failed") return null;
    const last = [...events].reverse().find((e) => /^(task\.finished|run\.failed|run\.timed_out)$/.test(e.type) && str(e.payload?.cause));
    if (!last) return null;
    const p = last.payload ?? {};
    return { label: causeLabel(str(p.cause)), reason: str(p.reason), retried: Boolean(p.auto_retried) };
  }, [events, task?.status]);
  const clarifying = useMemo(() => new Set(sessions.filter((s) => s.plan_state === "clarifying").map((s) => s.id)), [sessions]);
  const board = useMemo(
    () => buildBoard(messages, { status: task?.status, clarifying, lead: task?.assigned_agent_id, needsYouMessages }),
    [messages, task?.status, clarifying, task?.assigned_agent_id, needsYouMessages],
  );
  const needsYou = !!task && questNeedsYou({ ...task, decisions: board.summary });
  useEffect(() => {
    if (!optimisticMessages.length) return;
    const now = Date.now();
    let soonest = 15_000;
    for (const item of optimisticMessages) {
      const created = Date.parse(item.createdAt);
      const remaining = Number.isFinite(created) ? Math.max(0, created + 15_000 - now) : 15_000;
      if (remaining < soonest) soonest = remaining;
    }
    const timer = window.setTimeout(() => {
      setOptimisticMessages((prev) =>
        reconcileOptimisticSends(prev, messagesRef.current, {
          meId,
          normalizeBody: (body) => withoutQuestLink(body, taskId),
          nowMs: Date.now(),
        }),
      );
    }, soonest + 50);
    return () => window.clearTimeout(timer);
  }, [optimisticMessages, meId, taskId]);
  const displayMessages = useMemo(() => {
    if (!optimisticMessages.length) return messages;
    return [...messages, ...optimisticMessages.map((item) => item.message)];
  }, [messages, optimisticMessages]);
  const entries = useMemo(() => {
    if (task && task.id !== taskId) return [];
    const deliveredEvents = deliveredCompletionEvents(displayMessages, events, taskId);
    const startMarks = [
      ...events.filter((e) => e.type === "task.started").map((e) => ({ agentId: e.agent_id ?? null, at: e.created_at })),
      ...displayMessages.filter((m) => m.meta?.kind === "quest" && m.meta.status === "started").map((m) => ({ agentId: m.agent_id, at: m.created_at })),
    ];
    const list: Entry[] = [
      ...displayMessages
        .filter((m) => m.id !== clarification?.id && !board.folded.has(m.id) && kindOf(m) !== "question")
        .map((m) => ({ kind: "message" as const, at: m.created_at, key: `m${m.id}`, message: m })),
      ...board.threads.map((t) => ({ kind: "thread" as const, at: t.question.created_at, key: `q${t.question.id}`, thread: t })),
      ...events
        .filter((e) => !QUIET_EVENTS.test(e.type) && e.type !== "deadline.updated" && (e.type !== "reasoning.updated" || Boolean(e.payload?.switched)))
        .map((e) => ({ kind: "event" as const, at: e.created_at, key: `e${e.seq}`, event: e, deliveredSummary: deliveredEvents.has(e.seq) })),
      ...runs.filter((r) => r.kind !== "turn").map((r) => ({ kind: "run" as const, at: runAnchor(r, startMarks), key: `r${r.id}`, run: r })),
    ];
    const time = (at: string) => {
      const ms = Date.parse(at);
      return Number.isFinite(ms) ? ms : 0;
    };
    return list.map((entry, index) => ({ entry, index, ms: time(entry.at) })).sort((a, b) => a.ms - b.ms || a.index - b.index).map(({ entry }) => entry);
  }, [displayMessages, events, runs, board, task, taskId, clarification?.id]);

  const endRef = useRef<HTMLDivElement>(null);
  const tailKey = clarification ? `c${clarification.id}` : entries.length ? entries[entries.length - 1].key : undefined;
  const { unseen, away, jump, stick } = useFollowBottom(endRef, tailKey, taskId);

  const main = task?.assigned_agent_id ? byId.get(task.assigned_agent_id) : undefined;
  const { context: mainContext, loading: mainContextLoading } = useAgentContext(main?.id ?? "", Boolean(main?.id), task?.status ?? "");
  const owner = !!main && !!meId && main.owner_user_id === meId;
  const taskOwner = !!meId && task?.user_id === meId;
  const canManageAgent = viewerRole === "admin" || (viewerRole === "write" && owner);
  const canEditReasoning = !rail?.readOnly && (canManageAgent || taskOwner);
  const canonicalLead = members?.find((member) => member.default && member.member_kind === "agent" && member.role === "lead")?.member_id;
  const roomOwnerId = members?.find((member) => member.default && member.member_kind === "person" && member.role === "owner")?.member_id ?? (canonicalLead ? byId.get(canonicalLead)?.owner_user_id : undefined) ?? main?.owner_user_id ?? null;
  const roomOwner = !!meId && roomOwnerId === meId;
  const roomReady = serves && !!task?.assigned_agent_id;
  const helperLabel = useCallback(
    (s: SessionBrief) => {
      if (s.role === "review") return "Reviewer";
      if (s.role !== "task") return ROLE_LABEL[s.role] ?? s.role;
      if (s.id === executor?.id) return "Lead";
      if (s.attempt) return `Attempt ${s.attempt}`;
      if (s.title && s.title !== task?.title) return s.title;
      return "Collaborator";
    },
    [executor?.id, task?.title],
  );
  const crewMembers = useMemo(() => {
    const current = members ?? [];
    const sessionIds = new Set(current.filter((member) => member.member_kind === "session").map((member) => member.member_id));
    const lead = task?.assigned_agent_id && !current.some((member) => member.member_kind === "agent" && member.member_id === task.assigned_agent_id)
      ? [{ member_kind: "agent" as const, member_id: task.assigned_agent_id, role: "lead" as const, name: byId.get(task.assigned_agent_id)?.name ?? "Agent", default: true }]
      : [];
    const sessionMembers = visibleSessions
      .filter((session) => session.role !== "main" && !sessionIds.has(session.id))
      .map((session) => ({ member_kind: "session" as const, member_id: session.id, role: "helper" as const, name: byId.get(session.agent_id)?.name ?? "Agent", default: true }));
    return [...current, ...lead, ...sessionMembers];
  }, [members, visibleSessions, task?.assigned_agent_id, byId]);
  const crew = useMemo(
    () => crewOf({ members: crewMembers, sessions, agents: byId, lead: task?.assigned_agent_id, threads: board.all, sessionLabel: helperLabel, awaitsPlan: sessionAwaitsPlan }),
    [crewMembers, sessions, byId, task?.assigned_agent_id, board.all, helperLabel],
  );
  const crewStripEntries = useMemo(
    () => crew
      .filter((entry) => entry.kind !== "agent" || entry.agentId !== task?.assigned_agent_id || !crew.some((candidate) => candidate.sessionId === executor?.id && candidate.agentId === entry.agentId))
      .map((entry) => {
        const session = entry.sessionId ? visibleSessions.find((candidate) => candidate.id === entry.sessionId) : null;
        return session ? { ...entry, detail: `${helperLabel(session)} · ${crewStateText(entry.state)}` } : entry;
      })
      .sort((a, b) => {
        const aLead = a.sessionId === executor?.id ? 0 : a.kind === "agent" && a.agentId === task?.assigned_agent_id ? 1 : 2;
        const bLead = b.sessionId === executor?.id ? 0 : b.kind === "agent" && b.agentId === task?.assigned_agent_id ? 1 : 2;
        return aLead - bLead;
      }),
    [crew, visibleSessions, helperLabel, task?.assigned_agent_id, executor?.id],
  );
  const leadCrewEntry = crewStripEntries.find((entry) => entry.sessionId === executor?.id) ?? crewStripEntries.find((entry) => entry.agentId === task?.assigned_agent_id) ?? null;
  const stats = useMemo(() => crewStats(crew, board, sessions, decisionSummary), [crew, board, sessions, decisionSummary]);
  const showSide = board.threads.length > 0 || (!!asking && asking !== "off") || sessions.filter((s) => s.role === "task").length > 1;
  const askerOf = useCallback(
    (thread: Thread<AgentMessage>) => {
      if (thread.question.author_kind === "user") return thread.question.author_user_id === meId ? "You" : "Someone in the room";
      const session = sessions.find((s) => s.id === thread.question.asked_by_session);
      const agent = session ? byId.get(session.agent_id) : byId.get(thread.question.author_agent_id ?? "");
      if (session && (session.agent_id === task?.assigned_agent_id || !agent)) return helperLabel(session);
      return agent?.name ?? "A helper";
    },
    [sessions, byId, task?.assigned_agent_id, helperLabel, meId],
  );
  const askerAgentOf = (thread: Thread<AgentMessage>) => {
    const session = sessions.find((s) => s.id === thread.question.asked_by_session);
    return byId.get(session?.agent_id ?? thread.question.author_agent_id ?? "");
  };
  const leadName = main?.name ?? "the agent";
  const answerRoomCard = useCallback(
    async (card: AgentMessage, text: string) => {
      try {
        const sent = await worldApi.send(card.agent_id, text, [], undefined, card.id, undefined, scope.canonicalTaskId);
        setMessages((prev) => mergeRoomMessages(prev, [sent]));
        refreshSoon();
        return true;
      } catch {
        return false;
      }
    },
    [scope.canonicalTaskId, refreshSoon],
  );
  const answerQuestion = useCallback(
    async (questionId: string, text: string) => {
      try {
        await roomApi.answer(questionId, text);
        refreshSoon();
        return null;
      } catch (error) {
        return error instanceof WorldApiError ? error.message : "Not sent. Try again.";
      }
    },
    [refreshSoon],
  );
  const parkingRequests = useRef(new Map<string, Promise<string | null>>());
  const [parking, setParking] = useState<Set<string>>(() => new Set());
  const park = useCallback(
    (questionId: string) => {
      const pending = parkingRequests.current.get(questionId);
      if (pending) return pending;
      setParking((current) => new Set(current).add(questionId));
      const request = roomApi
        .park(questionId)
        .then(({ todo_id }) => {
          settleQuestion(questionId, "parked");
          refreshSoon();
          return todo_id;
        })
        .catch(() => null)
        .finally(() => {
          parkingRequests.current.delete(questionId);
          setParking((current) => {
            const next = new Set(current);
            next.delete(questionId);
            return next;
          });
        });
      parkingRequests.current.set(questionId, request);
      return request;
    },
    [refreshSoon, settleQuestion],
  );
  const changeDecision = useCallback(
    async (thread: Thread<AgentMessage>, text: string) => {
      const recipient = thread.question.agent_id.trim();
      if (!recipient) return "No agent owns this question.";
      try {
        const target = decisionTarget(thread);
        const sent = await worldApi.send(recipient, text, [], undefined, undefined, undefined, scope.canonicalTaskId, undefined, {
          text: pairQuote(thread, askerOf(thread)).slice(0, 2000),
          label: `Decision in task "${task?.title ?? ""}"`.slice(0, 120),
          source: `msg:${target}`,
        }, target);
        setMessages((prev) => mergeRoomMessages(prev, [sent]));
        refreshSoon();
        return null;
      } catch (error) {
        return error instanceof WorldApiError ? error.message : "Not sent. Try again.";
      }
    },
    [scope.canonicalTaskId, task?.title, askerOf, refreshSoon],
  );
  const [narrowTab, setNarrowTab] = useState<"room" | "details">("room");
  const [roomView, setRoomView] = useState<RoomView>("timeline");
  const [participantFocus, setParticipantFocus] = useState<string | null>(null);
  useEffect(() => {
    setNarrowTab("room");
    setRoomView("timeline");
  }, [taskId]);
  const feedRef = useRef<HTMLDivElement>(null);
  const [pendingTimelineJump, setPendingTimelineJump] = useState<string | null>(null);
  useEffect(() => setPendingTimelineJump(null), [taskId]);
  const jumpTo = (questionId: string) => {
    const target = threadOf(board, questionId)?.question.id ?? questionId;
    setParticipantFocus(null);
    setPendingTimelineJump(target);
    setNarrowTab("room");
    setRoomView("timeline");
  };
  useEffect(() => {
    if (roomView !== "timeline" || narrowTab !== "room" || !pendingTimelineJump) return;
    const el = feedRef.current?.querySelector(`[data-message-id="${CSS.escape(pendingTimelineJump)}"]`);
    if (!el) return;
    setPendingTimelineJump(null);
    scrollWithin(el, { block: "center", smooth: true });
    setFlash(pendingTimelineJump);
  }, [roomView, narrowTab, entries.length, pendingTimelineJump]);
  const [flash, setFlash] = useState<string | null>(null);
  const focused = useRef<string | null>(null);
  useEffect(() => {
    const request = focus ? `${taskId}:${focus}:${initialRequest ?? 0}` : null;
    if (!focus || focused.current === request) return;
    if (focus === "reasoning") {
      focused.current = request;
      setParticipantFocus(null);
      setNarrowTab("room");
      setRoomView("reasoning");
      return;
    }
    const target = threadOf(board, focus)?.question.id ?? focus;
    focused.current = request;
    setParticipantFocus(null);
    setPendingTimelineJump(target);
    setNarrowTab("room");
    setRoomView("timeline");
  }, [taskId, focus, initialRequest, board]);
  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), 2400);
    return () => window.clearTimeout(timer);
  }, [flash]);
  const [roomNote, setRoomNote] = useState<string | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [wide, setWide] = useState(false);
  const [inspectorOpen, setInspectorOpen] = useState(() => {
    if (typeof window === "undefined") return true;
    try {
      return window.localStorage.getItem("world.questRoom.details") !== "closed";
    } catch {
      return true;
    }
  });
  const [briefOpen, setBriefOpen] = useState(false);
  const toggleInspector = () => {
    setInspectorOpen((was) => {
      const next = !was;
      try {
        window.localStorage.setItem("world.questRoom.details", next ? "open" : "closed");
      } catch {}
      return next;
    });
  };
  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const measure = () => {
      const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
      setWide(el.clientWidth >= 56 * rem);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (wide) setNarrowTab("room");
  }, [wide]);
  const removeMember = async (entry: { kind: string; id: string; name: string }) => {
    if (entry.kind !== "agent" && entry.kind !== "person") return;
    try {
      await roomApi.removeMember(scope.canonicalTaskId, entry.kind, entry.id);
      setMembers((prev) => prev?.filter((m) => !(m.member_kind === entry.kind && m.member_id === entry.id)));
      setRoomNote(`${entry.name} left the room.`);
    } catch (error) {
      setRoomNote(error instanceof WorldApiError ? error.message : "Could not remove them.");
    }
  };

  const allTargets = useMemo(() => {
    const list: ComposerTarget[] = [];
    if (roomReady) list.push({ value: "room", label: "Room", hint: "everyone here can follow along" });
    if (executor && executor.status !== "archived") {
      const name = byId.get(executor.agent_id)?.name ?? "the builder";
      list.push({ value: executor.id, label: executor.running ? `Steer ${name}` : `Continue with ${name}`, hint: executor.running ? "joins the work in progress" : "continues this task session" });
    }
    if (reviewer && reviewer.status !== "archived") {
      const name = byId.get(reviewer.agent_id)?.name ?? "the reviewer";
      list.push({ value: reviewer.id, label: `Ask ${name}`, hint: "review session" });
    }
    for (const session of visibleSessions) {
      if (session.status === "archived" || session.id === executor?.id || session.id === reviewer?.id || (session.role !== "task" && session.role !== "review")) continue;
      const name = byId.get(session.agent_id)?.name ?? helperLabel(session);
      list.push({ value: session.id, label: session.running ? `Steer ${name}` : `Continue with ${name}`, hint: helperLabel(session) });
    }
    if (main) list.push({ value: "main", label: `Message ${main.name}`, hint: "main conversation, with this task linked" });
    if (roomReady) {
      for (const entry of crew) {
        if (entry.kind !== "agent" || entry.id === main?.id || !byId.has(entry.id)) continue;
        list.push({ value: `ask:${entry.id}`, label: `Ask ${entry.name}`, hint: "their answer shows here" });
      }
    }
    return list;
  }, [roomReady, executor, reviewer, visibleSessions, main, byId, crew, helperLabel]);
  const targets = useMemo(
    () => (rail && !owner ? allTargets.filter((target) => target.value === "room" || target.value.startsWith("ask:")) : allTargets),
    [rail, owner, allTargets],
  );
  const [composerFocus, setComposerFocus] = useState<ComposerFocus | null>(null);
  const focusedCrew = participantFocus ? crew.find((entry) => entry.key === participantFocus) ?? null : null;
  const visibleEntries = useMemo(() => {
    if (!focusedCrew) return entries;
    return entries.filter((entry) => {
      const sessionId = focusedCrew.sessionId;
      const agentId = focusedCrew.agentId;
      const personId = focusedCrew.kind === "person" ? focusedCrew.id : null;
      if (entry.kind === "run") return sessionId ? entry.run.session_id === sessionId : !!agentId && entry.run.agent_id === agentId;
      if (entry.kind === "event") return sessionId && entry.event.session_id ? entry.event.session_id === sessionId : !!agentId && entry.event.agent_id === agentId;
      if (entry.kind === "thread") return sessionId && entry.thread.question.asked_by_session ? entry.thread.question.asked_by_session === sessionId : (!!agentId && entry.thread.question.author_agent_id === agentId) || (!!personId && entry.thread.question.author_user_id === personId);
      const messageSession = entry.message.session_id ?? entry.message.meta?.session_id;
      return sessionId && messageSession ? messageSession === sessionId : (!!agentId && entry.message.author_agent_id === agentId) || (!!personId && entry.message.author_user_id === personId);
    });
  }, [entries, focusedCrew]);
  const focusCrew = (key: string) => {
    setParticipantFocus((current) => current === key ? null : key);
    setNarrowTab("room");
    setRoomView("timeline");
  };
  const steerCrew = (entry: CrewEntry) => {
    const value = entry.sessionId ?? (entry.agentId === main?.id ? "main" : entry.agentId ? `ask:${entry.agentId}` : "room");
    setComposerFocus({ value, nonce: Date.now() });
  };
  const canSteerCrew = (entry: CrewEntry) => {
    if (!entry.sessionId && !entry.agentId) return false;
    const value = entry.sessionId ?? (entry.agentId === main?.id ? "main" : entry.agentId ? `ask:${entry.agentId}` : "room");
    return targets.some((target) => target.value === value);
  };
  const [note, setNote] = useState<string | null>(null);

  const [resuming, setResuming] = useState(false);
  const [resumeOpen, setResumeOpen] = useState(false);
  const [resumeNote, setResumeNote] = useState<string | null>(null);
  const resumeState = !liveRun && task?.resume ? task.resume : null;
  const resumable = !!resumeState?.can;
  const resume = async () => {
    if (goneRef.current || resuming) return;
    setResuming(true);
    setResumeNote(null);
    try {
      const outcome = await worldApi.resumeQuest(taskId);
      if (goneRef.current) return;
      setResumeNote(outcome.result === "resumed" ? "Picking the task back up." : `${main?.name ?? "The agent"} is opening a fresh session to carry on.`);
      refresh();
    } catch (error) {
      if (!goneRef.current) setResumeNote(error instanceof WorldApiError ? error.message : "Could not resume the task.");
    } finally {
      setResuming(false);
    }
  };

  const [cancellingWait, setCancellingWait] = useState(false);
  const activeWait = !liveRun ? task?.active_wait ?? null : null;
  const cancelWait = async () => {
    if (goneRef.current || cancellingWait || !activeWait) return;
    setCancellingWait(true);
    setNote(null);
    try {
      await worldApi.cancelQuestWait(taskId);
      if (goneRef.current) return;
      setNote("Cancelled the condition wait.");
      refresh();
    } catch (error) {
      if (!goneRef.current) setNote(error instanceof WorldApiError ? error.message : "Could not cancel the wait.");
    } finally {
      setCancellingWait(false);
    }
  };
  const [stopping, setStopping] = useState<"step" | "run" | null>(null);
  const stop = async (mode: "step" | "run") => {
    if (goneRef.current || !liveRun || liveRun.status !== "running" || stopping) return;
    if (mode === "run" && !(await confirmAction("Stop this run? The work so far stays, and it can be resumed later.", { action: "Stop run", danger: true }))) return;
    setStopping(mode);
    try {
      await worldApi.stopRun(liveRun.id, mode);
      if (goneRef.current) return;
      setNote(mode === "step" ? "Stopping the current step. It carries on with the rest." : "Stopping the run.");
      refresh();
    } catch (error) {
      if (!goneRef.current) setNote(error instanceof Error ? error.message : "Could not stop it.");
    } finally {
      setStopping(null);
    }
  };

  const [withdrawing, setWithdrawing] = useState<string | null>(null);
  const withdraw = async (run: RoomRun) => {
    if (run.status !== "queued" || withdrawing) return;
    if (!(await confirmAction("Withdraw this waiting run? It will not start.", { action: "Withdraw", danger: true }))) return;
    const previousRuns = runs;
    setWithdrawing(run.id);
    setRuns((prev) => prev.filter((item) => item.id !== run.id));
    try {
      await worldApi.withdrawRun(run.id);
      setNote("Withdrew the waiting run.");
      refresh();
    } catch (error) {
      setRuns(previousRuns);
      setNote(error instanceof Error ? error.message : "Could not withdraw it.");
    } finally {
      setWithdrawing(null);
    }
  };
  const nowText = useMemo(() => {
    if (!liveRun) return null;
    const who = byId.get(liveRun.agent_id)?.name ?? "The agent";
    if (liveRun.status === "queued") return liveRun.waiting_for === "disk" ? `${who} is waiting for disk space on its device` : `${who} is waiting for a free slot`;
    return (progress?.runId === liveRun.id ? progress.text : null) ?? `${who} is ${liveRun.kind === "review" ? "reviewing" : "working"}`;
  }, [liveRun, progress, byId]);

  const cost = sessions.reduce((n, s) => n + s.cost_usd, 0);
  const tokens = sessions.reduce((n, s) => n + s.tokens, 0);
  const inputTokens = sessions.reduce((n, s) => n + s.input_tokens, 0);
  const cachedInputTokens = sessions.reduce((n, s) => n + s.cached_input_tokens, 0);
  const usage = formatUsage(cost, tokens, false, { inputTokens, cachedInputTokens });
  const openClarification = [...messages]
    .reverse()
    .find((message) => message.meta?.clarification && !messages.some((answer) => answer.meta?.answers === message.id));
  const canAnswerClarification = !!clarification && !!meId;
  const heldAnswerCard = answerCard?.taskId === taskId ? answerCard.card : null;
  const workshopSession = executor ?? reviewer;
  const [workspaceId, setWorkspaceId] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    setWorkspaceId(null);
    void reportsApi.list({ kind: "canvas", limit: 100 }).then((reports) => {
      if (current) setWorkspaceId(reports.find((report) => report.task_id === taskId)?.id ?? null);
    }).catch(() => {});
    return () => {
      current = false;
    };
  }, [taskId]);
  const outputCards = useMemo(() => events.flatMap((event) => eventCards(event).map((card, index) => ({ ...withTaskVerifyCommand(card, task?.verify_command), key: `${event.seq}:${index}` }))), [events, task?.verify_command]);
  const hasReportSummary = outputCards.some((card) => card.kind === "report" && str(card.data?.summary));
  const showResultFallback = Boolean(task?.result_content && !hasReportSummary);
  const changeEvents = useMemo(() => events.filter((event) => isGithubEvent(event.type) || event.type === "task.merged" || event.type === "task.ci_failed" || event.type === "task.review_feedback"), [events]);
  const sideColumn = (
    <>
      <CrewCard stats={stats} crew={crewStripEntries} byId={byId} sessions={sessions} progress={steps} handles={handles} onOpenAgent={onOpenAgent} />
      <section aria-label="Decisions">
        <p className="mb-1.5 flex items-center gap-1.5 text-w-xs font-semibold text-w-muted">
          <Scales size={14} weight="duotone" /> Decisions{board.decisions.length ? ` (${board.decisions.length})` : ""}
        </p>
        <DecisionsList decisions={board.decisions} askerOf={askerOf} lead={leadName} canAct={owner} onJump={jumpTo} onChange={changeDecision} />
      </section>
    </>
  );
  const browserFeature = useFeature("browser");
  const [linkCopied, copyLink] = useCopy();

  const timelineDecisionCard = useCallback(
    (e: WorldEvent) => {
      if (e.type !== "attention.requested") return null;
      return (
        board.needsYou.find((item) => {
          const msgId = str(e.payload?.message_id);
          if (msgId && item.id === msgId) return true;
          return Boolean(e.agent_id && item.agent_id === e.agent_id);
        }) ?? (board.needsYou.length === 1 ? board.needsYou[0] : null)
      );
    },
    [board.needsYou],
  );
  const inlineDecisionIds = useMemo(() => {
    const ids = new Set<string>();
    for (const entry of entries) {
      if (entry.kind !== "event") continue;
      const card = timelineDecisionCard(entry.event);
      if (card) ids.add(card.id);
    }
    return ids;
  }, [entries, timelineDecisionCard]);
  const stripNeedsYou = useMemo(
    () => board.needsYou.filter((item) => !inlineDecisionIds.has(item.id)),
    [board.needsYou, inlineDecisionIds],
  );

  const feedLoading = (!task || task.id !== taskId) && !gone && !failed;
  const feedList = (
    <StateReveal stateKey={feedLoading ? "loading" : failed ? "error" : "ready"} className="space-y-3">
      {failed && <p className="text-w-sm text-w-danger">{failed}</p>}
      {feedLoading && <ChatSkeleton rows={3} label="Opening the room" className="px-0" />}
      {task && task.id === taskId && entries.length === 0 && !clarification && (
        <EmptyState
          size="lg"
          icon={Hourglass}
          title="Nothing has happened on this task yet"
          description="Messages, agent runs, reasoning, and reviews will appear here as work gets underway."
        />
      )}
      {focusedCrew && visibleEntries.length === 0 && <ListEmpty>{focusedCrew.name} has no timeline entries in this task yet.</ListEmpty>}
      {visibleEntries.map((entry, i) => {
        const previous = visibleEntries[i - 1]?.at;
        const divider = <DayDivider at={entry.at} previous={previous} />;
        if (entry.kind === "message")
          return (
            <div key={entry.key}>
              {divider}
              <MessageRow message={entry.message} taskId={taskId} meId={meId} byId={byId} members={members} handles={handles} onOpenAgent={onOpenAgent} onOpenSession={(id) => onOpenSession(id, entry.message.agent_id)} />
            </div>
          );
        if (entry.kind === "thread")
          return (
            <div key={entry.key}>
              {divider}
              <QuestionThread
                highlighted={flash === entry.thread.question.id}
                byId={byId}
                members={members}
                thread={entry.thread}
                asker={askerOf(entry.thread)}
                askerAgent={askerAgentOf(entry.thread)}
                lead={leadName}
                canAct={owner}
                canAnswer={rail ? owner || rail.canAnswer : undefined}
                handles={handles}
                onOpenAgent={onOpenAgent}
                onChange={changeDecision}
                onAnswer={answerQuestion}
                onPark={park}
                parking={parking.has(entry.thread.question.id)}
                questTitle={task?.title ?? "this task"}
              />
            </div>
          );
        if (entry.kind === "event") {
          const e = entry.event;
          const eventAgent = e.agent_id ? byId.get(e.agent_id) : undefined;
          const who = eventAgent?.name || "Someone";
          const cards = eventCards(e, entry.deliveredSummary).map((card) => withTaskVerifyCommand(card, task?.verify_command));
          const pendingCard = timelineDecisionCard(e);
          const pendingThread = pendingCard ? board.all.find((t) => t.card?.id === pendingCard.id) ?? null : null;
          const canAnswerEvent = Boolean(
            pendingCard &&
              !rail?.readOnly &&
              meId &&
              byId.get(pendingCard.agent_id)?.owner_user_id === meId,
          );
          return (
            <div key={entry.key} className="space-y-2">
              {divider}
              <TimelineEventRow
                event={e}
                who={who}
                agent={eventAgent}
                pendingCard={pendingCard}
                pendingThread={pendingThread}
                canAnswer={canAnswerEvent}
                parking={pendingThread ? parking.has(pendingThread.question.id) : false}
                handles={handles}
                onAnswer={answerRoomCard}
                onPark={park}
                onOpenAgent={onOpenAgent}
              />
              {cards.map((card, j) => (
                <div key={j} className="w-full">
                  <ReportCard card={card} handles={handles} onOpenAgent={onOpenAgent} />
                </div>
              ))}
            </div>
          );
        }
        const session = sessions.find((s) => s.id === entry.run.session_id);
        if (!session) return null;
        return (
          <div key={entry.key}>
            {divider}
            <RunCard
              run={entry.run}
              session={session}
              agent={byId.get(entry.run.agent_id)}
              handles={handles}
              onOpenAgent={onOpenAgent}
              progress={entry.run.id === liveRunId && progress?.runId === liveRunId ? progress : null}
              tick={runIsLive(entry.run) ? tick : -1}
              onWithdraw={entry.run.status === "queued" && entry.run.kind !== "turn" ? () => void withdraw(entry.run) : undefined}
              withdrawing={withdrawing === entry.run.id}
              onStopStep={entry.run.id === liveRunId && entry.run.status === "running" && (entry.run.kind === "task" || entry.run.kind === "followup") ? () => void stop("step") : undefined}
              onStopRun={entry.run.id === liveRunId && entry.run.status === "running" ? () => void stop("run") : undefined}
              stopping={entry.run.id === liveRunId ? stopping : null}
            />
          </div>
        );
      })}
      {clarification && (
        <div className="w-full rounded-xl border-2 border-w-teal bg-w-aqua/50 px-3 py-2.5">
          <p className="text-w-xs font-semibold text-w-link">Your answer is needed before this task continues</p>
          <div className="mt-1 text-w-sm text-w-text">
            <RichText text={clarification.body} handles={handles} onOpenAgent={onOpenAgent} />
          </div>
        </div>
      )}
      <div ref={endRef} />
    </StateReveal>
  );
  const composerBody = (
    <>
      {heldAnswerCard && meId && (
        <div hidden={!canAnswerClarification || clarification?.id !== heldAnswerCard.id}>
          <ClarificationComposer key={`${taskId}:${heldAnswerCard.id}`} taskId={taskId} card={heldAnswerCard} onSettled={settleClarification} />
        </div>
      )}
      {clarification && !meId && <p className="text-w-xs text-w-muted">Loading who can answer this question...</p>}
      <QuestComposer
        key={taskId}
        taskId={taskId}
        canonicalTaskId={scope.canonicalTaskId}
        targets={targets}
        executor={executor}
        main={main}
        roomReady={roomReady}
        crew={crew}
        byId={byId}
        hidden={!!clarification}
        ready={!!task && task.id === taskId}
        focusTarget={composerFocus}
        refresh={refresh}
        stick={stick}
        onOptimisticSend={(clientId, body, targetAgentId, roomOnly) => {
          const createdAt = new Date().toISOString();
          const optimistic: AgentMessage = {
            id: clientId,
            agent_id: targetAgentId,
            session_id: null,
            author_kind: "user",
            author_user_id: meId,
            author_agent_id: null,
            session_role: null,
            body,
            kind: "chat",
            meta: roomOnly ? { room_only: true } : null,
            created_at: createdAt,
          };
          setOptimisticMessages((prev) => [
            ...prev,
            {
              clientId,
              targetKey: taskId,
              body,
              createdAt,
              status: "sending",
              knownIds: new Set(messagesRef.current.map((m) => m.id)),
              message: optimistic,
            },
          ]);
        }}
        onConfirmOptimisticSend={(clientId, confirmedId) => {
          setOptimisticMessages((prev) => {
            const marked = markOptimisticSendConfirmed(prev, clientId, confirmedId, Date.now());
            return reconcileOptimisticSends(marked, messagesRef.current, {
              meId,
              normalizeBody: (body) => withoutQuestLink(body, taskId),
              nowMs: Date.now(),
            });
          });
        }}
        onRollbackOptimisticSend={(clientId) => {
          setOptimisticMessages((prev) => removeOptimisticSend(prev, clientId));
        }}
      />
      {note && <p className="text-w-xs text-w-text2">{note}</p>}
      {task?.pr_url && (
        <a href={task.pr_url} target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-1 text-w-xs text-w-link underline sm:hidden">
          Open the PR <ArrowSquareOut size={10} weight="bold" />
        </a>
      )}
    </>
  );
  const [railJump, setRailJump] = useState<string | null>(null);
  const railTab = rail?.tab;
  useEffect(() => {
    if (!railJump || railTab !== "room") return;
    const target = threadOf(board, railJump)?.question.id ?? railJump;
    const el = feedRef.current?.querySelector(`[data-message-id="${CSS.escape(target)}"]`);
    setRailJump(null);
    if (!el) return;
    scrollWithin(el, { block: "center", smooth: true });
    setFlash(target);
  }, [railJump, railTab, board]);

  if (rail) {
    const openDecision = (questionId: string) => {
      rail.onTab("room");
      setRailJump(questionId);
    };
    return (
      <section aria-label="Task room" className="flex min-h-0 flex-1 flex-col">
        <div className="shrink-0 border-b border-w-line px-3 py-2">
          <div className="flex items-center gap-1.5 text-w-xs font-semibold text-w-muted">
            <span>Task room</span>
            {task && <StatusBadge status={task.status} size={11} />}
          </div>
          <div className="mt-0.5 flex items-center gap-2">
            <h3 className="min-w-0 flex-1 truncate text-w-base font-semibold text-w-strong">{gone ? "Task unavailable" : task?.title ?? <span className="inline-block motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]"><Shimmer>Opening the room</Shimmer></span>}</h3>
            {!gone && (
              <button type="button" onClick={rail.onOpenFull} title="Open the full task room" aria-label="Open the full task room" className={ICON_BTN}>
                <ArrowSquareOut size={14} weight="bold" />
              </button>
            )}
          </div>
          {nowText && (
            <p className="mt-1 truncate text-w-xs text-w-link" role="status" aria-live="polite">
              <Shimmer>{nowText}</Shimmer>
            </p>
          )}
        </div>
        <div className={cn("relative flex min-h-0 flex-1 flex-col", rail.tab !== "room" && "hidden")}>
          <div ref={feedRef} className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
            {feedList}
          </div>
          <DayPill endRef={endRef} />
          {!gone && <NewMessagesPill show={unseen} away={away} onClick={jump} />}
        </div>
        {rail.tab === "room" && !gone && (
          <div className="shrink-0 space-y-2 border-t-2 border-w-line bg-w-card/70 px-3 py-2.5">
            {rail.readOnly ? (
              <p className="text-w-xs text-w-text2">You can read this room. Ask the board owner for edit access to post here.</p>
            ) : (
              composerBody
            )}
          </div>
        )}
        {rail.tab === "decisions" && (
          <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
            {failed && <p className="mb-2 text-w-sm text-w-danger">{failed}</p>}
            <DecisionsList decisions={board.decisions} askerOf={askerOf} lead={leadName} canAct={owner} onJump={openDecision} onChange={changeDecision} />
          </div>
        )}
        {rail.tab === "summary" && (
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-3 py-3">
            {failed && <p className="text-w-sm text-w-danger">{failed}</p>}
            {!gone && board.needsYou.length > 0 && (
              <section aria-label="Needs you" className="space-y-2">
                <h3 className="text-w-xs font-semibold text-w-alert">Needs you</h3>
                <NeedsYouStrip items={board.needsYou} threads={board.all} byId={byId} meId={rail.readOnly ? null : meId} focus={focus} onAnswer={answerRoomCard} onPark={park} parking={parking} onOpenAgent={onOpenAgent} handles={handles} />
              </section>
            )}
            {!gone && (
              <section aria-label="People" className="space-y-2">
                <h3 className="text-w-xs font-semibold text-w-muted">People</h3>
                <CrewCard stats={stats} crew={crewStripEntries} byId={byId} sessions={sessions} progress={steps} handles={handles} onOpenAgent={onOpenAgent} />
                <MembersBar crew={crewStripEntries} byId={byId} canRemove={false} onOpenAgent={onOpenAgent} onOpenSession={onOpenSession} onRemove={() => {}} />
              </section>
            )}
            {!gone && (
              <section aria-label="Decisions" className="space-y-2">
                <h3 className="text-w-xs font-semibold text-w-muted">Decisions</h3>
                {board.decisions.length > 0 ? (
                  <DecisionsList decisions={board.decisions} askerOf={askerOf} lead={leadName} canAct={owner} onJump={openDecision} onChange={changeDecision} />
                ) : (
                  <EmptyState icon={Scales} title="No decisions yet" description="Decisions show up here as the task makes them." />
                )}
              </section>
            )}
          </div>
        )}
        {rail.tab === "people" && (
          <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-3 py-3">
            {failed && <p className="text-w-sm text-w-danger">{failed}</p>}
            {!gone && board.needsYou.length > 0 ? (
              <NeedsYouStrip items={board.needsYou} threads={board.all} byId={byId} meId={rail.readOnly ? null : meId} focus={focus} onAnswer={answerRoomCard} onPark={park} parking={parking} onOpenAgent={onOpenAgent} handles={handles} />
            ) : (
              !gone && <ListEmpty className="px-0 py-1 text-w-xs">Questions this task needs you to answer show up here.</ListEmpty>
            )}
            {!gone && <CrewCard stats={stats} crew={crewStripEntries} byId={byId} sessions={sessions} progress={steps} handles={handles} onOpenAgent={onOpenAgent} />}
            {!gone && <MembersBar crew={crewStripEntries} byId={byId} canRemove={false} onOpenAgent={onOpenAgent} onOpenSession={onOpenSession} onRemove={() => {}} />}
          </div>
        )}
      </section>
    );
  }


  const railCard = RAIL_CARD;
  const railHeading = (icon: Icon, text: React.ReactNode, tone: string) => {
    const Glyph = icon;
    return <h3 className="mb-2.5 flex items-center gap-1.5 text-w-sm font-semibold text-w-strong"><Glyph size={15} weight="duotone" className={tone} />{text}</h3>;
  };
  const countedMilestones = task?.milestones.filter((milestone) => milestone.status !== "skipped") ?? [];
  const completedMilestones = countedMilestones.filter((milestone) => milestone.status === "done").length;
  const nextMilestone = countedMilestones.find((milestone) => milestone.status !== "done") ?? null;
  const details = task ? (
    <div className="flex flex-col gap-4">
      <section aria-label="Details" className={cn(railCard, "order-3")}>
        {railHeading(Info, "Details", "text-w-indigo")}
        <dl className="space-y-2 text-w-xs">
          {personAssigneeId && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Assigned to</dt>
              <dd className="flex min-w-0 items-center gap-1.5 font-medium text-w-strong">
                {personAssignee ? (
                  <>
                    <PersonAvatar id={personAssignee.id} name={personName(personAssignee)} size={18} soft />
                    <span className="truncate">{personName(personAssignee)}</span>
                  </>
                ) : (
                  <span className="truncate text-w-text2">Person</span>
                )}
              </dd>
            </div>
          )}
          {task.pr_url && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Pull request</dt>
              <dd className="min-w-0"><PrChip url={task.pr_url} /></dd>
            </div>
          )}
          {!!task.past_prs?.length && (
            <div className="flex items-start justify-between gap-3">
              <dt className="shrink-0 pt-0.5 text-w-muted">Earlier</dt>
              <dd className="flex min-w-0 flex-col items-end gap-1">
                {task.past_prs.map((pr) => (
                  <span key={pr.url} className="inline-flex items-center gap-1.5 text-w-text2"><PrChip url={pr.url} />{pr.state}</span>
                ))}
              </dd>
            </div>
          )}
          {task.parent && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Part of</dt>
              <dd className="min-w-0 text-right"><button type="button" onClick={() => task.parent && openQuest(task.parent)} className="max-w-full truncate font-medium text-w-link underline underline-offset-4 decoration-w-link/30 hover:decoration-w-link">{task.parent.title}</button></dd>
            </div>
          )}
          {!!task.attempts && task.attempts > 1 && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Approach</dt>
              <dd className="text-w-text">Best of {task.attempts}</dd>
            </div>
          )}
          {task.plan_first && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Plan</dt>
              <dd className="text-w-text">Plan first</dd>
            </div>
          )}
          {task.pace && task.pace !== "normal" && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Pace</dt>
              <dd className="text-w-text">{paceLabel(task.pace)}</dd>
            </div>
          )}
          {task.verify_command?.trim() && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Verify</dt>
              <dd className="min-w-0">
                <code className="block truncate rounded-md bg-w-field/70 px-1.5 py-0.5 font-mono text-w-2xs text-w-strong" title={task.verify_command}>
                  {task.verify_command}
                </code>
              </dd>
            </div>
          )}
          {main && (
            <div className="flex items-center justify-between gap-3 pt-0.5">
              <dt className="shrink-0 text-w-muted">Context</dt>
              <dd className="min-w-0 rounded-md border border-w-violet/35 bg-w-violet/10 px-1 py-0.5">
                <TaskContextSummary
                  level={main.quest_context ?? "lean"}
                  inherited
                  context={mainContext}
                  loading={mainContextLoading}
                />
              </dd>
            </div>
          )}
          {usage && (
            <div className="flex items-center justify-between gap-3">
              <dt className="shrink-0 text-w-muted">Spent</dt>
              <dd className="min-w-0 rounded-md bg-w-sky/10">
                <TaskSpendSummary
                  cost={cost}
                  tokens={tokens}
                  inputTokens={inputTokens}
                  cachedInputTokens={cachedInputTokens}
                  runCount={runs.length}
                  summary={usage}
                />
              </dd>
            </div>
          )}
        </dl>
      </section>
      {task.handoff_note && (
        <section aria-label="Handoff note" className={cn(railCard, "order-2")}>
          {railHeading(Note, "Handoff note", "text-w-warn")}
          <div className="rounded-lg border border-w-line bg-w-field/70 px-3 py-2 text-w-sm leading-relaxed text-w-text">
            <RichText text={task.handoff_note} handles={handles} onOpenAgent={onOpenAgent} />
          </div>
        </section>
      )}
      {task.description && (
        <section aria-label="Brief" className={cn(railCard, "order-1")}>
          <div className="mb-2 flex items-center justify-between gap-2">
            <h3 className="flex items-center gap-1.5 text-w-sm font-semibold text-w-strong"><Article size={15} weight="duotone" className="text-w-sky" />Brief</h3>
            <button
              type="button"
              onClick={() => setBriefOpen((open) => !open)}
              aria-expanded={briefOpen}
              className="text-w-xs font-semibold text-w-link hover:underline"
            >
              {briefOpen ? "Collapse" : "Read full"}
            </button>
          </div>
          {!briefOpen && (
            <p className="line-clamp-3 text-w-sm leading-relaxed text-w-text2">{task.description}</p>
          )}
          <CollapsibleContent open={briefOpen}>
            <div className="group/code relative">
              <div className="max-h-60 overflow-y-auto rounded-lg border border-w-line bg-w-field/60 p-2.5 pr-10 text-w-sm leading-relaxed text-w-text">
                <RichText text={task.description} handles={handles} onOpenAgent={onOpenAgent} />
              </div>
              <CornerCopy text={task.description} label="Copy the brief" className="absolute right-1.5 top-1.5" />
            </div>
          </CollapsibleContent>
        </section>
      )}
      {task.milestones.length > 0 && (
        <section aria-label="Checklist" className={cn(railCard, "order-0")}>
          <h3 className="mb-2.5 flex items-center justify-between gap-3 text-w-sm font-semibold text-w-strong">
            <span className="flex items-center gap-1.5"><ListChecks size={15} weight="duotone" className="text-w-ok" />Checklist</span>
            {countedMilestones.length > 0 && (
              <span className="rounded-[0.25rem] border border-w-ok/35 bg-w-mint px-1.5 py-0.5 text-w-2xs font-semibold tabular-nums text-w-ok">
                {completedMilestones}/{countedMilestones.length} complete
              </span>
            )}
          </h3>
          {countedMilestones.length > 0 && (
            <ProgressBar value={completedMilestones} max={countedMilestones.length} steps={countedMilestones.length} size="sm" fill="bg-w-ok" label="Task checklist progress" valueText={`${completedMilestones} of ${countedMilestones.length} complete`} />
          )}
          {nextMilestone && (
            <p className="mt-2 flex items-center gap-2 rounded-md border border-w-warn/30 bg-w-lemon/55 px-2 py-1.5 text-w-xs text-w-text2">
              <StatusIcon status={nextMilestone.status} size={12} />
              <span className="min-w-0 flex-1 truncate font-medium text-w-strong">{nextMilestone.title}</span>
              <span className="shrink-0 font-semibold text-w-warn">Next</span>
            </p>
          )}
          <CollapsibleDisclosure
            className="mt-2"
            summary="View all milestones"
            summaryClassName="text-w-xs font-semibold text-w-link"
            caretSize={10}
          >
            <MilestoneList taskId={task.id} milestones={task.milestones} editable={false} onChanged={() => {}} className="mt-2.5" />
          </CollapsibleDisclosure>
        </section>
      )}
      {!!task.parts?.length && (
        <section aria-label="Parts" className={cn(railCard, "order-4")}>
          {railHeading(SquaresFour, <>Parts <span className="tabular-nums">{task.parts.filter((part) => part.status === "done").length}/{task.parts.filter((part) => part.status !== "cancelled").length}</span></>, "text-w-violet")}
          <ul className="max-h-48 space-y-1.5 overflow-y-auto">
            {task.parts.map((part) => (
              <li key={part.id} className="flex items-center gap-2 rounded-lg px-1.5 py-1 text-w-xs hover:bg-w-sand/60">
                <StatusIcon status={part.status} size={12} />
                <button type="button" onClick={() => openQuest(part)} className="min-w-0 flex-1 truncate text-left font-medium text-w-link underline underline-offset-4 decoration-w-link/30 hover:decoration-w-link">
                  {part.title}
                </button>
                <StatusBadge status={part.status} size={11} />
                {part.assigned_agent_id && byId.get(part.assigned_agent_id) && (
                  <span className="hidden shrink-0 text-w-2xs text-w-muted sm:inline">{byId.get(part.assigned_agent_id)?.name}</span>
                )}
                {part.pr_url && <PrChip url={part.pr_url} />}
              </li>
            ))}
          </ul>
        </section>
      )}
      {!gone && (
        <section aria-label="Members" className={cn(railCard, "order-5")}>
          {railHeading(UsersThree, "People in this room", "text-w-orange")}
          <MembersBar
            crew={crewStripEntries}
            byId={byId}
            canRemove={roomOwner && serves}
            onOpenAgent={onOpenAgent}
            onOpenSession={onOpenSession}
            onRemove={(entry) => void removeMember(entry)}
            add={roomOwner && serves ? <AddMember taskId={scope.canonicalTaskId} agents={agents} ownerId={roomOwnerId} crew={crew} onAdded={(text) => { setRoomNote(text); refreshSoon(); }} /> : undefined}
          />
        </section>
      )}
      {showSide && <div className="order-6 space-y-4">{sideColumn}</div>}
    </div>
  ) : null;

  const reasoningLedger = reasoningQuery.data;
  const reasoningSummary = reasoningLedger ? persistentSummaryFromLedger(reasoningLedger, task?.persistent_summary) : task?.persistent_summary ?? null;
  const reasoningChecksPassed = reasoningSummary?.checks_passed ?? 0;
  const reasoningChecksTotal = reasoningSummary?.checks_total ?? 0;
  const reasoningAttempt = reasoningLedger?.attempts.at(-1)?.attempt_num ?? reasoningSummary?.attempt_num ?? 1;
  const reasoningDeadline = reasoningLedger ? reasoningSummary?.deadline_at ?? null : reasoningSummary?.deadline_at ?? task?.persistent_deadline_at ?? null;
  const reasoningPaused = reasoningLedger ? reasoningSummary?.paused_remaining_secs ?? null : reasoningSummary?.paused_remaining_secs ?? task?.persistent_paused_remaining_secs ?? null;
  const reasoningCli = reasoningLedger?.state.updated_by_cli ?? reasoningSummary?.active_cli ?? executor?.backend ?? main?.cli ?? "";
  const reasoningModel = reasoningLedger?.state.updated_by_model ?? reasoningSummary?.active_model ?? executor?.model ?? main?.model ?? "";
  const leadModelSwitch = persistentEnabled && canManageAgent && leadCrewEntry && reasoningCli && reasoningModel ? {
    entryKey: leadCrewEntry.key,
    content: (
      <ReasoningModelSwitch
        cli={reasoningCli}
        model={reasoningModel}
        disabled={runs.some((run) => run.session_id === executor?.id && run.status === "running")}
        busy={switchTaskModel.isPending}
        onSwitch={async (body) => {
          await switchTaskModel.mutateAsync(body);
          refreshSoon();
        }}
      />
    ),
  } : undefined;
  const roomViews: { value: RoomView; label: string; icon: Icon; tone: string; count?: number }[] = [
    { value: "timeline", label: "Timeline", icon: ClockCounterClockwise, tone: "text-w-sky" },
    ...(persistentEnabled ? [{ value: "reasoning" as const, label: "Reasoning", icon: Robot, tone: "text-w-violet", count: reasoningLedger?.attempts.length ?? reasoningAttempt }] : []),
    { value: "changes", label: "Changes", icon: GitPullRequest, tone: "text-w-indigo", count: (task?.pr_url ? 1 : 0) + (task?.parts?.length ?? 0) },
    { value: "outputs", label: "Outputs", icon: CheckCircle, tone: "text-w-ok", count: outputCards.length + (showResultFallback ? 1 : 0) },
    { value: "sessions", label: "Sessions", icon: TerminalWindow, tone: "text-w-orange", count: visibleSessions.length },
  ];
  const roomNavigation = task ? (
    <div role="tablist" aria-label="Task room view" className="flex min-w-0 flex-1 basis-64 items-center gap-0.5 overflow-x-auto pr-4 scrollbar-none [mask-image:linear-gradient(to_right,black_calc(100%-1.5rem),transparent)]">
      {roomViews.map((view) => (
        <button
          key={view.value}
          type="button"
          role="tab"
          aria-selected={roomView === view.value && narrowTab === "room"}
          tabIndex={roomView === view.value && narrowTab === "room" ? 0 : -1}
          onClick={() => {
            setNarrowTab("room");
            setRoomView(view.value);
          }}
          onKeyDown={(event) => {
            if (event.key !== "ArrowLeft" && event.key !== "ArrowRight" && event.key !== "Home" && event.key !== "End") return;
            event.preventDefault();
            const current = roomViews.findIndex((item) => item.value === view.value);
            const next = event.key === "Home" ? 0 : event.key === "End" ? roomViews.length - 1 : (current + (event.key === "ArrowRight" ? 1 : -1) + roomViews.length) % roomViews.length;
            setNarrowTab("room");
            setRoomView(roomViews[next].value);
            event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>("[role=tab]")[next]?.focus();
          }}
          className={cn(
            "relative flex h-9 shrink-0 items-center gap-1.5 px-3 text-w-xs font-medium transition-colors touch:h-11 after:absolute after:inset-x-3 after:bottom-0 after:h-0.5 after:rounded-t-sm after:bg-transparent after:transition-colors",
            FOCUS,
            roomView === view.value && narrowTab === "room" ? "font-semibold text-w-strong after:bg-w-teal" : "text-w-muted hover:text-w-text hover:after:bg-w-line2",
          )}
        >
          <view.icon size={13} weight="duotone" className={view.tone} />
          <span className={roomView === view.value && narrowTab === "room" ? undefined : "sr-only @md/room:not-sr-only"}>{view.label}</span>
          {!!view.count && <span className="text-w-3xs tabular-nums text-w-faint">{view.count}</span>}
        </button>
      ))}
    </div>
  ) : null;
  const roomPanel = task && roomView !== "timeline" ? (
    <div className="min-h-0 flex-1 overflow-y-auto bg-w-paper px-5 py-5 @xl/room:px-7">
      <div className="mx-auto max-w-3xl">
        {roomView === "reasoning" && (
          <ReasoningInspector
            ledger={reasoningLedger}
            loading={reasoningQuery.isPending}
            error={reasoningQuery.error instanceof Error ? reasoningQuery.error.message : reasoningQuery.isError ? "Could not load the Reasoning Ledger." : null}
            canEdit={canEditReasoning}
            updating={updateReasoning.isPending}
            agent={executor ? byId.get(executor.agent_id) ?? null : null}
            onOpenAgent={onOpenAgent}
            onPatch={async (patch) => {
              await updateReasoning.mutateAsync(patch);
              refreshSoon();
            }}
          />
        )}
        {roomView === "changes" && (
          <div className="space-y-6">
            <div className="flex items-start justify-between gap-4">
              <div>
                <h3 className="text-w-base font-semibold text-w-strong">Changes</h3>
                <p className="mt-1 text-w-xs text-w-muted">Pull requests and task parts from this work.</p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                {workshopSession && (
                  <OpenT3DiffButton
                    runnerId={byId.get(workshopSession.agent_id)?.runner_id}
                    sessionId={executor?.id ?? workshopSession.id}
                    title={`Changes · ${task.title}`}
                    summary={task.repo ?? ""}
                    className={BTN_SECONDARY_SM}
                  />
                )}
                {workshopSession && <OpenWorkshop detail={{ sessionId: executor?.id ?? null, taskId, agentId: workshopSession.agent_id }} label="Open folder" className={BTN_SECONDARY_SM} />}
              </div>
            </div>
            {task.pr_url || task.past_prs?.length ? (
              <section aria-label="Pull requests" className="divide-y divide-w-line rounded-lg border border-w-line bg-w-card/50">
                {task.pr_url && <div className="flex items-center justify-between gap-3 px-4 py-3"><span className="text-w-sm font-medium text-w-strong">Current pull request</span><PrChip url={task.pr_url} /></div>}
                {task.past_prs?.map((pr) => <div key={pr.url} className="flex items-center justify-between gap-3 px-4 py-3"><span className="text-w-sm text-w-text2">Earlier pull request{pr.state ? ` · ${pr.state}` : ""}</span><PrChip url={pr.url} /></div>)}
              </section>
            ) : null}
            {!!task.parts?.length && (
              <section aria-label="Task parts">
                <h4 className="mb-2 text-w-xs font-semibold text-w-muted">Task parts</h4>
                <div className="divide-y divide-w-line rounded-lg border border-w-line bg-w-card/50">
                  {task.parts.map((part) => (
                    <div key={part.id} className="flex w-full items-center gap-3 px-4 py-3">
                      <StatusIcon status={part.status} size={13} />
                      <button type="button" onClick={() => openQuest(part)} className={cn("min-w-0 flex-1 truncate text-left text-w-sm font-medium text-w-strong hover:text-w-link", FOCUS)}>{part.title}</button>
                      <StatusBadge status={part.status} size={11} />
                      {part.pr_url && <PrChip url={part.pr_url} />}
                    </div>
                  ))}
                </div>
              </section>
            )}
            {changeEvents.length > 0 && (
              <section aria-label="Change activity">
                <h4 className="mb-2 text-w-xs font-semibold text-w-muted">Activity</h4>
                <div className="divide-y divide-w-line rounded-lg border border-w-line bg-w-card/50">
                  {changeEvents.map((event) => <p key={event.seq} className="px-4 py-3 text-w-sm text-w-text2">{eventLine(event, event.agent_id ? byId.get(event.agent_id)?.name ?? "The agent" : "The agent")}</p>)}
                </div>
              </section>
            )}
            {!task.pr_url && !task.past_prs?.length && !task.parts?.length && changeEvents.length === 0 && <EmptyState icon={GitPullRequest} title="No changes yet" description="Pull requests and task parts appear here as the work progresses." />}
          </div>
        )}
        {roomView === "outputs" && (
          <div className="space-y-6">
            <div>
              <h3 className="text-w-base font-semibold text-w-strong">Outputs</h3>
              <p className="mt-1 text-w-xs text-w-muted">Reports and deliverables produced by this task.</p>
            </div>
            {showResultFallback && <div className="rounded-lg border border-w-line bg-w-card/50 p-4 text-w-sm leading-relaxed"><RichText text={task.result_content!} handles={handles} onOpenAgent={onOpenAgent} /></div>}
            {outputCards.map(({ key, ...card }) => <ReportCard key={key} card={card} handles={handles} onOpenAgent={onOpenAgent} />)}
            {!showResultFallback && outputCards.length === 0 && <EmptyState icon={CheckCircle} title="No outputs yet" description="The task report and finished deliverables appear here." />}
          </div>
        )}
        {roomView === "sessions" && (
          <div className="space-y-6">
            <div className="flex items-start justify-between gap-4">
              <div>
                <h3 className="text-w-base font-semibold text-w-strong">Sessions</h3>
                <p className="mt-1 text-w-xs text-w-muted">Execution, review, and follow-up sessions for this task.</p>
              </div>
              {main && meId && main.owner_user_id === meId && browserFeature?.state === "ready" && <WatchBrowserButton agentId={main.id} questId={taskId} questTitle={task.title} className={BTN_SECONDARY_SM} />}
            </div>
            {visibleSessions.length > 0 ? (
              <div className="divide-y divide-w-line rounded-lg border border-w-line bg-w-card/50">
                {visibleSessions.map((session) => {
                  const sessionAgent = byId.get(session.agent_id);
                  return (
                    <button key={session.id} type="button" onClick={() => onOpenSession(session.id, session.agent_id)} className={cn("flex w-full items-center gap-3 px-4 py-3 text-left hover:bg-w-sand/35", FOCUS)}>
                      {sessionAgent ? <AgentFace agent={sessionAgent} size={24} /> : <Robot size={18} className="text-w-muted" />}
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-w-sm font-medium text-w-strong">{sessionAgent?.name ?? "Agent"}</span>
                        <span className="block truncate text-w-xs text-w-muted">{ROLE_LABEL[session.role] ?? session.role}{session.title ? ` · ${session.title}` : ""}</span>
                      </span>
                      <span className={cn("shrink-0 text-w-xs font-medium", session.running ? "text-w-link" : "text-w-muted")}>{session.running ? "Live" : session.status}</span>
                      <ArrowSquareOut size={13} className="shrink-0 text-w-faint" />
                    </button>
                  );
                })}
              </div>
            ) : <EmptyState icon={ClockCounterClockwise} title="No sessions yet" description="Sessions appear here when an agent starts the task." />}
          </div>
        )}
      </div>
    </div>
  ) : null;

  const resumeText = resumeNote ?? (task?.resume?.mode === "fresh" ? "Its session is gone. Resuming opens a fresh one on the same branch and hands over the last report." : "Resuming carries on in the same session and task folder.");
  return (
    <div role={pane ? "region" : "dialog"} aria-modal={pane ? undefined : true} aria-label="Task room" className={cn(WINDOW, "@container/room pointer-events-auto flex h-full w-full min-w-0 flex-col overflow-hidden", pane && "border-0 shadow-none ring-0")}>
      <header className={cn("@container/room-head flex shrink-0 items-center gap-3 border-b border-w-line bg-w-paper", pane ? "min-h-14 px-3 py-2" : "min-h-16 px-4 py-2.5 @xl/room:px-5")}>
        {(backLabel || !pane) && (
          <button
            type="button"
            onClick={onClose}
            aria-label={backLabel ?? "Back"}
            title={backLabel ?? "Back"}
            className={ICON_BTN}
          >
            <ArrowLeft size={15} weight="bold" />
          </button>
        )}
        <div className="min-w-0 flex-1">
          <h2 title={task?.title} data-tip-full className={cn("line-clamp-2 font-semibold leading-tight tracking-[-0.01em] text-w-strong wrap-break-word", pane ? "text-w-base" : "text-w-lg")}>
            {gone ? "Task unavailable" : task?.title ?? <span className="inline-block motion-safe:animate-[w-fade_150ms_ease-out_150ms_both]"><Shimmer>Opening the room</Shimmer></span>}
          </h2>
          <div className="mt-1 flex min-w-0 items-center gap-2 overflow-hidden text-w-xs text-w-muted">
            {task && <StatusBadge status={task.status} size={11} />}
            {task?.assigned_agent_id && byId.get(task.assigned_agent_id) && <><span aria-hidden className="text-w-faint">·</span><span className="shrink-0">{byId.get(task.assigned_agent_id)?.name}</span></>}
            {task?.repo && (
              <span className="hidden min-w-0 items-center gap-2 @md/room-head:flex">
                <span aria-hidden className="text-w-faint">·</span>
                <span className="truncate font-mono text-w-2xs">{task.repo}{task.branch ? ` / ${task.branch}` : ""}</span>
              </span>
            )}
            {task?.updated_at && <><span aria-hidden className="hidden text-w-faint @lg/room-head:inline">·</span><span className="hidden shrink-0 tabular-nums @lg/room-head:inline"><RelativeTime at={task.updated_at} prefix="updated " /></span></>}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {!gone && (
            <>
              {meId && (owner || main?.runner_id) && (
                <button
                  type="button"
                  onClick={() => openInTerminal({ runnerId: main?.runner_id ?? null, agentId: main?.id, workingDir: executor?.working_dir ?? workshopSession?.working_dir ?? null })}
                  title="Open in terminal"
                  aria-label="Open in terminal"
                  className={ICON_BTN}
                >
                  <TerminalWindow size={15} weight="bold" />
                </button>
              )}
              <button type="button" onClick={() => void copyLink(worldUrl("quest", taskId))} title={linkCopied ? "Link copied" : "Copy a link to this task"} aria-label={linkCopied ? "Link copied" : "Copy a link to this task"} className={ICON_BTN}>
                {linkCopied ? <Check size={15} weight="bold" className="text-w-ok" /> : <LinkIcon size={15} weight="bold" />}
              </button>
              {task && (
                <button
                  type="button"
                  onClick={() => wide ? toggleInspector() : setNarrowTab((tab) => tab === "details" ? "room" : "details")}
                  aria-pressed={wide ? inspectorOpen : narrowTab === "details"}
                  title={wide ? (inspectorOpen ? "Hide task details" : "Show task details") : (narrowTab === "details" ? "Back to task" : "Show task details")}
                  aria-label={wide ? (inspectorOpen ? "Hide task details" : "Show task details") : (narrowTab === "details" ? "Back to task" : "Show task details")}
                  className={cn(ICON_BTN, (wide ? inspectorOpen : narrowTab === "details") && "bg-w-aqua text-w-link")}
                >
                  <SidebarSimple size={15} weight={(wide ? inspectorOpen : narrowTab === "details") ? "fill" : "bold"} />
                </button>
              )}
            </>
          )}
          {sideToggle}
          {!pane && <CloseButton onClose={onClose} className={APP_HIDE} />}
        </div>
      </header>
      {!gone && task && (
        <div className="flex min-h-11 shrink-0 flex-wrap items-center justify-between gap-x-3 border-b border-w-line bg-w-paper px-2 @lg/room:px-3">
          {roomNavigation}
          <div className="flex min-w-0 items-center gap-2">
            {crewStripEntries.length > 0 && (
              <div className="min-w-0 max-w-full">
                <CrewStrip crew={crewStripEntries} byId={byId} selected={participantFocus} canSteer={canSteerCrew} onFocus={focusCrew} onSteer={steerCrew} modelSwitch={leadModelSwitch} />
              </div>
            )}
            {workshopSession && (
              <OpenWorkshop detail={{ sessionId: executor?.id ?? null, taskId, agentId: workshopSession.agent_id }} label="Open folder" labelClassName="hidden @3xl/room:inline" className={cn(BTN_SECONDARY_SM, "shrink-0")} />
            )}
            {workshopSession && (
              <OpenT3DiffButton
                runnerId={byId.get(workshopSession.agent_id)?.runner_id}
                sessionId={executor?.id ?? workshopSession.id}
                title={`Changes · ${task.title}`}
                summary={task.repo ?? ""}
                labelClassName="hidden @3xl/room:inline"
                className={cn(BTN_SECONDARY_SM, "shrink-0")}
              />
            )}
            {workspaceId && (
              <button type="button" onClick={() => window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE, { detail: { id: workspaceId, keepConversations: false } }))} aria-label="Open workspace" title="Open workspace" className={cn(BTN_SECONDARY_SM, "shrink-0")}>
                <SquaresFour size={13} weight="bold" />
                <span className="hidden @3xl/room:inline">Workspace</span>
              </button>
            )}
            {persistentEnabled && (
              <ReasoningSummaryControl
                attempt={reasoningAttempt}
                deadlineAt={reasoningDeadline}
                pausedRemainingSecs={reasoningPaused}
                checksPassed={reasoningChecksPassed}
                checksTotal={reasoningChecksTotal}
                bestTestScore={reasoningSummary?.best_test_score ?? null}
                evalVerdict={reasoningSummary?.eval_verdict ?? null}
                canEdit={canEditReasoning}
                busy={updateReasoning.isPending}
                onOpen={() => {
                  setNarrowTab("room");
                  setRoomView("reasoning");
                }}
                onExtend={async (minutes) => {
                  await updateReasoning.mutateAsync({ extend_minutes: minutes });
                  refreshSoon();
                }}
              />
            )}

          </div>
        </div>
      )}
      <div ref={bodyRef} className="@container flex min-h-0 flex-1">
        {!gone && task && !wide && narrowTab === "details" ? (
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto bg-w-paper px-5 py-5">
            {details}
          </div>
        ) : (
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            {(roomNote || stopReason) && (
              <div className="shrink-0 space-y-2 px-4 pt-3 @lg/room:px-5">
                {roomNote && <p className="text-w-xs text-w-text2" role="status">{roomNote}</p>}
                {stopReason && (
                  <StatusNotice className="max-w-2xl" label="Why it stopped" compact>
                    <span className="font-semibold">{stopReason.label}.</span> {stopReason.reason}
                    {stopReason.retried && " Loka had already tried again once, so it needs a look."}
                  </StatusNotice>
                )}
              </div>
            )}
            {!gone && stripNeedsYou.length > 0 && (
              <div className="shrink-0 px-4 pt-2 empty:hidden @lg/room:px-5">
                <NeedsYouStrip items={stripNeedsYou} threads={board.all} byId={byId} meId={meId} focus={focus} onAnswer={answerRoomCard} onPark={park} parking={parking} onOpenAgent={onOpenAgent} handles={handles} />
              </div>
            )}
            {!gone && task && roomView !== "timeline" ? roomPanel : (
              <>
                <div className="shrink-0 stacked:mt-2 stacked:mb-0 px-4 pt-3 empty:hidden @lg/room:px-5">
              {task && (
                <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-w-xs text-w-text2 empty:hidden">
                  {clarification || sessions.some((s) => s.plan_state === "clarifying") ? (
                    <span>
                      Waiting for your answers
                      {!clarification && openClarification && byId.get(openClarification.agent_id)?.owner_user_id === meId ? (
                        <> · <RichText text={`[Answer the questions](msg:${openClarification.id})`} handles={handles} onOpenAgent={onOpenAgent} /></>
                      ) : !clarification && task.assigned_agent_id && byId.get(task.assigned_agent_id)?.owner_user_id === meId ? (
                        <button type="button" className="ml-1.5 text-w-link underline underline-offset-4 decoration-w-link/30 hover:decoration-w-link" onClick={() => onOpenAgent(task.assigned_agent_id!)}>Answer in chat</button>
                      ) : null}
                    </span>
                  ) : questAwaitsPlan(task) ? (
                    <span className="font-semibold text-w-alert">Needs you: the plan is waiting for your approval</span>
                  ) : needsYou ? (
                    <span className="font-semibold text-w-alert">Needs you: a question is waiting for your answer</span>
                  ) : null}
                </p>
              )}
              {activeWait && (
                <div className="mt-2 rounded-lg border border-w-line bg-w-card/45 px-3.5 py-2.5" role="status" aria-live="polite">
                  <div className="flex flex-wrap items-center gap-2.5">
                    <Hourglass size={15} weight="duotone" className="shrink-0 text-w-link" aria-hidden />
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-w-sm font-semibold text-w-strong">
                        Waiting: {activeWait.reason}
                      </p>
                      <p className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-w-xs text-w-text2 tabular-nums">
                        <span>0 AI turns</span>
                        <span>·</span>
                        <span>
                          {activeWait.checks_run} {activeWait.checks_run === 1 ? "check" : "checks"}
                        </span>
                        <span>·</span>
                        <span>
                          {activeWait.last_checked_at ? (
                            <RelativeTime at={activeWait.last_checked_at} prefix="checked " />
                          ) : (
                            "first check pending"
                          )}
                        </span>
                        <span>·</span>
                        <span>
                          <RelativeTime at={activeWait.expires_at} prefix="expires " />
                        </span>
                      </p>
                      {activeWait.condition_summary && (
                        <p className="mt-0.5 truncate font-mono text-w-2xs text-w-muted">{activeWait.condition_summary}</p>
                      )}
                    </div>
                    {owner && (
                      <div className="flex shrink-0 items-center gap-1.5">
                        <button type="button" onClick={() => void resume()} disabled={resuming || cancellingWait} className={BTN_PRIMARY_SM}>
                          <Play size={12} weight="fill" />
                          {resuming ? <Shimmer>Resuming</Shimmer> : "Resume now"}
                        </button>
                        <button type="button" onClick={() => void cancelWait()} disabled={cancellingWait || resuming} className={BTN_SECONDARY_SM}>
                          {cancellingWait ? <Shimmer>Cancelling</Shimmer> : "Cancel wait"}
                        </button>
                      </div>
                    )}
                  </div>
                </div>
              )}
              {!activeWait && resumable && task?.status !== "done" && (
                <div className="mt-2 rounded-lg border border-w-line bg-w-card/45 px-3 py-2">
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setResumeOpen((open) => !open)}
                      aria-expanded={resumeOpen}
                      className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-w-sm @lg:pointer-events-none @lg:cursor-default"
                    >
                      <span className="truncate font-medium @lg:hidden">{task?.resume?.mode === "fresh" ? "Its session is gone" : "Ready to resume"}</span>
                      <CaretDown size={12} weight="bold" className={cn("shrink-0 text-w-muted transition-transform duration-200 ease-w-out @lg:hidden", resumeOpen && "rotate-180")} />
                      <span className="hidden @lg:inline">{resumeText}</span>
                    </button>
                    <button type="button" onClick={() => void resume()} disabled={resuming} className={BTN_PRIMARY_SM}>
                      <Play size={12} weight="fill" />
                      {resuming ? <Shimmer>Resuming</Shimmer> : "Resume task"}
                    </button>
                  </div>
                  <div className="@lg:hidden">
                    <CollapsibleContent open={resumeOpen}>
                      <p className="pb-0.5 pt-1.5 text-w-xs leading-relaxed text-w-text2">{resumeText}</p>
                    </CollapsibleContent>
                  </div>
                </div>
              )}
              {resumeState && !resumeState.can && resumeState.reason && (
                <p className="mt-2 rounded-lg border border-w-line bg-w-card/45 px-3 py-2 text-w-sm">Cannot resume yet: {resumeState.reason}.</p>
              )}
                </div>
                <div className="@container/feed relative flex min-h-0 min-w-0 flex-1 flex-col">
                  <div ref={feedRef} className="min-h-0 min-w-0 flex-1 overflow-y-auto px-4 py-4 @lg/room:px-5">
                    {feedList}
                  </div>
                  <DayPill endRef={endRef} />
                  {!gone && <NewMessagesPill show={unseen} away={away} onClick={jump} />}
                </div>
              </>
            )}
            {!gone && (
              <div className="shrink-0 space-y-2 border-t border-w-line bg-w-paper px-4 py-3 @lg/room:px-5">
                {composerBody}
              </div>
            )}
          </div>
        )}
        {!gone && task && wide && inspectorOpen && (
          <aside aria-label="Task details" className="w-84 shrink-0 space-y-4 overflow-y-auto border-l border-w-line bg-w-paper p-5">
            {details}
          </aside>
        )}
      </div>
    </div>
  );

}
