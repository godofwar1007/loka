"use client";

import { formatDurationMs } from "@/lib/duration";
import { SOLO } from "@/lib/edition";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import { CARD_LAYOUT, SEGMENT_SPRING } from "./motion";
import { LayoutGroup, motion } from "motion/react";
import { PaneResizer, usePaneWidth } from "./pane-resizer";
import { RelativeTime } from "./relative-time";
import { ownsQuest, ScopeToggle, setEveryone, useEveryone } from "./scope";
import { Fragment, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { computeActivityLanes, type ActivityLaneMeta } from "@/lib/activity-log";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, BellSimple, ChatCircleText, Clock, ClockCounterClockwise, CaretRight, Check, Copy, Flag, GitPullRequest, Hourglass, MagnifyingGlass, Plus, Robot, Scroll, SquaresFour, Terminal, UserCircle, Users, UsersThree, WarningCircle, type Icon } from "@phosphor-icons/react";
import { useCopy } from "@/lib/copy";
import { beginOptimisticInputClear, dismissalTombstones, getWorldScopeTag, needsInputQueryOptions, useWorldPrefetchers, useWorldScopeTag } from "@/lib/world-queries";
import { ActivityLaneRail, ActivityPhasePill, ActivityPhaseRow, ActivityStepPreview, classifyToolKind, RaySpinner, RunActivitySummary, toolActionLabel, toolKindBarClass, ToolKindIcon, ToolKindTile, type ActivityToolKind } from "./agentic-ui";
import { parseStatusError } from "./error-ui";
import { TodoNudgeActions, focusTodo } from "./todos-ui";
import { EventMark, eventGlyph } from "./event-glyphs";
import { cn } from "@/lib/utils";
import {
  formatUsage,
  matchesQuery,
  RUN_PAGE,
  reviewerLabel,
  WAITING_FOR_DISK,
  worldApi,
  WorldApiError,
  type Notifications,
  type RunEvent,
  type SessionBrief,
  type SessionRun,
  type TaskBrief,
  type WorldAgent,
  type WorldEvent,
  type Person,
} from "@/lib/world";
import { applyInputResolvedToNotifications, applyNotificationsSync } from "@/lib/notifications-sync";
import { cleanAnchorLabel, INPUTS_CLEARED_EVENT, type InputsClearedDetail } from "@/lib/chat-input-anchors";
import { BAR_SEARCH, SEGMENT, SEGMENT_ITEM, SEGMENT_OFF, SEGMENT_ON, BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, CHUNKY, FOCUS, ITEM_CARD, NAV_OFF, NAV_ON, PANEL, PILL_DANGER, PIXEL, PILL_NEUTRAL, PILL_OK, PILL_WARN, SIDEBAR, TAG_X, UNREAD, WINDOW, VIEW_BAR } from "./styles";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { BoardColumn } from "./board-kit";
import { requestSetup } from "./setup-hint";
import { milestoneProgress } from "./milestones-ui";
import { isDesktopApp } from "@/lib/desktop";
import { CollapsibleContent, CollapsibleDisclosure, CollapsibleSwap, Segmented, WSelect } from "./controls";
import { CliPicker, ModelPicker, cliModelsFor, useBackendCatalog } from "./runtime-controls";
import { FilterField } from "./filter-field";
import { VoiceField } from "./voice-ui";
import { useDraft } from "./drafts";
import { CopyButton, DayDivider, MessageStamp, RichText, useAgentHandles } from "./chat-kit";
import { openMessage } from "./message-links";
import { parseReportChecks } from "@/lib/report-checks";
import { Shimmer, StatusMark } from "./work-ui";
import { OpenT3DiffButton } from "./ui-patch";
import { ChatSkeleton, ListSkeleton, LoadingState, StateReveal } from "./skeleton";
import { LocalPathContext } from "./local-path";
import { LiveThinkingBlock, TranscriptThinkingBlock, useThinkingPref } from "./live-thinking";
import { groupTranscriptBlocks, TranscriptNotice, TranscriptToolGroup, useRunTranscript } from "./run-transcript";
import { quoteProps } from "./quote";
import { stripControlBlocks, useLiveRun } from "@/lib/live-stream";
import { openReport } from "@/lib/reports";
import { OpenWorkshop } from "./workbench/open-workshop";
import { AssigneeBadge, assigneeName, formatCreateTaskError, NewTaskDialog, personName, QUEST_STATUSES, SelectionBar, StatusBadge, StatusIcon, statusLabel, useQuestControls, type NewTaskDraft, type QuestViewer } from "./quest-ui";
import { EmptyStage, EmptyState, WindowHeader, ListEmpty, SidebarEdgeToggle } from "./settings-shell";
import { runtimeName } from "@/lib/model-names";
import { openRoomAsk, roomAsk } from "@/lib/quest-board";
import { escapeTaken } from "@/lib/escape";
import { EMBED_DRAG, embedDragData } from "@/lib/canvas-embeds";
import { endCompanionDrag, openCompanionSource, startCompanionDrag } from "./companion-source";
import { questNeedsYou } from "@/lib/quest-status";
import { useLiveQuests, useSetLiveQuests } from "./live-quests";
import { toolTimingAxis, toolTimingSpans } from "@/lib/run-timings";
import { confirmAction } from "./confirm-dialog";

export function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !escapeTaken(e) && !(e.target instanceof Element && e.target.closest("[data-companion]")) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

export function runIsLive(run: SessionRun): boolean {
  return run.status === "running" || run.status === "queued";
}

export function useWorldRefresh(refresh: () => void, match: (e: WorldEvent) => boolean) {
  useEffect(() => {
    const onEvent = (e: Event) => {
      if (match((e as CustomEvent<WorldEvent>).detail)) refresh();
    };
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", refresh);
    return () => {
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", refresh);
    };
  }, [refresh, match]);
}

export const ROLE_LABEL: Record<string, string> = {
  main: "Main mind",
  task: "Builder",
  review: "Reviewer",
  aside: "Aside",
  designer: "Designer",
  direct: "Folder session",
  action: "Pull request action",
};

export function Header({ title, subtitle, onClose }: { title: string; subtitle?: string; onClose: () => void }) {
  return (
    <WindowHeader title={title} subtitle={subtitle} onClose={onClose} />
  );
}

const BUBBLE = "max-w-[min(92%,46rem)] select-text rounded-lg border border-w-line bg-w-card/55 px-3.5 py-3 text-w-base leading-relaxed";

interface RunRequest {
  from: string;
  text: string;
  notes: string[];
}

function turnText(prompt: string): { text: string; refreshed: boolean } {
  const first = prompt.indexOf("[event]");
  const refreshed = first > 0 && /^\[(rules updated|instructions updated|memory handoff)\]/.test(prompt);
  const body = first >= 0 ? prompt.slice(first) : prompt;
  const parts = body.split(/\n\n(?=\[event\] )/).map((part) => {
    const msg = part.match(/^\[event\] message from ([^\n:]+):\n([\s\S]*)$/);
    if (msg) return `**${msg[1].trim()}:** ${msg[2].trim()}`;
    return part.replace(/^\[event\] /, "").trim();
  });
  return { text: parts.join("\n\n"), refreshed };
}

function runRequest(run: SessionRun, session: SessionBrief, agentName: string): RunRequest {
  const asked = run.request ?? {};
  const notes: string[] = asked.retry ? [asked.retry > 1 ? `Retry ${asked.retry}` : "Retry"] : [];
  const title = session.task_title ?? "";
  const worked = run.kind === "task" || run.kind === "followup";
  if ((worked || run.kind === "aside") && asked.from && asked.findings === undefined) return { from: asked.from, text: asked.text ?? "", notes };
  if (run.kind === "direct") return { from: "You", text: run.prompt.trim(), notes };
  if (worked && (run.kind === "task" || asked.text || asked.brief || asked.findings !== undefined)) {
    if (asked.findings !== undefined) {
      return { from: asked.from ?? "Reviewer", text: `Please fix the review findings on **${title}**.\n\n\`\`\`json\n${asked.findings}\n\`\`\``, notes: ["Fix round", ...notes] };
    }
    const lines = [title && `**${title}**`, asked.text, asked.brief && `**Brief:** ${asked.brief}`].filter(Boolean);
    return { from: "Task", text: lines.join("\n\n"), notes };
  }
  if (run.kind === "review") {
    const lines = [title ? `Review the work on **${title}**.` : "Review the work in this task folder.", asked.focus && `**Focus:** ${asked.focus}`].filter(Boolean);
    return { from: "Review request", text: lines.join("\n\n"), notes };
  }
  if (run.kind === "turn") {
    if (run.prompt.trim() === "/compact") return { from: "Runtime", text: `Compact ${agentName}'s memory.`, notes };
    const { text, refreshed } = turnText(run.prompt);
    return { from: "Inbox", text, notes: refreshed ? ["Instructions refreshed", ...notes] : notes };
  }
  return { from: "Prompt", text: run.prompt.trim(), notes };
}

export interface BlockCard {
  kind: string;
  data: Record<string, unknown> | null;
}

function splitBlocks(text: string): { text: string; cards: BlockCard[] } {
  const cards: BlockCard[] = [];
  const cleaned = text.replace(/<!--\s*(report|verdict|actions)\s*([\s\S]*?)\s*\1\s*-->/g, (_, kind: string, raw: string) => {
    let data: Record<string, unknown> | null = null;
    try {
      const parsed = JSON.parse(raw);
      data = parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : { items: parsed };
    } catch {
      data = null;
    }
    if (kind !== "actions") cards.push({ kind, data });
    return "";
  });
  return { text: cleaned.trim(), cards };
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function record(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v);
}

export function ReportCard({ card, handles, onOpenAgent }: { card: BlockCard; handles: Map<string, WorldAgent>; onOpenAgent: (id: string) => void }) {
  const d = card.data ?? {};
  const summary = str(d.summary);
  const findingsText = str(d.findings);
  const findings = Array.isArray(d.findings) ? d.findings.filter(record) : [];
  const outputs = Array.isArray(d.outputs) ? d.outputs.map(str).filter((output) => output && output !== summary) : [];
  const { runner: runnerChecks, author: checks } = parseReportChecks(d.checks, card.kind === "report" ? str(d.verify_command) : null);
  const followups = Array.isArray(d.followups) ? d.followups.map(str).filter(Boolean) : [];
  const badge = card.kind === "verdict" ? str(d.verdict) : str(d.status);
  return (
    <div className="mt-2 rounded-xl border-2 border-w-line bg-w-card/70 px-4 py-3 text-w-sm leading-relaxed">
      <p className="flex items-center gap-2 text-w-xs font-semibold text-w-muted">
        {card.kind === "verdict" ? "Verdict" : "Report"}
        {badge && (
          <span className={cn(badge === "approve" || badge === "done" ? PILL_OK : PILL_DANGER, "normal-case")}>
            {badge}
          </span>
        )}
      </p>
      {str(d.summary) && <RichText text={str(d.summary)} handles={handles} onOpenAgent={onOpenAgent} className="mt-1" />}
      {outputs.length > 0 && (
        <div className="mt-2">
          <p className="text-w-xs font-semibold text-w-text2">Outputs</p>
          <ul className="mt-1 ml-4 list-disc space-y-0.5">
            {outputs.map((output, index) => <li key={index}><RichText text={output} handles={handles} onOpenAgent={onOpenAgent} /></li>)}
          </ul>
        </div>
      )}
      {runnerChecks.length > 0 && (
        <div className="mt-2 divide-y divide-w-line rounded-lg border border-w-line bg-w-paper/60 px-2.5">
          {runnerChecks.map((check, index) => {
            const label = check.runnerVerified
              ? check.status === "pass"
                ? "Runner verified · Passed"
                : check.status === "fail"
                  ? "Runner verified · Failed"
                  : "Runner verified"
              : "Runner check · Not run";
            const labelTone =
              check.status === "pass"
                ? "text-w-ok"
                : check.status === "fail"
                  ? "text-w-danger"
                  : "text-w-muted";
            const rowHead = (
              <span className="flex min-w-0 flex-1 items-center gap-2">
                {check.status === "pending" ? (
                  <Clock size={13} weight="bold" aria-label="Not run" className="shrink-0 text-w-muted" />
                ) : (
                  <StatusMark status={check.status} size={13} />
                )}
                <code className="min-w-0 flex-1 truncate font-mono text-w-xs text-w-strong">{check.command}</code>
                <span className={cn("shrink-0 text-w-2xs font-semibold", labelTone)}>{label}</span>
              </span>
            );
            if (!check.output) {
              return (
                <div key={index} className="flex items-center py-1.5 text-w-xs">
                  {rowHead}
                </div>
              );
            }
            return (
              <CollapsibleDisclosure
                key={index}
                className="py-1.5 text-w-xs"
                summaryClassName="w-full items-center gap-1.5 font-medium text-w-text2 hover:text-w-strong"
                caretSize={10}
                summary={rowHead}
              >
                <pre className="mt-1.5 max-h-60 overflow-auto rounded-md border border-w-line bg-w-field/70 px-2.5 py-2 font-mono text-w-2xs leading-relaxed text-w-text whitespace-pre-wrap break-words">
                  {check.output}
                </pre>
              </CollapsibleDisclosure>
            );
          })}
        </div>
      )}
      {checks.length > 0 && (
        <div className="mt-2 divide-y divide-w-line border-y border-w-line">
          {checks.map((check, index) => (
            <CollapsibleDisclosure
              key={index}
              className="py-1.5 text-w-xs"
              summaryClassName="w-full font-medium text-w-text2 hover:text-w-strong"
              caretSize={10}
              summary={
                <>
                  {str(check.result) && <span className="mr-1.5 font-mono text-w-2xs uppercase text-w-muted">{str(check.result)}</span>}
                  {str(check.check)}
                </>
              }
            >
              {str(check.how) && <RichText text={str(check.how)} handles={handles} onOpenAgent={onOpenAgent} className="mt-1 pl-4 text-w-muted" />}
            </CollapsibleDisclosure>
          ))}
        </div>
      )}
      {findingsText && <RichText text={findingsText} handles={handles} onOpenAgent={onOpenAgent} className="mt-2" />}
      {findings.length > 0 && (
        <ul className="mt-1 ml-4 list-disc space-y-0.5">
          {findings.map((f, i) => (
            <li key={i}>
              <span className="font-semibold">{str(f.severity) || "note"}</span>
              {str(f.path) && <code className="mx-1 rounded-md bg-w-sand px-1 font-mono text-w-xs">{str(f.path)}</code>}
              {str(f.issue)}
            </li>
          ))}
        </ul>
      )}
      {followups.length > 0 && <p className="mt-2 text-w-xs text-w-muted"><span className="font-semibold text-w-text2">Left for later:</span> {followups.join("; ")}</p>}
    </div>
  );
}

type ThreadItem = { kind: "text"; body: string; id: string } | { kind: "error"; body: string; id: string } | { kind: "tools"; events: RunEvent[]; id: string };

function threadItems(run: SessionRun, events: RunEvent[] | undefined): ThreadItem[] {
  const items: ThreadItem[] = [];
  for (const e of events ?? []) {
    if (e.kind === "tool" || e.kind === "result") {
      const last = items[items.length - 1];
      if (last?.kind === "tools") last.events.push(e);
      else items.push({ kind: "tools", events: [e], id: `t${e.id}` });
    } else if (e.kind === "text" && e.body.trim()) {
      items.push({ kind: "text", body: e.body, id: `x${e.id}` });
    } else if (e.kind === "error") {
      items.push({ kind: "error", body: e.body, id: `e${e.id}` });
    }
  }
  const output = run.output?.trim();
  if (output) {
    const texts = items.filter((i): i is Extract<ThreadItem, { kind: "text" }> => i.kind === "text");
    const last = texts[texts.length - 1];
    if (!last || last.body.trim() !== output) {
      if (last && output.includes(last.body.trim())) items.splice(items.indexOf(last), 1);
      items.push({ kind: "text", body: output, id: "output" });
    }
  }
  if (run.error && !items.some((i) => i.kind === "error" && i.body === run.error)) items.push({ kind: "error", body: run.error, id: "run-error" });
  return items;
}

