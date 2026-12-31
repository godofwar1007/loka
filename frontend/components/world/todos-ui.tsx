"use client";

import { ErrorState, InlineError } from "./error-ui";
import { TOAST_CARD, TOAST_INNER, TOAST_TILE } from "./toast-kit";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { DndContext, DragOverlay, PointerSensor, pointerWithin, useDraggable, useDroppable, useSensor, useSensors, type DragEndEvent, type DragOverEvent, type DragStartEvent } from "@dnd-kit/core";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { Alarm, ArrowsOut, BellRinging, CalendarBlank, CaretRight, CheckCircle, CheckSquare, CircleHalf, Clock, Copy, Flag, LinkSimple, Notepad, Plus, Quotes, Square, UserCircle, X, Check, type Icon } from "@phosphor-icons/react";
import { MAIN_TARGET, sendQuote } from "./quote";
import { AnimatePresence, motion } from "motion/react";
import { BOTTOM_TOAST_MOTION, MODAL_MOTION, scrimMotion, CARD_LAYOUT } from "./motion";
import { cn } from "@/lib/utils";
import { scrollWithin } from "@/lib/scroll";
import { useNow } from "@/lib/clock";
import { ProposalPanel, ProposalStrip } from "./todo-actions";
import { matchesQuery, worldApi, type Todo, type WorldAgent } from "@/lib/world";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, CHUNKY, ITEM_CARD, MODAL, PILL_INFO, BTN_DANGER_GHOST, BTN_SECONDARY, PIXEL, FOCUS, INPUT } from "./styles";
import { BoardColumn } from "./board-kit";
import { StatusIcon } from "./quest-ui";
import { MOVE_FAILED, moveFailureNote, placeOpenTodo, shouldAutoDismissTodoPeek, type TodoPeekOutcome } from "@/lib/todo-board";
import { latestOnly } from "@/lib/latest";
import { qk } from "@/lib/query-keys";
import { todosQueryOptions, useWorldScopeTag } from "@/lib/world-queries";
import { AgentFace } from "./channel-ui";
import { GHOST_ICON_BTN } from "./settings-shell";
import { MENU, WSelect } from "./controls";
import { MeaningIcon } from "@/lib/meaning-icons";
import { RichText, useAgentHandles } from "./chat-kit";
import { LoadingState, StateReveal } from "./skeleton";

const PRIORITY = [
  { label: "Urgent", dot: "bg-w-danger", tone: "text-w-danger", bars: 3 },
  { label: "High", dot: "bg-w-alert", tone: "text-w-alert", bars: 2 },
  { label: "Normal", dot: "bg-w-muted", tone: "text-w-muted", bars: 1 },
  { label: "Low", dot: "bg-w-line2", tone: "text-w-faint", bars: 0 },
];

