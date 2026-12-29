"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowLeft,
  ArrowSquareOut,
  BellSimple,
  CaretDown,
  CaretUp,
  ChatCircleDots,
  Check,
  CheckCircle,
  ClockCounterClockwise,
  GitPullRequest,
  ListChecks,
  PaperPlaneTilt,
  Plus,
  Tray,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import {
  matchesQuery,
  worldApi,
  type ChatInputAnchor,
  type Notifications,
  type Todo,
  type WorldAgent,
  type WorldEvent,
} from "@/lib/world";
import {
  applyInputResolvedToNotifications,
  applyNotificationsSync,
  dedupeHomeNeeds,
} from "@/lib/notifications-sync";
import {
  cleanAnchorLabel,
  INPUT_TAG_TONE_STYLES,
  INPUTS_CLEARED_EVENT,
  resolveInputTag,
  type InputsClearedDetail,
} from "@/lib/chat-input-anchors";
import {
  beginOptimisticInputClear,
  dismissalTombstones,
  getWorldScopeTag,
  needsInputQueryOptions,
  todosQueryOptions,
  useWorldScopeTag,
} from "@/lib/world-queries";
import { AgentFace } from "./channel-ui";
import { useInputTags } from "./chat-input-anchors";
import { RichText, useAgentHandles } from "./chat-kit";
import { Segmented, WSelect } from "./controls";
import { ErrorState, errorText } from "./error-ui";
import { FilterField } from "./filter-field";
import Glide, { TabUnderline } from "./glide";
import { KeyHints } from "./keycap";
import { openMessage } from "./message-links";
import { describeNotification, NoteIcon, openNotification } from "./panels";
import { StatusIcon } from "./quest-ui";
import { RelativeTime } from "./relative-time";
import { EmptyState, ListEmpty, WindowHeader } from "./settings-shell";
import { Shimmer } from "./shimmer";
import { LoadingState, PageSkeleton, StateReveal } from "./skeleton";
import {
  BAR_SEARCH,
  BTN_GHOST_SM,
  BTN_PRIMARY,
  BTN_SECONDARY,
  FOCUS,
  INPUT,
  PILL_DANGER,
  PILL_INFO,
  PILL_NEUTRAL,
  PILL_OK,
  PILL_WARN,
  TAB,
  TAB_COUNT,
  TAB_OFF,
  TAB_ON,
  VIEW_TABS,
  WINDOW,
} from "./styles";
import { ProposalPanel } from "./todo-actions";
import { focusTodo, TodoBoard, TodoNudgeActions } from "./todos-ui";

type InboxViewMode = "inbox" | "todos";
type InboxFilter = "all" | "questions" | "mentions" | "tasks" | "reminders";
type StreamCategory = Exclude<InboxFilter, "all">;

type InboxEntry =
  | {
      key: string;
      source: "anchor";
      category: "questions";
      title: string;
      preview: string;
      sender: string;
      agent?: WorldAgent;
      createdAt: string;
      badgeLabel: string;
      badgeClass: string;
      badgeStatus?: string;
      anchor: ChatInputAnchor;
    }
  | {
      key: string;
      source: "todo";
      category: "tasks";
      title: string;
      preview: string;
      sender: string;
      agent?: WorldAgent;
      createdAt: string;
      badgeLabel: string;
      badgeClass: string;
      badgeStatus?: string;
      todo: Todo;
    }
  | {
      key: string;
      source: "event";
      category: StreamCategory;
      title: string;
      preview: string;
      sender: string;
      agent?: WorldAgent;
      createdAt: string;
      badgeLabel: string;
      badgeClass: string;
      badgeStatus?: string;
      event: WorldEvent;
      itemId?: number;
      kind?: string;
    };

const STREAM_FILTERS: { id: InboxFilter; label: string }[] = [
  { id: "all", label: "All updates" },
  { id: "questions", label: "Questions" },
  { id: "mentions", label: "Mentions" },
  { id: "tasks", label: "Tasks" },
  { id: "reminders", label: "Reminders" },
];

function formatFullTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

function categoryForEvent(type: string, kind?: string): StreamCategory {
  if (kind === "ask" || type === "attention.requested") return "questions";
  if (kind === "mention" || kind === "message" || type === "channel.message" || type === "channel.edited" || type === "message.created" || type === "aside.answered") return "mentions";
  if (kind === "reminder" || type === "todo.nudge" || type === "timer.done") return "reminders";
  return "tasks";
}

function badgeForEvent(type: string, kind?: string): { label: string; tone: string; status?: string } {
  if (kind === "ask" || type === "attention.requested") return { label: "Needs you", tone: PILL_WARN, status: "review" };
  if (type === "channel.message" || type === "channel.edited" || kind === "mention") return { label: "Mention", tone: PILL_INFO };
  if (type === "todo.nudge" || type === "timer.done" || kind === "reminder") return { label: "Reminder", tone: PILL_WARN, status: "review" };
  if (type === "run.failed" || type === "run.timed_out" || type === "action.failed" || kind === "alert") return { label: "Alert", tone: PILL_DANGER, status: "failed" };
  if (type === "task.finished" || type === "task.merged") return { label: "Task done", tone: PILL_OK, status: "done" };
  if (type.startsWith("task.")) return { label: "Task", tone: PILL_INFO, status: "in_progress" };
  return { label: "Update", tone: PILL_NEUTRAL };
}