const ENTER = "animate-[fade-in-up_180ms_ease-out_both] motion-reduce:animate-none";

type ToolKind = "command" | "read" | "edit" | "search" | "web" | "helper" | "plan" | "other";

const TOOL_WORDS: Record<ToolKind, (n: number) => string> = {
  command: (n) => `ran ${n} ${n === 1 ? "command" : "commands"}`,
  read: (n) => `read ${n} ${n === 1 ? "file" : "files"}`,
  edit: (n) => `edited ${n} ${n === 1 ? "file" : "files"}`,
  search: (n) => `searched ${n} ${n === 1 ? "time" : "times"}`,
  web: (n) => `looked up ${n} ${n === 1 ? "page" : "pages"}`,
  helper: (n) => `asked ${n} ${n === 1 ? "helper" : "helpers"}`,
  plan: () => "updated the plan",
  other: (n) => `used ${n} ${n === 1 ? "tool" : "tools"}`,
};

function toolKind(tool: string | null): ToolKind {
  const t = (tool ?? "").toLowerCase();
  if (/^(bash|shell|exec|command|commandexecution|command_execution|run)$/.test(t)) return "command";
  if (/^(read|view|cat|notebookread)$/.test(t)) return "read";
  if (/^(edit|multiedit|write|delete|filechange|file_change|apply_patch|patch|notebookedit)$/.test(t)) return "edit";
  if (/^(grep|glob|search|find|ls|list)$/.test(t)) return "search";
  if (/^(webfetch|websearch|fetch|web_search)$/.test(t)) return "web";
  if (/^(agent|task)$/.test(t)) return "helper";
  if (/^(todowrite|todo|update_plan)$/.test(t)) return "plan";
  return "other";
}

function toolSummary(calls: RunEvent[]): string {
  const counts = new Map<ToolKind, number>();
  for (const call of calls) {
    const kind = toolKind(call.tool);
    counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }
  const order: ToolKind[] = ["command", "read", "edit", "search", "web", "helper", "plan", "other"];
  const text = order
    .filter((k) => counts.has(k))
    .map((k) => TOOL_WORDS[k](counts.get(k) ?? 0))
    .join(", ");
  return text ? text[0].toUpperCase() + text.slice(1) : "Worked";
}

