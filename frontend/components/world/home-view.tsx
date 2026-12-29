"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AnimatePresence, motion } from "motion/react";
import { ArrowRight, ArrowSquareOut, ArrowUp, Check, CalendarCheck, CaretDown, CaretRight, ChatCircleDots, CheckCircle, Clock, Compass, Plugs, ClockCounterClockwise, Eye, FileText, ListChecks, MapTrifold, Question, Scroll, TerminalWindow, UsersThree, Wrench, X, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { worldApi, type ChatInputAnchor, type Notifications, type WorldAgent, type WorldEvent } from "@/lib/world";
import { INPUTS_CLEARED_EVENT, INPUT_TAG_TONE_STYLES, cleanAnchorLabel, resolveInputTag, type InputsClearedDetail } from "@/lib/chat-input-anchors";
import { dedupeHomeNeeds } from "@/lib/notifications-sync";
import { notifyPresenceMessageSent } from "@/lib/presence";
import { openReport, type ReportBrief } from "@/lib/reports";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import {
  beginOptimisticInputClear,
  dismissalTombstones,
  getWorldScopeTag,
  needsInputQueryOptions,
  useHomeReportsQuery,
  useUpcomingSchedulesQuery,
  useWorldPrefetchers,
  useWorldScopeTag,
} from "@/lib/world-queries";
import { awayFor, AWAY_AFTER_MS } from "@/lib/away";
import { homeComposerLayout } from "@/lib/home-composer";
import { TEACH_ME_FLOWS, type TeachMeKey } from "@/lib/teach-me";
import { isWelcomePage, openWelcome, welcomeRead, WELCOME_READ_EVENT } from "@/lib/welcome";
import { requestView } from "@/lib/view-tabs";
import { qk } from "@/lib/query-keys";
import { requestSetup, useReadiness } from "./setup-hint";
import { useTabTitle } from "./tab-title";
import { AgentFace } from "./channel-ui";
import { LokaMark } from "./loka-mark";
import { ProgressBar, WSelect } from "./controls";
import Glide from "./glide";
import { Shimmer } from "./shimmer";
import { SkeletonBar, StateReveal } from "./skeleton";
import { useInputTags } from "./chat-input-anchors";
import { openMessage, plainExcerpt } from "./message-links";
import { describeNotification } from "./panels";
import { RelativeTime } from "./relative-time";
import { SLOT_ICONS } from "./hud";
import type { UserProgress } from "./hud";
import { TodoNudgeActions, focusTodo } from "./todos-ui";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, CHUNKY, FOCUS, LIFT, PIXEL } from "./styles";
import { EASE_SMOOTH } from "./motion";
import { shortTodoAction } from "@/lib/away";
import { AWAY_DECIDED, type AwayState } from "./away-card";

export type HomeRecent = { key: string; label: string; detail?: string | null; icon?: ReactNode; agent?: WorldAgent; run: () => void };

type RecentRow = {
  key: string;
  title: string;
  icon?: ReactNode;
  agent?: WorldAgent;
  reportId?: string;
  meta: ReactNode;
  run: () => void;
};
const AGENT_KEY = "world.home.agent";
const SEASONED_KEY = "world.home.seasoned";
const ROWS = 10;
const NEEDS_ROWS = 24;
const LINK = cn("rounded-md font-semibold underline underline-offset-4 transition-[text-decoration-color]", FOCUS, "focus-visible:ring-offset-0");

const STARTERS = [
  { label: "Catch me up", icon: ClockCounterClockwise, text: "Catch me up on what happened since I was last here, and tell me what needs me first." },
  { label: "Plan my day", icon: CalendarCheck, text: "Look at my open to-dos, tasks and reminders and suggest a plan for today." },
  { label: "Start a task", icon: Scroll, text: "Start a task to " },
] as const;

const FIRST_STARTERS = [
  { label: "What can you do?", icon: Question, text: "What can you do for me? Give me a few ideas that fit my work." },
  { label: "Set me up", icon: Wrench, text: "Help me set up Loka for my work. Ask me what I do first." },
  { label: "Start a task", icon: Scroll, text: "Start a task to " },
] as const;

type Try = { key: string; title: string; line: string; icon: Icon; text?: string; town?: boolean };

const TRIES: Try[] = [
  { key: "quest", title: "Start a task", line: "An agent takes a task and opens a pull request.", icon: Scroll, text: "Start a task to " },
  { key: "page", title: "Write a page", line: "Ask for a plan, a write-up or notes.", icon: FileText, text: "Write a page about " },
  { key: "workspace", title: "Open a workspace", line: "A shared board for notes and tasks.", icon: SLOT_ICONS.Workspace, text: "Make a workspace for " },
  { key: "routine", title: "Set up a schedule", line: "Have an agent check in on a schedule.", icon: Clock, text: "Every weekday at 9am, " },
  { key: "team", title: "Grow your team", line: "Add agents with their own skills.", icon: UsersThree, text: "Bring in a teammate who " },
  { key: "town", title: "Explore the town", line: "See your agents at work in Loka.", icon: MapTrifold, town: true },
];

const TEACH_ME_ICONS: Record<TeachMeKey, Icon> = {
  quest: Scroll,
  rules: ListChecks,
  schedules: Clock,
  pages: FileText,
  tools: TerminalWindow,
};

function readAgent(): string | null {
  try {
    return window.localStorage.getItem(AGENT_KEY);
  } catch {
    return null;
  }
}

function writeAgent(id: string) {
  try {
    window.localStorage.setItem(AGENT_KEY, id);
  } catch {}
}

function firstName(name: string | null): string {
  return name ? name.trim().split(" ")[0] : "";
}

function greeting(name: string | null, fresh: boolean): string {
  const first = firstName(name);
  if (fresh) return first ? `Welcome to Loka, ${first}` : "Welcome to Loka";
  const hour = new Date().getHours();
  const part = hour < 5 ? "evening" : hour < 12 ? "morning" : hour < 18 ? "afternoon" : "evening";
  return first ? `Good ${part}, ${first}` : `Good ${part}`;
}

function names(list: string[]): string {
  if (list.length <= 1) return list[0] ?? "";
  if (list.length === 2) return `${list[0]} and ${list[1]}`;
  return `${list[0]}, ${list[1]} and ${list.length - 2} more`;
}

function fade(index: number) {
  return {
    initial: { opacity: 0 },
    animate: { opacity: 1, transition: { duration: 0.2, ease: EASE_SMOOTH, delay: Math.min(index, 5) * 0.03 } },
  };
}

function openWorkspace(id: string) {
  window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE, { detail: { id } }));
}