function PriorityMark({ level }: { level: number }) {
  const p = PRIORITY[Math.min(3, Math.max(0, level))];
  return (
    <svg viewBox="0 0 12 12" width={12} height={12} aria-hidden className={cn("shrink-0", p.tone)}>
      {[0, 1, 2].map((i) => (
        <rect key={i} x={1 + i * 4} y={8 - i * 3} width={2.4} height={3 + i * 3} rx={0.8} fill="currentColor" opacity={i < p.bars ? 1 : 0.25} />
      ))}
    </svg>
  );
}
const UNDO_MS = 4000;
const FAILED_MS = 6000;
type MoveStep = "up" | "down" | "left" | "right";
const MOVE_KEYS: Record<string, MoveStep> = { ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right" };
const SAVE_FAILED = "Could not save that change, so it is back as it was.";
const EMPTY_TODOS: Todo[] = [];
const COLUMN_STATUS: Record<string, string> = { todo: "todo", progress: "in_progress", done: "done", cancelled: "cancelled" };
const columnMark = (column: string, size = 12) => <StatusIcon status={COLUMN_STATUS[column] ?? "todo"} size={size} />;

export function ageLabel(ms: number): string {
  const m = Math.max(0, Math.floor(ms / 60000));
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h`;
  return `${Math.floor(h / 24)}d`;
}

export function tomorrowMorning(now = new Date()): Date {
  const d = new Date(now);
  d.setDate(d.getDate() + 1);
  d.setHours(9, 0, 0, 0);
  return d;
}

function inHour(): string {
  return new Date(Date.now() + 3600_000).toISOString();
}

function shortTime(iso: string): string {
  const d = new Date(iso);
  const sameDay = d.toDateString() === new Date().toDateString();
  return sameDay ? d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : d.toLocaleDateString([], { weekday: "short", hour: "numeric", minute: "2-digit" });
}

function ageTone(ms: number): string {
  const days = ms / 86_400_000;
  if (days >= 7) return "text-w-danger";
  if (days >= 3) return "text-w-warn";
  return "text-w-muted";
}

export function isTimerTodo(todo: Todo): boolean {
  return todo.status === "open" && Boolean(todo.nudge_at) && !todo.repeat_nudge;
}

export function countdown(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}

export function parseQuickTimer(input: string): { text: string; minutes: number | null } {
  const match = input.match(/\s+(?:in\s+)?(?:(\d+(?:\.\d+)?)\s*(?:h|hr|hrs|hours?))?\s*(?:(\d+)\s*(?:m|min|mins|minutes?))?\s*$/i);
  if (!match || (!match[1] && !match[2])) return { text: input.trim(), minutes: null };
  const minutes = Math.round(Number(match[1] ?? 0) * 60 + Number(match[2] ?? 0));
  const text = input.slice(0, match.index).trim();
  if (!text || minutes <= 0) return { text: input.trim(), minutes: null };
  return { text, minutes };
}

const TIMER_PRESETS = [5, 15, 30, 60, 180];

type Column = "todo" | "progress" | "done" | "cancelled";

const COLUMNS: { id: Column; label: string }[] = [
  { id: "todo", label: "To do" },
  { id: "progress", label: "In progress" },
  { id: "done", label: "Done" },
  { id: "cancelled", label: "Cancelled" },
];

function columnOf(todo: Todo): Column {
  if (todo.status === "done") return "done";
  if (todo.status === "dismissed") return "cancelled";
  return todo.started_at ? "progress" : "todo";
}

function columnPatch(column: Column): Parameters<typeof worldApi.updateTodo>[1] {
  switch (column) {
    case "todo":
      return { status: "open", started: false };
    case "progress":
      return { status: "open", started: true };
    case "done":
      return { status: "done" };
    case "cancelled":
      return { status: "dismissed" };
  }
}

function columnChange(column: Column, todo: Todo): Partial<Todo> {
  const stamp = new Date().toISOString();
  switch (column) {
    case "todo":
      return { status: "open", started_at: null, done_at: null };
    case "progress":
      return { status: "open", started_at: todo.started_at ?? stamp, done_at: null };
    case "done":
      return { status: "done", done_at: stamp, nudge_at: null };
    case "cancelled":
      return { status: "dismissed", done_at: stamp, nudge_at: null };
  }
}

function TimerChip({ todo, now, onClick }: { todo: Todo; now: number; onClick?: () => void }) {
  const timer = isTimerTodo(todo);
  const firesAt = timer && todo.nudge_at ? new Date(todo.nudge_at).getTime() : null;
  const tick = useNow(1000, firesAt !== null && firesAt - Date.now() < 3_600_000);
  if (firesAt === null) {
    if (!todo.nudge_at || todo.status !== "open") return null;
    return (
      <span className="flex items-center gap-1" title="Next reminder">
        <BellRinging size={11} weight="bold" />
        {shortTime(todo.nudge_at)}
      </span>
    );
  }
  const left = firesAt - Math.max(tick, now);
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        onClick?.();
      }}
      title={`Pings you at ${shortTime(todo.nudge_at as string)}`}
      className={cn("flex items-center gap-1 rounded px-1 py-0.5 font-semibold tabular-nums", left <= 0 ? "bg-w-rose text-w-danger" : "bg-w-sand text-w-danger")}
    >
      <Alarm size={11} weight="bold" />
      {left <= 0 ? "time's up" : left < 3_600_000 ? countdown(left) : shortTime(todo.nudge_at as string)}
    </button>
  );
}

function TodoCard({
  todo,
  column,
  pending,
  selected,
  selecting,
  agent,
  now,
  dragging,
  over,
  overlay = false,
  onOpen,
  onToggleSelect,
  onMoveKey,
  onStrike,
  onPriority,
  agents,
  onDecided,
}: {
  agents: WorldAgent[];
  onDecided: () => void;
  todo: Todo;
  column: Column;
  pending: boolean;
  selected: boolean;
  selecting: boolean;
  agent: WorldAgent | undefined;
  now: number;
  dragging: boolean;
  over: boolean;
  overlay?: boolean;
  onOpen: () => void;
  onToggleSelect: (range: boolean) => void;
  onMoveKey: (step: MoveStep) => void;
  onStrike: () => void;
  onPriority: () => void;
}) {
  const age = now - new Date(todo.added_at).getTime();
  const overdue = todo.status === "open" && todo.due_at ? new Date(todo.due_at).getTime() <= now : false;
  const p = PRIORITY[Math.min(3, Math.max(0, todo.priority))];
  const closed = todo.status !== "open";
  const { attributes, listeners, setNodeRef: setDragRef } = useDraggable({ id: todo.id, disabled: overlay, data: { todoId: todo.id, column } });
  const { setNodeRef: setDropRef } = useDroppable({ id: `card:${todo.id}`, disabled: overlay, data: { kind: "card", todoId: todo.id, column, closed } });
  const setRefs = useCallback(
    (node: HTMLDivElement | null) => {
      setDragRef(node);
      setDropRef(node);
    },
    [setDragRef, setDropRef],
  );
  const card = (
    <div
      ref={overlay ? undefined : setRefs}
      {...(overlay ? {} : { ...attributes, ...listeners })}
      tabIndex={overlay ? -1 : 0}
      data-todo-id={todo.id}
      aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown Alt+ArrowLeft Alt+ArrowRight"
      onClick={
        overlay
          ? undefined
          : (e) => {
              if (e.shiftKey || e.metaKey || e.ctrlKey || selecting) {
                e.preventDefault();
                onToggleSelect(e.shiftKey);
                return;
              }
              onOpen();
            }
      }
      onKeyDown={(e) => {
        if (overlay || e.target !== e.currentTarget) return;
        const step = e.altKey && !e.metaKey && !e.ctrlKey ? MOVE_KEYS[e.key] : undefined;
        if (step) {
          e.preventDefault();
          onMoveKey(step);
        } else if (e.key === "x" || e.key === "X") {
          e.preventDefault();
          onToggleSelect(e.shiftKey);
        } else if (e.key === "Enter") onOpen();
      }}
      className={cn(
        ITEM_CARD,
        "group relative flex cursor-pointer select-none items-start gap-2 px-3 py-2.5 text-w-sm outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal",
        selected && "border-w-teal! bg-w-aqua/25! ring-1 ring-inset ring-w-teal/40",
        dragging && !overlay && "opacity-40",
        overlay && "cursor-grabbing border-w-ink shadow-[0_8px_20px_-6px_rgb(var(--w-ink)/0.38)] ring-2 ring-w-teal/60",
        (pending || closed) && "opacity-65",
        over && "before:absolute before:-top-1.5 before:inset-x-1 before:h-0.5 before:rounded-md before:bg-w-teal",
      )}
    >
      {!overlay && (
        <button
          type="button"
          aria-pressed={selected}
          aria-label={selected ? `Unselect ${todo.text}` : `Select ${todo.text}`}
          title={selected ? "Unselect (X)" : "Select (X)"}
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation();
            onToggleSelect(e.shiftKey);
          }}
          className={cn(
            "absolute right-2 top-2 z-1 grid h-5 w-5 place-items-center rounded-[0.3rem] border transition-[opacity,background-color,border-color] duration-150",
            selected
              ? "border-w-teal bg-w-teal text-w-strong opacity-100"
              : selecting
                ? "border-w-line2 bg-w-paper text-transparent opacity-100 hover:border-w-teal"
                : "border-w-line2 bg-w-paper text-transparent opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 hover:border-w-teal",
          )}
        >
          <Check size={11} weight="bold" />
        </button>
      )}
      {closed ? (
        <span className="mt-0.5 shrink-0">{columnMark(column)}</span>
      ) : (
        <button
          type="button"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation();
            onStrike();
          }}
          title={pending ? "Undo complete" : "Mark done"}
          aria-label={pending ? `Undo ${todo.text}` : `Mark done: ${todo.text}`}
          className="mt-0.5 shrink-0 rounded-sm text-w-muted transition-colors hover:text-w-ok"
        >
          {pending ? <CheckCircle size={15} weight="fill" className="text-w-ok" /> : columnMark(column)}
        </button>
      )}
      <span className="min-w-0 flex-1">
        <span title={todo.text} data-tip-full className={cn("line-clamp-2 wrap-break-word pr-5 font-medium leading-snug text-w-strong", (pending || closed) && "font-normal text-w-muted line-through")}>{todo.text}</span>
        <span className="mt-2 flex items-center gap-2 text-w-xs text-w-muted">
          <button
            type="button"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onPriority();
            }}
            title={`${p.label} priority, click to change`}
            aria-label={`${p.label} priority, change it`}
            className={cn("-mx-1 flex items-center gap-1 rounded px-1 py-0.5 font-medium transition-colors hover:bg-w-sand", p.tone)}
          >
            <PriorityMark level={todo.priority} />
            {todo.priority < 2 && p.label}
          </button>
          <span className={cn("flex items-center gap-1 tabular-nums", ageTone(age))} title={`Added ${new Date(todo.added_at).toLocaleString()}`}>
            <Clock size={11} weight="bold" />
            {ageLabel(age)}
          </span>
          {todo.due_at && todo.status === "open" && (
            <span className={cn("flex items-center gap-1", overdue && "font-semibold text-w-danger")}>
              <CalendarBlank size={11} weight="bold" />
              {overdue ? "overdue" : shortTime(todo.due_at)}
            </span>
          )}
          <TimerChip todo={todo} now={now} onClick={onOpen} />
          {todo.source?.url && <LinkSimple size={11} weight="bold" aria-label="Has a link" />}
          <span className="ml-auto flex shrink-0 items-center gap-1.5">
            {todo.source?.suggested && (
              <span className={PILL_INFO} title="Suggested. Nothing starts until you approve.">
                <MeaningIcon.suggestion size={10} weight="fill" />
                Suggested
              </span>
            )}
            {agent ? (
              <span className="inline-flex shrink-0 items-center" title={`Added by ${agent.name}`} aria-label={`Added by ${agent.name}`}>
                <AgentFace agent={agent} size={18} />
              </span>
            ) : (
              <span
                className="grid size-4.5 shrink-0 place-items-center rounded-md bg-w-sand text-w-muted ring-1 ring-inset ring-w-line2"
                title="Added by you"
                aria-label="Added by you"
              >
                <UserCircle size={13} weight="fill" />
              </span>
            )}
          </span>
        </span>
        <ProposalStrip todo={todo} agents={agents} onDecided={onDecided} onOpen={onOpen} />
      </span>
    </div>
  );
  if (overlay) return card;
  return (
    <motion.li layout="position" layoutId={`todo-card-${todo.id}`} transition={CARD_LAYOUT} className="list-none">
      {card}
    </motion.li>
  );
}

function DroppableTodoColumn({ column, ...props }: { column: Column } & React.ComponentProps<typeof BoardColumn>) {
  const { setNodeRef } = useDroppable({ id: `col:${column}`, data: { kind: "column", column } });
  return <BoardColumn ref={setNodeRef} {...props} />;
}

function ColumnAdd({ column, onAdd, openSignal = 0 }: { column: Column; onAdd: (text: string, column: Column) => Promise<void>; openSignal?: number }) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (openSignal > 0) setOpen(true);
  }, [openSignal]);
  useEffect(() => {
    if (open) {
      input.current?.focus();
      scrollWithin(input.current, { block: "nearest", smooth: true });
    }
  }, [open]);
  if (!open)
    return (
      <button type="button" onClick={() => setOpen(true)} className="flex w-full items-center gap-1.5 rounded-lg px-2.5 py-2 text-w-sm text-w-muted transition-colors hover:bg-w-paper/70 hover:text-w-text">
        <Plus size={13} weight="bold" />
        Add a to-do
      </button>
    );
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        const text = draft.trim();
        if (!text) return;
        setDraft("");
        void onAdd(text, column).catch(() => setDraft(text));
      }}
    >
      <input
        ref={input}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          e.stopPropagation();
          setOpen(false);
        }}
        onBlur={() => !draft.trim() && setOpen(false)}
        placeholder="New to-do, add 10m for a timer"
        aria-label="New to-do"
        className="w-full rounded-lg border-2 border-w-line2 bg-w-field px-3 py-2 text-w-sm outline-hidden placeholder:text-w-faint focus:border-w-ink focus:shadow-[0_2px_0_rgb(var(--w-ink))]"
      />
    </form>
  );
}

function localInput(iso: string | null): string {
  const d = iso ? new Date(iso) : new Date(Date.now() + 3_600_000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function TodoDetail({
  active,
  todo,
  agent,
  now,
  onClose,
  onMove,
  onPatch,
  agents,
  onDecided,
  peek = false,
  onExpand,
  error,
}: {
  active: boolean;
  agents: WorldAgent[];
  onDecided: (kind?: "approved" | "dismissed") => void;
  peek?: boolean;
  onExpand?: () => void;
  error?: string | null;
  todo: Todo;
  agent: WorldAgent | undefined;
  now: number;
  onClose: () => void;
  onMove: (column: Column) => void;
  onPatch: (change: Partial<Todo>, send: Parameters<typeof worldApi.updateTodo>[1]) => void;
}) {
  const [text, setText] = useState(todo.text);
  const [custom, setCustom] = useState("");
  const [at, setAt] = useState(() => localInput(todo.nudge_at));
  const [copied, setCopied] = useState(false);
  const [timerError, setTimerError] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const handles = useAgentHandles(agents);
  useEffect(() => setText(todo.text), [todo.id, todo.text]);
  const column = columnOf(todo);
  const dirty = text.trim() !== todo.text && text.trim().length > 0;
  const save = () => dirty && onPatch({ text: text.trim() }, { text: text.trim() });
  const saveRef = useRef(save);
  saveRef.current = save;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!active || e.key !== "Escape") return;
      e.stopPropagation();
      saveRef.current();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active, onClose]);
  useEffect(() => box.current?.focus(), []);
  const setTimer = (when: Date) => {
    if (when.getTime() <= Date.now()) {
      setTimerError("Pick a time in the future.");
      return;
    }
    setTimerError(null);
    const iso = when.toISOString();
    onPatch({ nudge_at: iso, repeat_nudge: false }, { nudge_at: iso, repeat_nudge: false });
  };
  const fromMinutes = (m: number) => setTimer(new Date(Date.now() + m * 60_000));
  const timer = isTimerTodo(todo);
  const age = now - new Date(todo.added_at).getTime();
  const columnLabel = COLUMNS.find((c) => c.id === column)?.label ?? "To do";
  const close = () => {
    save();
    onClose();
  };
  const field = (Glyph: Icon, label: string, value: React.ReactNode) => (
    <div className="grid min-h-9 grid-cols-[7rem_minmax(0,1fr)] items-center gap-2">
      <span className="flex items-center gap-1.5 text-w-xs font-medium text-w-muted">
        <Glyph size={14} weight="duotone" className="shrink-0" />
        {label}
      </span>
      <div className="flex min-w-0 items-center">{value}</div>
    </div>
  );
  return (
    <motion.div {...scrimMotion(1)} className="fixed inset-0 z-40 grid place-items-center bg-w-scrim/40 p-3 sm:p-6" onMouseDown={(e) => {
        if (e.target !== e.currentTarget) return;
        close();
      }}>
      <motion.div
        {...MODAL_MOTION}
        ref={box}
        tabIndex={-1}
        role="dialog"
        aria-label="To-do"
        className={cn(MODAL, "flex max-h-[min(88dvh,46rem)] max-w-3xl flex-col overflow-hidden p-0 outline-hidden @container")}
      >
        <div className="flex h-12 shrink-0 items-center gap-1 border-b border-w-line pl-4 pr-2">
          <nav aria-label="Breadcrumb" className="flex min-w-0 flex-1 items-center gap-2 text-w-sm">
            <span className="flex items-center gap-1.5 text-w-muted">
              <Notepad size={16} weight="duotone" />
              To-dos
            </span>
            <CaretRight size={12} weight="bold" className="shrink-0 text-w-faint" />
            <span className="flex min-w-0 items-center gap-1.5 font-semibold text-w-strong">
              {columnMark(column)}
              <span className="truncate">{columnLabel}</span>
            </span>
          </nav>
          <button
            type="button"
            title="Quote this to-do in a message to your main agent"
            onClick={() => {
              close();
              sendQuote(MAIN_TARGET, { text: (text.trim() || todo.text).slice(0, 2000), label: "To-do", source: `todo:${todo.id}` });
            }}
            className={cn("inline-flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2 text-w-sm font-medium text-w-muted transition-colors duration-150 ease-w-press hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0")}
          >
            <Quotes size={15} weight="bold" />
            <span className="sr-only @md:not-sr-only">Ask about it</span>
          </button>
          <button
            type="button"
            title={copied ? "Copied" : "Copy the text"}
            aria-label={copied ? "Copied" : "Copy the text"}
            onClick={() => {
              void navigator.clipboard.writeText(text).then(() => {
                setCopied(true);
                window.setTimeout(() => setCopied(false), 1500);
              });
            }}
            className={GHOST_ICON_BTN}
          >
            {copied ? <Check size={16} weight="bold" className="text-w-ok" /> : <Copy size={16} weight="bold" />}
          </button>
          {onExpand && (
            <button
              type="button"
              aria-label="Open in Lists"
              title="Open in Lists"
              onClick={() => {
                save();
                onExpand();
              }}
              className={GHOST_ICON_BTN}
            >
              <ArrowsOut size={16} weight="bold" />
            </button>
          )}
          <span aria-hidden className="mx-1 h-5 w-px bg-w-line" />
          <button type="button" onClick={close} aria-label="Close" title="Close (Esc)" className={GHOST_ICON_BTN}>
            <X size={16} weight="bold" />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable]">
          <div className="px-5 pb-6 pt-5 @xl:px-7">
            {todo.source?.suggested && <span className={cn(PILL_INFO, "mb-1")}>Suggested</span>}
            <textarea
              value={text}
              onChange={(e) => setText(e.target.value)}
              onBlur={save}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  save();
                }
              }}
              aria-label="To-do text"
              rows={Math.min(8, Math.max(1, Math.ceil(text.length / 64)))}
              className="-mx-2 w-[calc(100%+1rem)] resize-none rounded-lg bg-transparent px-2 py-1 text-w-xl font-semibold leading-snug text-w-strong outline-hidden transition-colors hover:bg-w-sand/50 focus:bg-w-sand/60"
            />
            <div className="mt-4 grid gap-x-8 gap-y-1 border-t border-w-line pt-4 @lg:grid-cols-2">
              {field(CircleHalf, "Status", (
                <WSelect
                  size="sm"
                  ariaLabel="Status"
                  value={column}
                  onChange={(v) => onMove(v as Column)}
                  className="w-auto min-w-36"
                  options={COLUMNS.map((c) => ({ value: c.id, label: c.label, icon: columnMark(c.id) }))}
                />
              ))}
              {field(UserCircle, "Added by", (
                <span className="flex min-w-0 items-center gap-2 text-w-sm text-w-text">
                  {agent && <AgentFace agent={agent} size={20} />}
                  <span className="truncate">{agent ? agent.name : "You"}</span>
                  <span className="shrink-0 text-w-muted">· {ageLabel(age)} ago</span>
                </span>
              ))}
              {field(Flag, "Priority", (
                <WSelect
                  size="sm"
                  ariaLabel="Priority"
                  value={String(todo.priority)}
                  onChange={(v) => onPatch({ priority: Number(v) }, { priority: Number(v) })}
                  className="w-auto min-w-36"
                  options={PRIORITY.map((p, i) => ({ value: String(i), label: p.label, icon: <PriorityMark level={i} /> }))}
                />
              ))}
              {todo.status === "open" ? field(Alarm, "Timer", (
                <PopoverPrimitive.Root>
                  <PopoverPrimitive.Trigger asChild>
                    <button type="button" className="flex h-8 min-w-0 items-center gap-1.5 rounded-md px-2 text-left text-w-sm text-w-text transition-colors hover:bg-w-sand">
                      {todo.nudge_at ? (
                        <>
                          <span className="truncate text-w-muted">{timer ? "Pings once" : "Reminder"}</span>
                          <TimerChip todo={todo} now={now} />
                        </>
                      ) : (
                        <span className="text-w-faint">Set a timer</span>
                      )}
                    </button>
                  </PopoverPrimitive.Trigger>
                  <PopoverPrimitive.Portal>
                    <PopoverPrimitive.Content side="bottom" align="start" sideOffset={6} collisionPadding={12} className={cn(MENU, "w-80 space-y-2.5 p-3")}>
                      <div className="grid grid-cols-3 gap-1.5">
                        {TIMER_PRESETS.map((m) => (
                          <button key={m} type="button" onClick={() => fromMinutes(m)} className={cn(BTN_SECONDARY_SM, "w-full justify-center")}>
                            {m < 60 ? `${m}m` : `${m / 60}h`}
                          </button>
                        ))}
                        <button type="button" title="Tomorrow at 9am" onClick={() => setTimer(tomorrowMorning())} className={cn(BTN_SECONDARY_SM, "w-full justify-center")}>
                          Tomorrow
                        </button>
                      </div>
                      <form
                        className="flex items-center gap-1.5"
                        onSubmit={(e) => {
                          e.preventDefault();
                          const parsed = parseQuickTimer(`x ${custom.trim()}`);
                          const minutes = parsed.minutes ?? (Number(custom) > 0 ? Math.round(Number(custom)) : null);
                          if (!minutes) {
                            setTimerError("Try 45m, 2h or 1h30m.");
                            return;
                          }
                          setCustom("");
                          fromMinutes(minutes);
                        }}
                      >
                        <input value={custom} onChange={(e) => setCustom(e.target.value)} placeholder="In 45m, 2h, 1h30m" aria-label="Custom timer length" className={cn(INPUT, "h-8 text-w-xs")} />
                        <button type="submit" className={BTN_SECONDARY_SM}>Set</button>
                      </form>
                      <form
                        className="flex items-center gap-1.5"
                        onSubmit={(e) => {
                          e.preventDefault();
                          const when = new Date(at);
                          if (Number.isNaN(when.getTime())) {
                            setTimerError("Pick a date and time.");
                            return;
                          }
                          setTimer(when);
                        }}
                      >
                        <input type="datetime-local" value={at} onChange={(e) => setAt(e.target.value)} aria-label="Timer date and time" className={cn(INPUT, "h-8 text-w-xs")} />
                        <button type="submit" className={BTN_SECONDARY_SM}>Set</button>
                      </form>
                      {timerError && <p className="text-w-xs text-w-danger">{timerError}</p>}
                      {todo.nudge_at && (
                        <button
                          type="button"
                          onClick={() => onPatch({ nudge_at: null, repeat_nudge: true }, { nudge_at: null, repeat_nudge: true })}
                          className={cn(BTN_DANGER_GHOST, "h-8 w-full text-w-xs")}
                        >
                          Clear the timer
                        </button>
                      )}
                    </PopoverPrimitive.Content>
                  </PopoverPrimitive.Portal>
                </PopoverPrimitive.Root>
              )) : null}
              {todo.due_at ? field(CalendarBlank, "Due", <span className="text-w-sm text-w-text">{shortTime(todo.due_at)}</span>) : null}
              {todo.started_at ? field(Clock, "Started", <span className="text-w-sm text-w-text">{shortTime(todo.started_at)}</span>) : null}
              {todo.nudge_count > 0 ? field(BellRinging, "Pinged", <span className="text-w-sm text-w-text">{todo.nudge_count}x</span>) : null}
              {todo.source?.url ? field(LinkSimple, "Source", (
                <a href={todo.source.url} target="_blank" rel="noopener noreferrer" className="truncate text-w-sm text-w-link underline underline-offset-4 transition-[color,text-decoration-color] duration-150 decoration-w-link/30 hover:decoration-w-link">
                  {todo.source.label || "Open the source"}
                </a>
              )) : null}
            </div>
            {RICH.test(text) && <div className="mt-5 border-t border-w-line pt-4">
              <p className="mb-1.5 text-w-xs font-semibold text-w-muted">Preview and links</p>
              <div role="region" aria-label="To-do preview and links">
                <RichText
                  text={text}
                  handles={handles}
                  onOpenAgent={(id) => window.dispatchEvent(new CustomEvent("world:open-agent", { detail: { id } }))}
                  className="select-text text-w-sm leading-relaxed! text-w-text"
                />
              </div>
            </div>}
            {error && <InlineError className="mt-4">{error}</InlineError>}
            <div className="mt-4 empty:hidden">
              <ProposalPanel todo={todo} agents={agents} onDecided={onDecided} />
            </div>
          </div>
        </div>
      </motion.div>
    </motion.div>
  );
}

const RICH = /https?:\/\/|\n|[@#`*\[\]]|\b(quest|report|todo|msg):/;

function sortOpen(list: Todo[]): Todo[] {
  return [...list].sort((a, b) => a.priority - b.priority || (a.position ?? Number.MAX_SAFE_INTEGER) - (b.position ?? Number.MAX_SAFE_INTEGER) || a.added_at.localeCompare(b.added_at));
}

export function TodoPeek({ id, agents, onClose, onExpand }: { id: string; agents: WorldAgent[]; onClose: () => void; onExpand: () => void }) {
  const scopeTag = useWorldScopeTag();
  const queryClient = useQueryClient();
  const todosKey = useMemo(() => qk.scoped(scopeTag).todos(), [scopeTag]);
  const todosQuery = useQuery(todosQueryOptions(scopeTag));
  const todo = useMemo(() => todosQuery.data?.find((t) => t.id === id) ?? null, [todosQuery.data, id]);
  const missing = (todosQuery.isFetched || todosQuery.isError) && !todo;
  const [error, setError] = useState<string | null>(null);
  const now = useNow(30_000);
  const load = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: todosKey });
  }, [queryClient, todosKey]);
  useEffect(() => {
    window.addEventListener("world:todos-stale", load);
    return () => window.removeEventListener("world:todos-stale", load);
  }, [load]);
  useEffect(() => {
    if (missing) onClose();
  }, [missing, onClose]);
  const patch = (
    change: Partial<Todo>,
    send: Parameters<typeof worldApi.updateTodo>[1],
    outcome: TodoPeekOutcome = { kind: "patched" },
    failureMessage = SAVE_FAILED,
  ) => {
    setError(null);
    queryClient.setQueryData<Todo[]>(todosKey, (prev) => (prev ? prev.map((t) => (t.id === id ? { ...t, ...change } : t)) : prev));
    void worldApi
      .updateTodo(id, send)
      .then((saved) => {
        queryClient.setQueryData<Todo[]>(todosKey, (prev) => (prev ? prev.map((t) => (t.id === id ? saved : t)) : [saved]));
        window.dispatchEvent(new Event("world:todos-stale"));
        if (shouldAutoDismissTodoPeek(outcome, true)) onClose();
      })
      .catch(() => {
        setError(failureMessage);
        load();
      });
  };
  if (!todo) return null;
  return (
    <TodoDetail
      key={todo.id}
      active
      peek
      todo={todo}
      agent={todo.added_by_agent ? agents.find((a) => a.id === todo.added_by_agent) : undefined}
      now={now}
      error={error}
      onClose={onClose}
      onExpand={onExpand}
      onMove={(column) =>
        columnOf(todo) !== column &&
        patch(columnChange(column, todo), columnPatch(column), { kind: "moved", column }, MOVE_FAILED)
      }
      onPatch={(change, send) => patch(change, send)}
      agents={agents}
      onDecided={(kind) => {
        setError(null);
        window.dispatchEvent(new Event("world:todos-stale"));
        if (shouldAutoDismissTodoPeek({ kind: kind ?? "dismissed" }, true)) onClose();
        else load();
      }}
    />
  );
}