function stepPhrase(tool: string | null, body: string): string {
  const file = body.trim().split("/").pop()?.replace(/"/g, "") ?? "";
  switch (toolKind(tool)) {
    case "read":
      return file ? `Reading ${file}` : "Reading files";
    case "edit":
      return file ? `Editing ${file}` : "Editing files";
    case "search":
      return "Searching the code";
    case "command": {
      const cmd = body.trim().split(/\s+/)[0] ?? "";
      if (cmd === "git") return "Working with git";
      if (["cargo", "npm", "pnpm", "yarn", "pytest", "go", "make"].includes(cmd)) return `Running ${cmd}`;
      return "Running a command";
    }
    case "web":
      return "Looking something up";
    case "helper":
      return "Asking a helper";
    case "plan":
      return "Planning the steps";
    default: {
      const name = (tool ?? "a tool").split("/").pop()?.split("__").pop() ?? "a tool";
      return `Using ${name}`;
    }
  }
}

interface ToolStep {
  call: RunEvent | null;
  result: RunEvent | null;
}

function pairSteps(events: RunEvent[]): ToolStep[] {
  const steps: ToolStep[] = [];
  for (const e of events) {
    if (e.kind === "tool") steps.push({ call: e, result: null });
    else {
      const open = [...steps].reverse().find((s) => s.call && !s.result && (!e.tool || s.call.tool === e.tool));
      if (open) open.result = e;
      else steps.push({ call: null, result: e });
    }
  }
  return steps;
}

function StepRow({
  step,
  laneMeta,
  hasHelperLane,
  running,
}: {
  step: ToolStep;
  laneMeta: ActivityLaneMeta;
  hasHelperLane: boolean;
  running: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [copied, copy] = useCopy();
  const tool = step.call?.tool ?? "tool";
  const kind = classifyToolKind(tool);
  const verb = step.call ? toolActionLabel(tool) : "Output";
  const detail = step.call?.body.trim() ?? "";
  const output = step.result?.body.trim() ?? "";
  return (
    <li
      className={cn(
        "grid min-w-0 items-stretch gap-x-1.5",
        hasHelperLane ? "grid-cols-[2.125rem_minmax(0,1fr)]" : "grid-cols-[1.25rem_minmax(0,1fr)]",
      )}
    >
      <ActivityLaneRail meta={laneMeta} hasHelperLane={hasHelperLane} running={running} done={Boolean(output)} />
      <div
        className={cn(
          "my-0.5 min-w-0 rounded-lg border transition-[border-color,background-color] duration-150",
          running
            ? "border-w-teal/40 bg-w-aqua/20 px-2 py-[0.1875rem]"
            : open
              ? "border-w-line2 bg-w-paper/90 px-2 py-[0.1875rem] pb-2 shadow-[0_1px_0_rgb(var(--w-ink)/0.06)]"
              : "border-transparent px-2 py-[0.1875rem] hover:border-w-line/70 hover:bg-w-sand/40",
        )}
      >
        <button
          type="button"
          onClick={() => output && setOpen((o) => !o)}
          aria-expanded={output ? open : undefined}
          className={cn("group flex min-h-6 w-full min-w-0 items-center gap-2 text-left text-w-xs text-w-text2", output && "hover:text-w-strong")}
        >
          <ToolKindIcon kind={kind} size={12} />
          <span className="shrink-0 font-medium text-w-strong">{verb}</span>
          {detail && <ActivityStepPreview kind={kind} preview={detail} running={running} />}
          {running ? (
            <span className="ml-auto inline-flex shrink-0 items-center gap-1 pl-2 text-w-3xs font-semibold text-w-link">
              <RaySpinner size={10} variant="scan" />
              <Shimmer>running</Shimmer>
            </span>
          ) : output ? (
            <span className="ml-auto flex shrink-0 items-center gap-1.5 pl-2">
              <Check size={12} weight="bold" aria-hidden className="text-w-ok/85" />
              <span className={cn("text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none", open && "rotate-90 text-w-text2")}>
                <CaretRight size={10} weight="bold" />
              </span>
            </span>
          ) : null}
        </button>
        {output && (
          <CollapsibleContent open={open}>
            <div className="mt-2 border-t border-w-line/70 pt-2">
              <div className="mb-1 flex items-center justify-between text-w-2xs font-medium text-w-muted">
                <span>Result</span>
                <button type="button" onClick={() => void copy(output)} className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-medium text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong">
                  {copied ? <Check size={10} weight="bold" className="text-w-ok" /> : <Copy size={10} weight="bold" />}
                  {copied ? "Copied" : "Copy"}
                </button>
              </div>
              <pre className="max-h-60 select-text overflow-auto whitespace-pre-wrap wrap-break-word rounded-lg border border-w-line bg-w-card p-2.5 font-mono text-w-2xs leading-relaxed text-w-text2">{output}</pre>
            </div>
          </CollapsibleContent>
        )}
      </div>
    </li>
  );
}

function ToolGroup({ events, live = false }: { events: RunEvent[]; live?: boolean }) {
  const [open, setOpen] = useState(false);
  const calls = useMemo(() => events.filter((e) => e.kind === "tool"), [events]);
  const steps = useMemo(() => pairSteps(events), [events]);
  const kinds = useMemo(() => {
    const seen = new Set<ActivityToolKind>();
    for (const call of calls) seen.add(classifyToolKind(call.tool));
    return [...seen].slice(0, 4);
  }, [calls]);
  const lanes = useMemo(
    () =>
      computeActivityLanes(
        steps,
        (s) => classifyToolKind(s.call?.tool ?? "tool"),
        (s) => s.call?.body.trim() ?? "",
      ),
    [steps],
  );
  const hasRunningStep = live && steps.some((s) => Boolean(s.call && !s.result));
  return (
    <div
      className={cn(
        "@container/tools min-w-0 max-w-full overflow-hidden rounded-xl border text-w-xs transition-[border-color,background-color,box-shadow] duration-200 ease-w-out",
        hasRunningStep
          ? "border-w-teal/45 bg-w-aqua/15"
          : open
            ? "border-w-line2 bg-w-card shadow-[0_2px_0_rgb(var(--w-ink)/0.08)]"
            : "border-w-line bg-w-card/85 hover:border-w-line2 hover:bg-w-card",
        ENTER,
      )}
    >
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        className="group flex w-full min-w-0 items-center gap-2 px-3 py-2.5 text-left text-w-text2 hover:text-w-strong"
      >
        <span className="flex shrink-0 items-center gap-0.5">
          {kinds.map((kind) => (
            <ToolKindTile key={kind} kind={kind} size="xs" />
          ))}
        </span>
        <span className="min-w-0 flex-1 truncate font-medium text-w-strong">
          {hasRunningStep ? <Shimmer className="truncate">{toolSummary(calls)}</Shimmer> : toolSummary(calls)}
        </span>
        {calls.length > 0 && (
          <span className="shrink-0 rounded-[0.3125rem] border border-w-line bg-w-paper px-1.5 py-0.5 text-w-3xs font-semibold tabular-nums text-w-muted">
            {calls.length} {calls.length === 1 ? "step" : "steps"}
          </span>
        )}
        <span className={cn("shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none", open && "rotate-90 text-w-text2")}>
          <CaretRight size={12} weight="bold" />
        </span>
      </button>
      <CollapsibleContent open={open}>
        <div className="border-t border-w-line/70 px-2 pb-2 pt-2">
          <ol className="max-h-80 overflow-y-auto overflow-x-hidden pr-0.5">
            {steps.map((step, i) => {
              const meta = lanes.rows[i];
              const running = live && Boolean(step.call && !step.result);
              return (
                <Fragment key={step.call?.id ?? step.result?.id ?? i}>
                  {meta.showPhase && (
                    <ActivityPhaseRow
                      phase={meta.phase}
                      hasHelperLane={lanes.hasHelperLane}
                      hasPrev={meta.hasPrev}
                    />
                  )}
                  <StepRow step={step} laneMeta={meta} hasHelperLane={lanes.hasHelperLane} running={running} />
                </Fragment>
              );
            })}
          </ol>
        </div>
      </CollapsibleContent>
    </div>
  );
}

function Clamp({ long, fade = "from-w-card", children }: { long: boolean; fade?: string; children: React.ReactNode }) {
  const [open, setOpen] = useState(false);
  if (!long) return <>{children}</>;
  return (
    <div>
      <CollapsibleSwap activeKey={open ? "open" : "clamped"}>
        <div className={cn("relative", !open && "max-h-64 overflow-hidden")}>
          {children}
          {!open && <div className={cn("pointer-events-none absolute inset-x-0 bottom-0 h-12 bg-linear-to-t to-transparent", fade)} />}
        </div>
      </CollapsibleSwap>
      <button type="button" onClick={() => setOpen((o) => !o)} className="mt-1 text-w-xs font-semibold text-w-link underline underline-offset-4 decoration-w-link/30 hover:decoration-w-link">
        {open ? "Show less" : "Show more"}
      </button>
    </div>
  );
}

export interface Progress {
  text: string;
  at: number;
}

export function RunTiming({
  run,
  events,
  defaultOpen = false,
  onSelectTool,
}: {
  run: SessionRun;
  events: RunEvent[] | undefined;
  defaultOpen?: boolean;
  onSelectTool?: (toolId: string) => void;
}) {
  const [allTools, setAllTools] = useState(false);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const tools = useMemo(() => toolTimingSpans(events), [events]);
  const created = Date.parse(run.created_at);
  const started = run.started_at ? Date.parse(run.started_at) : Number.NaN;
  const finished = run.finished_at ? Date.parse(run.finished_at) : Number.NaN;
  const phase = [created, started, finished].every(Number.isFinite) && started >= created && finished >= started
    ? { createdMs: created, startedMs: started, finishedMs: finished }
    : null;
  const axis = toolTimingAxis(tools, phase);
  if (!phase && !axis) return null;
  const before = phase ? phase.startedMs - phase.createdMs : 0;
  const running = phase ? phase.finishedMs - phase.startedMs : 0;
  const total = before + running;
  const start = total ? (before / total) * 100 : 0;
  const axisDuration = axis ? Math.max(1, axis.endMs - axis.startMs) : 1;
  const shownTools = allTools ? tools : tools.slice(0, 30);
  const hoveredTool = hoveredId ? shownTools.find((t) => t.id === hoveredId) ?? null : null;

  return (
    <figure
      aria-label="Measured run timing"
      className="@container/timing min-w-0 max-w-full overflow-hidden rounded-xl border border-w-line bg-w-card/85 px-3 py-2.5 text-w-2xs text-w-muted"
    >
      {phase && (
        <dl className="grid gap-y-1.5">
          <div className="grid grid-cols-[4.75rem_minmax(0,1fr)_3.25rem] items-center gap-x-2 @sm/timing:grid-cols-[5.5rem_minmax(0,1fr)_3.5rem]">
            <dt className="truncate font-medium text-w-text2">Before start</dt>
            <dd className="contents">
              <span aria-hidden className="relative h-1.5 overflow-hidden rounded-xs bg-w-sand/85">
                <span className="absolute inset-y-0 left-0 rounded-xs bg-w-gold" style={{ width: total ? `${start}%` : "0%" }} />
              </span>
              <span className="text-right tabular-nums text-w-text2">{formatDurationMs(before)}</span>
            </dd>
          </div>
          <div className="grid grid-cols-[4.75rem_minmax(0,1fr)_3.25rem] items-center gap-x-2 @sm/timing:grid-cols-[5.5rem_minmax(0,1fr)_3.5rem]">
            <dt className="truncate font-medium text-w-text2">Run</dt>
            <dd className="contents">
              <span aria-hidden className="relative h-1.5 overflow-hidden rounded-xs bg-w-sand/85">
                <span className="absolute inset-y-0 rounded-xs bg-w-teal" style={{ left: `${start}%`, width: total ? `${100 - start}%` : "0%" }} />
              </span>
              <span className="text-right tabular-nums text-w-text2">{formatDurationMs(running)}</span>
            </dd>
          </div>
        </dl>
      )}
      {axis && (
        <CollapsibleDisclosure
          defaultOpen={defaultOpen}
          className={cn(phase && "mt-2 border-t border-w-line/70 pt-2")}
          summaryClassName="w-full font-semibold text-w-text2 hover:text-w-strong"
          caretSize={10}
          summary={
            <span className="flex min-w-0 items-center justify-between gap-2">
              <span className="truncate">Trace waterfall ({tools.length})</span>
              <span className="shrink-0 text-w-3xs font-normal tabular-nums text-w-muted">
                {hoveredTool
                  ? `${hoveredTool.name} · +${formatDurationMs(hoveredTool.startedAtMs - axis.startMs)} · ${formatDurationMs(hoveredTool.durationMs)}`
                  : formatDurationMs(axisDuration)}
              </span>
            </span>
          }
        >
          {phase && !axis.sharesRun && <p className="mt-1 text-w-faint">Scaled to recorded tools</p>}
          <dl className="mt-2 grid gap-y-1" onMouseLeave={() => setHoveredId(null)}>
            {shownTools.map((tool) => {
              const left = ((tool.startedAtMs - axis.startMs) / axisDuration) * 100;
              const width = Math.max(1.5, (tool.durationMs / axisDuration) * 100);
              const kind = classifyToolKind(tool.name);
              const hot = hoveredId === tool.id;
              return (
                <div
                  key={tool.id}
                  onMouseEnter={() => setHoveredId(tool.id)}
                  onClick={onSelectTool ? () => onSelectTool(tool.id) : undefined}
                  className={cn(
                    "grid grid-cols-[4.75rem_minmax(0,1fr)_3.25rem] items-center gap-x-2 rounded-[0.375rem] px-1 py-0.5 transition-colors @sm/timing:grid-cols-[6rem_minmax(0,1fr)_3.5rem]",
                    hot && "bg-w-aqua/25",
                    onSelectTool && "cursor-pointer",
                  )}
                >
                  <dt className="flex min-w-0 items-center gap-1.5" title={tool.name}>
                    <ToolKindIcon kind={kind} size={12} className="hidden @xs/timing:inline" />
                    <span className={cn("truncate font-medium", hot ? "text-w-strong" : "text-w-text2")}>{toolActionLabel(tool.name)}</span>
                  </dt>
                  <dd className="contents">
                    <span aria-hidden className="relative h-2 overflow-hidden rounded-xs bg-w-sand/85">
                      <span
                        className={cn(
                          "absolute inset-y-0 min-w-0.5 rounded-xs transition-opacity",
                          toolKindBarClass(kind),
                          hoveredId && !hot ? "opacity-45" : "opacity-100",
                        )}
                        style={{ left: `${left}%`, width: `${width}%` }}
                      />
                    </span>
                    <span className="sr-only">Starts {formatDurationMs(tool.startedAtMs - axis.startMs)} after the axis start.</span>
                    <span className={cn("text-right tabular-nums", hot ? "font-semibold text-w-strong" : "text-w-text2")}>
                      {formatDurationMs(tool.durationMs)}
                    </span>
                  </dd>
                </div>
              );
            })}
          </dl>
          {tools.length > 30 && (
            <button type="button" onClick={() => setAllTools((value) => !value)} className="mt-2 font-semibold text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link">
              {allTools ? "Show fewer tools" : `Show ${tools.length - 30} more tools`}
            </button>
          )}
        </CollapsibleDisclosure>
      )}
    </figure>
  );
}

export function StatusLine({ text }: { text: string }) {
  return (
    <div className="px-1 py-0.5">
      <ActivityPhasePill text={text} />
    </div>
  );
}

export function RunTurn({
  run,
  session,
  agent,
  agentName,
  events,
  previous,
  handles,
  onOpenAgent,
  onRetry,
  progress,
}: {
  run: SessionRun;
  session: SessionBrief;
  agent?: WorldAgent | null;
  agentName: string;
  events: RunEvent[] | undefined;
  previous?: string;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  onRetry?: (run: SessionRun) => Promise<void>;
  progress?: Progress | null;
}) {
  const [retrying, setRetrying] = useState(false);
  const [retryNote, setRetryNote] = useState<string | null>(null);
  const [retryFailed, setRetryFailed] = useState(false);
  const request = useMemo(() => runRequest(run, session, agentName), [run, session, agentName]);
  const items = useMemo(() => threadItems(run, events), [run, events]);
  const live = run.status === "running" || run.status === "queued";
  const liveState = useLiveRun(run.id);
  const transcript = useRunTranscript(run.id, run.status);
  const [thinkingExpanded, setThinkingExpanded] = useThinkingPref();
  const hydrated = !live && transcript.state === "ok" && transcript.blocks.length > 0;
  const groupedTranscript = useMemo(
    () => (hydrated ? groupTranscriptBlocks(transcript.blocks) : []),
    [hydrated, transcript.blocks],
  );
  const hasThinking = useMemo(() => {
    if (hydrated) return transcript.blocks.some((b) => b.kind === "thinking" && b.text.trim().length > 0);
    return !!liveState?.blocks.some((b) => b.kind === "thinking" && b.text.trim().length > 0);
  }, [hydrated, transcript.blocks, liveState]);
  const quoteSource = `run:${run.id}`;
  const deviceName = transcript.device?.name || agent?.runner_name || "your device";
  const statusText = useMemo(() => {
    if (run.status === "queued") return run.waiting_for === "disk" ? WAITING_FOR_DISK : run.kind === "followup" ? "Waiting for the running work to take it" : run.kind === "direct" ? "Handing it to your Mac" : "Waiting for a free slot";
    const list = events ?? [];
    const latest = list[list.length - 1];
    const latestAt = latest ? Date.parse(latest.created_at) : 0;
    if (progress && progress.at >= latestAt) return progress.text;
    if (!latest) return `${agentName} is thinking`;
    if (latest.kind === "text") return `${agentName} is writing`;
    const call = [...list].reverse().find((e) => e.kind === "tool");
    return call ? stepPhrase(call.tool, call.body) : `${agentName} is thinking`;
  }, [run.status, events, progress, agentName]);
  const usage = formatUsage(
    run.cost_usd,
    run.input_tokens + run.cached_input_tokens + run.output_tokens,
    false,
    run.cache_usage_measured ? { inputTokens: run.input_tokens, cachedInputTokens: run.cached_input_tokens } : undefined,
  );
  const retry = async () => {
    if (!onRetry || retrying) return;
    setRetrying(true);
    setRetryNote(null);
    setRetryFailed(false);
    try {
      await onRetry(run);
      setRetryNote("Retry queued. The new attempt will appear below.");
    } catch (error) {
      setRetryFailed(true);
      setRetryNote(error instanceof Error && error.message.startsWith("409 ") ? error.message.slice(4) : "Could not retry this run.");
    } finally {
      setRetrying(false);
    }
  };
  const savedCards = useMemo(
    () =>
      items
        .filter((item): item is Extract<(typeof items)[number], { kind: "text" }> => item.kind === "text")
        .flatMap((item) => splitBlocks(item.body).cards),
    [items],
  );
  const hydratedHasCards = useMemo(
    () =>
      hydrated &&
      transcript.blocks.some(
        (b) => b.kind === "submessage" && splitBlocks(b.text).cards.length > 0,
      ),
    [hydrated, transcript.blocks],
  );
  const lastHydratedFinalIdx = useMemo(() => {
    for (let idx = groupedTranscript.length - 1; idx >= 0; idx--) {
      const entry = groupedTranscript[idx];
      if (entry.kind === "block" && entry.block.kind === "submessage" && entry.block.phase !== "commentary") {
        return idx;
      }
    }
    return -1;
  }, [groupedTranscript]);
  const activityCounts = useMemo(() => {
    const counts: Partial<Record<ActivityToolKind, number>> = {};
    if (hydrated) {
      for (const b of transcript.blocks) {
        if (b.kind === "tool") {
          const k = classifyToolKind(b.tool);
          counts[k] = (counts[k] ?? 0) + 1;
        }
      }
    } else {
      for (const e of events ?? []) {
        if (e.kind === "tool") {
          const k = classifyToolKind(e.tool);
          counts[k] = (counts[k] ?? 0) + 1;
        }
      }
    }
    return counts;
  }, [hydrated, transcript.blocks, events]);
  const hasActivityCounts = Object.keys(activityCounts).length > 0;
  return (
    <>
      <DayDivider at={run.created_at} previous={previous} />
      <div className={cn("group ml-auto max-w-[min(92%,46rem)] select-text rounded-lg border border-w-teal/30 bg-w-aqua/20 px-3.5 py-3 text-w-sm leading-relaxed", ENTER)}>
        <p className="mb-1 flex flex-wrap items-center gap-1.5 text-w-xs font-semibold text-w-link">
          {request.from}
          {request.notes.map((n) => (
            <span key={n} className="rounded-md bg-w-invert px-1.5 py-px text-w-3xs text-w-oninvert">
              {n}
            </span>
          ))}
        </p>
        <div className="max-h-64 overflow-y-auto text-w-text">
          <RichText text={request.text || "(empty prompt)"} handles={handles} onOpenAgent={onOpenAgent} />
        </div>
        <div className="mt-1.5 flex items-start justify-end gap-2 border-t border-w-teal/15 pt-1.5">
          <CollapsibleDisclosure
            className="mr-auto min-w-0 flex-1 text-w-2xs text-w-text2"
            summary="Full prompt"
            summaryClassName="font-medium text-w-muted hover:text-w-strong"
            caretSize={10}
          >
            <pre className="mt-1.5 max-h-60 select-text overflow-auto whitespace-pre-wrap rounded-md border border-w-line bg-w-card p-2 font-mono text-w-2xs">{run.prompt}</pre>
          </CollapsibleDisclosure>
          <CopyButton text={request.text} />
          <MessageStamp createdAt={run.created_at} />
        </div>
      </div>
      {!live && <RunTiming run={run} events={events} />}
      {!live && (transcript.state === "offline" || transcript.state === "missing" || transcript.state === "encrypted") && (
        <TranscriptNotice
          state={transcript.state}
          deviceName={deviceName}
          onRetry={transcript.retry}
          loading={transcript.loading}
        />
      )}
      {(hasActivityCounts || hasThinking || (hydrated && transcript.hasMore && !!transcript.prevCursor)) && (
        <RunActivitySummary
          counts={activityCounts}
          extra={
            <>
              {hydrated && transcript.hasMore && transcript.prevCursor && (
                <button
                  type="button"
                  onClick={transcript.loadEarlier}
                  disabled={transcript.loadingMore}
                  className="rounded-md border border-w-line bg-w-card px-2 py-0.5 text-w-2xs font-medium text-w-text2 hover:bg-w-sand hover:text-w-strong disabled:opacity-60"
                >
                  {transcript.loadingMore ? <Shimmer>Loading earlier</Shimmer> : "Earlier steps"}
                </button>
              )}
              {hasThinking && (
                <button
                  type="button"
                  onClick={() => setThinkingExpanded(!thinkingExpanded)}
                  className="rounded-md border border-w-line bg-w-card px-2 py-0.5 text-w-2xs font-medium text-w-text2 hover:bg-w-sand hover:text-w-strong"
                >
                  Reasoning: {thinkingExpanded ? "expanded" : "collapsed"}
                </button>
              )}
            </>
          }
        />
      )}
      {hydrated ? (
        <>
          {groupedTranscript.map((entry, idx) => {
            if (entry.kind === "tools") {
              return <TranscriptToolGroup key={entry.id} tools={entry.tools} />;
            }
            const block = entry.block;
            if (block.kind === "thinking") {
              return (
                <TranscriptThinkingBlock
                  key={entry.id}
                  block={block}
                  agent={agent}
                  onOpenAgent={onOpenAgent}
                  quoteSource={quoteSource}
                  quoteLabel={`${agentName}'s reasoning`}
                />
              );
            }
            if (block.kind === "error") {
              const parsed = parseStatusError(block.text);
              return (
                <div key={entry.id} role="alert" className={cn("w-fit max-w-xl rounded-lg border border-w-danger/35 bg-w-rose/55 px-2.5 py-1.5 text-w-xs text-w-text", ENTER)}>
                  <div className="flex items-start gap-2">
                    <WarningCircle size={14} weight="bold" aria-hidden className="mt-0.5 shrink-0 text-w-danger" />
                    <div className="min-w-0 flex-1 space-y-0.5">
                      {(parsed.source || parsed.meta) && (
                        <div className="flex flex-wrap items-baseline gap-x-1.5 leading-snug">
                          {parsed.source && <span className="font-semibold text-w-danger">{parsed.source} error</span>}
                          {parsed.meta && <span className="text-w-2xs text-w-muted">{parsed.meta}</span>}
                        </div>
                      )}
                      <div className="select-text whitespace-pre-wrap wrap-break-word leading-snug text-w-text">
                        <Clamp long={parsed.detail.length > 600}>{parsed.detail}</Clamp>
                      </div>
                    </div>
                  </div>
                </div>
              );
            }
            const { text: rawText, cards } = splitBlocks(block.text);
            const clean = stripControlBlocks(rawText).trim();
            if (!clean && cards.length === 0) return null;
            if (block.phase === "commentary" && cards.length === 0) {
              return (
                <div
                  key={entry.id}
                  {...quoteProps(quoteSource, `${agentName}'s run`)}
                  className="border-l-2 border-w-line pl-3 text-w-sm text-w-text"
                >
                  <LocalPathContext.Provider value={agent ?? null}>
                    <RichText text={clean} handles={handles} onOpenAgent={onOpenAgent} />
                  </LocalPathContext.Provider>
                </div>
              );
            }
            const isLastFinal = idx === lastHydratedFinalIdx;
            return (
              <div key={entry.id} className={cn(BUBBLE, "group relative", ENTER)}>
                {clean && <CopyButton text={clean} className="absolute right-1.5 top-1.5 bg-w-card" />}
                {clean && (
                  <Clamp long={clean.length > 1600}>
                    <div {...quoteProps(quoteSource, `${agentName}'s run`)}>
                      <LocalPathContext.Provider value={agent ?? null}>
                        <RichText text={clean} handles={handles} onOpenAgent={onOpenAgent} />
                      </LocalPathContext.Provider>
                    </div>
                  </Clamp>
                )}
                {cards.map((card, j) => (
                  <ReportCard key={j} card={card} handles={handles} onOpenAgent={onOpenAgent} />
                ))}
                {isLastFinal && (
                  <div className="mt-1 flex items-center justify-end gap-2">
                    {usage && <span className="mr-auto text-w-2xs tabular-nums text-w-muted">{usage}</span>}
                    <MessageStamp createdAt={run.finished_at ?? run.created_at} />
                  </div>
                )}
              </div>
            );
          })}
          {!hydratedHasCards && savedCards.length > 0 && (
            <div className={cn(BUBBLE, "group relative", ENTER)}>
              {savedCards.map((card, j) => (
                <ReportCard key={j} card={card} handles={handles} onOpenAgent={onOpenAgent} />
              ))}
              {lastHydratedFinalIdx === -1 && (
                <div className="mt-1 flex items-center justify-end gap-2">
                  {usage && <span className="mr-auto text-w-2xs tabular-nums text-w-muted">{usage}</span>}
                  <MessageStamp createdAt={run.finished_at ?? run.created_at} />
                </div>
              )}
            </div>
          )}
          {transcript.hasMore && !transcript.prevCursor && transcript.nextCursor && (
            <div className="pt-1">
              <button
                type="button"
                onClick={transcript.loadMore}
                disabled={transcript.loadingMore}
                className="rounded-md border border-w-line px-2 py-0.5 text-w-xs text-w-text2 hover:bg-w-sand/60 hover:text-w-strong disabled:opacity-60"
              >
                {transcript.loadingMore ? <Shimmer>Loading more steps</Shimmer> : "Load more steps"}
              </button>
            </div>
          )}
        </>
      ) : (
        items.map((item, i) => {
          if (item.kind === "tools") return <ToolGroup key={item.id} events={item.events} live={live && i === items.length - 1} />;
          if (item.kind === "error") {
            const parsed = parseStatusError(item.body);
            return (
              <div key={item.id} role="alert" className={cn("w-fit max-w-xl rounded-lg border border-w-danger/35 bg-w-rose/55 px-2.5 py-1.5 text-w-xs text-w-text", ENTER)}>
                <div className="flex items-start gap-2">
                  <WarningCircle size={14} weight="bold" aria-hidden className="mt-0.5 shrink-0 text-w-danger" />
                  <div className="min-w-0 flex-1 space-y-0.5">
                    {(parsed.source || parsed.meta) && (
                      <div className="flex flex-wrap items-baseline gap-x-1.5 leading-snug">
                        {parsed.source && <span className="font-semibold text-w-danger">{parsed.source} error</span>}
                        {parsed.meta && <span className="text-w-2xs text-w-muted">{parsed.meta}</span>}
                      </div>
                    )}
                    <div className="select-text whitespace-pre-wrap wrap-break-word leading-snug text-w-text">
                      <Clamp long={parsed.detail.length > 600}>
                        {parsed.detail}
                      </Clamp>
                    </div>
                  </div>
                </div>
              </div>
            );
          }
          const { text, cards } = splitBlocks(item.body);
          const sessionMatch = cards.length === 0 ? text.trim().match(/^Session started:\s+([0-9a-zA-Z_-]+)$/) : null;
          if (sessionMatch) {
            return (
              <div key={item.id} className="inline-flex max-w-full items-center gap-1.5 rounded-md border border-w-line bg-w-paper/70 px-2 py-1 font-mono text-w-2xs text-w-muted">
                <Terminal size={12} weight="bold" aria-hidden className="shrink-0 text-w-faint" />
                <span className="truncate">Session {sessionMatch[1]}</span>
              </div>
            );
          }
          const lastText = !items.slice(i + 1).some((n) => n.kind === "text");
          return (
            <div key={item.id} className={cn(BUBBLE, "group relative", ENTER)}>
              {text && <CopyButton text={text} className="absolute right-1.5 top-1.5 bg-w-card" />}
              {text && (
                <Clamp long={text.length > 1600}>
                  <div {...quoteProps(quoteSource, `${agentName}'s run`)}>
                    <LocalPathContext.Provider value={agent ?? null}>
                      <RichText text={text} handles={handles} onOpenAgent={onOpenAgent} />
                    </LocalPathContext.Provider>
                  </div>
                </Clamp>
              )}
              {cards.map((card, j) => (
                <ReportCard key={j} card={card} handles={handles} onOpenAgent={onOpenAgent} />
              ))}
              {lastText && !live && (
                <div className="mt-1 flex items-center justify-end gap-2">
                  {usage && <span className="mr-auto text-w-2xs tabular-nums text-w-muted">{usage}</span>}
                  <MessageStamp createdAt={run.finished_at ?? run.created_at} />
                </div>
              )}
            </div>
          );
        })
      )}
      {!hydrated && liveState && liveState.blocks.length > 0 && (() => {
        const normalize = (value: string) => stripControlBlocks(value).replace(/\s+/g, " ").trim();
        const recordedTexts = items
          .filter((item) => item.kind === "text")
          .map((item) => normalize(item.body))
          .filter(Boolean);
        const visibleBlocks = liveState.blocks.filter((block) => {
          if (block.kind === "thinking") return block.text.trim().length > 0;
          if (!live) return false;
          const clean = normalize(block.text);
          if (!clean) return false;
          return !recordedTexts.some((rec) => rec === clean || rec.includes(clean) || (clean.length >= 24 && clean.includes(rec)));
        });
        if (visibleBlocks.length === 0) return null;
        return (
          <div className="space-y-1.5">
            {visibleBlocks.map((block) => {
              if (block.kind === "thinking") {
                return (
                  <LiveThinkingBlock
                    key={`t:${block.id}`}
                    block={block}
                    agent={agent}
                    onOpenAgent={onOpenAgent}
                    quoteSource={quoteSource}
                    quoteLabel={`${agentName}'s reasoning`}
                  />
                );
              }
              const clean = stripControlBlocks(block.text).trim();
              return (
                <div
                  key={`s:${block.id}`}
                  {...quoteProps(quoteSource, `${agentName}'s run`)}
                  className="border-l-2 border-w-line pl-3 text-w-sm text-w-text"
                >
                  <LocalPathContext.Provider value={agent ?? null}>
                    <RichText text={clean} handles={handles} onOpenAgent={onOpenAgent} />
                  </LocalPathContext.Provider>
                </div>
              );
            })}
          </div>
        );
      })()}
      {run.steered_into && (
        <p className="text-w-xs text-w-text2">
          {run.interrupt ? "Stopped the step it was on and passed this into the running work." : "Passed into the running work."}
        </p>
      )}
      {live && <StatusLine text={statusText} />}
      {!live && run.status !== "completed" && !items.some((i) => i.kind === "error") && !transcript.blocks.some((b) => b.kind === "error") && (
        <p className="text-w-xs text-w-danger">This run ended as {run.status.replace("_", " ")}.</p>
      )}
      {onRetry && run.retry_mode && (
        <div className="flex flex-wrap items-center gap-2 text-w-xs text-w-text2">
          <button type="button" onClick={() => void retry()} disabled={retrying} className={cn(CHUNKY, "bg-w-gold px-2 py-1 text-w-xs hover:bg-w-gold2")}>
            {retrying ? <Shimmer>Queuing</Shimmer> : run.kind === "turn" ? "Retry reply" : run.retry_mode === "resume" ? "Resume work" : "Retry with saved files"}
          </button>
          <span>
            {run.retry_mode === "resume"
              ? "Continues in the same CLI session with its previous conversation context."
              : "Starts a new CLI session in the same task folder, with its saved files still available."}
          </span>
        </div>
      )}
      {retryNote && <p role={retryFailed ? "alert" : "status"} className={cn("text-w-xs", retryFailed ? "text-w-danger" : "text-w-text2")}>{retryNote}</p>}
    </>
  );
}

export function sessionTitle(session: SessionBrief, agentName?: string): string {
  if (session.title) return session.title;
  if (session.task_title) return session.role === "review" ? `Review: ${session.task_title}` : session.task_title;
  if (session.role === "main" && agentName) return `${agentName} main`;
  return ROLE_LABEL[session.role] ?? session.role;
}

export function SessionTab({ sessionId, agents, onOpenAgent, onTitle }: { sessionId: string; agents: WorldAgent[]; onOpenAgent: (id: string) => void; onTitle?: (title: string) => void }) {
  const [session, setSession] = useState<SessionBrief | null>(null);
  const [missing, setMissing] = useState(false);
  const titleRef = useRef(onTitle);
  titleRef.current = onTitle;
  const load = useCallback(() => {
    worldApi
      .sessions(undefined, sessionId)
      .then((list) => {
        const found = list.find((s) => s.id === sessionId) ?? null;
        setSession(found);
        setMissing(!found);
        if (found) titleRef.current?.(sessionTitle(found, agents.find((a) => a.id === found.agent_id)?.name));
      })
      .catch(() => setMissing(true));
  }, [sessionId, agents]);
  useEffect(load, [load]);
  return (
    <StateReveal stateKey={missing ? "missing" : !session ? "loading" : `session:${session.id}`} className="h-full overflow-hidden bg-w-paper">
      {missing ? (
        <EmptyStage className="h-full">
          <EmptyState size="lg" icon={ClockCounterClockwise} title="Session unavailable" description="This session is closed or you cannot open it." />
        </EmptyStage>
      ) : !session ? (
        <ChatSkeleton rows={4} label="Opening the session" />
      ) : (
        <SessionDetail key={session.id} session={session} agents={agents} onSessionRefresh={load} onOpenAgent={onOpenAgent} workshop={false} />
      )}
    </StateReveal>
  );
}

export function SessionDetail({
  session,
  agents,
  onSessionRefresh,
  onOpenAgent,
  workshop = true,
}: {
  session: SessionBrief;
  agents: WorldAgent[];
  onSessionRefresh: () => void;
  onOpenAgent: (id: string) => void;
  workshop?: boolean;
}) {
  const [runs, setRuns] = useState<SessionRun[]>([]);
  const [events, setEvents] = useState<Record<string, RunEvent[]>>({});
  const [text, setText] = useDraft(`session:${session.id}`);
  const [reviewer, setReviewer] = useState("");
  const [reviewCli, setReviewCli] = useState("");
  const [reviewModel, setReviewModel] = useState("");
  const [focus, setFocus] = useState("");
  const [showReview, setShowReview] = useState(false);
  const [interrupt, setInterrupt] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const loaded = useRef<Set<string>>(new Set());
  const fetching = useRef<Set<string>>(new Set());
  const lastEvent = useRef<Record<string, number>>({});
  const texts = useRef<Map<string, { prompt: string; output: string | null; done: boolean }>>(new Map());
  const seeded = useRef(false);
  const handles = useAgentHandles(agents);
  const agent = agents.find((a) => a.id === session.agent_id);
  const handleName = agent?.name ?? "The agent";
  const { backends, loading: backendsLoading } = useBackendCatalog();
  const reviewTargetCli = reviewCli || session.backend || agent?.cli || "claude";

  const agentName = handleName;
  const effectiveReviewCli = reviewTargetCli;
  const reviewModels = cliModelsFor(effectiveReviewCli, backends, effectiveReviewCli === "claude" ? ["fable"] : []);
  const [hasEarlier, setHasEarlier] = useState(false);
  const [ready, setReady] = useState(false);
  const fromBottom = useRef(0);
  const loadEvents = useCallback((list: SessionRun[]) => {
    for (const run of list) {
      const live = runIsLive(run);
      if (loaded.current.has(run.id) || fetching.current.has(run.id)) continue;
      fetching.current.add(run.id);
      const after = lastEvent.current[run.id];
      worldApi
        .runEvents(run.id, after, !live)
        .then((fresh) => {
          if (fresh.length) lastEvent.current[run.id] = fresh[fresh.length - 1].id;
          if (!live) loaded.current.add(run.id);
          if (after === undefined) setEvents((prev) => ({ ...prev, [run.id]: fresh }));
          else if (fresh.length)
            setEvents((prev) => {
              const have = prev[run.id] ?? [];
              const last = have.length ? have[have.length - 1].id : -1;
              return { ...prev, [run.id]: [...have, ...fresh.filter((e) => e.id > last)] };
            });
        })
        .catch(() => {})
        .finally(() => fetching.current.delete(run.id));
    }
  }, []);
  const fillText = useCallback((list: SessionRun[]) => {
    for (const run of list) {
      const known = texts.current.get(run.id);
      if (known && (known.done || runIsLive(run))) continue;
      worldApi
        .runText(run.id)
        .then(({ prompt, output }) => {
          texts.current.set(run.id, { prompt, output, done: !runIsLive(run) });
          setRuns((prev) => prev.map((r) => (r.id === run.id ? { ...r, prompt, output } : r)));
        })
        .catch(() => {});
    }
  }, []);
  const withText = (run: SessionRun): SessionRun => {
    const known = texts.current.get(run.id);
    return known ? { ...run, prompt: known.prompt, output: known.output } : run;
  };
  const remember = (list: SessionRun[]) => {
    for (const run of list) texts.current.set(run.id, { prompt: run.prompt, output: run.output, done: !runIsLive(run) });
  };
  const refresh = useCallback(() => {
    const light = seeded.current;
    const id = session.id;
    worldApi
      .sessionRuns(id, undefined, light)
      .then((page) => {
        if (id !== sessionRef.current) return;
        seeded.current = true;
        setReady(true);
        if (!light) remember(page);
        const next = page.map(withText);
        setRuns((prev) => {
          const first = next[0]?.created_at;
          const older = first ? prev.filter((run) => run.created_at < first) : [];
          if (!older.length) setHasEarlier(next.length >= RUN_PAGE);
          return [...older, ...next];
        });
        loadEvents(next);
        if (light) fillText(page);
      })
      .catch(() => {
        if (id === sessionRef.current) setReady(true);
      });
  }, [session.id, loadEvents, fillText]);
  const loadEarlier = () => {
    const first = runs[0]?.created_at;
    if (!first) return;
    worldApi
      .sessionRuns(session.id, first)
      .then((page) => {
        remember(page);
        setHasEarlier(page.length >= RUN_PAGE);
        setRuns((prev) => [...page.filter((run) => !prev.some((p) => p.id === run.id)), ...prev]);
        loadEvents(page);
      })
      .catch(() => {});
  };
  const sessionRef = useRef(session.id);
  useEffect(() => {
    sessionRef.current = session.id;
    seeded.current = false;
    texts.current = new Map();
    loaded.current = new Set();
    fetching.current = new Set();
    lastEvent.current = {};
    fromBottom.current = 0;
    setReady(false);
    setRuns([]);
    setEvents({});
  }, [session.id]);
  const pending = useRef<number | null>(null);
  const refreshSoon = useCallback(() => {
    if (pending.current !== null) return;
    pending.current = window.setTimeout(() => {
      pending.current = null;
      refresh();
    }, 1200);
  }, [refresh]);
  useEffect(() => () => {
    if (pending.current !== null) window.clearTimeout(pending.current);
  }, []);
  useEffect(() => refresh(), [refresh]);
  const match = useCallback((e: WorldEvent) => e.agent_id === session.agent_id && (e.type.startsWith("run.") || e.type.startsWith("session.") || e.type.startsWith("review.")), [session.agent_id]);
  useWorldRefresh(refreshSoon, match);
  const pickedUp = useCallback((e: WorldEvent) => e.agent_id === session.agent_id && (e.type === "run.started" || e.type === "run.steered"), [session.agent_id]);
  useWorldRefresh(refresh, pickedUp);
  const liveRun = [...runs].reverse().find((r) => r.status === "running" || r.status === "queued");
  const runningRun = runs.find((r) => r.status === "running");
  const stopTarget = runningRun ?? (liveRun && liveRun.kind !== "turn" ? liveRun : null);
  const [stopping, setStopping] = useState<"step" | "run" | null>(null);
  const stop = async (mode: "step" | "run") => {
    const target = mode === "step" ? runningRun : stopTarget;
    if (!target || stopping) return;
    const queuedOnly = target.status === "queued";
    if (
      mode === "run" &&
      !(await confirmAction(
        queuedOnly
          ? `Withdraw ${agentName}'s queued run? It will not start.`
          : `Stop ${agentName}'s run? The work so far stays, and you can resume it later.`,
        { action: queuedOnly ? "Withdraw run" : "Stop run", danger: true },
      ))
    )
      return;
    setStopping(mode);
    try {
      await worldApi.stopRun(target.id, mode);
      setNote(
        mode === "step"
          ? "Stopping the current step. It will carry on with the rest."
          : queuedOnly
            ? "Withdrew the queued run."
            : "Stopping the run.",
      );
      refresh();
    } catch (error) {
      setNote(error instanceof Error ? error.message : "Could not stop it.");
    } finally {
      setStopping(null);
    }
  };
  const live = !!liveRun;
  const liveKind = liveRun?.kind ?? null;
  const [progress, setProgress] = useState<Progress | null>(null);
  useEffect(() => {
    if (!liveKind) {
      setProgress(null);
      return;
    }
    const onEvent = (ev: Event) => {
      const e = (ev as CustomEvent<WorldEvent>).detail;
      if (e.agent_id !== session.agent_id) return;
      const p = e.payload ?? {};
      if (e.type === "agent.progress" && typeof p.text === "string" && p.text.trim() && (!p.run_kind || p.run_kind === liveKind)) {
        setProgress({ text: p.text.trim(), at: Date.now() });
      } else if (e.type === "agent.status" && liveKind !== "turn" && typeof p.detail === "string" && p.detail.trim() && p.status !== "idle") {
        setProgress({ text: p.detail.trim(), at: Date.now() });
      }
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [liveKind, session.agent_id]);
  useEffect(() => {
    if (!live) return;
    const timer = window.setInterval(refresh, 15000);
    return () => window.clearInterval(timer);
  }, [live, refresh]);
  const eventCount = Object.values(events).reduce((n, list) => n + list.length, 0);
  useLayoutEffect(() => {
    const box = scrollRef.current;
    if (box) box.scrollTop = box.scrollHeight - box.clientHeight - fromBottom.current;
  }, [runs.length, eventCount, ready]);

  const isMain = session.role === "main";
  const canTalk = session.status !== "archived" && (isMain || session.role === "task" || session.role === "review" || session.role === "direct");

  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!text.trim() || sending) return;
    setSending(true);
    try {
      if (isMain) await worldApi.send(session.agent_id, text.trim());
      else await worldApi.followUp(session.id, text.trim(), interrupt && (session.running || !!runningRun));
      setText("");
      setInterrupt(false);
      setNote(null);
      refresh();
    } catch (error) {
      setNote(error instanceof WorldApiError ? error.message : error instanceof Error && /^4\d\d /.test(error.message) ? error.message.slice(4) : isMain ? "Could not send that message." : "Could not send that follow-up.");
    } finally {
      setSending(false);
    }
  };

  const review = async () => {
    try {
      const pick = reviewer === "model" ? { cli: reviewCli || null, model: reviewModel.trim() || null } : { agentId: reviewer || null };
      await worldApi.review(session.id, pick, focus.trim() || null);
      setFocus("");
      setShowReview(false);
      setNote("Review requested. The verdict goes to the agent and shows up as a new reviewer session.");
      onSessionRefresh();
    } catch (error) {
      setNote(error instanceof WorldApiError ? error.message : "Could not request a review for this session.");
    }
  };

  const retry = async (run: SessionRun) => {
    await worldApi.retryRun(run.id);
    refresh();
    onSessionRefresh();
  };

  const retryable = [...runs].reverse().find((run) => run.retryable)?.id;
  const usage = formatUsage(session.cost_usd, session.tokens, false, {
    inputTokens: session.input_tokens,
    cachedInputTokens: session.cached_input_tokens,
  });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="border-b border-w-line px-4 py-3">
        <div className="flex items-center gap-2">
          <h3 className="min-w-0 flex-1 truncate text-w-lg font-semibold text-w-strong">{sessionTitle(session, agent?.name)}</h3>
          {workshop && session.role === "direct" && <OpenWorkshop detail={{ sessionId: session.id, agentId: session.agent_id }} label="Folder" />}
          {workshop && (session.role === "task" || session.role === "review") && (
            <OpenWorkshop detail={{ sessionId: session.role === "task" ? session.id : null, taskId: session.task_id, agentId: session.agent_id }} label="Folder" />
          )}
          {(session.role === "direct" || session.role === "task" || session.role === "review") && (
            <OpenT3DiffButton
              runnerId={agent?.runner_id}
              sessionId={session.id}
              title={`Changes · ${sessionTitle(session, agent?.name)}`}
              summary={agent ? `${agent.name} · ${ROLE_LABEL[session.role] ?? session.role}` : ROLE_LABEL[session.role] ?? session.role}
            />
          )}
        </div>
        <p className="mt-0.5 truncate text-w-xs text-w-text2">
          {agent ? `${agent.name} · ` : ""}
          {ROLE_LABEL[session.role] ?? session.role} on {runtimeName(session.backend, session.model)} · {session.status}
          {session.running ? " · working now" : ""}
          {usage ? ` · ${usage}` : ""}
        </p>
        {canTalk && !isMain && stopTarget && (
          <div className="mt-2 flex flex-wrap gap-2">
            {runningRun && (session.role === "task" && (runningRun.kind === "task" || runningRun.kind === "followup") || session.role === "direct" && runningRun.kind === "direct") && (
              <button
                type="button"
                onClick={() => void stop("step")}
                disabled={!!stopping}
                title="Stop the current step, keep the task going"
                className={BTN_SECONDARY_SM}
              >
                {stopping === "step" ? <Shimmer>Stopping</Shimmer> : "Stop step"}
              </button>
            )}
            <button
              type="button"
              onClick={() => void stop("run")}
              disabled={!!stopping}
              title={stopTarget.status === "queued" ? "Withdraw this queued run" : "End this run now"}
              className={cn(CHUNKY, "px-2.5 py-1 text-w-xs bg-w-alert text-w-onalert hover:bg-w-coral")}
            >
              {stopping === "run" ? <Shimmer>Stopping</Shimmer> : stopTarget.status === "queued" ? "Withdraw queued" : "Stop run"}
            </button>
          </div>
        )}
        {session.summary && (
          <CollapsibleDisclosure
            className="mt-1 text-w-sm"
            summary="Last report"
            summaryClassName="text-w-xs font-medium text-w-muted hover:text-w-strong"
            caretSize={10}
          >
            <pre className="mt-1 max-h-48 select-text overflow-auto whitespace-pre-wrap rounded-md bg-w-card p-2 font-sans text-w-xs">{session.summary}</pre>
          </CollapsibleDisclosure>
        )}
      </div>
      <div
        ref={scrollRef}
        onScroll={(e) => {
          const box = e.currentTarget;
          const gap = box.scrollHeight - box.clientHeight - box.scrollTop;
          fromBottom.current = gap < 40 ? 0 : gap;
        }}
        className={cn("min-h-0 flex-1 space-y-2 overflow-y-auto px-4 py-3", ready ? "motion-safe:animate-w-fade" : "opacity-0")}
      >
        {ready && runs.length === 0 && (
          <EmptyStage className="min-h-60">
            <EmptyState size="lg" icon={ChatCircleText} title="No messages yet" description={workshop ? "Send a message below to start this session." : "Ask for a change below and the agent works on it here."} />
          </EmptyStage>
        )}
        {hasEarlier && (
          <button type="button" onClick={loadEarlier} className="mx-auto block rounded-md border-2 border-w-line2 bg-w-field/70 px-3 py-1 text-w-xs text-w-text2 hover:border-w-ink">
            Show earlier
          </button>
        )}
        {runs.map((run, i) => (
          <RunTurn
            key={run.id}
            run={run}
            session={session}
            agent={agent}
            agentName={agentName}
            events={events[run.id]}
            previous={runs[i - 1]?.created_at}
            handles={handles}
            onOpenAgent={onOpenAgent}
            onRetry={run.id === retryable ? retry : undefined}
            progress={run.id === liveRun?.id ? progress : null}
          />
        ))}
      </div>
      {canTalk ? (
        <div className="space-y-2 border-t-2 border-w-line bg-w-card/70 px-4 py-3">
          {showReview && session.role === "task" && (
            <div className="flex flex-wrap gap-2">
              <WSelect
                ariaLabel="Reviewer"
                className={cn(reviewer === "model" ? "w-full sm:w-40" : "w-full sm:w-56", "flex-none")}
                value={reviewer}
                onChange={setReviewer}
                options={[
                  { value: "", label: "Default reviewer", hint: agent ? reviewerLabel(agent.reviewer, agent) : undefined },
                  { value: "model", label: "Pick a model" },
                  ...agents.map((a) => ({ value: a.id, label: `${a.name}'s model`, hint: a.model })),
                ]}
              />
              {reviewer === "model" && (
                <>
                  <CliPicker
                    ariaLabel="Reviewer CLI"
                    className="w-full flex-none sm:w-44"
                    value={reviewCli}
                    loading={backendsLoading}
                    onChange={setReviewCli}
                    options={[
                      { value: "", label: "Session's CLI", hint: session.backend },
                      ...["claude", "codex", "cursor", "omp", ...( "opencode" in backends ? ["opencode"] : [])].map((c) => ({
                        value: c,
                        label: c === "claude" ? "Claude Code" : c === "codex" ? "Codex" : c === "cursor" ? "Cursor" : c === "opencode" ? "OpenCode" : "oh-my-pi",
                      })),
                    ]}
                  />
                  <div className="min-w-44 flex-1">
                    <ModelPicker
                      cli={effectiveReviewCli}
                      ariaLabel="Reviewer model"
                      value={reviewModel}
                      onChange={setReviewModel}
                      placeholder="Model, e.g. fable"
                      options={reviewModels}
                      loading={backendsLoading}
                      defaultModel={backends[effectiveReviewCli]?.default_model}
                      labels={backends[effectiveReviewCli]?.labels}
                    />
                  </div>
                </>
              )}
              <div className="min-w-56 flex-1">
                <VoiceField placeholder="Review focus (optional)" ariaLabel="Review focus" value={focus} onChange={setFocus} />
              </div>
              <button type="button" onClick={() => void review()} className={cn(CHUNKY, "bg-w-gold px-3 text-w-sm hover:bg-w-gold2")}>
                Request review
              </button>
            </div>
          )}
          <form onSubmit={send} className="flex items-end gap-2">
            <VoiceField
              composer
              placeholder={isMain ? `Message ${agentName}'s main mind` : session.role === "review" ? "Ask this reviewer something" : session.role === "direct" ? (runningRun ? `Tell ${agentName} something while it works` : `Ask ${agentName} or tell it what to change`) : "Tell this executor something, or ask it a question"}
              ariaLabel="Follow-up"
              value={text}
              onChange={setText}
            />
            {(session.role === "task" && session.running || session.role === "direct" && !!runningRun) && !isMain && (
              <button
                type="button"
                onClick={() => setInterrupt((s) => !s)}
                aria-pressed={interrupt}
                title="Interrupt the current step first"
                className={cn(CHUNKY, "h-10 whitespace-nowrap px-3 text-w-sm", interrupt ? "bg-w-alert text-w-onalert" : "bg-w-card hover:bg-w-sand")}
              >
                Stop step
              </button>
            )}
            {session.role === "task" && (
              <button
                type="button"
                onClick={() => setShowReview((s) => !s)}
                aria-pressed={showReview}
                className={cn(CHUNKY, "h-10 px-3 text-w-sm", showReview ? "bg-w-gold" : "bg-w-card hover:bg-w-sand")}
              >
                Review
              </button>
            )}
            <button type="submit" disabled={!text.trim() || sending} className={cn(CHUNKY, "h-10 bg-w-teal px-3 text-w-sm hover:bg-w-teal2 font-semibold text-w-strong")}>
              {sending ? <Shimmer>Sending</Shimmer> : "Send"}
            </button>
          </form>
          {note && <p className="text-w-xs text-w-text2">{note}</p>}
        </div>
      ) : (
        note && <p className="px-4 pb-3 text-w-xs text-w-text2">{note}</p>
      )}
    </div>
  );
}

export type SessionFocus = { taskId?: string | null; sessionId?: string | null; item?: string | null };

export function HistoryPanel({
  agents,
  initialAgentId,
  fixedAgentId = null,
  embedded = false,
  pane = false,
  sideToggle,
  focus = null,
  onNavigate,
  onClose,
  onOpenAgent = () => {},
}: {
  agents: WorldAgent[];
  initialAgentId: string | null;
  fixedAgentId?: string | null;
  embedded?: boolean;
  pane?: boolean;
  sideToggle?: ReactNode;
  focus?: SessionFocus | null;
  onNavigate: (select: () => void) => void;
  onClose: () => void;
  onOpenAgent?: (id: string) => void;
}) {
  const noop = useCallback(() => {}, []);
  useEscape(embedded || pane ? noop : onClose);
  const [agentId, setAgentId] = useState<string>(fixedAgentId ?? initialAgentId ?? "");
  const effectiveAgentId = fixedAgentId ?? agentId;
  const [sessions, setSessions] = useState<SessionBrief[]>([]);
  const [selected, setSelected] = useState<string | null>(focus?.sessionId ?? null);
  const [missing, setMissing] = useState(false);
  const [listed, setListed] = useState(false);
  const focused = useRef(false);
  useEffect(() => {
    if (!focus?.sessionId && !focus?.taskId) return;
    if (focus.sessionId) setSelected(focus.sessionId);
    setMissing(false);
    focused.current = false;
  }, [focus?.sessionId, focus?.taskId]);
  const refresh = useCallback(() => {
    worldApi
      .sessions(effectiveAgentId || undefined)
      .then((list) => {
        setSessions(list);
        setListed(true);
        if (focused.current || !focus) return;
        focused.current = true;
        const pick =
          (focus.sessionId && list.find((x) => x.id === focus.sessionId)) ||
          (focus.taskId && (list.find((x) => x.task_id === focus.taskId && x.role === "task") ?? list.find((x) => x.task_id === focus.taskId)));
        if (pick) setSelected(pick.id);
        else setMissing(true);
      })
      .catch(() => {});
  }, [effectiveAgentId, focus]);
  useEffect(() => refresh(), [refresh]);
  const match = useCallback((e: WorldEvent) => e.type.startsWith("task.") || e.type.startsWith("run.") || e.type.endsWith(".finished"), []);
  useWorldRefresh(refresh, match);
  const names = useMemo(() => new Map(agents.map((a) => [a.id, a.name])), [agents]);
  const agentNames = useMemo(() => new Map(agents.map((a) => [a.id, a.name])), [agents]);
  const current = sessions.find((s) => s.id === selected) ?? null;
  const [filter, setFilter] = useState("");
  const historyPane = usePaneWidth("history.list", 18, 13, 34);
  const [historyHidden, setHistoryHidden] = useState(false);
  const [historyMoving, setHistoryMoving] = useState(false);
  const historyMoveTimer = useRef<number | null>(null);
  useEffect(() => {
    try {
      setHistoryHidden(window.localStorage.getItem("world.history.list") === "hidden");
    } catch {}
    return () => {
      if (historyMoveTimer.current !== null) window.clearTimeout(historyMoveTimer.current);
    };
  }, []);
  const toggleHistory = () => {
    if (historyHidden) historyPane.set(null);
    setHistoryMoving(true);
    if (historyMoveTimer.current !== null) window.clearTimeout(historyMoveTimer.current);
    historyMoveTimer.current = window.setTimeout(() => setHistoryMoving(false), 360);
    setHistoryHidden((hidden) => {
      try {
        window.localStorage.setItem("world.history.list", hidden ? "shown" : "hidden");
      } catch {}
      return !hidden;
    });
  };
  const shown = useMemo(
    () => sessions.filter((s) => matchesQuery(filter, sessionTitle(s, agentNames.get(s.agent_id)), agentNames.get(s.agent_id), ROLE_LABEL[s.role] ?? s.role)),
    [sessions, filter, agentNames],
  );

  return (
    <div
      role={embedded || pane ? undefined : "dialog"}
      aria-modal={embedded || pane ? undefined : "true"}
      aria-label="Session history"
      className={cn(!embedded && WINDOW, pane && "rounded-none border-0 shadow-none ring-0", "@container/history pointer-events-auto flex h-full min-h-0 w-full flex-col overflow-hidden")}
    >
      {!embedded && <WindowHeader title="Session history" subtitle="Every main conversation, task, review and aside." onClose={onClose} />}
      <div className="flex min-h-0 flex-1 flex-col @2xl/history:flex-row">
        <div
          style={historyPane.style}
          className={cn(
            "min-h-0 flex-col border-w-line @2xl/history:flex @2xl/history:shrink-0 @2xl/history:overflow-hidden @2xl/history:border-r-2 @2xl/history:*:min-w-52",
            historyMoving && "transition-[width,min-width,opacity,padding,visibility] duration-300 ease-w-drawer motion-reduce:transition-none",
            current ? "hidden" : "flex flex-1 @2xl/history:flex-none",
            historyHidden
              ? "@2xl/history:invisible @2xl/history:w-0! @2xl/history:min-w-0! @2xl/history:border-r-0 @2xl/history:opacity-0"
              : historyPane.custom ? "@2xl/history:w-(--pane-w)" : "@2xl/history:w-[30%] @2xl/history:min-w-60 @2xl/history:max-w-88",
            SIDEBAR,
          )}
        >
          <div className={cn("flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-w-line/70 px-3 py-2.5", fixedAgentId && "bg-w-paper/50")}>
            <FilterField value={filter} onChange={setFilter} placeholder="Filter sessions" className={cn(BAR_SEARCH, "@2xl/history:w-auto @2xl/history:flex-1")} />
            {!fixedAgentId && (
              <WSelect
                ariaLabel="Whose sessions"
                className="w-auto max-w-36 shrink-0"
                value={agentId}
                onChange={(id) => onNavigate(() => setAgentId(id))}
                options={[{ value: "", label: "Everyone" }, ...agents.map((a) => ({ value: a.id, label: a.name }))]}
              />
            )}
          </div>
          <div className="flex-1 overflow-y-auto px-2 pb-3 pt-1.5">
            <StateReveal stateKey={!listed ? "loading" : !shown.length ? (filter ? "no-match" : "empty") : "ready"}>
              <ul className="space-y-0.5">
                {!listed && <li><ListSkeleton rows={6} compact label="Loading sessions" /></li>}
                {listed && filter && !shown.length && <ListEmpty as="li" search>No sessions match.</ListEmpty>}
                {listed && !filter && !sessions.length && (
                  <ListEmpty as="li">{effectiveAgentId ? "No sessions for this agent yet. They appear once it replies or starts a task." : "No sessions yet. They appear once an agent replies or starts a task."}</ListEmpty>
                )}
            {shown.map((s) => {
              const usage = formatUsage(s.cost_usd, s.tokens, false, {
                inputTokens: s.input_tokens,
                cachedInputTokens: s.cached_input_tokens,
              });
              return (
                <li key={s.id}>
                  <button
                    type="button"
                    onClick={() => onNavigate(() => setSelected(s.id))}
                    className={cn("w-full rounded-lg px-2.5 py-2.5 text-left text-w-sm", selected === s.id ? NAV_ON : NAV_OFF)}
                  >
                    <span className="flex items-center gap-2">
                      <span className="min-w-0 flex-1 truncate font-semibold text-w-strong">{sessionTitle(s, agentNames.get(s.agent_id))}</span>
                      {s.running ? <Shimmer className="shrink-0 text-w-2xs">running</Shimmer> : <RelativeTime at={s.updated_at} className="shrink-0 text-w-2xs font-normal text-w-muted" />}
                    </span>
                    <span className="mt-1 flex min-w-0 items-center gap-1.5 text-w-xs font-normal text-w-muted">
                      <span className={cn(PILL_NEUTRAL, "shrink-0")}>{ROLE_LABEL[s.role] ?? s.role}</span>
                      <span className="truncate">
                        {!fixedAgentId ? `${names.get(s.agent_id) ?? "?"} · ` : ""}
                        {s.runs} {s.runs === 1 ? "run" : "runs"}
                        {usage ? ` · ${usage}` : ""}
                      </span>
                    </span>
                  </button>
                </li>
              );
            })}
              </ul>
            </StateReveal>
          </div>
        </div>
        {!historyHidden && <PaneResizer pane={historyPane} edge="right" label="Resize the session list" className="hidden @2xl/history:block" onCollapse={toggleHistory} />}
        <div className={cn("relative min-h-0 min-w-0 flex-1 flex-col", current ? "flex" : "hidden @2xl/history:flex")}>
          <SidebarEdgeToggle open={!historyHidden} onToggle={toggleHistory} showLabel="Show the session list" hideLabel="Hide the session list" className="left-0! hidden @2xl/history:grid" />
          {current && (
            <div className="flex shrink-0 items-center justify-between gap-2 border-b border-w-line bg-w-sand/30 px-3 py-1.5 @2xl/history:hidden">
              <button
                type="button"
                onClick={() => onNavigate(() => setSelected(null))}
                className={cn("inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-w-xs font-semibold text-w-text2 hover:bg-w-paper hover:text-w-strong", FOCUS)}
              >
                <ArrowLeft size={13} weight="bold" aria-hidden />
                All sessions
              </button>
              {shown.length > 0 && <span className="text-w-2xs tabular-nums text-w-muted">{shown.length} sessions</span>}
            </div>
          )}
          <StateReveal stateKey={current ? `session:${current.id}` : !listed ? "loading" : missing ? "missing" : "empty"} className="flex min-h-0 flex-1 flex-col">
          {current ? (
            <SessionDetail key={current.id} session={current} agents={agents} onSessionRefresh={refresh} onOpenAgent={onOpenAgent} />
          ) : !listed ? (
            <div className="min-h-0 flex-1 overflow-y-auto p-4">
              <ChatSkeleton label="Loading session" rows={4} />
            </div>
          ) : (
            <EmptyStage>
              <EmptyState
                size="lg"
                icon={ClockCounterClockwise}
                title={missing ? "Not started yet" : "Pick a session"}
                description={
                  missing
                    ? "This task has not started a session yet. It shows up here once its agent picks it up."
                    : "Read any session as a conversation, with every tool step one click away."
                }
              />
            </EmptyStage>
          )}
          </StateReveal>
        </div>
      </div>
    </div>
  );
}

const COLUMN_EMPTY: Record<string, string> = {
  todo: "New tasks wait here until an agent starts",
  in_progress: "Tasks an agent is working on show here",
  review: "Anything that needs your answer shows here",
  done: "Finished tasks land here",
  failed: "Tasks that get stuck show here",
  cancelled: "Tasks you cancel move here",
};

type QuestWho = "all" | "agents" | "people" | "mine";

const WHO_KEY = "world.questWho";

const WHO: [QuestWho, string, Icon][] = [
  ["all", "All", SquaresFour],
  ["agents", "Agents", Robot],
  ["people", "People", Users],
  ["mine", "Mine", UserCircle],
];

function readWho(): QuestWho {
  if (SOLO) return "all";
  try {
    const saved = window.localStorage.getItem(WHO_KEY);
    return WHO.some(([value]) => value === saved) ? (saved as QuestWho) : "all";
  } catch {
    return "all";
  }
}

function PeopleStrip({ tasks, people, person, onPick }: { tasks: TaskBrief[]; people: Person[]; person: string | null; onPick: (id: string | null) => void }) {
  const counts = new Map<string, number>();
  for (const t of tasks) {
    if (t.assigned_agent_id || !t.assignee_user_id || t.status === "done") continue;
    counts.set(t.assignee_user_id, (counts.get(t.assignee_user_id) ?? 0) + 1);
  }
  const shown = people.filter((p) => counts.has(p.id)).sort((a, b) => (counts.get(b.id) ?? 0) - (counts.get(a.id) ?? 0) || personName(a).localeCompare(personName(b)));
  if (shown.length === 0) return null;
  return (
    <div role="radiogroup" aria-label="Person" className="flex gap-1.5 overflow-x-auto px-4 pt-2.5 sm:px-5">
      {[null, ...shown].map((p) => {
        const on = (p?.id ?? null) === person;
        return (
          <button
            key={p?.id ?? "everyone"}
            type="button"
            role="radio"
            aria-checked={on}
            onClick={() => onPick(p?.id ?? null)}
            className={cn("inline-flex h-8 shrink-0 items-center gap-1.5 rounded-md border px-2 text-w-xs font-medium", FOCUS, "focus-visible:ring-offset-0", on ? "border-w-teal bg-w-aqua/35 text-w-strong" : "border-w-line bg-w-card/50 text-w-text2 hover:border-w-line2 hover:text-w-strong")}
          >
            {p ? <PersonAvatar id={p.id} name={personName(p)} size={18} soft /> : null}
            <span className="max-w-36 truncate">{p ? personName(p) : "Everyone"}</span>
            {p && <span className="tabular-nums text-w-muted">{counts.get(p.id)}</span>}
          </button>
        );
      })}
    </div>
  );
}

export function QuestBoard({
  active = true,
  agents,
  viewer,
  onOpenAgent,
  onOpenQuest,
  createSignal = 0,
  hideCreateButton = false,
  createInHeader = false,
  onHeaderCreateChange,
}: {
  active?: boolean;
  agents: WorldAgent[];
  viewer: QuestViewer | null;
  onOpenAgent: (id: string) => void;
  onOpenQuest: (task: TaskBrief) => void;
  createSignal?: number;
  hideCreateButton?: boolean;
  createInHeader?: boolean;
  onHeaderCreateChange?: (show: boolean) => void;
}) {
  const prefetchers = useWorldPrefetchers();
  const liveTasks = useLiveQuests();
  const tasks = liveTasks ?? [];
  const tasksLoading = liveTasks === undefined;
  const setTasks = useSetLiveQuests();
  const [dragging, setDragging] = useState<string[] | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [who, setWho] = useState<QuestWho>(readWho);
  const [person, setPerson] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  useEffect(() => {
    if (createSignal > 0) setCreating(true);
  }, [createSignal]);
  const pickWho = (next: QuestWho) => {
    setWho(next);
    setPerson(null);
    try {
      window.localStorage.setItem(WHO_KEY, next);
    } catch {}
  };
  const canCreateTask = Boolean(viewer && (viewer.role === "write" || viewer.role === "admin"));
  const everyone = useEveryone("tasks");
  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const others = useMemo(() => tasks.filter((t) => !ownsQuest(t, byId, viewer?.id)).length, [tasks, byId, viewer?.id]);
  const hasTasksInAll = useMemo(
    () => (everyone ? tasks.length > 0 : tasks.some((t) => ownsQuest(t, byId, viewer?.id))),
    [everyone, tasks, byId, viewer?.id],
  );
  const shown = useMemo(() => {
    return tasks.filter(
      (t) =>
        (everyone || who !== "agents" || ownsQuest(t, byId, viewer?.id)) &&
        (who === "all" ? everyone || ownsQuest(t, byId, viewer?.id) : who === "agents" ? !!t.assigned_agent_id : who === "people" ? !t.assigned_agent_id && !!t.assignee_user_id && (!person || t.assignee_user_id === person) : !t.assigned_agent_id && t.assignee_user_id === viewer?.id) &&
        matchesQuery(filter, t.title, t.repo, t.handoff_note, t.active_wait?.reason, statusLabel(t.status), t.assigned_agent_id ? byId.get(t.assigned_agent_id)?.name : null),
    );
  }, [tasks, byId, filter, everyone, viewer?.id, who, person]);
  const columns = useMemo(
    () => QUEST_STATUSES.map((col) => ({ ...col, items: shown.filter((t) => col.match.includes(t.status)) })),
    [shown],
  );
  const order = useMemo(() => columns.flatMap((c) => c.items.map((t) => t.id)), [columns]);
  const q = useQuestControls({ active, tasks, setTasks, agents, viewer, order });
  const createTask = useCallback(
    async (draft: NewTaskDraft) => {
      const tempId = `optimistic-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      const optimisticTask: TaskBrief = {
        id: tempId,
        title: draft.title,
        status: "todo",
        repo: null,
        pr_url: null,
        assigned_agent_id: draft.assigned_agent_id,
        assignee_user_id: draft.assignee_user_id,
        result_content: null,
        user_id: viewer?.id ?? null,
        handoff_note: draft.handoff_note,
      };
      if (draft.assignee_user_id) {
        if (who === "agents") pickWho("people");
        else if (who === "mine" && draft.assignee_user_id !== viewer?.id) pickWho("people");
        else if (who === "people" && person && draft.assignee_user_id !== person) setPerson(draft.assignee_user_id);
      } else if (draft.assigned_agent_id && (who === "people" || who === "mine")) {
        pickWho("all");
      }
      setTasks((prev) => [optimisticTask, ...prev]);
      try {
        const created = await worldApi.createTask({
          title: draft.title,
          description: draft.description || undefined,
          assigned_agent_id: draft.assigned_agent_id,
          assignee_user_id: draft.assignee_user_id,
          handoff_note: draft.handoff_note,
          persistent: draft.persistent,
          deadline_minutes: draft.deadline_minutes,
          verify_command: draft.verify_command,
        });
        setTasks((prev) => {
          const withoutDup = prev.filter((item) => item.id !== created.id);
          let replaced = false;
          const next = withoutDup.map((item) => {
            if (item.id === tempId) {
              replaced = true;
              return created;
            }
            return item;
          });
          return replaced ? next : [created, ...next];
        });
      } catch (error) {
        setTasks((prev) => prev.filter((item) => item.id !== tempId));
        q.notify(formatCreateTaskError(error));
      }
    },
    [viewer?.id, who, person, setTasks, q],
  );
  const acceptDrop = (e: React.DragEvent, column: string) => {
    if (!dragging) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    if (over !== column) setOver(column);
  };
  const emptyState = useMemo(() => {
    if (shown.length > 0) return null;
    if (filter.trim()) {
      return {
        icon: MagnifyingGlass,
        title: "No tasks match your search",
        description: `Nothing matched "${filter.trim()}". Try another keyword or clear the filter.`,
        action: (
          <button type="button" onClick={() => setFilter("")} className={BTN_SECONDARY_SM}>
            Clear filter
          </button>
        ),
      };
    }
    if (who === "people") {
      return {
        icon: UsersThree,
        title: "No tasks assigned to people yet",
        description: "Assign a task to yourself or a teammate to track human handoffs alongside agent work.",
        action: (
          <div className="flex flex-wrap items-center justify-center gap-2">
            {canCreateTask && (
              <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY}>
                <Plus size={14} weight="bold" />
                New task
              </button>
            )}
            {hasTasksInAll && (
              <button type="button" onClick={() => pickWho("all")} className={BTN_SECONDARY}>
                Show all tasks
              </button>
            )}
          </div>
        ),
      };
    }
    if (who === "mine") {
      return {
        icon: UsersThree,
        title: "Nothing assigned to you right now",
        description: "Tasks handed to you show up here so you can pick them up without digging through the board.",
        action: (
          <div className="flex flex-wrap items-center justify-center gap-2">
            {canCreateTask && (
              <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY}>
                <Plus size={14} weight="bold" />
                New task
              </button>
            )}
            {hasTasksInAll && (
              <button type="button" onClick={() => pickWho("all")} className={BTN_SECONDARY}>
                Show all tasks
              </button>
            )}
          </div>
        ),
      };
    }
    if (who === "agents") {
      return {
        icon: Scroll,
        title: "No agent tasks yet",
        description: "Give an agent a task and follow its progress from planning through pull request.",
        docs: { slug: "quests", label: "How tasks work" },
        action: (
          <div className="flex flex-wrap items-center justify-center gap-2">
            {canCreateTask && (
              <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY}>
                <Plus size={14} weight="bold" />
                New task
              </button>
            )}
            {hasTasksInAll && (
              <button type="button" onClick={() => pickWho("all")} className={BTN_SECONDARY}>
                Show all tasks
              </button>
            )}
            {!hasTasksInAll && !everyone && others > 0 && (
              <button type="button" onClick={() => setEveryone("tasks", true)} className={BTN_SECONDARY}>
                Show everyone&apos;s
              </button>
            )}
          </div>
        ),
      };
    }
    if (!everyone && others > 0) {
      return {
        icon: Scroll,
        title: "No tasks of yours yet",
        description: `Your team has ${others} more. Switch to Everyone's to see them, or start a new task.`,
        action: (
          <div className="flex flex-wrap items-center justify-center gap-2">
            {canCreateTask && (
              <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY}>
                <Plus size={14} weight="bold" />
                New task
              </button>
            )}
            <button type="button" onClick={() => setEveryone("tasks", true)} className={BTN_SECONDARY}>
              Show everyone&apos;s
            </button>
          </div>
        ),
      };
    }
    return {
      icon: Scroll,
      title: "Your tasks will live here",
      description: `An agent takes a task, works in its own copy of your code and comes back with a pull request and a report.${SOLO ? "" : " You can hand tasks to teammates too."}`,
      docs: { slug: "quests", label: "How tasks work" },
      action: canCreateTask ? (
        <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY}>
          <Plus size={14} weight="bold" />
          New task
        </button>
      ) : undefined,
    };
  }, [shown.length, filter, who, canCreateTask, hasTasksInAll, everyone, others]);

  const emptyHasCreate = Boolean(emptyState && !filter.trim() && canCreateTask);
  const headerCreate = canCreateTask && !emptyHasCreate;
  useEffect(() => {
    onHeaderCreateChange?.(headerCreate);
  }, [headerCreate, onHeaderCreateChange]);

  const scoped = (who === "all" || who === "agents") && (others > 0 || everyone);
  return (
    <div className="@container/board relative flex min-h-0 flex-1 flex-col">
      <div className={cn(VIEW_BAR, "gap-2 bg-w-paper")}>
        {!SOLO && (
          <Segmented
            ariaLabel="Whose tasks"
            value={who}
            onChange={pickWho}
            className="h-8 shrink-0 items-stretch touch:h-10"
            itemClassName="inline-flex h-full items-center gap-1.5 py-0"
            options={WHO.map(([value, label, WhoIcon]) => ({
              value,
              title: label,
              label: (
                <>
                  <WhoIcon size={14} weight="bold" className={cn("shrink-0", scoped ? "@3xl/board:hidden" : "@2xl/board:hidden")} />
                  <span className={scoped ? "sr-only @3xl/board:not-sr-only" : "sr-only @2xl/board:not-sr-only"}>{label}</span>
                </>
              ),
            }))}
          />
        )}
        <div className="ml-auto flex min-w-0 flex-1 items-center justify-end gap-2">
          {filter && <span className="hidden shrink-0 text-w-xs tabular-nums text-w-muted @3xl/board:inline">{shown.length} of {tasks.length}</span>}
          {(who === "all" || who === "agents") && <ScopeToggle view="tasks" others={others} labelClassName={SOLO ? "sr-only @2xl/board:not-sr-only" : "sr-only @4xl/board:not-sr-only"} />}
          <FilterField value={filter} onChange={setFilter} placeholder="Filter tasks" className={BAR_SEARCH} />
          {canCreateTask && !hideCreateButton && !emptyHasCreate && (
            <button type="button" onClick={() => setCreating(true)} aria-label="New task" title="New task" className={cn(BTN_PRIMARY, "w-8 shrink-0 px-0! touch:w-10 @lg/board:w-auto @lg/board:px-3!", createInHeader && "hidden! group-data-tabs/app:inline-flex!")}>
              <Plus size={14} weight="bold" />
              <span className="sr-only @lg/board:not-sr-only">New task</span>
            </button>
          )}
        </div>
      </div>
      {who === "people" && (
        <PeopleStrip tasks={tasks} people={q.people} person={person} onPick={setPerson} />
      )}
      <StateReveal stateKey={tasksLoading ? "loading" : emptyState ? `empty:${who}` : "board"} className="flex min-h-0 flex-1 flex-col">
      {tasksLoading ? (
        <div className="min-h-0 flex-1 overflow-y-auto bg-w-paper p-5">
          <LoadingState label="Loading tasks" variant="cards" rows={3} />
        </div>
      ) : emptyState ? (
        <EmptyStage>
          <EmptyState
            size="lg"
            icon={emptyState.icon}
            title={emptyState.title}
            description={emptyState.description}
            action={emptyState.action}
            docs={"docs" in emptyState ? emptyState.docs : undefined}
          />
        </EmptyStage>
      ) : (
      <div className="flex min-h-0 flex-1 snap-x snap-mandatory items-start gap-4 overflow-x-auto scroll-px-4 bg-w-paper px-4 pb-4 pt-4 @lg/board:snap-none @lg/board:px-5 @lg/board:scroll-px-5">
        {columns.map((col) => (
          <BoardColumn
            key={col.id}
            label={col.label}
            count={col.items.length}
            icon={<StatusIcon status={col.id} />}
            over={over === col.id}
            empty={COLUMN_EMPTY[col.id]}
            onDragEnter={(e) => acceptDrop(e, col.id)}
            onDragOver={(e) => acceptDrop(e, col.id)}
            onDragLeave={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node)) setOver((o) => (o === col.id ? null : o));
            }}
            onDrop={(e) => {
              e.preventDefault();
              const ids = dragging ?? [];
              setDragging(null);
              setOver(null);
              const moving = ids.filter((id) => tasks.find((t) => t.id === id && !col.match.includes(t.status)));
              if (moving.length) void q.apply(moving, { status: col.id });
            }}
          >
              {col.items.map((t) => {
                const a = t.assigned_agent_id ? q.byId.get(t.assigned_agent_id) : undefined;
                const done = t.status === "done";
                const canEdit = q.editable(t);
                const picked = q.selected.has(t.id);
                const progress = milestoneProgress(t.milestones);
                const merge = t.milestones?.find((m) => m.kind === "merge" && m.status === "active");
                return (
                  <motion.li key={t.id} layout="position" layoutId={`quest-card-${t.id}`} transition={CARD_LAYOUT}>
                    <div
                      data-quest={t.id}
                      tabIndex={0}
                      draggable
                      onDragStart={(e) => {
                        if (!canEdit) {
                          e.dataTransfer.effectAllowed = "copy";
                          if (!startCompanionDrag(e, { kind: "quest", id: t.id, title: t.title })) e.preventDefault();
                          return;
                        }
                        const ids = picked ? [...q.selected] : [t.id];
                        e.dataTransfer.effectAllowed = "copyMove";
                        e.dataTransfer.setData("text/plain", ids.join(","));
                        if (ids.length === 1) {
                          e.dataTransfer.setData(EMBED_DRAG, embedDragData({ kind: "quest", target: t.id }, t.title));
                        }
                        window.requestAnimationFrame(() => setDragging(ids));
                      }}
                      onDragEnd={(e) => {
                        endCompanionDrag(e);
                        setDragging(null);
                        setOver(null);
                      }}
                      onAuxClick={(e) => {
                        if (e.button !== 1) return;
                        e.preventDefault();
                        openCompanionSource({ kind: "quest", id: t.id, title: t.title }, undefined, true);
                      }}
                      onPointerEnter={() => prefetchers.questProps(t.id).onPointerEnter?.()}
                      onPointerLeave={() => prefetchers.questProps(t.id).onPointerLeave?.()}
                      onMouseMove={() => q.hover(t.id)}
                      onMouseLeave={() => q.hover(null)}
                      onFocus={() => {
                        q.hover(t.id);
                        prefetchers.questProps(t.id).onFocus?.();
                      }}
                      onBlur={() => {
                        q.hover(null);
                        prefetchers.questProps(t.id).onBlur?.();
                      }}
                      onClickCapture={(e) => {
                        if (!(e.shiftKey || e.metaKey || e.ctrlKey) || !canEdit) return;
                        e.preventDefault();
                        e.stopPropagation();
                        q.toggle(t.id, e.shiftKey);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && e.target === e.currentTarget && (a || t.assignee_user_id)) onOpenQuest(t);
                      }}
                      className={cn(
                        ITEM_CARD,
                        "group relative rounded-md! px-3 py-2.5 text-w-sm outline-hidden [-webkit-user-drag:element] focus-visible:ring-2 focus-visible:ring-w-teal",
                        picked && "border-w-teal! bg-w-aqua/45 hover:border-w-teal!",
                        dragging?.includes(t.id) && "opacity-50",
                        canEdit && "cursor-grab active:cursor-grabbing",
                      )}
                    >
                      <div className="flex items-start gap-2">
                        {canEdit ? (
                          <button
                            type="button"
                            data-quest-status={t.id}
                            onClick={(e) => q.open("status", t.id, e.currentTarget)}
                            title={`${statusLabel(t.status)}. Change status (S)`}
                            aria-label={`Status: ${statusLabel(t.status)}. Change status`}
                            className="-m-0.5 -mt-px grid shrink-0 place-items-center rounded-md p-0.5 hover:bg-w-sand"
                          >
                            <StatusIcon status={t.status} />
                          </button>
                        ) : (
                          <span className="mt-[3px] shrink-0" title={statusLabel(t.status)}>
                            <StatusIcon status={t.status} />
                          </span>
                        )}
                        <button
                          type="button"
                          onClick={() => onOpenQuest(t)}
                          title="Open the task"
                          className={cn("min-w-0 flex-1 rounded text-left outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal disabled:cursor-default", canEdit && "pr-5", canEdit && q.selected.size === 0 && "pointer-coarse:pr-0")}
                          disabled={!a && !t.assignee_user_id}
                        >
                          <span title={t.title} data-tip-full className="line-clamp-2 text-pretty font-semibold leading-snug text-w-strong">{t.title}</span>
                          {t.handoff_note && (
                            <span className="mt-1 line-clamp-2 block text-w-xs leading-snug text-w-text2">
                              {t.handoff_note}
                            </span>
                          )}
                          {questNeedsYou(t) && (
                            <StatusBadge status="review" label="Needs you" size={12} className="mt-1" title="This task is waiting for you" />
                          )}
                          {!done && t.active_wait && (
                            <span className="mt-1 flex items-center gap-1.5 text-w-xs text-w-text2 tabular-nums" title={`Waiting on condition (${t.active_wait.condition_summary})`}>
                              <Hourglass size={12} weight="duotone" className="shrink-0 text-w-link" aria-hidden />
                              <span className="truncate">
                                Waiting: {t.active_wait.reason} · 0 AI turns ({t.active_wait.checks_run} {t.active_wait.checks_run === 1 ? "check" : "checks"})
                              </span>
                            </span>
                          )}
                          {progress && (
                            <span className="mt-1 flex items-center gap-1.5 text-w-xs text-w-muted">
                              <Flag size={12} weight="bold" className="shrink-0" />
                              <span className="truncate">
                                {progress}
                                {merge ? ` · ${merge.detail ?? "waiting for review"}` : ""}
                              </span>
                            </span>
                          )}
                          {done && t.result_content && <span className="mt-1.5 line-clamp-2 whitespace-pre-wrap text-w-xs leading-relaxed text-w-text2">{t.result_content}</span>}
                        </button>
                        {canEdit && (
                          <button
                            type="button"
                            onClick={() => q.toggle(t.id)}
                            aria-label={picked ? "Deselect task" : "Select task"}
                            aria-pressed={picked}
                            title="Select (X)"
                            className={cn(
                              "absolute right-2 top-2 grid h-5 w-5 place-items-center rounded-[0.25rem] border bg-w-card transition-opacity",
                              picked ? "border-w-teal bg-w-teal text-w-strong opacity-100" : "border-w-line2 bg-w-field opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 pointer-coarse:hidden",
                              q.selected.size > 0 && "opacity-100 pointer-coarse:grid",
                            )}
                          >
                            {picked && <Check size={10} weight="bold" />}
                          </button>
                        )}
                      </div>
                      <div className="mt-2.5 flex items-center gap-2 text-w-xs text-w-text2">
                        {canEdit ? (
                          <button
                            type="button"
                            data-quest-assignee={t.id}
                            onClick={(e) => q.open("assignee", t.id, e.currentTarget)}
                            title={`${assigneeName(t, q.byId, q.people)}. Change assignee (A)`}
                            aria-label={`Assignee: ${assigneeName(t, q.byId, q.people)}. Change assignee`}
                            className="grid shrink-0 place-items-center rounded-md transition-opacity hover:opacity-80"
                          >
                            <AssigneeBadge task={t} byId={q.byId} people={q.people} />
                          </button>
                        ) : (
                          <span className="grid shrink-0 place-items-center">
                            <AssigneeBadge task={t} byId={q.byId} people={q.people} />
                          </span>
                        )}
                        {a ? (
                          <button type="button" onClick={() => onOpenAgent(a.id)} className="min-w-0 truncate font-medium hover:text-w-link">
                            {a.name}
                          </button>
                        ) : (
                          <span className="min-w-0 truncate text-w-muted">{assigneeName(t, q.byId, q.people)}</span>
                        )}
                        {t.pr_url && (
                          <a
                            href={t.pr_url}
                            target="_blank"
                            rel="noopener noreferrer"
                            onClick={(e) => e.stopPropagation()}
                            title="Open the pull request"
                            className={cn(PILL_OK, "ml-auto shrink-0 hover:border-w-ok")}
                          >
                            <GitPullRequest size={12} weight="bold" />
                            PR
                          </a>
                        )}
                      </div>
                    </div>
                  </motion.li>
                );
              })}
          </BoardColumn>
        ))}
      </div>
      )}
      </StateReveal>
      <SelectionBar
        count={q.selected.size}
        onStatus={(el) => q.open("status", null, el)}
        onAssignee={(el) => q.open("assignee", null, el)}
        onClear={q.clear}
      />
      {q.overlay}
      <NewTaskDialog
        open={creating}
        agents={agents}
        people={q.people}
        viewer={viewer}
        defaultKind={who === "people" || who === "mine" ? "person" : "agent"}
        defaultPersonId={who === "people" ? person : who === "mine" ? (viewer?.id ?? null) : null}
        onClose={() => setCreating(false)}
        onCreate={createTask}
      />
    </div>
  );
}