export function HomeView({
  meName,
  agents,
  mainId,
  notes,
  away,
  recent,
  progress,
  canWrite,
  active,
  onSend,
  onOpenAgent,
  onOpenNote,
  onSeeAllNotes,
  onSeeAway,
  onDismissAway,
  onDismissTeachMe,
  onRefreshProgress,
  onVisitTown,
}: {
  meName: string | null;
  agents: WorldAgent[];
  mainId: string | null;
  notes: Notifications;
  away: AwayState | null;
  recent: HomeRecent[];
  progress?: UserProgress | null;
  canWrite: boolean;
  active: boolean;
  onSend: (agentId: string, text: string) => Promise<void>;
  onOpenAgent: (id: string) => void;
  onOpenNote: (event: WorldEvent) => void;
  onSeeAllNotes: () => void;
  onSeeAway: () => void;
  onDismissAway: () => void;
  onDismissTeachMe?: () => void;
  onRefreshProgress?: () => void;
  onVisitTown: () => void;
}) {
  useTabTitle("Home");
  const queryClient = useQueryClient();
  const prefetchers = useWorldPrefetchers();
  const [text, setText] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [failed, setFailed] = useState(false);
  const [startingFlow, setStartingFlow] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const [boxHeight, setBoxHeight] = useState(0);
  const [gone, setGone] = useState<Set<number>>(() => new Set());
  const scopeTag = useWorldScopeTag();
  const inputTags = useInputTags(canWrite);
  const needsInputQuery = useQuery({ ...needsInputQueryOptions(scopeTag), enabled: canWrite });
  const inputAnchors = useMemo(
    () => (canWrite && needsInputQuery.data ? dismissalTombstones.filterAnchors(needsInputQuery.data) : []),
    [canWrite, needsInputQuery.data],
  );
  const [dismissedInputs, setDismissedInputs] = useState<Set<string>>(() => new Set());
  const [decided, setDecided] = useState<Set<string>>(() => new Set());
  const [busyTodo, setBusyTodo] = useState<string | null>(null);
  const [failedTodo, setFailedTodo] = useState<string | null>(null);
  const notesRef = useRef(notes);
  notesRef.current = notes;
  useEffect(() => {
    if (!canWrite) return;
    const onCleared = (e: Event) => {
      const detail = (e as CustomEvent<InputsClearedDetail>).detail;
      if (!detail) return;
      if (detail.all) {
        setDismissedInputs(new Set());
        setGone((prev) => {
          const next = new Set(prev);
          for (const ev of notesRef.current.events) next.add(ev.seq);
          return next;
        });
        return;
      }
      const idSet = detail.messageIds?.length ? new Set(detail.messageIds) : null;
      if (idSet) {
        setDismissedInputs((prev) => {
          const next = new Set(prev);
          for (const id of idSet) next.add(id);
          return next;
        });
        setGone((prev) => {
          const next = new Set(prev);
          for (const ev of notesRef.current.events) {
            const msgId = typeof ev.payload.message_id === "string" ? ev.payload.message_id : null;
            if (msgId && idSet.has(msgId)) next.add(ev.seq);
          }
          return next;
        });
      }
    };
    window.addEventListener(INPUTS_CLEARED_EVENT, onCleared);
    return () => window.removeEventListener(INPUTS_CLEARED_EVENT, onCleared);
  }, [canWrite]);
  useEffect(() => {
    const onDecided = (e: Event) => {
      const id = (e as CustomEvent<{ id?: string }>).detail?.id;
      if (id) setDecided((cur) => (cur.has(id) ? cur : new Set(cur).add(id)));
    };
    window.addEventListener(AWAY_DECIDED, onDecided);
    return () => window.removeEventListener(AWAY_DECIDED, onDecided);
  }, []);
  const [seasoned, setSeasoned] = useState(false);
  useEffect(() => {
    setPicked(readAgent());
    try {
      if (window.localStorage.getItem(SEASONED_KEY) === "1") setSeasoned(true);
    } catch {}
  }, []);

  const homeReports = useHomeReportsQuery(true);
  const lists = homeReports.ready ? homeReports : null;
  const scheduleAgentIds = useMemo(() => agents.slice(0, 8).map((a) => a.id), [agents]);
  const upcoming = useUpcomingSchedulesQuery(scheduleAgentIds, scheduleAgentIds.length > 0);

  const agentId = picked && agents.some((a) => a.id === picked) ? picked : mainId && agents.some((a) => a.id === mainId) ? mainId : agents[0]?.id ?? null;
  const agent = agents.find((a) => a.id === agentId) ?? null;
  const working = agents.filter((a) => a.jobs?.some((j) => j.status === "running"));

  const syncComposer = useCallback(() => {
    const el = field.current;
    const box = scrollRef.current;
    const nextHeight = box?.clientHeight ?? 0;
    setBoxHeight((cur) => (cur === nextHeight ? cur : nextHeight));
    if (!el) return;
    if (el.clientWidth < 80) {
      el.style.height = "";
      el.style.maxHeight = "";
      return;
    }
    const prevTop = box?.scrollTop ?? 0;
    el.style.height = "auto";
    const { height, maxHeight } = homeComposerLayout({
      fieldWidth: el.clientWidth,
      scrollHeight: el.scrollHeight,
      boxHeight: nextHeight,
      viewportHeight: window.innerHeight,
    });
    el.style.maxHeight = maxHeight === null ? "" : `${maxHeight}px`;
    el.style.height = height === null ? "" : `${height}px`;
    if (box && box.scrollTop !== prevTop) box.scrollTop = prevTop;
  }, []);

  useLayoutEffect(() => {
    syncComposer();
  }, [text, active, agentId, syncComposer]);

  const wasActive = useRef(active);
  const hasUntried = Boolean(progress && !progress.teach_me_dismissed && progress.untried.length > 0);
  useEffect(() => {
    if (active && !wasActive.current && hasUntried && onRefreshProgress) {
      onRefreshProgress();
    }
    wasActive.current = active;
  }, [active, hasUntried, onRefreshProgress]);
  useEffect(() => {
    syncComposer();
    const observer = typeof ResizeObserver === "function" ? new ResizeObserver(() => syncComposer()) : null;
    if (observer) {
      if (field.current) observer.observe(field.current);
      if (scrollRef.current) observer.observe(scrollRef.current);
    }
    window.addEventListener("resize", syncComposer);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", syncComposer);
    };
  }, [agentId, canWrite, syncComposer]);

  const { openInputAnchors, asks } = useMemo(
    () => dedupeHomeNeeds(inputAnchors, notes, gone, dismissedInputs),
    [inputAnchors, notes, gone, dismissedInputs],
  );
  const dismissInput = (anchor: ChatInputAnchor) => {
    setDismissedInputs((prev) => new Set(prev).add(anchor.id));
    const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), {
      agentId: anchor.agent_id,
      messageIds: [anchor.id],
    });
    void worldApi
      .dismissMessageInput(anchor.id)
      .then(() => {
        op.acknowledge();
        window.dispatchEvent(new Event("world:notes-stale"));
      })
      .catch(() => {
        op.rollback();
        setDismissedInputs((prev) => {
          const next = new Set(prev);
          next.delete(anchor.id);
          return next;
        });
      });
  };
  const openInputAnchor = (anchor: ChatInputAnchor) => {
    const who = byId.get(anchor.agent_id);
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
  };
  const itemOf = useMemo(() => new Map((notes.items ?? []).map((i) => [i.seq, i] as const)), [notes]);
  const clearNote = (seq: number) => {
    const item = itemOf.get(seq);
    if (!item) return;
    const ev = notes.events.find((e) => e.seq === seq);
    const msgId = ev && ev.type === "attention.requested" && typeof ev.payload.message_id === "string" ? ev.payload.message_id : null;
    setGone((prev) => new Set(prev).add(seq));
    const op = msgId
      ? beginOptimisticInputClear(queryClient, getWorldScopeTag(), { agentId: ev?.agent_id ?? undefined, messageIds: [msgId] })
      : null;
    void worldApi
      .clearNotes({ ids: [item.id] })
      .then(() => {
        op?.acknowledge();
        window.dispatchEvent(new Event("world:notes-stale"));
      })
      .catch(() => {
        op?.rollback();
        setGone((prev) => {
          const next = new Set(prev);
          next.delete(seq);
          return next;
        });
      });
  };
  const approve = async (id: string) => {
    setBusyTodo(id);
    setFailedTodo(null);
    try {
      await worldApi.decideTodo(id, 0);
      setDecided((prev) => new Set(prev).add(id));
      window.dispatchEvent(new CustomEvent(AWAY_DECIDED, { detail: { id } }));
    } catch {
      setFailedTodo(id);
    } finally {
      setBusyTodo(null);
    }
  };
  const agentNames = useMemo(() => new Map(agents.map((a) => [a.id, a.name])), [agents]);
  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);

  const looksNew = lists !== null && agents.length > 0 && !away && working.length === 0 && recent.length === 0 && lists.pages.every(isWelcomePage) && lists.workspaces.length === 0 && agents.length <= 1;
  const fresh = !seasoned && looksNew;
  useEffect(() => {
    if (seasoned || lists === null || looksNew) return;
    setSeasoned(true);
    try {
      window.localStorage.setItem(SEASONED_KEY, "1");
    } catch {}
  }, [seasoned, lists, looksNew]);

  const send = async () => {
    const body = text.trim();
    if (!body || !agentId || sending) return;
    setSending(true);
    setFailed(false);
    try {
      await onSend(agentId, body);
      notifyPresenceMessageSent("agent", agentId);
      setText("");
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  };

  const applyStarter = (value: string) => {
    setText(value);
    window.requestAnimationFrame(() => {
      const el = field.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(value.length, value.length);
    });
  };

  const pick = (id: string) => {
    setPicked(id);
    writeAgent(id);
  };
  const pickTry = (t: Try) => (t.town ? onVisitTown() : t.text && applyStarter(t.text));
  const startTeachMeRef = useRef<(key: string, prompt: string) => Promise<void>>(async () => {});
  const readiness = useReadiness();
  const guideWanted = canWrite && Boolean(agent) && Boolean(progress) && !progress?.teach_me_dismissed;
  const connectionsQuery = useQuery({ queryKey: qk.connections(), queryFn: () => worldApi.connections(), enabled: guideWanted && active, staleTime: 60_000 });
  const [readWelcome, setReadWelcome] = useState(false);
  useEffect(() => {
    setReadWelcome(welcomeRead());
    const onRead = () => setReadWelcome(true);
    window.addEventListener(WELCOME_READ_EVENT, onRead);
    return () => window.removeEventListener(WELCOME_READ_EVENT, onRead);
  }, []);
  const welcomePage = useMemo(() => (lists?.pages ?? []).find(isWelcomePage) ?? null, [lists]);
  const toolsLinked =
    Boolean(readiness?.features.some((f) => (f.key === "github_feed" || f.key === "slack") && f.state === "ready")) ||
    Boolean(connectionsQuery.data?.connections.some((c) => c.state === "connected" || c.state === "pending"));
  const guideSteps = useMemo<GuideStep[]>(() => {
    const tried = new Set(progress?.tried ?? []);
    return [
      { key: "setup", title: "Set up Loka", line: "Your agent and your look are ready.", icon: Check, done: true, cta: "", run: () => {} },
      { key: "welcome", title: "Read the welcome guide", line: "A two-minute tour of how Loka works.", icon: Compass, done: readWelcome, cta: "Open", run: () => void openWelcome(welcomePage) },
      { key: "connect", title: "Connect your tools", line: "GitHub, Slack, Linear, Notion and more.", icon: Plugs, done: toolsLinked, cta: "Connect", run: () => requestSetup("connections") },
      { key: "team", title: "Build your team", line: "Add coders and a reviewer in one click.", icon: UsersThree, done: agents.length > 1, cta: "Open", run: () => requestView("agents") },
      ...TEACH_ME_FLOWS.filter((flow) => flow.key !== "tools").map((flow) => ({
        key: flow.key,
        title: flow.title,
        line: flow.line,
        icon: TEACH_ME_ICONS[flow.key],
        done: tried.has(flow.key),
        cta: "Try it",
        run: () => void startTeachMeRef.current(flow.key, flow.prompt),
      })),
    ];
  }, [progress, readWelcome, toolsLinked, welcomePage, agents.length]);
  const guideRelevant = (progress?.untried ?? []).some((key) => key !== "tools") || (welcomePage !== null && !readWelcome);
  const showGuide = guideWanted && guideRelevant && guideSteps.some((step) => !step.done);
  const startTeachMe = async (key: string, prompt: string) => {
    if (!agentId || startingFlow || sending) return;
    setStartingFlow(key);
    setFailed(false);
    try {
      await onSend(agentId, prompt);
    } catch {
      setFailed(true);
    } finally {
      setStartingFlow(null);
    }
  };
  startTeachMeRef.current = startTeachMe;

  const summary = away?.summary ?? null;
  const awayStats = summary
    ? [
        { key: "quests", value: summary.quests.filter((q) => q.status === "done").length, label: "done" },
        { key: "review", value: summary.quests.filter((q) => q.status === "review" || q.status === "failed").length, label: "to review" },
        { key: "pages", value: summary.reports.length, label: summary.reports.length === 1 ? "page" : "pages" },
        { key: "messages", value: summary.messages.reduce((n, m) => n + m.messages, 0), label: "messages" },
      ].filter((s) => s.value > 0)
    : [];
  const awayLength = away ? awayFor(Math.max(AWAY_AFTER_MS, Date.now() - away.since)) : "";
  const todos = (away?.todos ?? []).filter((t) => !decided.has(t.id) || busyTodo === t.id);
  const doneTodos = (away?.todos ?? []).filter((t) => decided.has(t.id));
  const showAway = !!away && awayStats.length > 0;

  const needsTotal = openInputAnchors.length + todos.length + asks.length;
  const inputRows = openInputAnchors.slice(0, NEEDS_ROWS);
  const todoRows = (away?.todos ?? []).slice(0, Math.max(0, NEEDS_ROWS - inputRows.length));
  const askRows = asks.slice(0, Math.max(0, NEEDS_ROWS - inputRows.length - todoRows.length));
  const visibleTodos = todoRows.filter((todo) => !decided.has(todo.id)).length;
  const needsMore = Math.max(0, needsTotal - inputRows.length - visibleTodos - askRows.length);
  const recentRows = useMemo(() => {
    const seen = new Set<string>();
    const rows: RecentRow[] = [];
    for (const item of recent) {
      rows.push({ key: item.key, title: item.label, icon: item.icon, agent: item.agent, meta: item.detail ?? null, run: item.run });
      seen.add(item.key.replace(/^tab:/, ""));
    }
    const library = [...(lists?.pages ?? []), ...(lists?.workspaces ?? [])].sort((a, b) => b.updated_at.localeCompare(a.updated_at));
    for (const r of library) {
      const canvas = r.kind === "canvas";
      if (seen.has(canvas ? `report:${r.id}:canvas` : `report:${r.id}`) || seen.has(`report:${r.id}`)) continue;
      rows.push({
        key: `lib:${r.id}`,
        title: r.title,
        icon: canvas ? <SLOT_ICONS.Workspace size={15} weight="duotone" /> : <FileText size={15} weight="duotone" />,
        reportId: r.id,
        meta: canvas ? "Workspace" : "Page",
        run: () => (canvas ? openWorkspace(r.id) : openReport(r.id, null, true)),
      });
    }
    return rows.slice(0, ROWS);
  }, [recent, lists]);

  const pages = lists?.pages ?? [];
  const boards = lists?.workspaces ?? [];
  const unused = TRIES.filter((t) => (t.key === "page" ? pages.length === 0 : t.key === "workspace" ? boards.length === 0 : t.key === "routine" ? !upcoming.length : t.key === "team" ? agents.length <= 2 : t.key === "quest"));
  const tries = fresh ? (showGuide ? [] : TRIES) : lists !== null && recentRows.length < 2 ? unused.slice(0, Math.min(4, ROWS - recentRows.length)) : [];
  const next = upcoming[0] ?? null;
  const nextAgent = next ? byId.get(next.agent_id) : undefined;
  const short = boxHeight > 0 && boxHeight < 520;
  const fitViewport = !short && !showGuide && !showAway && boxHeight >= 760;
  const deckBounds = fitViewport
    ? "min-h-64 max-h-[clamp(18rem,40vh,24rem)] @2xl/home:h-full"
    : "min-h-64 max-h-84";
  useEffect(() => {
    if (fitViewport && scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [fitViewport]);

  return (
    <div ref={scrollRef} className={cn("@container/home flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-w-paper", fitViewport && "@2xl/home:overflow-hidden")}>
      <div className={cn("mx-auto flex w-full max-w-216 min-w-0 flex-1 flex-col px-3.5 @sm/home:px-4 @lg/home:px-6", fitViewport && "@2xl/home:h-full @2xl/home:min-h-0", short ? "pb-4 pt-3.5" : "pb-5 pt-5 @lg/home:pt-6 @2xl/home:pt-[clamp(1.25rem,4vh,2.75rem)]")}>
        <div className="w-full min-w-0 shrink-0">
          <motion.header {...fade(0)} data-arrive="" className="@2xl/home:text-center">
            <h1 className={cn(PIXEL, "text-balance text-w-xl leading-tight text-w-strong @2xl/home:text-[1.75rem]")}>{greeting(meName, fresh)}</h1>
            <p className="mt-1.5 flex min-h-6 flex-wrap items-center gap-x-2 gap-y-1 text-w-sm text-w-muted @2xl/home:justify-center">
              {fresh ? (
                <span>{agent ? `${agent.name} is ready. Ask for anything, or pick something to try.` : "Your agents are ready. Pick something to try."}</span>
              ) : working.length > 0 ? (
                <button type="button" onClick={() => onOpenAgent(working[0].id)} className={cn("inline-flex min-w-0 max-w-full items-center gap-2 rounded-md", FOCUS, "focus-visible:ring-offset-0")}>
                  <span className="flex shrink-0 -space-x-1.5">
                    {working.slice(0, 3).map((a) => (
                      <AgentFace key={a.id} agent={a} size={20} rounded="rounded-md" className="ring-2 ring-w-paper" />
                    ))}
                  </span>
                  <Shimmer className="truncate">{`${names(working.map((a) => a.name))} ${working.length === 1 ? "is" : "are"} working`}</Shimmer>
                </button>
              ) : (
                <span>{agents.length ? "Everyone is free. Give them something to do." : "Ask your main agent to bring in a few teammates."}</span>
              )}
              {!fresh && next && (
                <>
                  <span aria-hidden className="hidden text-w-faint @md/home:inline">·</span>
                  <button type="button" onClick={() => window.dispatchEvent(new CustomEvent("world:open-schedule", { detail: { agentId: next.agent_id, id: next.id } }))} title={nextAgent ? `${nextAgent.name}'s ${next.kind === "heartbeat" ? "heartbeat" : "routine"}` : undefined} className={cn("inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-md transition-colors hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}>
                    <Clock size={14} weight="duotone" className="shrink-0" />
                    <span className="max-w-48 truncate">{next.name}</span>
                    <RelativeTime at={next.at} />
                  </button>
                </>
              )}
            </p>
          </motion.header>

          {canWrite && agent && (
            <motion.form
              {...fade(1)}
              data-arrive=""
              onSubmit={(e) => {
                e.preventDefault();
                void send();
              }}
              className={cn("@container/composer rounded-xl bg-w-paper has-[textarea:focus]:border-w-teal has-[textarea:focus]:shadow-[0_3px_0_rgb(var(--w-teal))] has-[textarea:focus]:ring-1 has-[textarea:focus]:ring-w-teal/20", LIFT, short ? "mt-4" : "mt-5 @lg/home:mt-6")}
            >
              <label htmlFor="home-prompt" className="sr-only">
                Ask {agent.name}
              </label>
              <textarea
                id="home-prompt"
                ref={field}
                rows={2}
                value={text}
                onChange={(e) => {
                  setText(e.target.value);
                  if (failed) setFailed(false);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    void send();
                  }
                }}
                placeholder={fresh ? `Ask ${agent.name} for a task, a page or a plan` : "What should your agents do next?"}
                className="block min-h-15 w-full resize-none overflow-y-auto bg-transparent px-3 pb-1 pt-3 text-w-base leading-relaxed text-w-strong outline-hidden placeholder:text-w-faint @sm/composer:px-4 @sm/composer:pt-3.5"
              />
              <div className="flex items-center gap-1.5 px-2 pb-2 pt-1 @sm/composer:gap-2 @sm/composer:px-2.5 @sm/composer:pb-2.5">
                <WSelect
                  size="sm"
                  ariaLabel="Send to"
                  value={agent.id}
                  onChange={pick}
                  options={agents.map((a) => ({ value: a.id, label: a.name, hint: a.id === mainId ? "Main" : undefined, icon: <span data-land-agent={a.id} className="grid place-items-center"><AgentFace agent={a} size="1.125rem" rounded="rounded-md" /></span> }))}
                  className="w-auto min-w-0 max-w-[min(12rem,100%)] gap-2! bg-w-card! px-2.5! font-semibold text-w-strong! hover:bg-w-sand! data-[state=open]:bg-w-sand!"
                />
                <AnimatePresence initial={false}>
                  {failed && (
                    <motion.span key="failed" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0, transition: { duration: 0.1 } }} role="alert" className="min-w-0 truncate text-w-xs font-medium text-w-danger">
                      Could not send. Try again.
                    </motion.span>
                  )}
                </AnimatePresence>
                <button
                  type="submit"
                  disabled={!text.trim() || sending}
                  aria-label={sending ? "Sending" : `Send to ${agent.name}`}
                  className={cn(CHUNKY, "ml-auto inline-flex h-8 shrink-0 items-center justify-center gap-1.5 bg-w-teal px-3 text-w-sm font-semibold text-w-strong hover:bg-w-teal2 touch:h-10")}
                >
                  {sending ? <Shimmer>Sending</Shimmer> : <><ArrowUp size={14} weight="bold" />Send</>}
                </button>
              </div>
            </motion.form>
          )}

          <motion.div {...fade(2)} data-arrive="" className="mt-3 flex flex-wrap gap-2 @2xl/home:justify-center">
            {canWrite && agent && (fresh ? FIRST_STARTERS : STARTERS).map((s) => (
              <Chip key={s.label} icon={s.icon} label={s.label} onClick={() => applyStarter(s.text)} />
            ))}
            <Chip icon={MapTrifold} label="Explore the town" onClick={onVisitTown} />
          </motion.div>
        </div>

        <AnimatePresence initial={false}>
          {showAway && (
            <motion.div
              key="away"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1, transition: { duration: 0.2, ease: EASE_SMOOTH, delay: 0.1 } }}
              exit={{ opacity: 0, transition: { duration: 0.12 } }}
              className={cn("mt-5 flex min-h-11 shrink-0 flex-wrap items-center gap-x-3 gap-y-1 rounded-xl bg-w-card/55 py-1.5 pl-3.5 pr-1.5", LIFT)}
            >
              <Eye size={16} weight="duotone" className="shrink-0 text-w-muted" />
              <span className="text-w-sm font-semibold text-w-strong">
                While you were away <span className="font-medium text-w-muted">· {awayLength}</span>
              </span>
              <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 text-w-sm text-w-text2">
                {awayStats.map((s, i) => (
                  <span key={s.key} className="whitespace-nowrap">
                    {i > 0 && <span aria-hidden className="mr-2 text-w-faint">·</span>}
                    <span className="font-semibold tabular-nums text-w-strong">{s.value}</span> {s.label}
                  </span>
                ))}
              </span>
              <span className="ml-auto flex shrink-0 items-center gap-1">
                <button type="button" onClick={onSeeAway} className={cn(LINK, "px-1.5 py-1 text-w-xs text-w-text2 decoration-w-text2/30 hover:decoration-w-text2")}>
                  See all
                </button>
                <button type="button" onClick={onDismissAway} aria-label="Dismiss" className={cn("grid size-7 place-items-center rounded-md text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}>
                  <X size={13} weight="bold" />
                </button>
              </span>
            </motion.div>
          )}
        </AnimatePresence>

        <AnimatePresence initial={false}>
          {showGuide && agent && (
            <GettingStarted
              key="getting-started"
              agentName={agent.name}
              steps={guideSteps}
              starting={startingFlow}
              locked={startingFlow !== null || sending}
              grow={fresh}
              onDismiss={onDismissTeachMe}
            />
          )}
        </AnimatePresence>

        <div className={cn("grid min-h-0 flex-1 content-start grid-cols-1 gap-x-8 gap-y-6 @2xl/home:grid-cols-2", fitViewport && "@2xl/home:content-stretch @2xl/home:grid-rows-[minmax(16rem,clamp(18rem,40vh,24rem))]", fresh && showGuide && "hidden", short ? "mt-5" : showAway ? "mt-6" : "mt-8")}>
          <motion.section {...fade(3)} data-arrive="" aria-labelledby="home-needs" className={cn("flex min-w-0 flex-col rounded-xl bg-w-card/45 p-3", LIFT, deckBounds)}>
            <SectionHead
              id="home-needs"
              title="Needs you"
              count={needsTotal}
              action={needsTotal > 0 ? { label: needsMore > 0 ? `${needsMore} more` : "See all", run: todos.length > 0 && asks.length === 0 ? onSeeAway : onSeeAllNotes } : undefined}
            />
            <StateReveal
              stateKey={needsTotal === 0 && doneTodos.length === 0 ? (canWrite && needsInputQuery.isPending ? "loading" : "empty") : "ready"}
              className="flex min-h-0 flex-1 flex-col"
            >
            {needsTotal === 0 && doneTodos.length === 0 ? (
              canWrite && needsInputQuery.isPending ? (
                <div role="status" aria-busy="true" className="mt-2 space-y-2.5 px-0.5 py-1 motion-safe:animate-w-fade motion-safe:[animation-delay:140ms]">
                  <span className="sr-only">Loading items that need you</span>
                  <SkeletonBar className="h-9 w-full rounded-lg" />
                  <SkeletonBar className="h-9 w-full rounded-lg" />
                </div>
              ) : (
                <div className="-mx-2.5 mt-1.5 flex items-center gap-3 rounded-lg px-2.5 py-2">
                  <LeadIcon tone="ok">
                    <CheckCircle size={16} weight="duotone" />
                  </LeadIcon>
                  <span className="min-w-0">
                    <span className="block text-w-sm font-medium text-w-text">You are all caught up</span>
                    <span className="mt-0.5 block text-w-2xs font-medium text-w-muted">Questions and finished tasks land here.</span>
                  </span>
                </div>
              )
            ) : (
              <ScrollDeck surface="card" clamped>
                <ul className="divide-y divide-w-line/60">
                  <AnimatePresence initial={false}>
                    {inputRows.map((anchor) => {
                      const who = byId.get(anchor.agent_id);
                      const agentLabel = who?.name ?? anchor.agent_name ?? "Agent";
                      const tag = resolveInputTag(anchor.input_tag, inputTags);
                      const tone = tag ? INPUT_TAG_TONE_STYLES[tag.tone] : INPUT_TAG_TONE_STYLES.amber;
                      return (
                        <motion.li
                          key={`input:${anchor.id}`}
                          data-home-row=""
                          exit={{ opacity: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
                          className="group relative z-1 flex min-h-14 items-start gap-3 px-2.5 py-2 hover:bg-w-sand/55"
                        >
                          <button
                            type="button"
                            onClick={() => openInputAnchor(anchor)}
                            {...prefetchers.agentProps(who)}
                            className={cn("flex min-w-0 flex-1 items-start gap-3 rounded-md text-left", FOCUS, "focus-visible:ring-offset-0")}
                          >
                            <span className="mt-0.5 flex shrink-0">
                              {who ? <AgentFace agent={who} size="1.75rem" rounded="rounded-lg" /> : <LeadIcon tone="warn"><ChatCircleDots size={15} weight="duotone" /></LeadIcon>}
                            </span>
                            <span className="min-w-0 flex-1">
                              <span className="flex items-baseline gap-1.5">
                                <span className="block wrap-break-word text-w-sm font-medium leading-snug text-w-strong">{cleanAnchorLabel(anchor.input_label)}</span>
                                <span className="shrink-0 text-w-2xs text-w-muted">{agentLabel}</span>
                              </span>
                              <span className="mt-1 flex items-center gap-1.5 text-w-2xs font-medium leading-none">
                                <span className={cn("font-mono", tone.text)}>{tag ? tag.label : "Needs your input"}</span>
                                <span aria-hidden="true" className="text-w-faint">&middot;</span>
                                <RelativeTime at={anchor.created_at} className="text-w-muted" />
                              </span>
                            </span>
                          </button>
                          <button
                            type="button"
                            aria-label={`Dismiss ${cleanAnchorLabel(anchor.input_label)}`}
                            title="Dismiss"
                            onClick={() => dismissInput(anchor)}
                            className={cn("mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-w-muted opacity-0 transition-opacity duration-150 ease-w-out hover:bg-w-card hover:text-w-strong group-hover:opacity-100 focus-visible:opacity-100 motion-reduce:transition-none", FOCUS)}
                          >
                            <X size={13} weight="bold" />
                          </button>
                        </motion.li>
                      );
                    })}
                    {todoRows.map((todo) => {
                      const done = decided.has(todo.id);
                      const shortAction = shortTodoAction(todo.action);
                      const detail = shortAction !== todo.action ? todo.action : null;
                      return (
                        <motion.li key={`todo:${todo.id}`} data-home-row="" exit={{ opacity: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } }} className="relative z-1 flex min-h-14 items-start gap-3 px-2.5 py-2">
                          <span className="mt-0.5 flex shrink-0">
                            <LeadIcon tone="warn">
                              <ListChecks size={15} weight="duotone" />
                            </LeadIcon>
                          </span>
                          <span className="min-w-0 flex-1">
                            <span className={cn("block wrap-break-word text-w-sm font-medium leading-snug", done ? "text-w-text2" : "text-w-text")}>{todo.text}</span>
                            <span className="mt-1 flex min-w-0 items-center gap-1.5 text-w-2xs font-medium leading-none">
                              <span className={cn("shrink-0", done ? "text-w-ok" : "text-w-warn")}>{done ? "Done" : "Waiting for your okay"}</span>
                              {detail && (
                                <>
                                  <span aria-hidden className="text-w-faint">&middot;</span>
                                  <span className="min-w-0 truncate text-w-muted">{detail}</span>
                                </>
                              )}
                            </span>
                          </span>
                          <AnimatePresence initial={false}>
                            {done ? (
                              <motion.span key="done" initial={{ opacity: 0, transform: "scale(0.96)" }} animate={{ opacity: 1, transform: "scale(1)" }} transition={{ duration: 0.15, ease: EASE_SMOOTH }} title={todo.action} className="mt-0.5 inline-flex shrink-0 items-center justify-end gap-1 text-w-xs font-semibold text-w-ok">
                                <Check size={13} weight="bold" className="shrink-0" />
                                <span>{shortAction}</span>
                              </motion.span>
                            ) : (
                              <motion.button key="act" exit={{ opacity: 0, transform: "scale(0.96)", transition: { duration: 0.1 } }} type="button" disabled={busyTodo === todo.id} title={todo.action} onClick={() => void approve(todo.id)} className={cn(BTN_SECONDARY_SM, "mt-0.5 h-7! max-w-32 shrink-0 px-2.5!")}>
                                <span className="truncate">{busyTodo === todo.id ? <Shimmer>Sending</Shimmer> : failedTodo === todo.id ? "Try again" : shortAction}</span>
                              </motion.button>
                            )}
                          </AnimatePresence>
                        </motion.li>
                      );
                    })}
                    {askRows.map((e) => {
                      const who = e.agent_id ? byId.get(e.agent_id) : undefined;
                      const ask = itemOf.get(e.seq)?.kind === "ask";
                      return (
                        <NoteRow
                          key={e.seq}
                          event={e}
                          lead={who ? <AgentFace agent={who} size="1.75rem" rounded="rounded-lg" /> : <LeadIcon><ChatCircleDots size={15} weight="duotone" /></LeadIcon>}
                          title={describeNotification(e, agentNames)}
                          ask={ask}
                          onOpen={() => {
                            if (!ask) clearNote(e.seq);
                            onOpenNote(e);
                          }}
                          onClear={ask ? undefined : () => clearNote(e.seq)}
                        />
                      );
                    })}
                  </AnimatePresence>
                </ul>
              </ScrollDeck>
            )}
            </StateReveal>
          </motion.section>

          <motion.section {...fade(4)} data-arrive="" aria-labelledby="home-recent" className={cn("flex min-w-0 flex-col", deckBounds)}>
            <SectionHead id="home-recent" title={recentRows.length ? "Recent" : "Things to try"} />
            <StateReveal
              stateKey={lists === null && recentRows.length === 0 ? "loading" : recentRows.length === 0 && tries.length === 0 ? "empty" : "ready"}
              className="flex min-h-0 flex-1 flex-col"
            >
            {lists === null && recentRows.length === 0 ? (
              <div role="status" aria-label="Loading recent items" className="mt-2 space-y-2 motion-safe:animate-w-fade motion-safe:[animation-delay:140ms]">
                {[0, 1, 2, 3].map((i) => (
                  <div key={i} className="flex items-center gap-3 px-0.5 py-1.5">
                    <SkeletonBar className="size-7 shrink-0 rounded-md" />
                    <span className="min-w-0 flex-1 space-y-1.5">
                      <SkeletonBar className="h-3 w-3/5" />
                      <SkeletonBar className="h-2.5 w-2/5" />
                    </span>
                  </div>
                ))}
              </div>
            ) : recentRows.length === 0 && tries.length === 0 ? (
              <div className="-mx-2.5 mt-1.5 flex items-center gap-3 rounded-lg px-2.5 py-2">
                <LeadIcon>
                  <ClockCounterClockwise size={16} weight="duotone" />
                </LeadIcon>
                <span className="min-w-0">
                  <span className="block text-w-sm font-medium text-w-text">Nothing recent yet</span>
                  <span className="mt-0.5 block text-w-2xs font-medium text-w-muted">Tabs, pages and workspaces you open appear here.</span>
                </span>
              </div>
            ) : (
              <ScrollDeck clamped>
                <ul className="space-y-0.5">
                  {recentRows.map((row) => (
                    <Row
                      key={row.key}
                      lead={row.agent ? <AgentFace agent={row.agent} size="1.75rem" rounded="rounded-lg" /> : <LeadIcon className="group-hover/row:text-w-strong">{row.icon}</LeadIcon>}
                      title={row.title}
                      meta={row.meta ?? undefined}
                      prefetchProps={
                        row.agent
                          ? prefetchers.agentProps(row.agent)
                          : row.reportId
                            ? prefetchers.reportProps(row.reportId)
                            : undefined
                      }
                      onClick={row.run}
                    />
                  ))}
                  {tries.map((t) => (
                    <TryRow key={t.key} item={t} onClick={() => pickTry(t)} />
                  ))}
                </ul>
              </ScrollDeck>
            )}
            </StateReveal>
          </motion.section>
        </div>
      </div>
    </div>
  );
}

type GuideStep = { key: string; title: string; line: string; icon: Icon; done: boolean; cta: string; run: () => void };

function GettingStarted({ agentName, steps, starting, locked, grow, onDismiss }: { agentName: string; steps: GuideStep[]; starting: string | null; locked: boolean; grow: boolean; onDismiss?: () => void }) {
  const done = steps.filter((step) => step.done).length;
  const welcome = steps.find((step) => step.key === "welcome" && !step.done) ?? null;
  const rest = steps.filter((step) => step.key !== "welcome" && step.key !== "setup");
  const setupDone = steps.some((step) => step.key === "setup" && step.done);
  return (
    <motion.section
      aria-labelledby="home-guide"
      data-arrive=""
      initial={{ opacity: 0 }}
      animate={{ opacity: 1, transition: { duration: 0.2, ease: EASE_SMOOTH, delay: 0.08 } }}
      exit={{ opacity: 0, transition: { duration: 0.12 } }}
      className={cn("shrink-0 rounded-xl bg-w-card/55 p-3.5 @lg/home:p-4", LIFT, grow ? "mt-6 @lg/home:mt-8" : "mt-5")}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-baseline gap-x-2">
            <h2 id="home-guide" className="text-w-sm font-semibold text-w-strong">
              Getting started
            </h2>
            <span className="text-w-xs font-semibold tabular-nums text-w-muted">
              {done} of {steps.length}
            </span>
          </div>
          <p className="mt-0.5 text-pretty text-w-xs text-w-muted">{setupDone ? "Setup is done. " : ""}A few quick wins with {agentName}.</p>
        </div>
        {onDismiss && (
          <button
            type="button"
            onClick={onDismiss}
            aria-label="Hide Getting started"
            title="Hide"
            className={cn("grid size-7 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}
          >
            <X size={13} weight="bold" />
          </button>
        )}
      </div>
      <ProgressBar value={done} max={steps.length} steps={steps.length} label="Getting started progress" valueText={`${done} of ${steps.length} done`} className="mt-3" />
      {welcome && (
        <button
          type="button"
          onClick={welcome.run}
          className={cn("group/welcome mt-3 flex w-full items-center gap-3.5 rounded-lg border-2 border-w-ink bg-w-paper px-3.5 py-3 text-left shadow-[0_2px_0_rgb(var(--w-ink))] transition-colors duration-150 hover:bg-w-card", FOCUS, "focus-visible:ring-offset-0")}
        >
          <span aria-hidden className="grid size-11 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-card shadow-[0_2px_0_rgb(var(--w-ink))]">
            <LokaMark className="size-7" />
          </span>
          <span className="min-w-0 flex-1">
            <span className={cn(PIXEL, "block truncate text-w-base leading-tight text-w-strong")}>Welcome to Loka</span>
            <span className="mt-1 block text-pretty text-w-xs leading-relaxed text-w-muted">How Loka works, where everything is, and the docs to read next. About two minutes.</span>
          </span>
          <span className={cn(BTN_PRIMARY_SM, "hidden shrink-0 @md/home:inline-flex")}>
            Open the guide
            <ArrowRight size={12} weight="bold" />
          </span>
        </button>
      )}
      <ul className="mt-3 grid grid-cols-1 gap-1 @3xl/home:grid-cols-2 @3xl/home:gap-x-3">
        {rest.map((step) => {
          const busy = starting === step.key;
          return (
            <li key={step.key}>
              <button
                type="button"
                disabled={locked && !step.done}
                onClick={step.run}
                className={cn(
                  "group/guide relative flex w-full items-center gap-3 rounded-lg border border-transparent px-2.5 py-2 text-left transition-colors duration-150 hover:border-w-line hover:bg-w-paper disabled:opacity-60",
                  FOCUS,
                  "focus-visible:ring-offset-0",
                )}
              >
                {step.done ? (
                  <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-md bg-w-mint text-w-ok ring-1 ring-inset ring-w-ok/35 motion-safe:animate-w-pop">
                    <Check size={14} weight="bold" />
                  </span>
                ) : (
                  <LeadIcon className="group-hover/guide:text-w-strong">
                    <step.icon size={15} weight="duotone" />
                  </LeadIcon>
                )}
                <span className="min-w-0 flex-1">
                  <span className={cn("block truncate text-w-sm font-medium leading-snug", step.done ? "text-w-muted line-through decoration-w-faint" : "text-w-text group-hover/guide:text-w-strong")}>
                    {busy ? <Shimmer>Starting</Shimmer> : step.title}
                    <span className="sr-only">{step.done ? ", done" : ""}</span>
                  </span>
                  <span className="mt-0.5 block truncate text-w-2xs font-medium text-w-muted">{step.line}</span>
                </span>
                {!step.done && (
                  <span className="inline-flex shrink-0 items-center gap-0.5 whitespace-nowrap text-w-xs font-semibold text-w-link opacity-0 transition-opacity duration-150 group-hover/guide:opacity-100 group-focus-visible/guide:opacity-100">
                    {step.cta}
                    <CaretRight size={11} weight="bold" />
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </motion.section>
  );
}

function LeadIcon({ children, tone = "plain", className }: { children: ReactNode; tone?: "plain" | "warn" | "ok"; className?: string }) {
  return (
    <span
      className={cn(
        "grid size-7 shrink-0 place-items-center rounded-md ring-1 ring-inset ring-w-line2",
        tone === "warn" ? "bg-w-lemon/80 text-w-warn" : tone === "ok" ? "bg-w-mint text-w-ok" : "bg-w-sand/90 text-w-text2",
        className,
      )}
    >
      {children}
    </span>
  );
}

function ScrollDeck({ children, surface = "paper", clamped = true }: { children: ReactNode; surface?: "paper" | "card"; clamped?: boolean }) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const thumbRef = useRef<HTMLSpanElement>(null);
  const [canUp, setCanUp] = useState(false);
  const [canDown, setCanDown] = useState(false);
  const [scrollable, setScrollable] = useState(false);
  const [scrolling, setScrolling] = useState(false);
  const scrollTimer = useRef(0);

  const sync = useCallback(() => {
    const el = viewportRef.current;
    if (!el || !clamped) {
      setScrollable(false);
      setCanUp(false);
      setCanDown(false);
      return;
    }
    const max = el.scrollHeight - el.clientHeight;
    const can = max > 4;
    const up = el.scrollTop > 4;
    const down = max - el.scrollTop > 4;
    setScrollable((cur) => (cur === can ? cur : can));
    setCanUp((cur) => (cur === up ? cur : up));
    setCanDown((cur) => (cur === down ? cur : down));
    const thumb = thumbRef.current;
    if (thumb && can) {
      const ratio = Math.max(0.18, Math.min(1, el.clientHeight / el.scrollHeight));
      const progress = el.scrollTop / max;
      thumb.style.height = `${ratio * 100}%`;
      thumb.style.top = `${progress * (1 - ratio) * 100}%`;
    }
  }, [clamped]);

  useLayoutEffect(() => {
    sync();
    const el = viewportRef.current;
    if (!el || !clamped) return;
    const ro = typeof ResizeObserver === "function" ? new ResizeObserver(sync) : null;
    ro?.observe(el);
    if (el.firstElementChild) ro?.observe(el.firstElementChild);
    const mo = typeof MutationObserver === "function" ? new MutationObserver(sync) : null;
    mo?.observe(el, { childList: true, subtree: true });
    return () => {
      ro?.disconnect();
      mo?.disconnect();
    };
  }, [sync, clamped]);

  useEffect(() => () => window.clearTimeout(scrollTimer.current), []);

  const onScroll = () => {
    sync();
    setScrolling(true);
    window.clearTimeout(scrollTimer.current);
    scrollTimer.current = window.setTimeout(() => setScrolling(false), 600);
  };

  const nudgeDown = () => {
    const el = viewportRef.current;
    if (!el) return;
    const calm = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    el.scrollBy({ top: Math.max(120, Math.round(el.clientHeight * 0.65)), behavior: calm ? "auto" : "smooth" });
  };

  const fadeTop = surface === "card" ? "from-w-card via-w-card/80" : "from-w-paper via-w-paper/80";
  const fadeBottom = surface === "card" ? "from-w-card via-w-card/90" : "from-w-paper via-w-paper/90";

  if (!clamped) {
    return (
      <div className="relative -mx-2.5 mt-1 py-1">
        <Glide hover="[data-home-row]" className="rounded-lg bg-w-sand/85" />
        {children}
      </div>
    );
  }

  return (
    <div className="group/deck relative -mx-2.5 mt-1 flex min-h-0 flex-1 flex-col overflow-hidden">
      <div
        ref={viewportRef}
        onScroll={onScroll}
        className="relative min-h-0 flex-1 overflow-y-auto overscroll-contain py-1 scrollbar-none"
      >
        <Glide hover="[data-home-row]" className="rounded-lg bg-w-sand/85" />
        {children}
      </div>
      <div
        aria-hidden
        className={cn(
          "pointer-events-none absolute inset-x-0 top-0 z-10 h-6 bg-linear-to-b to-transparent transition-opacity duration-200 ease-w-out motion-reduce:transition-none",
          fadeTop,
          canUp ? "opacity-100" : "opacity-0",
        )}
      />
      <div
        aria-hidden
        className={cn(
          "pointer-events-none absolute inset-x-0 bottom-0 z-10 h-11 bg-linear-to-t to-transparent transition-opacity duration-200 ease-w-out motion-reduce:transition-none",
          fadeBottom,
          canDown ? "opacity-100" : "opacity-0",
        )}
      />
      {scrollable && (
        <div
          aria-hidden
          className={cn(
            "pointer-events-none absolute bottom-2 right-0.5 top-2 z-20 w-1 rounded-sm transition-opacity duration-200 ease-w-out motion-reduce:transition-none",
            scrolling ? "opacity-90" : "opacity-0 group-hover/deck:opacity-75",
          )}
        >
          <span ref={thumbRef} className="absolute inset-x-0 top-0 block rounded-sm bg-w-line2" />
        </div>
      )}
      <AnimatePresence>
        {canDown && (
          <motion.button
            key="more"
            type="button"
            onClick={nudgeDown}
            initial={{ opacity: 0, y: 6, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1, transition: { duration: 0.18, ease: EASE_SMOOTH } }}
            exit={{ opacity: 0, y: 4, scale: 0.96, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
            aria-label="Scroll for more"
            className={cn(
              "absolute bottom-1.5 left-1/2 z-20 inline-flex h-6 -translate-x-1/2 items-center gap-1 rounded-md border border-w-line2 bg-w-card/95 px-2 text-w-3xs font-semibold text-w-text2 shadow-[0_2px_0_rgb(var(--w-line2)),0_6px_14px_-6px_rgb(0_0_0/0.25)] transition-[border-color,color,background-color,transform,translate] duration-150 ease-w-out hover:border-w-ink hover:bg-w-sand hover:text-w-strong group-hover/deck:border-w-ink/70 group-hover/deck:text-w-strong active:translate-y-px motion-reduce:transition-none",
              FOCUS,
              "focus-visible:ring-offset-0",
            )}
          >
            <CaretDown size={11} weight="bold" />
            <span>More</span>
          </motion.button>
        )}
      </AnimatePresence>
    </div>
  );
}

function TryRow({ item, onClick }: { item: Try; onClick: () => void }) {
  return (
    <li>
      <button type="button" data-home-row="" onClick={onClick} className={cn("group/try relative z-1 flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left transition-colors duration-150", FOCUS, "focus-visible:ring-offset-0")}>
        <LeadIcon className="group-hover/try:text-w-strong">
          <item.icon size={15} weight="duotone" />
        </LeadIcon>
        <span className="min-w-0 flex-1 pr-5">
          <span className="block truncate text-w-sm font-medium leading-snug text-w-text group-hover/try:text-w-strong">{item.title}</span>
          <span className="mt-0.5 block truncate text-w-2xs font-medium text-w-muted">{item.line}</span>
        </span>
        <CaretRight size={13} weight="bold" className="absolute right-2.5 top-1/2 -translate-y-1/2 text-w-muted opacity-0 transition-opacity duration-150 group-hover/try:opacity-100 group-focus-visible/try:opacity-100" />
      </button>
    </li>
  );
}

function Chip({ icon: Glyph, label, onClick }: { icon: Icon; label: string; onClick: () => void }) {
  return (
    <button type="button" onClick={onClick} className={cn("inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-w-xs font-medium text-w-muted hover:bg-w-sand hover:text-w-strong active:scale-[0.98] motion-reduce:active:scale-100", FOCUS, "focus-visible:ring-offset-0")}>
      <Glyph size={14} weight="duotone" />
      {label}
    </button>
  );
}

function SectionHead({ id, icon: Glyph, title, count, quiet, action }: { id: string; icon?: Icon; title: string; count?: number; quiet?: boolean; action?: { label: string; run: () => void } }) {
  return (
    <div className="flex h-7 shrink-0 items-center gap-2">
      {Glyph && <Glyph size={15} weight="duotone" className="shrink-0 text-w-muted" />}
      <h2 id={id} className="text-w-sm font-semibold text-w-strong">
        {title}
      </h2>
      {count !== undefined && count > 0 && <span className={cn("grid h-5 min-w-5 place-items-center rounded-md px-1.5 text-w-3xs font-semibold tabular-nums", quiet ? "bg-w-sand text-w-text2" : "bg-w-lemon text-w-warn")}>{count}</span>}
      {action && (
        <button type="button" onClick={action.run} className={cn("ml-auto inline-flex items-center gap-0.5 rounded-md px-1.5 py-1 text-w-xs font-semibold text-w-text2 transition-colors hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}>
          {action.label}
          <ArrowRight size={12} weight="bold" />
        </button>
      )}
    </div>
  );
}

function PrLink({ href }: { href: string }) {
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" onClick={(e) => e.stopPropagation()} className={cn(BTN_PRIMARY_SM, "h-7! gap-1 px-2!")}>
      PR
      <ArrowSquareOut size={12} weight="bold" />
    </a>
  );
}

function NoteRow({ event, lead, title, ask, className, onOpen, onClear }: { event: WorldEvent; lead: ReactNode; title: string; ask: boolean; className?: string; onOpen: () => void; onClear?: () => void }) {
  const pr = typeof event.payload.pr_url === "string" ? event.payload.pr_url : null;
  const todo = event.type === "todo.nudge" && typeof event.payload.todo_id === "string" ? event.payload.todo_id : null;
  return (
    <motion.li data-home-row="" exit={{ opacity: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } }} className={cn("group/note relative z-1 flex min-h-14 flex-wrap items-start gap-x-3 gap-y-2 px-2.5 py-2", className)}>
      <span className="mt-0.5 flex shrink-0">{lead}</span>
      <button type="button" onClick={onOpen} className={cn("min-w-0 flex-1 rounded-md text-left", FOCUS, "focus-visible:ring-offset-0")}>
        <span className="block wrap-break-word text-w-sm font-medium leading-snug text-w-text group-hover/note:text-w-strong">{title}</span>
        <span className="mt-1 flex items-center gap-1.5 text-w-2xs font-medium leading-none text-w-muted">
          <RelativeTime at={event.created_at} />
          {ask && <span className="text-w-warn">· Waiting on you</span>}
        </span>
      </button>
      {(pr || onClear) && (
        <div className="mt-0.5 flex shrink-0 items-center gap-1">
          {pr && <PrLink href={pr} />}
          {onClear && (
            <button type="button" onClick={onClear} aria-label="Clear" className={cn("grid size-7 place-items-center rounded-md text-w-muted hover:bg-w-mint hover:text-w-ok active:bg-w-ok/20", FOCUS, "focus-visible:ring-offset-0")}>
              <Check size={14} weight="bold" />
            </button>
          )}
        </div>
      )}
      {todo && (
        <div className="basis-full pl-10">
          <TodoNudgeActions todoId={todo} onOpen={() => focusTodo(todo)} />
        </div>
      )}
    </motion.li>
  );
}

function Row({ lead, title, sub, meta, action, wrap, className, prefetchProps, onClick }: { lead: ReactNode; title: string; sub?: ReactNode; meta?: ReactNode; action?: ReactNode; wrap?: boolean; className?: string; prefetchProps?: { onPointerEnter?: () => void; onPointerLeave?: () => void; onFocus?: () => void; onBlur?: () => void }; onClick: () => void }) {
  const button = (
    <button type="button" data-home-row="" onClick={onClick} {...prefetchProps} title={wrap ? undefined : title} className={cn("group/row relative z-1 flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left transition-colors duration-150", FOCUS, "focus-visible:ring-offset-0")}>
      <span className="flex shrink-0">{lead}</span>
      <span className="min-w-0 flex-1">
        <span className={cn("text-w-sm font-medium leading-snug text-w-text group-hover/row:text-w-strong", wrap ? "line-clamp-2" : "block truncate")}>{title}</span>
        {sub && <span className="mt-0.5 block truncate text-w-2xs font-medium text-w-muted">{sub}</span>}
      </span>
      {meta && <span className="shrink-0 text-w-2xs font-medium text-w-muted transition-opacity duration-150 group-hover/row:opacity-0">{meta}</span>}
      <CaretRight size={13} weight="bold" className="absolute right-2.5 top-1/2 -translate-y-1/2 text-w-muted opacity-0 transition-opacity duration-150 group-hover/row:opacity-100 group-focus-visible/row:opacity-100" />
    </button>
  );
  return (
    <li className={cn(action ? "flex items-center gap-1" : undefined, className)}>
      {action ? (
        <>
          <div className="min-w-0 flex-1">{button}</div>
          {action}
        </>
      ) : (
        button
      )}
    </li>
  );
}