export function focusTodo(id: string, full = false) {
  window.dispatchEvent(new CustomEvent("world:todo-focus", { detail: { id, full } }));
}

export function TodoBoard({ active = true, agents, filter = "", focus, createSignal = 0, onNavigate, onFailed }: { active?: boolean; agents: WorldAgent[]; filter?: string; focus?: { todo: Todo; nonce: number } | null; createSignal?: number; onNavigate?: (todo: Todo) => void; onFailed?: (failed: boolean) => void }) {
  const scopeTag = useWorldScopeTag();
  const queryClient = useQueryClient();
  const todosKey = useMemo(() => qk.scoped(scopeTag).todos(), [scopeTag]);
  const todosQuery = useQuery(todosQueryOptions(scopeTag));
  const todos = todosQuery.data ?? EMPTY_TODOS;
  const loaded = todosQuery.isFetched || todosQuery.data !== undefined;
  const loadFailed = todosQuery.isError && todosQuery.data === undefined;
  const failedShown = loadFailed && !todos.length;
  useEffect(() => {
    onFailed?.(failedShown);
  }, [failedShown, onFailed]);
  const setTodos = useCallback(
    (update: (prev: Todo[]) => Todo[]) => {
      queryClient.setQueryData<Todo[]>(todosKey, (prev) => update(prev ?? []));
    },
    [queryClient, todosKey],
  );
  const [pending, setPending] = useState<Record<string, number>>({});
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const lastSelected = useRef<string | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const [over, setOver] = useState<{ column: Column; before: string | null } | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const [outsideBoard, setOutsideBoard] = useState<Todo | null>(null);
  const todoSelection = useRef(latestOnly()).current;
  const [failed, setFailed] = useState<string | null>(null);
  const [refocus, setRefocus] = useState<string | null>(null);
  const boardRef = useRef<HTMLElement>(null);
  const [now, setNow] = useState(() => Date.now());
  const pendingRef = useRef(pending);
  pendingRef.current = pending;

  const load = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: todosKey });
  }, [queryClient, todosKey]);

  const focusedNonce = useRef(0);
  useEffect(() => {
    if (!focus || focus.nonce === focusedNonce.current) return;
    focusedNonce.current = focus.nonce;
    todoSelection.begin();
    const local = todos.find((todo) => todo.id === focus.todo.id);
    setOutsideBoard(local ? null : focus.todo);
    setOpened(focus.todo.id);
  }, [focus, todos, todoSelection]);
  const openCard = (id: string | null) => {
    const todo = id ? todos.find((item) => item.id === id) ?? (outsideBoard?.id === id ? outsideBoard : null) : null;
    if (todo && onNavigate) {
      onNavigate(todo);
      return;
    }
    todoSelection.begin();
    setOutsideBoard(null);
    setOpened(id);
  };

  useEffect(() => {
    window.addEventListener("world:todos-stale", load);
    const tick = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => {
      window.removeEventListener("world:todos-stale", load);
      window.clearInterval(tick);
    };
  }, [load]);

  useEffect(() => {
    if (!failed) return;
    const timer = window.setTimeout(() => setFailed(null), FAILED_MS);
    return () => window.clearTimeout(timer);
  }, [failed]);

  const commit = useCallback(
    (id: string) => {
      window.clearTimeout(pendingRef.current[id]);
      setPending(({ [id]: _, ...rest }) => rest);
      void worldApi.updateTodo(id, { status: "done" }).then(load, load);
    },
    [load],
  );

  useEffect(
    () => () => {
      for (const [id, timer] of Object.entries(pendingRef.current)) {
        window.clearTimeout(timer);
        void worldApi.updateTodo(id, { status: "done" }).catch(() => {});
      }
    },
    [],
  );

  const strike = (id: string) => {
    if (pending[id]) {
      window.clearTimeout(pending[id]);
      setPending(({ [id]: _, ...rest }) => rest);
      return;
    }
    const timer = window.setTimeout(() => commit(id), UNDO_MS);
    setPending((p) => ({ ...p, [id]: timer }));
  };

  const settle = (work: Promise<unknown>, message: string) => {
    void work.then(load, () => {
      setFailed(message);
      load();
    });
  };

  const patch = (id: string, change: Partial<Todo>, send: Parameters<typeof worldApi.updateTodo>[1], message = SAVE_FAILED) => {
    setTodos((prev) => prev.map((t) => (t.id === id ? { ...t, ...change } : t)));
    settle(worldApi.updateTodo(id, send).then((saved) => {
      setOutsideBoard((current) => current?.id === saved.id ? saved : current);
    }), message);
  };

  const byColumn = useMemo(() => {
    const groups: Record<Column, Todo[]> = { todo: [], progress: [], done: [], cancelled: [] };
    for (const t of todos) groups[columnOf(t)].push(t);
    groups.todo = sortOpen(groups.todo);
    groups.progress = sortOpen(groups.progress);
    const recent = (a: Todo, b: Todo) => (b.done_at ?? "").localeCompare(a.done_at ?? "");
    groups.done.sort(recent);
    groups.cancelled.sort(recent);
    return groups;
  }, [todos]);
  const by = (id: string | null) => (id ? agents.find((a) => a.id === id) : undefined);

  const move = (id: string, column: Column, before: string | null) => {
    const moved = todos.find((t) => t.id === id);
    if (!moved) {
      if (outsideBoard?.id === id && columnOf(outsideBoard) !== column) patch(id, columnChange(column, outsideBoard), columnPatch(column), MOVE_FAILED);
      return;
    }
    const from = columnOf(moved);
    if (pending[id]) {
      window.clearTimeout(pending[id]);
      setPending(({ [id]: _, ...rest }) => rest);
    }
    if (column === "done" || column === "cancelled") {
      if (from !== column) patch(id, columnChange(column, moved), columnPatch(column), MOVE_FAILED);
      return;
    }
    if (before === id) return;
    const placed = { ...moved, ...columnChange(column, moved) };
    const { priority, order } = placeOpenTodo({ todo: byColumn.todo, progress: byColumn.progress }, moved, column, before);
    const positioned = new Map(order.map((todoId, i) => [todoId, i + 1]));
    setTodos((prev) =>
      prev.map((t) => {
        const next = t.id === id ? { ...placed, priority } : t;
        const position = positioned.get(t.id);
        return position ? { ...next, position } : next;
      }),
    );
    const saved = { column: false, priority: false };
    const label = COLUMNS.find((c) => c.id === column)?.label ?? column;
    const save = async () => {
      if (from !== column) {
        await worldApi.updateTodo(id, columnPatch(column));
        saved.column = true;
      }
      if (priority !== moved.priority) {
        await worldApi.updateTodo(id, { priority });
        saved.priority = true;
      }
      await worldApi.reorderTodos(order);
    };
    void save().then(load, () => {
      setFailed(moveFailureNote(saved, label));
      load();
    });
  };

  const add = async (input: string, column: Column) => {
    const { text, minutes } = parseQuickTimer(input);
    const nowIso = new Date().toISOString();
    const nudgeAt = minutes ? new Date(Date.now() + minutes * 60_000).toISOString() : null;
    const tempId = `pending:${Date.now()}:${Math.random().toString(36).slice(2, 8)}`;
    const base: Todo = {
      id: tempId,
      owner_user_id: "",
      org_id: "",
      text,
      status: "open",
      priority: 2,
      position: 0,
      due_at: null,
      nudge_at: nudgeAt,
      nudge_count: 0,
      repeat_nudge: false,
      last_nudged_at: null,
      source: null,
      added_by_agent: null,
      added_by_user: null,
      added_at: nowIso,
      updated_at: nowIso,
      started_at: null,
      done_at: null,
    };
    const optimistic: Todo = column === "todo" ? base : { ...base, ...columnChange(column, base) };
    setTodos((prev) => [optimistic, ...prev]);
    setFailed(null);
    try {
      const made = await worldApi.addTodo(nudgeAt ? { text, nudge_at: nudgeAt, repeat_nudge: false } : { text });
      const saved = column !== "todo" ? await worldApi.updateTodo(made.id, columnPatch(column)) : made;
      setTodos((prev) => prev.map((t) => (t.id === tempId ? saved : t)));
      load();
    } catch {
      setTodos((prev) => prev.filter((t) => t.id !== tempId));
      setFailed("Could not add that to-do. Try again.");
    }
  };

  const drop = (column: Column, before: string | null) => {
    const id = dragging;
    setDragging(null);
    setOver(null);
    if (id) move(id, column, before);
  };

  const moveByKey = (id: string, column: Column, items: Todo[], step: MoveStep) => {
    const closed = column === "done" || column === "cancelled";
    if (step === "left" || step === "right") {
      const next = COLUMNS[COLUMNS.findIndex((c) => c.id === column) + (step === "left" ? -1 : 1)];
      if (!next) return;
      setRefocus(id);
      move(id, next.id, null);
      return;
    }
    const at = items.findIndex((t) => t.id === id);
    if (closed || at < 0) return;
    const before = step === "up" ? (at > 0 ? items[at - 1].id : undefined) : at < items.length - 1 ? (items[at + 2]?.id ?? null) : undefined;
    if (before === undefined) return;
    setRefocus(id);
    move(id, column, before);
  };

  useEffect(() => {
    if (!refocus) return;
    boardRef.current?.querySelector<HTMLElement>(`[data-todo-id="${refocus}"]`)?.focus();
    setRefocus(null);
  }, [refocus, todos]);

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }));
  const struck = Object.keys(pending).length;
  const detail = opened ? todos.find((t) => t.id === opened) ?? (outsideBoard?.id === opened ? outsideBoard : undefined) : undefined;
  const draggedTodo = dragging ? todos.find((t) => t.id === dragging) : undefined;

  const targetFromOver = (overTarget: DragOverEvent["over"] | DragEndEvent["over"]): { column: Column; before: string | null } | null => {
    const data = overTarget?.data.current as { kind?: string; column?: Column; todoId?: string; closed?: boolean } | undefined;
    if (!data?.column) return null;
    if (data.kind === "card" && data.todoId) return { column: data.column, before: data.closed ? null : data.todoId };
    return { column: data.column, before: null };
  };

  const handleDragStart = (event: DragStartEvent) => {
    setDragging(String(event.active.id));
  };

  const handleDragOver = (event: DragOverEvent) => {
    const next = targetFromOver(event.over);
    if (!next) {
      if (over !== null) setOver(null);
      return;
    }
    if (over?.column !== next.column || over.before !== next.before) setOver(next);
  };

  useEffect(() => {
    if (!selected.size) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setSelected(new Set());
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selected.size]);

  const toggleSelect = useCallback(
    (id: string, range: boolean) => {
      setSelected((prev) => {
        const next = new Set(prev);
        if (range && lastSelected.current) {
          const ordered = COLUMNS.flatMap((c) => byColumn[c.id].map((t) => t.id));
          const a = ordered.indexOf(lastSelected.current);
          const b = ordered.indexOf(id);
          if (a >= 0 && b >= 0) {
            const [lo, hi] = a < b ? [a, b] : [b, a];
            for (let i = lo; i <= hi; i++) next.add(ordered[i]);
            return next;
          }
        }
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      });
      lastSelected.current = id;
    },
    [byColumn],
  );

  const moveSelected = useCallback(
    (column: Column) => {
      const ids = [...selected];
      if (!ids.length) return;
      const send = columnPatch(column);
      setTodos((prev) => prev.map((t) => (selected.has(t.id) ? { ...t, ...columnChange(column, t) } : t)));
      setSelected(new Set());
      void Promise.allSettled(ids.map((id) => worldApi.updateTodo(id, send))).then((res) => {
        if (res.some((r) => r.status === "rejected")) setFailed("Some to-dos could not move. Try again.");
        load();
      });
    },
    [selected, setTodos, load],
  );

  const handleDragEnd = (event: DragEndEvent) => {
    const id = String(event.active.id);
    const target = targetFromOver(event.over) ?? over;
    setDragging(null);
    setOver(null);
    if (!target) return;
    if (selected.has(id) && selected.size > 1) {
      moveSelected(target.column);
      return;
    }
    move(id, target.column, target.before);
  };

  return (
    <StateReveal
      stateKey={loadFailed && !todos.length ? "error" : !loaded ? "loading" : "ready"}
      className="flex min-h-0 flex-1 flex-col"
    >
      {loadFailed && !todos.length ? (
        <section className="grid min-h-0 flex-1 place-items-center">
          <ErrorState size="lg" title="Your to-dos could not load" description="Check your connection and try again." onRetry={load} />
        </section>
      ) : !loaded ? (
        <section className="flex min-h-0 flex-1 flex-col">
          <LoadingState label="Loading to-dos" variant="cards" rows={3} />
        </section>
      ) : (
        <section ref={boardRef} className="@container/board relative flex min-h-0 flex-1 flex-col">
      <DndContext
        sensors={sensors}
        collisionDetection={pointerWithin}
        onDragStart={handleDragStart}
        onDragOver={handleDragOver}
        onDragEnd={handleDragEnd}
        onDragCancel={() => {
          setDragging(null);
          setOver(null);
        }}
      >
      <div className="flex min-h-0 flex-1 snap-x snap-mandatory items-start gap-3 overflow-x-auto pb-1 sm:snap-none">
        {COLUMNS.map((col) => {
          const items = filter ? byColumn[col.id].filter((t) => matchesQuery(filter, t.text, t.source?.label, by(t.added_by_agent)?.name)) : byColumn[col.id];
          const closed = col.id === "done" || col.id === "cancelled";
          return (
            <DroppableTodoColumn
              key={col.id}
              column={col.id}
              label={col.label}
              count={items.length}
              icon={columnMark(col.id)}
              over={over?.column === col.id}
              empty={closed ? (col.id === "done" ? "Tick things off or drop them here" : "Drop things you will not do here") : null}
            >
                {items.map((t) => (
                  <TodoCard
                    key={t.id}
                    todo={t}
                    column={col.id}
                    pending={Boolean(pending[t.id])}
                    selected={selected.has(t.id)}
                    selecting={selected.size > 0}
                    agent={by(t.added_by_agent)}
                    now={now}
                    dragging={dragging === t.id || (Boolean(dragging) && selected.has(dragging!) && selected.has(t.id))}
                    over={over?.before === t.id}
                    onOpen={() => openCard(t.id)}
                    onToggleSelect={(range) => toggleSelect(t.id, range)}
                    onMoveKey={(step) => moveByKey(t.id, col.id, items, step)}
                    onStrike={() => strike(t.id)}
                    agents={agents}
                    onDecided={load}
                    onPriority={() => {
                      const priority = (t.priority + 3) % 4;
                      patch(t.id, { priority }, { priority });
                    }}
                  />
                ))}
                {!closed && (
                  <li>
                    <ColumnAdd column={col.id} onAdd={add} openSignal={col.id === "todo" ? createSignal : 0} />
                  </li>
                )}
            </DroppableTodoColumn>
          );
        })}
      </div>
      <DragOverlay dropAnimation={null}>
        {draggedTodo && (
          <div className="w-[min(17rem,80vw)] rotate-[1.5deg]">
            <TodoCard
              todo={draggedTodo}
              column={columnOf(draggedTodo)}
              pending={Boolean(pending[draggedTodo.id])}
              selected={selected.has(draggedTodo.id)}
              selecting={selected.size > 0}
              agent={by(draggedTodo.added_by_agent)}
              now={now}
              dragging={false}
              over={false}
              overlay
              onOpen={() => {}}
              onToggleSelect={() => {}}
              onMoveKey={() => {}}
              onStrike={() => {}}
              agents={agents}
              onDecided={() => {}}
              onPriority={() => {}}
            />
          </div>
        )}
      </DragOverlay>
      </DndContext>
      {failed && (
        <InlineError className="mt-2">{failed}</InlineError>
      )}
      <AnimatePresence>
        {selected.size > 0 && (
          <motion.div
            key="todo-selection-bar"
            role="toolbar"
            aria-label="Bulk to-do actions"
            {...BOTTOM_TOAST_MOTION}
            className="pointer-events-auto sticky bottom-2 z-20 mx-auto mt-2 flex w-fit max-w-full flex-wrap items-center gap-1.5 rounded-xl border-2 border-w-ink bg-w-paper px-2.5 py-1.5 shadow-[0_3px_0_rgb(var(--w-ink))]"
          >
            <span className="px-1.5 text-w-xs font-semibold tabular-nums text-w-strong">{selected.size} selected</span>
            <span aria-hidden className="h-4 w-px bg-w-line2" />
            {COLUMNS.map((col) => (
              <button key={col.id} type="button" onClick={() => moveSelected(col.id)} className={BTN_SECONDARY_SM}>
                {columnMark(col.id)}
                {col.label}
              </button>
            ))}
            <button type="button" onClick={() => setSelected(new Set())} aria-label="Clear selection" className="grid h-7 w-7 place-items-center rounded-md text-w-muted hover:bg-w-sand hover:text-w-strong">
              <X size={13} weight="bold" />
            </button>
          </motion.div>
        )}
      </AnimatePresence>
      <AnimatePresence>
        {struck > 0 && (
          <motion.div
            key="struck-undo"
            role="status"
            {...BOTTOM_TOAST_MOTION}
            className={cn(TOAST_CARD, "mt-2 w-auto max-w-sm")}
          >
            <div className={cn(TOAST_INNER, "flex items-center justify-between gap-2.5 p-2 text-w-sm font-medium text-w-strong")}>
              <span aria-hidden className={cn(TOAST_TILE, "bg-w-mint text-w-ok")}>
                <Check size={14} weight="bold" />
              </span>
              <span className="min-w-0 flex-1">{struck === 1 ? "Struck off" : `${struck} struck off`}</span>
              <button
                type="button"
                onClick={() => {
                  Object.values(pending).forEach((t) => window.clearTimeout(t));
                  setPending({});
                }}
                className={BTN_SECONDARY_SM}
              >
                Undo
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      <AnimatePresence>
      {detail && (
        <TodoDetail
          key={detail.id}
          active={active}
          todo={detail}
          agent={by(detail.added_by_agent)}
          now={now}
          onClose={() => openCard(null)}
          onMove={(column) => move(detail.id, column, null)}
          onPatch={(change, send) => patch(detail.id, change, send)}
          agents={agents}
          onDecided={load}
        />
      )}
      </AnimatePresence>
        </section>
      )}
    </StateReveal>
  );
}

export function TodoNudgeActions({ todoId, onOpen }: { todoId: string; onOpen: () => void }) {
  const [state, setState] = useState<string | null>(null);
  const act = (label: string, patch: Parameters<typeof worldApi.updateTodo>[1]) => {
    setState(label);
    void worldApi
      .updateTodo(todoId, patch)
      .then(() => window.dispatchEvent(new Event("world:todos-stale")))
      .catch(() => setState("Could not save"));
  };
  if (state) return <span className="shrink-0 text-w-xs text-w-muted">{state}</span>;
  const btn = cn(BTN_SECONDARY_SM, "shrink-0");
  return (
    <span className="flex shrink-0 flex-wrap gap-1.5">
      <button type="button" onClick={() => act("Done", { status: "done" })} className={cn(BTN_PRIMARY_SM, "shrink-0")}>
        Done
      </button>
      <button type="button" onClick={() => act("Snoozed 1h", { nudge_at: inHour() })} className={btn}>
        1h
      </button>
      <button type="button" onClick={() => act("Snoozed to tomorrow", { nudge_at: tomorrowMorning().toISOString() })} className={btn}>
        Tmrw
      </button>
      <button type="button" onClick={onOpen} className={btn}>
        Open
      </button>
    </span>
  );
}