export function NoteIcon({ type, error, agent }: { type: string; error: boolean; agent?: WorldAgent }) {
  if (type === "slack.notification")
    return (
      <span role="img" aria-label="Slack" className="grid size-9 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-card shadow-[0_2px_0_rgb(var(--w-ink))]">
        <SlackMark size={16} />
      </span>
    );
  return <EventMark glyph={eventGlyph(type, error)} agent={agent} size={36} />;
}

export function describeNotification(e: WorldEvent, names: Map<string, string>): string {
  const who = (e.agent_id && names.get(e.agent_id)) || "Someone";
  const p = e.payload as Record<string, unknown>;
  const str = (k: string) => (typeof p[k] === "string" ? (p[k] as string) : "");
  switch (e.type) {
    case "message.created":
      return `${who}: ${str("body").slice(0, 160)}`;
    case "task.finished": {
      if (str("error")) return `${who}'s task needs attention: ${str("error")}`;
      const report = p.report as Record<string, unknown> | undefined;
      const summary = typeof report?.summary === "string" ? report.summary : "";
      return `${who} finished a task${str("pr_url") ? " and opened a PR for you to review" : ""}. ${summary.slice(0, 140)}`;
    }
    case "task.merged":
      return `${who}'s task is done: the PR for "${str("title")}" was merged`;
    case "task.pr_closed":
      return `The PR for ${who}'s task "${str("title")}" was closed without merging`;
    case "task.assigned":
      if (typeof p.assignee_user_id === "string") {
        const by = str("by") || who;
        const note = str("handoff_note");
        return `${by} handed you a task: ${str("title")}${note ? ` - ${note.slice(0, 120)}` : ""}`;
      }
      return `${who} picked up a task: ${str("title")}`;
    case "task.updated":
      if (typeof p.assignee_user_id === "string") {
        const by = str("by") || who;
        const note = str("handoff_note");
        return `${by} handed you a task: ${str("title")}${note ? ` - ${note.slice(0, 120)}` : ""}`;
      }
      return `${who} updated a task: ${str("title")}`;
    case "action.ran":
    case "action.skipped":
    case "action.failed":
      return `${who}: ${str("line")}`;
    case "run.failed":
    case "run.timed_out":
      return `${who} ran into trouble: ${str("error")}`;
    case "aside.answered":
      return `${who} answered your aside: ${str("answer").slice(0, 140)}`;
    case "agent.status":
      return `${who} is stuck: ${str("detail") || "an error stopped them"}`;
    case "timer.done":
      return `Timer done: ${str("label")}`;
    case "report.shared":
      return `${str("by_name") || "Someone"} shared ${p.report_kind === "doc" ? "a page" : "a workspace"} with you: ${str("title")}`;
    case "report.created":
      return p.report_kind === "canvas" ? `${who} made a workspace: ${str("title")}` : `${who} wrote a page: ${str("title")}`;
    case "todo.nudge":
      if (p.timer) return `Time's up: ${str("text")}`;
      return `${p.overdue ? "Overdue" : "Still open"}: ${str("text")}${str("age") ? ` (${str("age")} old${str("added_by") ? `, from ${str("added_by")}` : ""})` : ""}`;
    case "agent.transferred": {
      const keys = Array.isArray(p.wanted_keys) ? (p.wanted_keys as string[]) : [];
      return `${str("by") || "Someone"} handed ${who} over to you.${keys.length ? ` Add ${keys.join(", ")} in Settings > Keys.` : ""}`;
    }
    case "attention.requested":
      return `${who} needs you: ${str("input_label") || str("text")}`;
    case "agent.budget":
      return p.paused ? `${who} paused for today: ${str("text")}` : `${who} is near its daily budget: ${str("text")}`;
    case "runner.disk_low":
      return str("message") || `${str("runner_name") || "A device"} is almost out of disk space.`;
    case "channel.message":
    case "channel.edited":
      return `${str("author")} mentioned you in ${str("channel")}: ${str("body").slice(0, 140)}`;
    case "slack.notification": {
      const author = str("author") || "Someone";
      const where = str("kind") === "dm" ? "Slack" : `#${str("channel_name")} on Slack`;
      return `${author} in ${where}: ${str("text").slice(0, 160)}`;
    }
    default:
      return `${who}: ${e.type}`;
  }
}