function cleanExcerptFallback(text: string): string {
  const trimmed = text.trim();
  if (trimmed.length < 310 || /[.!?…"')\]`]$/.test(trimmed)) return trimmed;
  const cut = trimmed.replace(/\s+\S*$/, "").trimEnd();
  return cut ? `${cut}...` : `${trimmed}...`;
}

function headingFromBody(body: string, fallback: string): string {
  const firstLine = body
    .split(/\r?\n/)
    .map((line) => line.replace(/^[\s#>*`-]+/, "").trim())
    .find((line) => line.length > 0);
  if (!firstLine) return fallback;
  const sentence = firstLine.match(/^(.{12,120}?[.!?])(?:\s|$)/);
  if (sentence) return sentence[1];
  const cleaned = firstLine.replace(/:\s*$/, "").trim();
  if (cleaned && cleaned.length <= 120 && !cleaned.endsWith("...")) return cleaned;
  return fallback;
}

function detailTitleForEntry(entry: InboxEntry, fullBody: string | null): string {
  if (entry.source === "anchor") {
    const rawLabel = entry.title.trim();
    const isAutoTruncated = rawLabel.endsWith("...") || rawLabel.endsWith("\u2026");
    if (rawLabel && !isAutoTruncated) return rawLabel;
    const sourceText = fullBody ?? entry.anchor.excerpt ?? "";
    return headingFromBody(sourceText, `${entry.badgeLabel} from ${entry.sender}`);
  }
  if (entry.source === "event") {
    const p = entry.event.payload as Record<string, unknown>;
    const str = (k: string) => (typeof p[k] === "string" ? (p[k] as string).trim() : "");
    if (entry.event.type === "channel.message" || entry.event.type === "channel.edited") {
      const author = str("author") || entry.sender;
      const channel = str("channel");
      return channel ? `${author} mentioned you in ${channel}` : `${author} mentioned you`;
    }
    if (entry.event.type === "message.created") {
      return `Message from ${entry.sender}`;
    }
    if (entry.event.type === "aside.answered") {
      return `${entry.sender} answered your aside`;
    }
    if (entry.event.type === "slack.notification") {
      const author = str("author") || "Someone";
      const where = str("kind") === "dm" ? "Slack" : str("channel_name") ? `#${str("channel_name")} on Slack` : "Slack";
      return `${author} in ${where}`;
    }
    if (entry.event.type === "attention.requested") {
      const label = str("input_label");
      if (label && !label.endsWith("...") && !label.endsWith("\u2026")) return label;
      const sourceText = fullBody ?? str("text") ?? str("question");
      return headingFromBody(sourceText, `${entry.sender} needs you`);
    }
  }
  return entry.title;
}

function eventBodyText(event: WorldEvent): string {
  const p = event.payload as Record<string, unknown>;
  const str = (k: string) => (typeof p[k] === "string" ? (p[k] as string).trim() : "");
  if (event.type === "aside.answered") return str("answer");
  if (event.type === "task.finished") {
    const report = p.report as Record<string, unknown> | undefined;
    const summary = typeof report?.summary === "string" ? report.summary.trim() : "";
    return str("error") || summary;
  }
  return eventPreview(event);
}

function openActionLabel(entry: InboxEntry): string {
  if (entry.category === "tasks") return "Open task";
  if (entry.category === "questions" || entry.category === "mentions") return "Open conversation";
  return "Open";
}

function eventPreview(event: WorldEvent): string {
  const fields = ["question", "reason", "summary", "body", "text", "error", "title"];
  for (const field of fields) {
    const raw = event.payload[field];
    if (typeof raw === "string" && raw.trim()) return raw.trim();
  }
  return "";
}

export function InboxPanel({
  pane = false,
  notes,
  agents,
  canWrite,
  onOpenAgent,
  onChanged,
  onClose,
}: {
  pane?: boolean;
  notes: Notifications;
  agents: WorldAgent[];
  canWrite: boolean;
  onOpenAgent: (id: string) => void;
  onChanged: () => void;
  onClose: () => void;
}) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const inputTags = useInputTags(canWrite);
  const handles = useAgentHandles(agents);
  const needsInputQuery = useQuery({ ...needsInputQueryOptions(scopeTag), enabled: canWrite });
  const todosQuery = useQuery({ ...todosQueryOptions(scopeTag), enabled: canWrite });

  const [viewMode, setViewMode] = useState<InboxViewMode>("inbox");
  const [tab, setTab] = useState<"open" | "cleared">("open");
  const [category, setCategory] = useState<InboxFilter>("all");
  const [query, setQuery] = useState("");
  const [todoCreateSignal, setTodoCreateSignal] = useState(0);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [mobileDetail, setMobileDetail] = useState(false);

  const [clearedHistory, setClearedHistory] = useState<Notifications | null>(null);
  const [clearedLoading, setClearedLoading] = useState(false);
  const [clearedError, setClearedError] = useState<string | null>(null);
  const [liveNotes, setLiveNotes] = useState<Notifications>(notes);
  const [goneSeqs, setGoneSeqs] = useState<Set<number>>(() => new Set());
  const [dismissedAnchors, setDismissedAnchors] = useState<Set<string>>(() => new Set());
  const [replyText, setReplyText] = useState("");
  const [replyBusy, setReplyBusy] = useState(false);
  const [replyError, setReplyError] = useState<string | null>(null);
  const [replySent, setReplySent] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setLiveNotes(notes);
  }, [notes]);

  const loadCleared = useCallback(async () => {
    setClearedLoading(true);
    setClearedError(null);
    try {
      const next = await worldApi.notifications(true);
      setClearedHistory(next);
    } catch (err) {
      setClearedError(errorText(err, "Could not load cleared items."));
    } finally {
      setClearedLoading(false);
    }
  }, []);

  useEffect(() => {
    if (tab === "cleared" && clearedHistory === null && !clearedLoading) {
      void loadCleared();
    }
  }, [tab, clearedHistory, clearedLoading, loadCleared]);

  useEffect(() => {
    const onWorldEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (!ev) return;
      if (ev.type === "notifications.sync") {
        setLiveNotes((prev) => {
          const patched = applyNotificationsSync(prev, ev, null);
          return patched.changed ? patched.next : prev;
        });
        if (tab === "cleared") void loadCleared();
        return;
      }
      if (ev.type === "message.input_updated" || ev.type === "messages.input_cleared") {
        setLiveNotes((prev) => applyInputResolvedToNotifications(prev, ev));
        if (tab === "cleared") void loadCleared();
      }
    };
    window.addEventListener("world-event", onWorldEvent);
    return () => window.removeEventListener("world-event", onWorldEvent);
  }, [tab, loadCleared]);

  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const names = useMemo(() => new Map(agents.map((a) => [a.id, a.name])), [agents]);

  const openEntries = useMemo<InboxEntry[]>(() => {
    const rawAnchors = needsInputQuery.data ? dismissalTombstones.filterAnchors(needsInputQuery.data) : [];
    const { openInputAnchors: anchors, asks: dedupedEvents } = dedupeHomeNeeds(rawAnchors, liveNotes, goneSeqs, dismissedAnchors);
    const pendingTodos = (todosQuery.data ?? []).filter((t) => t.status === "open" && (t.proposals?.length ?? 0) > 0 && !t.decision);
    const itemBySeq = new Map((liveNotes.items ?? []).map((item) => [item.seq, item]));

    const entries: InboxEntry[] = [];

    for (const anchor of anchors) {
      const agent = byId.get(anchor.agent_id);
      const sender = agent?.name ?? anchor.agent_name ?? "Agent";
      const tag = resolveInputTag(anchor.input_tag, inputTags);
      const tone = tag ? INPUT_TAG_TONE_STYLES[tag.tone] : INPUT_TAG_TONE_STYLES.amber;
      const anchorPill =
        tag?.tone === "blue"
          ? PILL_INFO
          : tag?.tone === "rose"
            ? PILL_DANGER
            : tag?.tone === "green"
              ? PILL_OK
              : tag?.tone === "ink"
                ? PILL_NEUTRAL
                : PILL_WARN;
      const anchorStatus =
        tag?.tone === "blue"
          ? "in_progress"
          : tag?.tone === "rose"
            ? "failed"
            : tag?.tone === "green"
              ? "done"
              : tag?.tone === "ink"
                ? "todo"
                : "review";
      const label = cleanAnchorLabel(anchor.input_label, anchor.excerpt);
      entries.push({
        key: `anchor:${anchor.id}`,
        source: "anchor",
        category: "questions",
        title: label,
        preview: anchor.excerpt?.trim() || label,
        sender,
        agent,
        createdAt: anchor.created_at,
        badgeLabel: tag?.label ?? "Needs you",
        badgeClass: cn(anchorPill, tone.text),
        badgeStatus: anchorStatus,
        anchor,
      });
    }

    for (const todo of pendingTodos) {
      const agent = todo.added_by_agent ? byId.get(todo.added_by_agent) : undefined;
      const sender = agent?.name ?? "Agent";
      const count = todo.proposals?.length ?? 0;
      entries.push({
        key: `todo:${todo.id}`,
        source: "todo",
        category: "tasks",
        title: todo.text,
        preview: count > 1 ? `${sender} suggested ${count} actions to review.` : (todo.proposals?.[0]?.label || todo.proposals?.[0]?.title || "Suggested action waiting for approval."),
        sender,
        agent,
        createdAt: todo.added_at,
        badgeLabel: count > 1 ? `${count} actions` : "Approval",
        badgeClass: PILL_WARN,
        badgeStatus: "review",
        todo,
      });
    }

    for (const event of dedupedEvents) {
      const meta = itemBySeq.get(event.seq);
      const agent = event.agent_id ? byId.get(event.agent_id) : undefined;
      const title = describeNotification(event, names);
      const preview = eventPreview(event);
      const badge = badgeForEvent(event.type, meta?.kind);
      entries.push({
        key: `event:${event.seq}`,
        source: "event",
        category: categoryForEvent(event.type, meta?.kind),
        title,
        preview: preview && preview !== title ? preview : "",
        sender: agent?.name ?? "Loka",
        agent,
        createdAt: event.created_at,
        badgeLabel: badge.label,
        badgeClass: badge.tone,
        badgeStatus: badge.status,
        event,
        itemId: meta?.id,
        kind: meta?.kind,
      });
    }

    return entries.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  }, [needsInputQuery.data, dismissedAnchors, todosQuery.data, liveNotes, goneSeqs, byId, inputTags, names]);

  const clearedEntries = useMemo<InboxEntry[]>(() => {
    const itemBySeq = new Map((clearedHistory?.items ?? []).map((item) => [item.seq, item]));
    return [...(clearedHistory?.events ?? [])]
      .sort((a, b) => (itemBySeq.get(b.seq)?.id ?? 0) - (itemBySeq.get(a.seq)?.id ?? 0))
      .map((event) => {
        const meta = itemBySeq.get(event.seq);
        const agent = event.agent_id ? byId.get(event.agent_id) : undefined;
        const title = describeNotification(event, names);
        const preview = eventPreview(event);
        const badge = badgeForEvent(event.type, meta?.kind);
        return {
          key: `cleared:${event.seq}`,
          source: "event" as const,
          category: categoryForEvent(event.type, meta?.kind),
          title,
          preview: preview && preview !== title ? preview : "",
          sender: agent?.name ?? "Loka",
          agent,
          createdAt: event.created_at,
          badgeLabel: badge.label,
          badgeClass: badge.tone,
          badgeStatus: badge.status,
          event,
          itemId: meta?.id,
          kind: meta?.kind,
        };
      });
  }, [clearedHistory, byId, names]);

  const baseList = tab === "open" ? openEntries : clearedEntries;
  const openTodosCount = useMemo(
    () => (todosQuery.data ?? []).filter((t) => t.status === "open").length,
    [todosQuery.data],
  );
  const filtered = useMemo(() => {
    if (viewMode === "todos") return [];
    return baseList.filter((item) => {
      if (category !== "all" && item.category !== category) return false;
      if (query.trim() && !matchesQuery(query, item.title, item.preview, item.sender, item.badgeLabel)) return false;
      return true;
    });
  }, [baseList, viewMode, category, query]);

  const activeEntry = useMemo(
    () => filtered.find((entry) => entry.key === selectedKey) ?? filtered[0] ?? null,
    [filtered, selectedKey],
  );
  const activeIndex = useMemo(
    () => (activeEntry ? filtered.findIndex((entry) => entry.key === activeEntry.key) : -1),
    [filtered, activeEntry],
  );
  const openLoading = tab === "open" && canWrite && (needsInputQuery.isPending || todosQuery.isPending);
  const clearedPending = tab === "cleared" && clearedHistory === null && !clearedError;
  const listLoading = openLoading || clearedPending;

  const activeMessageTarget = useMemo(() => {
    if (!activeEntry || listLoading) return null;
    if (activeEntry.source === "anchor") {
      return { agentId: activeEntry.anchor.agent_id, messageId: activeEntry.anchor.id };
    }
    if (
      activeEntry.source === "event" &&
      activeEntry.event.agent_id &&
      typeof activeEntry.event.payload.message_id === "string" &&
      activeEntry.event.payload.message_id.trim()
    ) {
      return { agentId: activeEntry.event.agent_id, messageId: activeEntry.event.payload.message_id };
    }
    return null;
  }, [activeEntry, listLoading]);

  const activeMessageQuery = useQuery({
    queryKey: ["world", scopeTag, "inbox-message", activeMessageTarget?.agentId ?? "", activeMessageTarget?.messageId ?? ""],
    enabled: Boolean(activeMessageTarget),
    staleTime: 60_000,
    queryFn: async ({ signal }) => {
      if (!activeMessageTarget) return null;
      const windowData = await worldApi.messagesAround(activeMessageTarget.agentId, activeMessageTarget.messageId, 3, signal);
      return windowData.messages.find((m) => m.id === activeMessageTarget.messageId) ?? null;
    },
  });
  const activeFullBody = activeMessageQuery.data?.body?.trim() || null;
  const activeDetailTitle = useMemo(
    () => (activeEntry ? detailTitleForEntry(activeEntry, activeFullBody) : ""),
    [activeEntry, activeFullBody],
  );
  const activeEventBody = useMemo(() => {
    if (!activeEntry || activeEntry.source !== "event") return "";
    return activeFullBody || eventBodyText(activeEntry.event);
  }, [activeEntry, activeFullBody]);

  useEffect(() => {
    setReplyText("");
    setReplyError(null);
    setReplySent(false);
  }, [activeEntry?.key]);

  const dismissEntry = useCallback(
    (entry: InboxEntry) => {
      if (entry.source === "anchor") {
        const id = entry.anchor.id;
        setDismissedAnchors((prev) => new Set(prev).add(id));
        const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), { messageIds: [id] });
        void worldApi
          .dismissMessageInput(id)
          .then(() => {
            op.acknowledge();
            onChanged();
            window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail: { agentId: entry.anchor.agent_id, messageIds: [id] } }));
          })
          .catch(() => {
            op.rollback();
            setDismissedAnchors((prev) => {
              const next = new Set(prev);
              next.delete(id);
              return next;
            });
          });
        return;
      }
      if (entry.source === "todo") {
        void worldApi.clearTodoProposals(entry.todo.id).then(() => {
          void queryClient.invalidateQueries({ queryKey: qkTodos(scopeTag) });
          onChanged();
        });
        return;
      }
      if (tab === "cleared") return;
      const seq = entry.event.seq;
      const itemId = entry.itemId;
      setGoneSeqs((prev) => new Set(prev).add(seq));
      const msgId = entry.event.type === "attention.requested" && typeof entry.event.payload.message_id === "string" ? entry.event.payload.message_id : null;
      const op = msgId ? beginOptimisticInputClear(queryClient, getWorldScopeTag(), { messageIds: [msgId] }) : null;
      if (itemId !== undefined) {
        void worldApi
          .clearNotes({ ids: [itemId] })
          .then(() => {
            op?.acknowledge();
            onChanged();
            window.dispatchEvent(new Event("world:notes-stale"));
          })
          .catch(() => {
            op?.rollback();
            setGoneSeqs((prev) => {
              const next = new Set(prev);
              next.delete(seq);
              return next;
            });
          });
      }
    },
    [queryClient, onChanged, scopeTag, tab],
  );

  const dismissActiveEntry = useCallback(
    (entry: InboxEntry) => {
      const idx = filtered.findIndex((item) => item.key === entry.key);
      const next = idx >= 0 ? (filtered[idx + 1] ?? filtered[idx - 1] ?? null) : null;
      if (next) setSelectedKey(next.key);
      dismissEntry(entry);
    },
    [filtered, dismissEntry],
  );

  const openEntryTarget = useCallback(
    (entry: InboxEntry) => {
      if (entry.source === "anchor") {
        const who = byId.get(entry.anchor.agent_id);
        openMessage({
          ref: entry.anchor.id,
          kind: "agent",
          agent_id: entry.anchor.agent_id,
          channel_id: null,
          channel_name: null,
          channel_kind: null,
          author: who?.name ?? entry.anchor.agent_name ?? "",
          author_kind: entry.anchor.author_kind,
          author_emoji: who?.avatar_emoji ?? "",
          excerpt: entry.anchor.excerpt,
          created_at: entry.anchor.created_at,
        });
        return;
      }
      if (entry.source === "todo") {
        focusTodo(entry.todo.id);
        return;
      }
      if (tab === "open" && entry.kind !== "ask") dismissEntry(entry);
      openNotification(entry.event, onOpenAgent);
    },
    [tab, dismissEntry, onOpenAgent, byId],
  );

  const clearAll = () => {
    const seqs = liveNotes.events.map((e) => e.seq);
    const prevGone = new Set(goneSeqs);
    const prevDismissed = new Set(dismissedAnchors);
    setGoneSeqs(new Set([...goneSeqs, ...seqs]));
    setDismissedAnchors(new Set([...dismissedAnchors, ...(needsInputQuery.data ?? []).map((a) => a.id)]));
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
        setGoneSeqs(prevGone);
        setDismissedAnchors(prevDismissed);
        onChanged();
      });
  };

  const sendAnchorReply = async (anchor: ChatInputAnchor) => {
    const text = replyText.trim();
    if (!text || replyBusy) return;
    setReplyBusy(true);
    setReplyError(null);
    try {
      await worldApi.send(anchor.agent_id, text, [], undefined, anchor.id);
      setReplyText("");
      setReplySent(true);
      dismissEntry({
        key: `anchor:${anchor.id}`,
        source: "anchor",
        category: "questions",
        title: cleanAnchorLabel(anchor.input_label, anchor.excerpt),
        preview: anchor.excerpt ?? "",
        sender: anchor.agent_name ?? "Agent",
        createdAt: anchor.created_at,
        badgeLabel: "Needs you",
        badgeClass: PILL_WARN,
        anchor,
      });
    } catch (err) {
      setReplyError(errorText(err, "Could not send that reply."));
    } finally {
      setReplyBusy(false);
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (e.target instanceof HTMLElement && e.target.closest("input, textarea, select, [contenteditable='true']")) return;
      if (!filtered.length) return;
      const idx = activeEntry ? filtered.findIndex((item) => item.key === activeEntry.key) : -1;
      if (e.key === "j" || e.key === "ArrowDown") {
        e.preventDefault();
        const next = filtered[Math.min(filtered.length - 1, Math.max(0, idx + 1))];
        if (next) setSelectedKey(next.key);
      } else if (e.key === "k" || e.key === "ArrowUp") {
        e.preventDefault();
        const next = filtered[Math.max(0, idx - 1)];
        if (next) setSelectedKey(next.key);
      } else if (e.key === "e" && tab === "open" && activeEntry) {
        e.preventDefault();
        dismissActiveEntry(activeEntry);
      } else if (e.key === "Enter" && activeEntry) {
        e.preventDefault();
        openEntryTarget(activeEntry);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [filtered, activeEntry, tab, dismissActiveEntry, openEntryTarget]);

  const openError = needsInputQuery.isError && !openEntries.length ? errorText(needsInputQuery.error, "Could not load your inbox.") : null;

  return (
    <div
      role={pane ? undefined : "dialog"}
      aria-modal={pane ? undefined : true}
      aria-label="Inbox"
      className={cn(!pane && WINDOW, pane && "bg-w-paper", "@container/inbox pointer-events-auto flex h-full min-h-0 w-full flex-col overflow-hidden")}
    >
      {!pane && <WindowHeader title="Inbox" subtitle="Everything waiting on your reply, approval, or review." onClose={onClose} />}
      <div className={VIEW_TABS} role="tablist" aria-label="Inbox sections">
        <TabUnderline />
        <button
          type="button"
          role="tab"
          aria-selected={viewMode === "inbox"}
          title="Inbox"
          onClick={() => {
            setViewMode("inbox");
            setMobileDetail(false);
          }}
          className={cn(TAB, viewMode === "inbox" ? TAB_ON : TAB_OFF)}
        >
          <Tray size={15} weight={viewMode === "inbox" ? "fill" : "regular"} />
          <span className="sr-only @sm/inbox:not-sr-only">Inbox</span>
          <span
            aria-hidden={openLoading || undefined}
            className={cn(TAB_COUNT, openLoading ? "opacity-0" : openEntries.length === 0 && "bg-w-sand/60 text-w-faint")}
          >
            {openEntries.length}
          </span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={viewMode === "todos"}
          title="To-dos"
          onClick={() => {
            setViewMode("todos");
            setMobileDetail(false);
          }}
          className={cn(TAB, viewMode === "todos" ? TAB_ON : TAB_OFF)}
        >
          <ListChecks size={15} weight={viewMode === "todos" ? "fill" : "regular"} />
          <span className="sr-only @sm/inbox:not-sr-only">To-dos</span>
          <span
            aria-hidden={(canWrite && todosQuery.isPending) || undefined}
            className={cn(TAB_COUNT, canWrite && todosQuery.isPending ? "opacity-0" : openTodosCount === 0 && "bg-w-sand/60 text-w-faint")}
          >
            {openTodosCount}
          </span>
        </button>
        <div className="ml-auto flex min-w-0 items-center justify-end gap-1.5 self-center pl-2 @2xl/inbox:gap-2">
          {viewMode === "inbox" && (
            <>
              <Segmented
                ariaLabel="Inbox state"
                value={tab}
                onChange={(next) => {
                  setTab(next);
                  setMobileDetail(false);
                  if (next === "cleared" && clearedHistory === null && !clearedLoading) {
                    void loadCleared();
                  }
                }}
                className="h-8 shrink-0 items-stretch touch:h-10"
                itemClassName="inline-flex h-full items-center gap-1.5 py-0"
                options={[
                  {
                    value: "open",
                    title: "Open",
                    label: () => (
                      <>
                        <Tray size={13} weight="bold" className="shrink-0" />
                        <span className="sr-only @4xl/inbox:not-sr-only">Open</span>
                      </>
                    ),
                  },
                  {
                    value: "cleared",
                    title: "Cleared",
                    label: () => (
                      <>
                        <ClockCounterClockwise size={13} weight="bold" className="shrink-0" />
                        <span className="sr-only @4xl/inbox:not-sr-only">Cleared</span>
                      </>
                    ),
                  },
                ]}
              />
              <div className="hidden @2xl/inbox:block">
                <WSelect
                  ariaLabel="Filter inbox by category"
                  value={category}
                  onChange={(next) => {
                    setCategory(next as InboxFilter);
                    setMobileDetail(false);
                  }}
                  className="w-34 shrink-0"
                  options={STREAM_FILTERS.map((f) => {
                    const count = f.id === "all" ? baseList.length : baseList.filter((item) => item.category === f.id).length;
                    return {
                      value: f.id,
                      label: count > 0 && f.id !== "all" ? `${f.label} (${count})` : f.label,
                    };
                  })}
                />
              </div>
            </>
          )}
          <FilterField value={query} onChange={setQuery} placeholder={viewMode === "todos" ? "Filter to-dos" : "Filter inbox"} className={cn(BAR_SEARCH, "hidden @2xl/inbox:flex")} />
          {viewMode === "todos" && canWrite && (
            <button
              type="button"
              onClick={() => setTodoCreateSignal((n) => n + 1)}
              aria-label="New to-do"
              title="New to-do"
              className={cn(BTN_PRIMARY, "w-8 shrink-0 px-0! touch:w-10 @lg/inbox:w-auto @lg/inbox:px-3!")}
            >
              <Plus size={14} weight="bold" />
              <span className="sr-only @lg/inbox:not-sr-only">New to-do</span>
            </button>
          )}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2 border-b border-w-line bg-w-paper px-3 py-2 @2xl/inbox:hidden">
        <FilterField value={query} onChange={setQuery} placeholder={viewMode === "todos" ? "Filter to-dos" : "Filter inbox"} shortcut={false} className="min-w-0 flex-1" />
        {viewMode === "inbox" && (
          <WSelect
            ariaLabel="Filter inbox by category"
            value={category}
            onChange={(next) => {
              setCategory(next as InboxFilter);
              setMobileDetail(false);
            }}
            className="w-32 shrink-0"
            options={STREAM_FILTERS.map((f) => {
              const count = f.id === "all" ? baseList.length : baseList.filter((item) => item.category === f.id).length;
              return {
                value: f.id,
                label: count > 0 && f.id !== "all" ? `${f.label} (${count})` : f.label,
              };
            })}
          />
        )}
      </div>

      {viewMode === "todos" ? (
        <div key="todos-view" className="flex min-h-0 flex-1 flex-col overflow-y-auto scrollbar-gutter-stable p-4 motion-safe:animate-w-view-in @xl/inbox:p-5 @4xl/inbox:overflow-hidden">
          <TodoBoard active agents={agents} filter={query} createSignal={todoCreateSignal} />
        </div>
      ) : (
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <div
          className={cn(
            "relative flex min-h-0 flex-col border-w-line bg-w-sand/25 @3xl/inbox:w-76 @3xl/inbox:shrink-0 @3xl/inbox:border-r @4xl/inbox:w-88 @5xl/inbox:w-96",
            mobileDetail ? "hidden @3xl/inbox:flex" : "w-full",
          )}
        >
          <div ref={listRef} className="relative flex min-h-0 flex-1 flex-col overflow-y-auto scrollbar-gutter-stable">
          <StateReveal
            stateKey={
              tab === "open" && openError
                ? "error:open"
                : tab === "cleared" && clearedError && !clearedHistory
                  ? "error:cleared"
                  : listLoading
                    ? `loading:${tab}`
                    : filtered.length === 0
                      ? `empty:${tab}:${category}:${query ? "q" : "all"}`
                      : `list:${tab}:${category}`
            }
            className="flex min-h-full flex-col"
          >
          {tab === "open" && openError ? (
            <div className="p-4">
              <ErrorState title="Could not load inbox" description={openError} onRetry={() => void needsInputQuery.refetch()} />
            </div>
          ) : tab === "cleared" && clearedError && !clearedHistory ? (
            <div className="p-4">
              <ErrorState title="Could not load cleared items" description={clearedError} onRetry={() => void loadCleared()} />
            </div>
          ) : listLoading ? (
            <div className="p-3">
              <LoadingState label={tab === "open" ? "Loading inbox" : "Loading cleared items"} rows={5} />
            </div>
          ) : filtered.length === 0 ? (
            <div className="my-auto p-6">
              {query.trim() || category !== "all" ? (
                <ListEmpty search>No inbox items match these filters.</ListEmpty>
              ) : tab === "open" ? (
                <EmptyState
                  icon={CheckCircle}
                  title="You are all caught up"
                  description="Agent questions, approvals, mentions and task updates land here."
                />
              ) : (
                <EmptyState
                  icon={ClockCounterClockwise}
                  title="Nothing cleared yet"
                  description="Items you answer, approve or clear appear here."
                />
              )}
            </div>
          ) : (
            <div className="relative space-y-1 py-2 pl-2.5 pr-1">
              <Glide hover=".inbox-row" className="rounded-xl bg-w-paper/70" />
              {filtered.map((entry) => {
                const selected = activeEntry?.key === entry.key;
                return (
                  <div
                    key={entry.key}
                    className={cn(
                      "group relative flex items-start rounded-xl px-3 py-2.5 transition-[background-color,box-shadow] duration-150",
                      selected
                        ? "bg-w-paper ring-1 ring-inset ring-w-line2 shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)]"
                        : "inbox-row hover:bg-w-paper/55",
                    )}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        setSelectedKey(entry.key);
                        setMobileDetail(true);
                      }}
                      className={cn("flex min-w-0 flex-1 items-start gap-2.5 rounded-md text-left", FOCUS, "focus-visible:ring-offset-0")}
                    >
                      <span className="mt-0.5 shrink-0">
                        {entry.agent ? (
                          <AgentFace agent={entry.agent} size={28} rounded="rounded-md" />
                        ) : entry.source === "event" ? (
                          <NoteIcon type={entry.event.type} error={typeof entry.event.payload.error === "string" && !!entry.event.payload.error} />
                        ) : (
                          <span className="grid h-7 w-7 place-items-center rounded-md border border-w-line bg-w-card text-w-muted">
                            <BellSimple size={14} weight="duotone" />
                          </span>
                        )}
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="flex items-center justify-between gap-2">
                          <span className={cn("truncate text-w-xs font-semibold", selected ? "text-w-strong" : "text-w-text")}>{entry.sender}</span>
                          <span className={cn("shrink-0 text-w-3xs tabular-nums text-w-faint transition-opacity", tab === "open" && "group-hover:opacity-0 group-focus-within:opacity-0")}>
                            <RelativeTime at={entry.createdAt} />
                          </span>
                        </span>
                        <span className={cn("mt-0.5 line-clamp-1 wrap-break-word text-w-sm leading-snug", selected ? "font-semibold text-w-strong" : "font-medium text-w-text")}>
                          {entry.title}
                        </span>
                        <span className="mt-1.5 flex items-center gap-1.5">
                          <span className={cn(entry.badgeClass, "shrink-0")}>
                            {entry.badgeStatus && <StatusIcon status={entry.badgeStatus} size={11} />}
                            {entry.badgeLabel}
                          </span>
                          {entry.preview && entry.preview !== entry.title && (
                            <span className="min-w-0 truncate text-w-2xs text-w-muted">{entry.preview}</span>
                          )}
                        </span>
                      </span>
                    </button>
                    {tab === "open" && (
                      <button
                        type="button"
                        onClick={() => dismissActiveEntry(entry)}
                        title="Clear (E)"
                        aria-label={`Clear ${entry.title}`}
                        className={cn(
                          "absolute right-2 top-2 grid h-6 w-6 place-items-center rounded-md border border-w-line2 bg-w-paper/95 text-w-muted opacity-0 shadow-[0_1px_2px_rgb(var(--w-ink)/0.08)] transition-opacity hover:bg-w-sand hover:text-w-strong group-hover:opacity-100 focus-visible:opacity-100 touch:opacity-100",
                          FOCUS,
                        )}
                      >
                        <Check size={13} weight="bold" />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          )}
          </StateReveal>
          </div>
          <div
            className={cn(
              "h-10 shrink-0 items-center justify-between gap-2 border-t border-w-line bg-w-paper/85 px-3",
              tab === "open" && !openLoading && openEntries.length > 0 ? "flex" : "hidden @3xl/inbox:flex",
            )}
          >
            <div className="hidden min-w-0 items-center @3xl/inbox:flex">
              <KeyHints
                hints={
                  tab === "open"
                    ? [
                        { keys: ["J", "K"], label: "Navigate" },
                        { keys: ["E"], label: "Clear" },
                      ]
                    : [{ keys: ["J", "K"], label: "Navigate" }]
                }
              />
            </div>
            {tab === "open" && (
              <button
                type="button"
                onClick={clearAll}
                disabled={openLoading || openEntries.length === 0}
                className={cn(BTN_GHOST_SM, "ml-auto shrink-0 font-semibold")}
                aria-label="Clear all"
                title="Clear all open inbox items"
              >
                <Check size={13} weight="bold" />
                Clear all
              </button>
            )}
          </div>
        </div>

        <div className={cn("flex min-h-0 min-w-0 flex-1 flex-col bg-w-paper", mobileDetail ? "flex" : "hidden @3xl/inbox:flex")}>
          <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-w-line bg-w-paper px-4 @2xl/inbox:gap-3 @2xl/inbox:px-8">
            <div className="flex min-w-0 items-center gap-2">
              <button
                type="button"
                onClick={() => setMobileDetail(false)}
                aria-label="Back to inbox"
                className={cn(BTN_GHOST_SM, "-ml-1.5 shrink-0 @3xl/inbox:hidden")}
              >
                <ArrowLeft size={14} weight="bold" />
                Inbox
              </button>
              <div className="flex min-w-0 items-center gap-1">
                <button
                  type="button"
                  disabled={listLoading || activeIndex <= 0}
                  onClick={() => {
                    const prev = filtered[activeIndex - 1];
                    if (prev) setSelectedKey(prev.key);
                  }}
                  aria-label="Previous item"
                  title="Previous item (K)"
                  className={cn(BTN_GHOST_SM, "h-7 w-7 shrink-0 px-0")}
                >
                  <CaretUp size={14} weight="bold" />
                </button>
                <button
                  type="button"
                  disabled={listLoading || activeIndex < 0 || activeIndex >= filtered.length - 1}
                  onClick={() => {
                    const next = filtered[activeIndex + 1];
                    if (next) setSelectedKey(next.key);
                  }}
                  aria-label="Next item"
                  title="Next item (J)"
                  className={cn(BTN_GHOST_SM, "h-7 w-7 shrink-0 px-0")}
                >
                  <CaretDown size={14} weight="bold" />
                </button>
                {activeEntry && !listLoading && activeIndex >= 0 && (
                  <span className="ml-1 hidden shrink-0 text-w-xs tabular-nums text-w-muted @md/inbox:inline">
                    {activeIndex + 1} of {filtered.length}
                  </span>
                )}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <button
                type="button"
                disabled={!activeEntry || listLoading}
                onClick={() => activeEntry && openEntryTarget(activeEntry)}
                title={activeEntry ? openActionLabel(activeEntry) : "Open"}
                aria-label={activeEntry ? openActionLabel(activeEntry) : "Open"}
                className={cn(BTN_PRIMARY, "w-22 shrink-0 px-2.5 @lg/inbox:w-24 @lg/inbox:px-3")}
              >
                <ArrowSquareOut size={14} weight="bold" />
                Open
              </button>
              {tab === "open" && (
                <button
                  type="button"
                  disabled={!activeEntry || listLoading}
                  onClick={() => activeEntry && dismissActiveEntry(activeEntry)}
                  title="Clear (E)"
                  aria-label={activeEntry ? `Clear ${activeEntry.title}` : "Clear"}
                  className={cn(BTN_SECONDARY, "w-22 shrink-0 px-2.5 @lg/inbox:w-24 @lg/inbox:px-3")}
                >
                  <Check size={14} weight="bold" />
                  Clear
                </button>
              )}
            </div>
          </div>

          <StateReveal
            stateKey={listLoading ? `detail-loading:${tab}` : activeEntry ? `detail:${activeEntry.key}` : `detail-empty:${tab}`}
            className="flex min-h-0 flex-1 flex-col"
          >
          {listLoading ? (
            <div className="min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable px-5 py-6 @2xl/inbox:px-8 @2xl/inbox:py-7">
              <PageSkeleton label="Loading inbox item" className="mx-0 max-w-none px-0 py-0" />
            </div>
          ) : activeEntry ? (
              <div className="flex min-h-0 flex-1 flex-col">
                <div className="min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable px-5 py-5 @2xl/inbox:px-8 @2xl/inbox:py-6">
                  <article className="w-full space-y-5 text-left">
                    <header className="space-y-3.5">
                      <h2 className="text-w-xl font-semibold leading-snug tracking-[-0.02em] text-w-strong wrap-break-word">
                        {activeDetailTitle}
                      </h2>
                      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
                        <div className="flex min-w-0 items-center gap-3">
                          <span className="shrink-0">
                            {activeEntry.agent ? (
                              <AgentFace agent={activeEntry.agent} size={34} rounded="rounded-lg" />
                            ) : activeEntry.source === "event" ? (
                              <NoteIcon type={activeEntry.event.type} error={typeof activeEntry.event.payload.error === "string" && !!activeEntry.event.payload.error} />
                            ) : (
                              <span className="grid size-8.5 place-items-center rounded-lg border border-w-line2 bg-w-card text-w-muted">
                                <BellSimple size={15} weight="duotone" />
                              </span>
                            )}
                          </span>
                          <div className="flex min-w-0 flex-wrap items-center gap-2">
                            <span className="truncate text-w-sm font-semibold text-w-strong">{activeEntry.sender}</span>
                            <span className={activeEntry.badgeClass}>
                              {activeEntry.badgeStatus && <StatusIcon status={activeEntry.badgeStatus} size={11} />}
                              {activeEntry.badgeLabel}
                            </span>
                          </div>
                        </div>
                        <p className="flex shrink-0 flex-wrap items-center gap-1.5 text-w-xs text-w-muted">
                          <RelativeTime at={activeEntry.createdAt} />
                          {formatFullTime(activeEntry.createdAt) && (
                            <>
                              <span aria-hidden className="text-w-faint">&middot;</span>
                              <span>{formatFullTime(activeEntry.createdAt)}</span>
                            </>
                          )}
                        </p>
                      </div>
                    </header>

                    <div className="border-t border-w-line/80" />

                    <div className="space-y-4">
                      {activeEntry.source === "anchor" && (
                        <StateReveal
                          stateKey={
                            activeFullBody
                              ? `full:${activeEntry.key}`
                              : activeMessageQuery.isPending && (activeEntry.anchor.excerpt?.trim().length ?? 0) >= 310
                                ? `loading:${activeEntry.key}`
                                : `fallback:${activeEntry.key}`
                          }
                          className="space-y-2 text-w-base leading-relaxed text-w-text"
                        >
                          {activeFullBody ? (
                            <RichText text={activeFullBody} handles={handles} onOpenAgent={onOpenAgent} />
                          ) : activeMessageQuery.isPending && (activeEntry.anchor.excerpt?.trim().length ?? 0) >= 310 ? (
                            <LoadingState label="Loading full message" variant="inline" rows={3} />
                          ) : (
                            <RichText text={cleanExcerptFallback(activeEntry.anchor.excerpt?.trim() || activeEntry.title)} handles={handles} onOpenAgent={onOpenAgent} />
                          )}
                        </StateReveal>
                      )}
                      {activeEntry.source === "todo" && (
                        <div className="space-y-3">
                          <ProposalPanel
                            todo={activeEntry.todo}
                            agents={agents}
                            onDecided={() => {
                              void queryClient.invalidateQueries({ queryKey: qkTodos(scopeTag) });
                              onChanged();
                            }}
                          />
                        </div>
                      )}
                      {activeEntry.source === "event" && (
                        <div className="space-y-4">
                          <StateReveal
                            stateKey={
                              activeMessageQuery.isPending && !activeFullBody && activeMessageTarget
                                ? `loading:${activeEntry.key}`
                                : `body:${activeEntry.key}`
                            }
                          >
                            {activeMessageQuery.isPending && !activeFullBody && activeMessageTarget ? (
                              <LoadingState label="Loading full message" variant="inline" rows={3} />
                            ) : activeEventBody && activeEventBody !== activeDetailTitle ? (
                              <div className="text-w-base leading-relaxed text-w-text">
                                <RichText text={activeEventBody} handles={handles} onOpenAgent={onOpenAgent} />
                              </div>
                            ) : (
                              <p className="text-w-sm leading-relaxed text-w-muted">
                                Open the conversation or task to view the full context and reply.
                              </p>
                            )}
                          </StateReveal>
                          {typeof activeEntry.event.payload.pr_url === "string" && (
                            <div>
                              <a
                                href={activeEntry.event.payload.pr_url}
                                target="_blank"
                                rel="noopener noreferrer"
                                className={BTN_SECONDARY}
                              >
                                <GitPullRequest size={14} weight="bold" />
                                Open pull request
                              </a>
                            </div>
                          )}
                          {activeEntry.event.type === "todo.nudge" && typeof activeEntry.event.payload.todo_id === "string" && (
                            <div className="pt-1">
                              <TodoNudgeActions
                                todoId={activeEntry.event.payload.todo_id}
                                onOpen={() => openEntryTarget(activeEntry)}
                              />
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </article>
                </div>

                {activeEntry.source === "anchor" && canWrite && (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      void sendAnchorReply(activeEntry.anchor);
                    }}
                    className="shrink-0 border-t border-w-line bg-w-sand/20 px-5 py-3.5 @2xl/inbox:px-8"
                  >
                    <div className="flex w-full items-center gap-2">
                      <ChatCircleDots size={16} weight="duotone" className="shrink-0 text-w-muted" />
                      <input
                        value={replyText}
                        onChange={(e) => setReplyText(e.target.value)}
                        placeholder={`Reply to ${activeEntry.sender}...`}
                        aria-label={`Reply to ${activeEntry.sender}`}
                        className={cn(INPUT, "min-w-0 flex-1")}
                      />
                      <button type="submit" disabled={!replyText.trim() || replyBusy} className={BTN_PRIMARY}>
                        <PaperPlaneTilt size={14} weight="bold" />
                        {replyBusy ? <Shimmer>Sending</Shimmer> : "Reply"}
                      </button>
                    </div>
                    {replyError && <p role="alert" className="mt-1.5 text-w-xs text-w-danger">{replyError}</p>}
                    {replySent && <p role="status" className="mt-1.5 text-w-xs text-w-ok">Reply sent.</p>}
                  </form>
                )}
              </div>
          ) : (
            <div className="my-auto max-w-md px-6 py-8 @2xl/inbox:px-8">
              <EmptyState
                icon={Tray}
                title={tab === "open" ? "Select an item to review" : "Select a cleared item"}
                description="Choose anything on the left to read details, reply, or jump straight to the conversation."
              />
            </div>
          )}
          </StateReveal>
        </div>
      </div>
      )}
    </div>
  );
}

function qkTodos(scopeTag: string) {
  return todosQueryOptions(scopeTag).queryKey;
}