import { SlackMark } from "../brand-marks";
export { SlackMark } from "../brand-marks";

function notificationGroup(e: WorldEvent, names: Map<string, string>): string {
  if (e.type === "todo.nudge") return `todo:${String(e.payload.todo_id)}`;
  if (e.agent_id && typeof e.payload.pr_url !== "string") {
    if (e.type === "task.finished" && e.payload.error) return `${e.agent_id}:quest-error`;
    if (["agent.status", "run.failed", "run.timed_out"].includes(e.type)) return `${e.agent_id}:${e.type}`;
  }
  return `${e.type}:${e.agent_id ?? ""}:${describeNotification(e, names)}`;
}


function keepNotes(prev: Notifications, next: Notifications, selfClearedIds: ReadonlySet<number>): Notifications {
  const nextIds = new Set((next.items ?? []).map((i) => i.id));
  const items = new Map(
    (prev.items ?? [])
      .filter((i) => nextIds.has(i.id) || (i.kind !== "ask" && selfClearedIds.has(i.id)))
      .map((i) => [i.id, i]),
  );
  for (const i of next.items ?? []) items.set(i.id, i);
  const keptSeqs = new Set([...items.values()].map((i) => i.seq));
  const events = new Map(prev.events.filter((e) => keptSeqs.has(e.seq)).map((e) => [e.seq, e]));
  for (const e of next.events) events.set(e.seq, e);
  return { ...next, items: [...items.values()], events: [...events.values()].sort((a, b) => a.seq - b.seq) };
}

export function openNotification(e: WorldEvent, onOpenAgent: (id: string) => void): boolean {
  if (e.type === "report.created" && typeof e.payload.report_id === "string") openReport(e.payload.report_id);
  else if (e.type === "report.shared" && typeof e.payload.report_id === "string")
    window.dispatchEvent(new CustomEvent(e.payload.report_kind === "doc" ? "world:open-report" : OPEN_WORKSPACE, { detail: { id: e.payload.report_id } }));
  else if ((e.type === "channel.message" || e.type === "channel.edited") && typeof e.payload.channel_id === "string")
    window.dispatchEvent(new CustomEvent("world:open-channel", { detail: { id: e.payload.channel_id } }));
  else if (e.type === "todo.nudge" || e.type === "timer.done") {
    if (typeof e.payload.todo_id === "string") focusTodo(e.payload.todo_id);
    else window.dispatchEvent(new Event("world:open-lists"));
  }
  else if (e.type === "runner.disk_low") requestSetup("storage");
  else if (roomAsk(e)) openRoomAsk(roomAsk(e)!, e.agent_id);
  else if ((e.type.startsWith("task.") || e.type.startsWith("action.") || e.type.startsWith("review.") || e.type === "attention.requested") && e.task_id)
    window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: e.task_id, agentId: e.agent_id } }));
  else if (e.type === "attention.requested" && e.agent_id && typeof e.payload.message_id === "string")
    openMessage({
      ref: e.payload.message_id,
      kind: "agent",
      agent_id: e.agent_id,
      channel_id: null,
      channel_name: null,
      channel_kind: null,
      author: "",
      author_kind: "agent",
      author_emoji: "",
      excerpt: typeof e.payload.text === "string" ? e.payload.text : "",
      created_at: e.created_at,
    });
  else if (e.agent_id) onOpenAgent(e.agent_id);
  else return false;
  return true;
}

export function NotificationsPanel({
  notes,
  agents,
  onOpenAgent,
  onChanged,
  onClose,
}: {
  notes: Notifications;
  agents: WorldAgent[];
  onOpenAgent: (id: string) => void;
  onChanged: () => void;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopImmediatePropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const needsInputQuery = useQuery({ ...needsInputQueryOptions(scopeTag), enabled: true });
  const needsInputAnchors = useMemo(
    () => (needsInputQuery.data ? dismissalTombstones.filterAnchors(needsInputQuery.data) : []),
    [needsInputQuery.data],
  );
  const [dismissedInputs, setDismissedInputs] = useState<Set<string>>(() => new Set());
  const [view, setView] = useState<"open" | "cleared">("open");
  const [history, setHistory] = useState<Notifications | null>(null);
  const [gone, setGone] = useState<Set<number>>(new Set());
  useEffect(() => {
    if (view !== "cleared") return;
    let live = true;
    worldApi
      .notifications(true)
      .then((n) => live && setHistory(n))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [view]);
  const selfClearedIdsRef = useRef<Set<number>>(new Set());
  const [kept, setKept] = useState<Notifications>(notes);
  useEffect(() => {
    setKept((prev) => keepNotes(prev, notes, selfClearedIdsRef.current));
    const ids = (notes.items ?? [])
      .filter((i) => i.kind !== "ask" && !selfClearedIdsRef.current.has(i.id))
      .map((i) => i.id);
    if (ids.length) {
      for (const id of ids) selfClearedIdsRef.current.add(id);
      void worldApi.clearNotes({ ids }).then(onChanged).catch(() => {
        for (const id of ids) selfClearedIdsRef.current.delete(id);
      });
    }
  }, [notes, onChanged]);
  useEffect(() => {
    let live = true;
    const refreshCleared = () => {
      if (view !== "cleared") return;
      void worldApi
        .notifications(true)
        .then((n) => live && setHistory(n))
        .catch(() => {});
    };
    const onWorldEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (!ev) return;
      if (ev.type === "notifications.sync") {
        setKept((prev) => {
          const patched = applyNotificationsSync(prev, ev, null, selfClearedIdsRef.current);
          return patched.changed ? patched.next : prev;
        });
        refreshCleared();
        return;
      }
      if (ev.type === "message.input_updated" || ev.type === "messages.input_cleared") {
        setKept((prev) => applyInputResolvedToNotifications(prev, ev));
        refreshCleared();
      }
    };
    window.addEventListener("world-event", onWorldEvent);
    return () => {
      live = false;
      window.removeEventListener("world-event", onWorldEvent);
    };
  }, [view]);
  const shown = view === "open" ? kept : history;
  const names = useMemo(() => new Map(agents.map((a) => [a.id, a.name])), [agents]);
  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const itemOf = useMemo(() => new Map((shown?.items ?? []).map((i) => [i.seq, i.id])), [shown]);
  const kindOf = useMemo(() => new Map((shown?.items ?? []).map((i) => [i.seq, i.kind])), [shown]);
  const list = useMemo(() => {
    const events = (shown?.events ?? []).filter((e) => !gone.has(e.seq));
    const newest = view === "open" ? [...events].reverse() : [...events].sort((a, b) => (itemOf.get(b.seq) ?? 0) - (itemOf.get(a.seq) ?? 0));
    const groups = new Map<string, { event: WorldEvent; seqs: number[] }>();
    for (const event of newest) {
      const key = notificationGroup(event, names);
      const g = groups.get(key);
      if (g) g.seqs.push(event.seq);
      else groups.set(key, { event, seqs: [event.seq] });
    }
    return [...groups.values()];
  }, [shown, gone, names, view, itemOf]);
  const clear = (seqs: number[]) => {
    const ids = seqs.map((seq) => itemOf.get(seq)).filter((id): id is number => typeof id === "number");
    if (view !== "open" || !ids.length) return;
    const seqSet = new Set(seqs);
    const messageIds = (shown?.events ?? [])
      .filter((e) => seqSet.has(e.seq) && e.type === "attention.requested" && typeof e.payload.message_id === "string")
      .map((e) => e.payload.message_id as string);
    setGone((prev) => new Set([...prev, ...seqs]));
    const op = messageIds.length
      ? beginOptimisticInputClear(queryClient, getWorldScopeTag(), { messageIds })
      : null;
    void worldApi
      .clearNotes({ ids })
      .then(() => {
        op?.acknowledge();
        onChanged();
        window.dispatchEvent(new Event("world:notes-stale"));
      })
      .catch(() => {
        op?.rollback();
        setGone((prev) => {
          const next = new Set(prev);
          for (const seq of seqs) next.delete(seq);
          return next;
        });
        onChanged();
      });
  };
  const clearAll = () => {
    const prevGone = gone;
    selfClearedIdsRef.current.clear();
    setGone(new Set((kept.events ?? []).map((e) => e.seq)));
    const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), { all: true });
    void worldApi
      .clearNotes({ all: true })
      .then(() => {
        op.acknowledge();
        onChanged();
        window.dispatchEvent(new Event("world:notes-stale"));
      })
      .catch(() => {
        op.rollback();
        setGone(prevGone);
        onChanged();
      });
  };
  const open = (e: WorldEvent, seqs: number[]) => {
    if (kindOf.get(e.seq) !== "ask") clear(seqs);
    openNotification(e, onOpenAgent);
  };
  const openAnchors = useMemo(() => {
    if (view !== "open") return [];
    const seenMessages = new Set<string>();
    for (const g of list) {
      const msgId = typeof g.event.payload.message_id === "string" ? g.event.payload.message_id : null;
      if (msgId) seenMessages.add(msgId);
    }
    return needsInputAnchors.filter((a) => !dismissedInputs.has(a.id) && !seenMessages.has(a.id));
  }, [view, list, needsInputAnchors, dismissedInputs]);
  const dismissAnchor = (anchorId: string, agentId: string) => {
    setDismissedInputs((prev) => new Set(prev).add(anchorId));
    const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), { messageIds: [anchorId] });
    void worldApi
      .dismissMessageInput(anchorId)
      .then(() => {
        op.acknowledge();
        onChanged();
        window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail: { agentId, messageIds: [anchorId] } }));
      })
      .catch(() => {
        op.rollback();
        setDismissedInputs((prev) => {
          const next = new Set(prev);
          next.delete(anchorId);
          return next;
        });
      });
  };
  const openCount = view === "open" ? list.reduce((n, g) => n + g.seqs.length, 0) + openAnchors.length : 0;
  return (
    <div role="dialog" aria-label="Notifications" className={cn(PANEL, "pointer-events-auto flex max-h-full w-full flex-col overflow-hidden")}>
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-w-line pl-4 pr-2">
        <h2 className={cn(PIXEL, "min-w-0 flex-1 truncate text-w-base leading-none text-w-strong")}>Needs you</h2>
        <LayoutGroup id="notif-view">
        <div role="tablist" aria-label="Show" className={cn(SEGMENT, "shrink-0")}>
          {(["open", "cleared"] as const).map((v) => (
            <button
              key={v}
              type="button"
              role="tab"
              aria-selected={view === v}
              onClick={() => setView(v)}
              className={cn("relative isolate h-6 rounded-md px-2 text-w-xs font-semibold", FOCUS, "focus-visible:ring-offset-0", view === v ? "text-w-oninvert" : SEGMENT_OFF)}
            >
              {view === v && <motion.span layoutId="notif-view-pill" layoutDependency={v} transition={SEGMENT_SPRING} aria-hidden className="pointer-events-none absolute inset-0 -z-10 rounded-md bg-w-invert" />}
              {v === "open" ? "Open" : "Cleared"}
            </button>
          ))}
        </div>
        </LayoutGroup>
        {openCount > 0 && (
          <button
            type="button"
            onClick={clearAll}
            title="Clear all notifications and dismiss waiting Needs-you items across agents"
            aria-label="Clear all notifications and dismiss waiting Needs-you items across agents"
            className={cn("h-8 shrink-0 rounded-md px-2 text-w-xs font-semibold text-w-text2 hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}
          >
            Clear all
          </button>
        )}
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <StateReveal
          stateKey={
            view === "cleared" && history === null
              ? "loading:cleared"
              : view === "open" && list.length === 0 && openAnchors.length === 0 && needsInputQuery.isPending
                ? "loading:open"
                : list.length === 0 && openAnchors.length === 0
                  ? `empty:${view}`
                  : `list:${view}`
          }
        >
        <ul className="divide-y divide-w-line">
        {view === "cleared" && history === null ? (
          <li className="p-3">
            <LoadingState label="Loading cleared items" rows={3} />
          </li>
        ) : view === "open" && list.length === 0 && openAnchors.length === 0 && needsInputQuery.isPending ? (
          <li className="p-3">
            <LoadingState label="Loading notifications" rows={3} />
          </li>
        ) : list.length === 0 && openAnchors.length === 0 && (
          <li className="p-4">
            {view === "open" ? (
              <EmptyState icon={BellSimple} title="Nothing needs you" description="Questions wait here until you answer them. Messages, mentions, reminders and task results clear once you open the bell." />
            ) : (
              <EmptyState icon={ClockCounterClockwise} title="Nothing cleared yet" description="Items you answer, open or clear move here." />
            )}
          </li>
        )}
        {openAnchors.map((anchor, i) => {
          const who = byId.get(anchor.agent_id);
          const agentLabel = who?.name ?? anchor.agent_name ?? "Agent";
          return (
            <li key={`anchor:${anchor.id}`} style={i < 10 ? { animationDelay: `${i * 30}ms` } : undefined} className="group relative flex items-start gap-x-3 gap-y-2 px-3.5 py-2.5 hover:bg-w-sand/40 motion-safe:animate-w-row-in">
              <span className="mt-0.5 flex shrink-0">
                <NoteIcon type="attention.requested" error={false} agent={who} />
              </span>
              <button
                type="button"
                onClick={() => {
                  onClose();
                  openMessage({
                    ref: anchor.id,
                    kind: "agent",
                    agent_id: anchor.agent_id,
                    channel_id: null,
                    channel_name: null,
                    channel_kind: null,
                    author: who?.name ?? anchor.agent_name ?? "",
                    author_kind: anchor.author_kind,
                    author_emoji: who?.avatar_emoji ?? "",
                    excerpt: anchor.excerpt,
                    created_at: anchor.created_at,
                  });
                }}
                className={cn("min-w-0 flex-1 rounded-md text-left", FOCUS, "focus-visible:ring-offset-0")}
              >
                <span className="line-clamp-3 wrap-break-word text-w-sm leading-snug text-w-text group-hover:text-w-strong">
                  <span className="font-semibold text-w-strong">{agentLabel}:</span> {cleanAnchorLabel(anchor.input_label, anchor.excerpt)}
                </span>
                <span className="mt-0.5 block text-w-2xs text-w-muted">
                  <RelativeTime at={anchor.created_at} />
                </span>
              </button>
              <button
                type="button"
                onClick={() => dismissAnchor(anchor.id, anchor.agent_id)}
                title="Dismiss"
                aria-label={`Dismiss ${cleanAnchorLabel(anchor.input_label, anchor.excerpt)}`}
                className={cn("mt-0.5 grid h-6 w-6 shrink-0 place-items-center rounded-md text-w-muted opacity-0 transition-opacity hover:bg-w-sand hover:text-w-strong group-hover:opacity-100 focus-visible:opacity-100", FOCUS)}
              >
                <Check size={13} weight="bold" />
              </button>
            </li>
          );
        })}
        {list.map(({ event: e, seqs }, i) => {
          const pr = typeof e.payload.pr_url === "string" ? (e.payload.pr_url as string) : null;
          return (
            <li key={e.seq} style={i < 10 ? { animationDelay: `${i * 30}ms` } : undefined} className="group relative flex flex-wrap items-start gap-x-3 gap-y-2 px-3.5 py-2.5 hover:bg-w-sand/40 motion-safe:animate-w-row-in">
              <span className="mt-0.5 flex shrink-0">
                <NoteIcon type={e.type} error={typeof e.payload.error === "string" && !!e.payload.error} agent={e.agent_id ? byId.get(e.agent_id) : undefined} />
              </span>
              <button type="button" onClick={() => open(e, seqs)} className={cn("min-w-0 flex-1 rounded-md text-left", FOCUS, "focus-visible:ring-offset-0")}>
                <span className="line-clamp-3 wrap-break-word text-w-sm leading-snug text-w-text group-hover:text-w-strong">
                  {describeNotification(e, names)}
                  {seqs.length > 1 && <span className={cn(TAG_X, "ml-1.5 align-middle")}>x{seqs.length}</span>}
                </span>
                <RelativeTime at={e.created_at} className="mt-1 block text-w-2xs font-medium leading-none text-w-muted" />
              </button>
              <div className="mt-0.5 flex shrink-0 items-center gap-1">
                {pr && (
                  <a href={pr} target="_blank" rel="noopener noreferrer" className={cn(BTN_PRIMARY_SM, "h-7! gap-1 px-2!")}>
                    PR
                  </a>
                )}
                {view === "open" && (
                  <button type="button" onClick={() => clear(seqs)} title="Clear" aria-label="Clear" className={cn("grid size-7 place-items-center rounded-md text-w-muted opacity-0 transition-[opacity,background-color,color] hover:bg-w-mint hover:text-w-ok focus-visible:opacity-100 group-hover:opacity-100 active:bg-w-ok/20 [@media(hover:none)]:opacity-100", FOCUS, "focus-visible:ring-offset-0")}>
                    <Check size={14} weight="bold" />
                  </button>
                )}
              </div>
              {view === "open" && e.type === "todo.nudge" && typeof e.payload.todo_id === "string" && (
                <div className="basis-full pl-12">
                  <TodoNudgeActions todoId={e.payload.todo_id} onOpen={() => focusTodo(e.payload.todo_id as string)} />
                </div>
              )}
            </li>
          );
        })}
        </ul>
        </StateReveal>
      </div>
    </div>
  );
}

