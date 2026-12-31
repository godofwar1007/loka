"use client";

import { TabUnderline } from "./glide";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { DndContext, DragOverlay, PointerSensor, closestCenter, useDraggable, useDroppable, useSensor, useSensors, type DragEndEvent } from "@dnd-kit/core";
import { AnimatePresence, motion } from "motion/react";
import { Alarm, ArrowLeft, ArrowsOut, ArrowsOutLineHorizontal, CaretDown, CaretRight, Check, CheckSquareOffset, Copy, DotsSixVertical, LinkSimple, Notepad, PaintBucket, Plus, Trash, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { guardedDetailLoader, type NavigationRequest } from "@/lib/exact-world-navigation";
import { navigationDetails } from "@/lib/navigation-details";
import { useNow } from "@/lib/clock";
import { checklistMarkdown, useCopy } from "@/lib/copy";
import { matchesQuery, worldApi, type WorldAgent, type WorldItem } from "@/lib/world";
import { BAR_SEARCH, BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD, FIELD_FOCUS_WITHIN, FOCUS, INPUT, MODAL, TAB, VIEW_TABS, TAB_COUNT, TAB_LABEL, TAB_OFF, TAB_ON, TAG_X, WINDOW, SCRIM_PHONE } from "./styles";
import { MODAL_MOTION, POPOVER_MOTION, SCRIM_MOTION } from "./motion";
import { CollapsibleContent } from "./controls";
import { Keys } from "./keycap";
import { FilterField } from "./filter-field";
import { TodoBoard } from "./todos-ui";
import { ownsItem, ScopeToggle, useEveryone } from "./scope";
import { EmptyStage, EmptyState, GHOST_ICON_BTN, ModalHeader, WindowHeader, ListEmpty } from "./settings-shell";
import { escapeTaken, takeEscape } from "@/lib/escape";
import { LIST_PEEK, openWorldLink, WorldLinkButton, worldUrl } from "./message-links";
import { quoteProps } from "./quote";
import { InlineError } from "./error-ui";
import { ListSkeleton, StateReveal } from "./skeleton";

function left(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}

type Entry = { text: string; done: boolean };

export function isAgentTimer(t: WorldItem): boolean {
  return Boolean(t.created_by_agent && typeof t.data.then === "string" && t.data.then.trim());
}

type TimerGroup = {
  key: string;
  name: string;
  active: boolean;
  ids: string[];
  count: number;
  firesAt: number | null;
  agentId: string | null;
};

function groupTimers(timers: WorldItem[]): TimerGroup[] {
  const groups = new Map<string, TimerGroup>();
  for (const t of timers) {
    const active = t.status === "active" && Boolean(t.fires_at);
    const key = `${active ? "a" : "d"}|${t.created_by_agent ?? ""}|${t.name.trim().toLowerCase()}`;
    const at = active ? new Date(t.fires_at as string).getTime() : null;
    const count = active ? 1 : t.done_count ?? 1;
    const g = groups.get(key);
    if (!g)
      groups.set(key, {
        key,
        name: t.name,
        active,
        ids: [t.id],
        count,
        firesAt: at,
        agentId: t.created_by_agent,
      });
    else {
      g.ids.push(t.id);
      g.count += count;
      if (at !== null && (g.firesAt === null || at < g.firesAt)) g.firesAt = at;
    }
  }
  return [...groups.values()].sort((a, b) => Number(b.active) - Number(a.active) || (a.firesAt ?? 0) - (b.firesAt ?? 0));
}

function ReminderStack({ groups, now, by, canWrite, onArchive }: { groups: TimerGroup[]; now: number; by: (id: string | null) => WorldAgent | undefined; canWrite: boolean; onArchive: (...ids: string[]) => void }) {
  const [open, setOpen] = useState(false);
  const [showDone, setShowDone] = useState(false);
  const active = groups.filter((g) => g.active);
  const finished = groups.filter((g) => !g.active);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!(e.target as HTMLElement).closest("[data-reminder-stack]")) setOpen(false);
    };
    window.addEventListener("mousedown", away);
    return () => window.removeEventListener("mousedown", away);
  }, [open]);
  if (!groups.length) return null;
  const shown = showDone ? [...active, ...finished] : active;
  return (
    <div data-reminder-stack className="relative">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        title="Agent reminders"
        className={cn("relative flex h-8 shrink-0 items-center gap-1 rounded-lg px-2 text-w-sm font-medium text-w-text2 transition-colors duration-150 hover:bg-w-sand hover:text-w-strong aria-expanded:bg-w-sand aria-expanded:text-w-strong touch:h-10", FOCUS)}
      >
        <Alarm size={15} weight="bold" />
        <span className="tabular-nums">{active.length}</span>
        <span className="sr-only">agent {active.length === 1 ? "reminder" : "reminders"}</span>
      </button>
      <AnimatePresence>
        {open && (
          <motion.div {...POPOVER_MOTION} className="absolute right-0 top-full z-30 mt-2 max-h-[60vh] w-[min(20rem,calc(100vw-1.5rem))] overflow-y-auto rounded-lg border border-w-line2 bg-w-paper p-1.5 shadow-[0_1px_2px_rgb(var(--w-ink)/0.1),0_12px_32px_-10px_rgb(var(--w-ink)/0.4)] motion-reduce:transition-none">
            <p className="px-1.5 pb-1.5 pt-0.5 text-w-xs text-w-muted">Agents check back on these themselves. They never ping you.</p>
            {shown.length === 0 && <EmptyState icon={Alarm} title="Nothing ticking right now" description="When an agent sets a reminder to check back, it waits here." className="border-0 px-1" />}
            <ul className="space-y-0.5">
              {shown.map((g, i) => (
                <li
                  key={g.key}
                  style={{ zIndex: shown.length - i }}
                  className={cn("relative flex items-center gap-2 rounded-md px-2 py-1.5 text-w-sm hover:bg-w-sand/60", !g.active && "opacity-60")}
                >
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">{g.name}</span>
                    {by(g.agentId) && (
                      <span className="block truncate text-w-2xs text-w-muted">
                        {by(g.agentId)?.name}
                      </span>
                    )}
                  </span>
                  {g.count > 1 && <span className={TAG_X}>x{g.count}</span>}
                  <span className="text-w-sm font-semibold tabular-nums text-w-strong">{g.active && g.firesAt !== null ? left(g.firesAt - now) : "done"}</span>
                  {canWrite && (
                    <button type="button" onClick={() => onArchive(...g.ids)} aria-label={`Remove ${g.name}`} className="rounded-md p-1 text-w-muted hover:bg-w-sand hover:text-w-danger">
                      <Trash size={12} weight="bold" />
                    </button>
                  )}
                </li>
              ))}
            </ul>
            {finished.length > 0 && (
              <button type="button" onClick={() => setShowDone((v) => !v)} className="mt-2 px-1 text-w-xs text-w-muted hover:text-w-text">
                {showDone ? "Hide finished" : `Show ${finished.length} finished`}
              </button>
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

function Fold({ title, count, open, onToggle, children }: { title: string; count: number; open: boolean; onToggle: () => void; children: React.ReactNode }) {
  return (
    <section className="rounded-xl border-2 border-w-line bg-w-field/50 p-2.5">
      <button type="button" onClick={onToggle} aria-expanded={open} className="flex w-full items-center gap-1.5 text-left text-w-sm font-semibold text-w-strong">
        <CaretDown size={12} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", !open && "-rotate-90")} />
        {title}
        <span className="text-w-muted">{count}</span>
      </button>
      <CollapsibleContent open={open}>
        <div className="mt-2">{children}</div>
      </CollapsibleContent>
    </section>
  );
}

const NOTE_COLORS: Record<string, string> = {
  lemon: "bg-w-lemon",
  mint: "bg-w-mint",
  rose: "bg-w-rose",
  aqua: "bg-w-aqua",
  honey: "bg-w-honey/60",
  seafoam: "bg-w-seafoam/50",
  coral: "bg-w-coral/40",
  sand: "bg-w-sand",
};
const NOTE_COLOR_NAMES = Object.keys(NOTE_COLORS);
const NOTE_SIZES = ["small", "medium", "large"] as const;

interface NoteStyle {
  color?: string;
  size?: (typeof NOTE_SIZES)[number];
  order?: number;
}

function noteOf(list: WorldItem): NoteStyle {
  const note = list.data.note;
  return note && typeof note === "object" ? (note as NoteStyle) : {};
}

function tiltOf(id: string) {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) % 1009;
  return ((h % 9) - 4) * 0.45;
}

function ListCheck({ done }: { done: boolean }) {
  return (
    <span
      aria-hidden
      className={cn(
        "mt-[0.09375rem] grid size-4.25 shrink-0 place-items-center rounded-[0.3125rem] border-2 transition-[background-color,border-color] duration-200 ease-w-out motion-reduce:transition-none",
        done ? "border-w-teal bg-w-teal text-w-paper" : "border-w-ink/30 bg-w-field/70",
      )}
    >
      <Check size={10} weight="bold" className={cn("transition-[opacity,transform,translate,scale,rotate] duration-200 ease-w-out motion-reduce:transition-none", done ? "scale-100 opacity-100" : "scale-50 opacity-0")} />
    </span>
  );
}

const PIN_COLORS = ["bg-w-alert", "bg-w-teal", "bg-w-gold", "bg-w-chart-2"];

function StickyNote({
  list,
  index,
  board = false,
  maker,
  meId,
  canWrite,
  dragging,
  overlay = false,
  onToggle,
  onRestyle,
  onArchive,
}: {
  list: WorldItem;
  index: number;
  board?: boolean;
  maker?: string;
  meId: string | null;
  canWrite: boolean;
  dragging: string | null;
  overlay?: boolean;
  onToggle: (i: number) => void;
  onRestyle: (change: Partial<NoteStyle>) => void;
  onArchive: () => void;
}) {
  const [copied, copy] = useCopy();
  const canReference = meId !== null && list.owner_user_id === meId;
  const note = noteOf(list);
  const color = note.color && NOTE_COLORS[note.color] ? note.color : NOTE_COLOR_NAMES[index % 4];
  const size = note.size && NOTE_SIZES.includes(note.size) ? note.size : "medium";
  const entries = (list.data.items as Entry[] | undefined) ?? [];
  const done = entries.filter((e) => e.done).length;
  const next = <T,>(all: readonly T[], current: T) => all[(all.indexOf(current) + 1) % all.length];
  const { attributes, listeners, setNodeRef: setDragRef, setActivatorNodeRef } = useDraggable({ id: list.id, disabled: !board || !canWrite || overlay });
  const { setNodeRef: setDropRef, isOver } = useDroppable({ id: list.id, disabled: !board || overlay });
  const setRefs = useCallback(
    (node: HTMLDivElement | null) => {
      setDragRef(node);
      setDropRef(node);
    },
    [setDragRef, setDropRef],
  );
  const over = isOver && dragging !== null && dragging !== list.id;
  return (
    <div
      ref={overlay ? undefined : setRefs}
      {...(canReference && !overlay ? quoteProps(`list:${list.id}`, `List "${list.name}"`) : {})}
      style={board && !overlay ? ({ "--tilt": `${tiltOf(list.id)}deg`, animationDelay: `${Math.min(index, 10) * 45}ms` } as React.CSSProperties) : undefined}
      className={cn(
        "group relative flex select-text flex-col rounded-md border-2 border-w-ink px-4 pb-4 pt-5 shadow-[0_3px_0_rgb(var(--w-ink))]",
        NOTE_COLORS[color],
        size === "large" && "sm:col-span-2",
        board && !overlay && "origin-top rotate-(--tilt) transition-[rotate,transform,translate,scale,box-shadow,opacity] duration-300 ease-w-out motion-safe:animate-w-pin hover:rotate-0 hover:-translate-y-1 hover:shadow-[0_8px_0_-2px_rgb(var(--w-ink)),0_14px_24px_-12px_rgb(var(--w-ink)/0.5)] focus-within:rotate-0 motion-reduce:transition-none",
        overlay && "shadow-[0_12px_24px_-8px_rgb(var(--w-ink)/0.5)] ring-2 ring-w-teal",
        dragging === list.id && !overlay && "scale-[0.98] opacity-50",
        over && "ring-4 ring-w-teal ring-offset-2 ring-offset-w-sand",
      )}
    >
      {board && <span aria-hidden className={cn("absolute -top-2 left-1/2 h-4 w-4 -translate-x-1/2 rounded-full border-2 border-w-ink shadow-[0_2px_0_rgb(var(--w-ink)/0.6)]", PIN_COLORS[index % PIN_COLORS.length])} />}
      <div className="mb-2.5 flex items-start gap-1.5 pl-1.5">
        {canWrite && board && (
          <span
            ref={overlay ? undefined : setActivatorNodeRef}
            {...(overlay ? {} : { ...attributes, ...listeners })}
            className="absolute left-0.5 top-5.5 cursor-grab touch-none text-w-muted opacity-0 transition-opacity duration-150 group-hover:opacity-100 active:cursor-grabbing [@media(hover:none)]:opacity-100"
            aria-label={`Reorder ${list.name}`}
          >
            <DotsSixVertical size={16} weight="bold" />
          </span>
        )}
        <div className="min-w-0 flex-1">
          <p className="text-w-md font-semibold leading-snug tracking-[-0.01em] text-w-strong wrap-anywhere">{list.name}</p>
          <p className="mt-0.5 text-w-xs text-w-muted">
            {done}/{entries.length} done
            {maker ? ` · made by ${maker}` : ""}
          </p>
        </div>
        <div className="flex shrink-0 items-center opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100 [@media(hover:none)]:opacity-100">
          {canReference && <WorldLinkButton kind="list" id={list.id} label={list.name} className="p-1" />}
          {canWrite && (
            <>
              <button type="button" onClick={() => onRestyle({ color: next(NOTE_COLOR_NAMES, color) })} aria-label={`Change colour of ${list.name}`} title="Change colour" className="rounded-md p-1 text-w-muted hover:bg-w-field/60 hover:text-w-text">
                <PaintBucket size={14} weight="bold" />
              </button>
              <button type="button" onClick={() => onRestyle({ size: next(NOTE_SIZES, size) })} aria-label={`Change size of ${list.name}, now ${size}`} title={`Size: ${size}`} className="rounded-md p-1 text-w-muted hover:bg-w-field/60 hover:text-w-text">
                <ArrowsOutLineHorizontal size={14} weight="bold" />
              </button>
            </>
          )}
          <button
            type="button"
            onClick={() => void copy(checklistMarkdown(list.name, entries))}
            aria-label={copied ? "Copied" : `Copy ${list.name} as a Markdown checklist`}
            title={copied ? "Copied" : "Copy as a checklist"}
            className={cn("rounded-md p-1 hover:bg-w-field/60", copied ? "text-w-ok" : "text-w-muted hover:text-w-text")}
          >
            {copied ? <Check size={14} weight="bold" /> : <Copy size={14} weight="bold" />}
          </button>
          {canWrite && (
            <button type="button" onClick={onArchive} aria-label={`Remove ${list.name}`} className="rounded-md p-1 text-w-muted hover:bg-w-field/60 hover:text-w-danger">
              <Trash size={14} weight="bold" />
            </button>
          )}
        </div>
      </div>
      {entries.length > 0 && (
        <span aria-hidden className="-mt-0.5 mb-2.5 ml-1.5 block h-1 overflow-hidden rounded-xs bg-w-ink/10">
          <span className="block h-full rounded-xs bg-w-ok transition-[width] duration-500 ease-w-out motion-reduce:transition-none" style={{ width: `${(done / entries.length) * 100}%` }} />
        </span>
      )}
      <ul className={cn("space-y-1", size === "small" && "max-h-56 overflow-y-auto pr-1", size === "large" && "sm:columns-2 sm:gap-4")}>
        {entries.map((e, i) => (
          <li key={i} className="break-inside-avoid">
            {canWrite ? (
              <button type="button" onClick={() => onToggle(i)} className="group/entry flex w-full items-start gap-2.5 rounded-md px-1.5 py-1 text-left text-w-sm leading-5 transition-colors duration-150 hover:bg-w-field/50 active:bg-w-field/70">
                <span className="shrink-0 transition-transform duration-150 ease-w-press group-active/entry:scale-90 motion-reduce:transform-none">
                  <ListCheck done={!!e.done} />
                </span>
                <span className={cn("min-w-0 transition-colors duration-200 wrap-anywhere", e.done ? "text-w-muted line-through decoration-w-muted/60" : "text-w-text")}>{e.text}</span>
              </button>
            ) : (
              <div className="flex w-full items-start gap-2.5 px-1.5 py-1 text-w-sm leading-5">
                <ListCheck done={!!e.done} />
                <span className={cn("min-w-0 wrap-anywhere", e.done ? "text-w-muted line-through decoration-w-muted/60" : "text-w-text")}>{e.text}</span>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function ItemRows({ rows, onChange, disabled }: { rows: string[]; onChange: (rows: string[]) => void; disabled?: boolean }) {
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  const pending = useRef<{ row: number; caret: number } | null>(null);
  const list = rows.length && rows[rows.length - 1] === "" ? rows : [...rows, ""];
  useLayoutEffect(() => {
    const next = pending.current;
    if (!next) return;
    pending.current = null;
    const el = inputs.current[next.row];
    if (!el) return;
    el.focus();
    el.setSelectionRange(next.caret, next.caret);
  });
  const commit = (next: string[], focus?: { row: number; caret: number }) => {
    const trimmed = [...next];
    while (trimmed.length > 1 && trimmed[trimmed.length - 1] === "" && trimmed[trimmed.length - 2] === "") trimmed.pop();
    if (focus) pending.current = { row: Math.min(focus.row, trimmed.length - 1), caret: focus.caret };
    onChange(trimmed);
  };
  const remove = (i: number) => commit(list.filter((_, j) => j !== i), { row: Math.max(0, i - 1), caret: list[Math.max(0, i - 1)]?.length ?? 0 });
  return (
    <div className={cn(FIELD, FIELD_FOCUS_WITHIN, "max-h-72 overflow-y-auto overscroll-contain py-1 [scrollbar-gutter:stable]")}>
      {list.map((line, i) => {
        const last = i === list.length - 1;
        return (
          <div key={i} className="group/row flex h-8 items-center gap-2.5 pl-2.5 pr-1">
            <span className={cn("transition-opacity duration-150", last && !line && "opacity-45")}>
              <ListCheck done={false} />
            </span>
            <input
              ref={(el) => {
                inputs.current[i] = el;
              }}
              value={line}
              disabled={disabled}
              aria-label={last && !line ? "Add an item" : `Item ${i + 1}`}
              placeholder={last ? (list.length === 1 ? "First item, press Enter for the next" : "Add an item") : undefined}
              onChange={(e) => commit(list.map((x, j) => (j === i ? e.target.value : x)))}
              onKeyDown={(e) => {
                const el = e.currentTarget;
                const start = el.selectionStart ?? 0;
                const end = el.selectionEnd ?? 0;
                if (e.key === "Enter" && !e.metaKey && !e.ctrlKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  if (!line.trim() && last) return;
                  commit([...list.slice(0, i), line.slice(0, start), line.slice(end), ...list.slice(i + 1)], { row: i + 1, caret: 0 });
                } else if (e.key === "Backspace" && start === 0 && end === 0 && i > 0) {
                  e.preventDefault();
                  const prev = list[i - 1];
                  commit([...list.slice(0, i - 1), prev + line, ...list.slice(i + 1)], { row: i - 1, caret: prev.length });
                } else if (e.key === "ArrowUp" && i > 0) {
                  e.preventDefault();
                  pending.current = { row: i - 1, caret: Math.min(start, list[i - 1].length) };
                  onChange([...list]);
                } else if (e.key === "ArrowDown" && i < list.length - 1) {
                  e.preventDefault();
                  pending.current = { row: i + 1, caret: Math.min(start, list[i + 1].length) };
                  onChange([...list]);
                }
              }}
              onPaste={(e) => {
                const text = e.clipboardData.getData("text");
                if (!text.includes("\n")) return;
                e.preventDefault();
                const el = e.currentTarget;
                const start = el.selectionStart ?? line.length;
                const end = el.selectionEnd ?? line.length;
                const parts = text.replace(/\r/g, "").split("\n").map((part) => part.replace(/^\s*(?:[-*+]\s+(?:\[[ xX]\]\s+)?|\d+[.)]\s+)/, ""));
                const head = line.slice(0, start) + parts[0];
                const tail = parts[parts.length - 1] + line.slice(end);
                const middle = parts.slice(1, -1);
                const added = parts.length === 1 ? [head + line.slice(end)] : [head, ...middle, tail];
                commit([...list.slice(0, i), ...added, ...list.slice(i + 1)], { row: i + added.length - 1, caret: added[added.length - 1].length - line.slice(end).length });
              }}
              className="h-full min-w-0 flex-1 bg-transparent text-w-sm text-w-text outline-hidden placeholder:text-w-faint disabled:opacity-60"
            />
            {!last && (
              <button
                type="button"
                tabIndex={-1}
                aria-label={`Remove ${line || "item"}`}
                onClick={() => remove(i)}
                disabled={disabled}
                className="grid size-6 shrink-0 place-items-center rounded-md text-w-faint opacity-0 transition-[opacity,background-color,color] duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong group-focus-within/row:opacity-100 group-hover/row:opacity-100 pointer-coarse:opacity-100 motion-reduce:transition-none"
              >
                <X size={12} weight="bold" />
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

function NewListForm({ onCancel, onCreated, onBeginNavigation, onChanged }: { onCancel: () => void; onCreated: (item: WorldItem, request?: NavigationRequest) => void; onBeginNavigation?: () => NavigationRequest; onChanged: () => void }) {
  const [title, setTitle] = useState("");
  const [rows, setRows] = useState<string[]>([""]);
  const [color, setColor] = useState("lemon");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const live = useRef(true);
  const cancel = useRef(onCancel);
  cancel.current = onCancel;
  const busyRef = useRef(busy);
  busyRef.current = busy;
  useEffect(() => {
    live.current = true;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e)) return;
      takeEscape(e);
      if (!busyRef.current) cancel.current();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      live.current = false;
      window.removeEventListener("keydown", onKey, true);
    };
  }, []);
  const entries = rows.map((line) => line.trim()).filter(Boolean);
  const submit = async (event: FormEvent | React.KeyboardEvent) => {
    event.preventDefault();
    if (!title.trim() || busy) return;
    const request = onBeginNavigation?.();
    setBusy(true);
    setError(null);
    try {
      const made = await worldApi.createList(title, entries);
      const item = color === "lemon" ? made : await worldApi.updateItem(made.id, { data: { ...made.data, note: { ...noteOf(made), color } } }).catch(() => made);
      onChanged();
      if (!live.current) return;
      if (request && !request.current()) {
        setBusy(false);
        return;
      }
      onCreated(item, request);
    } catch {
      if (!live.current) return;
      setBusy(false);
      if (request && !request.current()) return;
      setError("Could not make the list.");
    }
  };
  return (
    <motion.div
      {...SCRIM_MOTION}
      className={cn("absolute inset-0 z-40 flex items-center justify-center bg-w-scrim/55 p-3 sm:p-6", SCRIM_PHONE)}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onCancel();
      }}
    >
      <motion.form
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label="New list"
        onSubmit={submit}
        onKeyDown={(event) => {
          if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) void submit(event);
        }}
        className={cn(MODAL, "flex max-h-[min(88dvh,46rem)] max-w-3xl flex-col overflow-hidden p-0 outline-hidden @container")}
      >
        <ModalHeader section="Lists" icon={Notepad} title="New list" onClose={busy ? undefined : onCancel} />
        <div className="grid min-h-0 flex-1 gap-6 overflow-y-auto [scrollbar-gutter:stable] px-5 py-5 @2xl:grid-cols-[minmax(0,1fr)_15rem]">
          <div className="space-y-4">
            <label className="block">
              <span className="mb-1.5 block text-w-xs font-semibold text-w-muted">Name</span>
              <input autoFocus className={cn(INPUT, "w-full")} value={title} onChange={(event) => setTitle(event.target.value)} placeholder="Groceries, launch checklist, reading list" aria-label="List name" />
            </label>
            <div role="group" aria-label="Items">
              <span className="mb-1.5 flex items-baseline justify-between gap-2 text-w-xs font-semibold text-w-muted">
                Items
                <span className="font-normal tabular-nums text-w-faint">{entries.length === 1 ? "1 item" : `${entries.length} items`}</span>
              </span>
              <ItemRows rows={rows} onChange={setRows} disabled={busy} />
            </div>
            <div>
              <span className="mb-1.5 block text-w-xs font-semibold text-w-muted">Colour</span>
              <div role="radiogroup" aria-label="Note colour" className="flex flex-wrap gap-2">
                {NOTE_COLOR_NAMES.map((name) => (
                  <button
                    key={name}
                    type="button"
                    role="radio"
                    aria-checked={color === name}
                    aria-label={name}
                    title={name}
                    onClick={() => setColor(name)}
                    className={cn(
                      "grid h-8 w-8 place-items-center rounded-md border-2 transition-[transform,translate,scale,rotate,box-shadow,border-color] duration-150 ease-w-press active:scale-90 motion-reduce:transform-none",
                      NOTE_COLORS[name],
                      color === name ? "border-w-teal shadow-[0_2px_0_rgb(var(--w-teal))]" : "border-w-ink shadow-none",
                    )}
                  >
                    <Check size={12} weight="bold" className={cn("text-w-strong transition-opacity duration-150", color === name ? "opacity-100" : "opacity-0")} />
                  </button>
                ))}
              </div>
            </div>
            {error && <p role="alert" className="text-w-sm text-w-danger">{error}</p>}
          </div>
          <div className="hidden @2xl:block">
            <span className="mb-1.5 block text-w-xs font-semibold text-w-muted">Preview</span>
            <div className="rounded-xl border-2 border-w-line bg-w-sand/60 bg-[radial-gradient(rgb(var(--w-line2))_1px,transparent_1.2px)] p-5 pt-6 bg-size-[1.25rem_1.25rem]">
              <div className={cn("relative -rotate-1 rounded-md border-2 border-w-ink px-4 pb-4 pt-5 shadow-[0_3px_0_rgb(var(--w-ink))] transition-colors duration-200", NOTE_COLORS[color])}>
                <span aria-hidden className="absolute -top-2 left-1/2 h-4 w-4 -translate-x-1/2 rounded-full border-2 border-w-ink bg-w-alert shadow-[0_2px_0_rgb(var(--w-ink)/0.6)]" />
                <p className={cn("text-w-md font-semibold leading-snug tracking-[-0.01em] wrap-anywhere", title.trim() ? "text-w-strong" : "text-w-faint")}>{title.trim() || "Your list"}</p>
                <p className="mt-0.5 text-w-xs text-w-muted">0/{entries.length} done</p>
                <ul className="mt-2.5 space-y-1">
                  {(entries.length ? entries.slice(0, 6) : ["First item"]).map((line, i) => (
                    <li key={`${i}-${line}`} className={cn("flex items-start gap-2.5 text-w-sm leading-5 motion-safe:animate-w-fade", entries.length ? "text-w-text" : "text-w-faint")}>
                      <ListCheck done={false} />
                      <span className="min-w-0 wrap-anywhere">{line}</span>
                    </li>
                  ))}
                  {entries.length > 6 && <li className="pl-7 text-w-xs text-w-muted">and {entries.length - 6} more</li>}
                </ul>
              </div>
            </div>
          </div>
        </div>
        <div className="flex items-center justify-between gap-3 border-t border-w-line px-5 py-3">
          <span className="hidden items-center gap-1.5 text-w-xs text-w-muted sm:flex">
            <Keys keys={["⌘", "↵"]} size="sm" /> to make it
          </span>
          <div className="ml-auto flex gap-2">
            <button type="button" onClick={onCancel} disabled={busy} className={BTN_SECONDARY}>Cancel</button>
            <button type="submit" disabled={busy || !title.trim()} className={BTN_PRIMARY}>{busy ? "Making" : "Make list"}</button>
          </div>
        </div>
      </motion.form>
    </motion.div>
  );
}

export function ListsPanel({
  active = true,
  items: allItems,
  agents,
  meId,
  canWrite,
  sideToggle,
  focusId,
  initialFocus,
  onFocusChange,
  todoFocus,
  onNavigateList,
  onNavigateTodo,
  onBeginNavigation,
  onClose,
  onChanged,
}: {
  active?: boolean;
  items: WorldItem[];
  agents: WorldAgent[];
  meId: string | null;
  canWrite: boolean;
  sideToggle?: ReactNode;
  focusId?: string | null;
  initialFocus?: WorldItem;
  onFocusChange?: (id: string | null) => void;
  todoFocus?: { todo: import("@/lib/world").Todo; nonce: number } | null;
  onNavigateList?: (item: WorldItem | null, request?: NavigationRequest) => void;
  onNavigateTodo?: (todo: import("@/lib/world").Todo) => void;
  onBeginNavigation?: () => NavigationRequest;
  onClose: () => void;
  onChanged: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => active && e.key === "Escape" && !escapeTaken(e) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, onClose]);
  const [filter, setFilter] = useState("");
  const [todosFailed, setTodosFailed] = useState(false);
  const [creating, setCreating] = useState(false);
  const [focused, setFocused] = useState<WorldItem | null | undefined>(initialFocus);
  const focusIdRef = useRef(focusId);
  focusIdRef.current = focusId;
  const detailLoader = useRef(guardedDetailLoader()).current;
  const [linkCopied, copyLink] = useCopy();
  const appliedFocus = useRef<{ item: WorldItem; items: WorldItem[] } | undefined>(undefined);
  useEffect(() => {
    if (!focusId) {
      detailLoader.invalidate();
      setFocused(undefined);
      return;
    }
    const local = allItems.find((item) => item.id === focusId);
    if (initialFocus?.id === focusId) {
      const applied = appliedFocus.current;
      if (applied?.item !== initialFocus || applied.items === allItems) {
        appliedFocus.current = { item: initialFocus, items: allItems };
        setFocused(local && ownsItem(local, meId) ? local : initialFocus);
        return;
      }
      if (local && ownsItem(local, meId)) {
        setFocused(local);
        return;
      }
    }
    setFocused(local && ownsItem(local, meId) ? local : undefined);
    const intent = detailLoader.begin(() => focusIdRef.current === focusId);
    void navigationDetails.item(intent, focusId).then((item) => {
      if (item && intent.current()) setFocused(item);
    }).catch(() => {
      if (intent.current()) setFocused(null);
    });
    return () => {
      if (intent.current()) detailLoader.invalidate();
    };
  }, [focusId, allItems, initialFocus, meId, detailLoader]);
  const [patches, setPatches] = useState<Record<string, WorldItem | null>>({});
  const [itemError, setItemError] = useState<string | null>(null);
  const inFlight = useRef(new Map<string, number>());
  useEffect(() => {
    setPatches((prev) => {
      const keys = Object.keys(prev);
      if (!keys.length) return prev;
      let changed = false;
      const next: Record<string, WorldItem | null> = {};
      for (const k of keys) {
        if ((inFlight.current.get(k) ?? 0) > 0) next[k] = prev[k];
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [allItems]);
  const beginPatch = (entries: Array<[string, WorldItem | null]>) => {
    setItemError(null);
    for (const [id] of entries) inFlight.current.set(id, (inFlight.current.get(id) ?? 0) + 1);
    setPatches((prev) => {
      const next = { ...prev };
      for (const [id, value] of entries) next[id] = value;
      return next;
    });
  };
  const finishPatch = (ids: string[], failed: boolean, message?: string) => {
    for (const id of ids) {
      const leftCount = (inFlight.current.get(id) ?? 1) - 1;
      if (leftCount <= 0) inFlight.current.delete(id);
      else inFlight.current.set(id, leftCount);
    }
    if (failed) {
      setPatches((prev) => {
        const next = { ...prev };
        for (const id of ids) if (!inFlight.current.has(id)) delete next[id];
        return next;
      });
      setItemError(message ?? "Could not save that change. Try again.");
    }
  };
  const mergedItems = allItems.flatMap((i) => {
    if (!(i.id in patches)) return [i];
    const patched = patches[i.id];
    return patched ? [patched] : [];
  });
  const everyone = useEveryone("lists");
  const mineOnly = mergedItems.filter((i) => ownsItem(i, meId));
  const items = everyone ? mergedItems : mineOnly;
  const othersCount = mergedItems.filter((i) => (i.kind === "list" || i.kind === "timer") && !ownsItem(i, meId)).reduce((n, i) => n + (i.done_count ?? 1), 0);
  const [dragging, setDragging] = useState<string | null>(null);
  const lists = items
    .filter((i) => i.kind === "list" && i.status !== "archived")
    .filter((l) => matchesQuery(filter, l.name, ...((l.data.items as Entry[] | undefined) ?? []).map((e) => e.text)))
    .sort((a, b) => (noteOf(a).order ?? 1000) - (noteOf(b).order ?? 1000) || a.created_at.localeCompare(b.created_at));
  const timers = items.filter((i) => i.kind === "timer" && i.status !== "archived" && matchesQuery(filter, i.name));
  const focusedTimerActive = focused?.kind === "timer" && focused.id === focusId && focused.status === "active";
  const now = useNow(1000, focusedTimerActive || timers.some((t) => t.status === "active"));
  const by = (id: string | null) => agents.find((a) => a.id === id);
  const yours = groupTimers(timers.filter((t) => !isAgentTimer(t)));
  const reminders = groupTimers(timers.filter(isAgentTimer));
  const [timersOpen, setTimersOpen] = useState(true);
  const [view, setView] = useState<"todos" | "lists">("todos");
  const todoNonce = useRef(0);
  useEffect(() => {
    if (!todoFocus || todoFocus.nonce === todoNonce.current) return;
    todoNonce.current = todoFocus.nonce;
    setView("todos");
    setCreating(false);
  }, [todoFocus]);
  const shown = creating || focusId ? "lists" : view;
  const noteSensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }));
  const draggedList = dragging ? lists.find((l) => l.id === dragging) : undefined;
  const draggedListIndex = draggedList ? lists.indexOf(draggedList) : 0;

  const toggle = async (list: WorldItem, index: number) => {
    const entries = ((list.data.items as Entry[] | undefined) ?? []).map((e, i) => (i === index ? { ...e, done: !e.done } : e));
    const optimistic: WorldItem = { ...list, data: { ...list.data, items: entries } };
    beginPatch([[list.id, optimistic]]);
    setFocused((current) => (current?.id === list.id ? optimistic : current));
    const updated = await worldApi.updateItem(list.id, { data: optimistic.data }).catch(() => null);
    if (updated) {
      setPatches((prev) => ({ ...prev, [updated.id]: updated }));
      setFocused((current) => (current?.id === updated.id ? updated : current));
      finishPatch([list.id], false);
    } else {
      setFocused((current) => (current?.id === list.id ? list : current));
      finishPatch([list.id], true, "Could not update that item. Try again.");
    }
    onChanged();
  };
  const restyle = async (list: WorldItem, change: Partial<NoteStyle>) => {
    const optimistic: WorldItem = { ...list, data: { ...list.data, note: { ...noteOf(list), ...change } } };
    beginPatch([[list.id, optimistic]]);
    setFocused((current) => (current?.id === list.id ? optimistic : current));
    const updated = await worldApi.updateItem(list.id, { data: optimistic.data }).catch(() => null);
    if (updated) {
      setPatches((prev) => ({ ...prev, [updated.id]: updated }));
      setFocused((current) => (current?.id === updated.id ? updated : current));
      finishPatch([list.id], false);
    } else {
      setFocused((current) => (current?.id === list.id ? list : current));
      finishPatch([list.id], true, "Could not save that style. Try again.");
    }
    onChanged();
  };
  const moveBefore = async (id: string, target: string) => {
    if (id === target) return;
    const ids = lists.map((l) => l.id).filter((x) => x !== id);
    ids.splice(ids.indexOf(target), 0, id);
    const updates = ids.flatMap((x, i) => {
      const list = lists.find((l) => l.id === x);
      if (!list || noteOf(list).order === i + 1) return [];
      const optimistic: WorldItem = { ...list, data: { ...list.data, note: { ...noteOf(list), order: i + 1 } } };
      return [{ id: x, optimistic }];
    });
    if (!updates.length) return;
    beginPatch(updates.map((u) => [u.id, u.optimistic]));
    const results = await Promise.allSettled(updates.map((u) => worldApi.updateItem(u.id, { data: u.optimistic.data })));
    const failed = results.some((r) => r.status === "rejected");
    finishPatch(updates.map((u) => u.id), failed, "Could not reorder lists. Try again.");
    onChanged();
  };
  const archive = async (...ids: string[]) => {
    if (!ids.length) return;
    beginPatch(ids.map((id) => [id, null]));
    const results = await Promise.allSettled(ids.map((id) => worldApi.updateItem(id, { status: "archived", group: true })));
    const failed = results.some((r) => r.status === "rejected");
    finishPatch(ids, failed, "Could not remove that item. Try again.");
    if (!failed && focusIdRef.current && ids.includes(focusIdRef.current)) onFocusChange?.(null);
    onChanged();
  };
  const timerList = (groups: TimerGroup[], empty: string, showAgent: boolean) => (
    <ul className="space-y-2">
      {groups.length === 0 && <ListEmpty as="li">{empty}</ListEmpty>}
      {groups.map((g) => (
        <li key={g.key} className="flex items-center gap-2 rounded-lg border-2 border-w-line bg-w-field/60 px-3 py-2 text-w-base">
          <Alarm size={16} weight="bold" className={g.active ? "text-w-alert" : "text-w-muted"} />
          <span className="min-w-0 flex-1">
            <span className="block truncate">{g.name}</span>
            {showAgent && by(g.agentId) && (
              <span className="block truncate text-w-xs text-w-muted">
                {by(g.agentId)?.name}
              </span>
            )}
          </span>
          {g.count > 1 && <span className={TAG_X}>x{g.count}</span>}
          <span className="text-w-base font-semibold tabular-nums text-w-strong">{g.active && g.firesAt !== null ? left(g.firesAt - now) : "done"}</span>
          {canWrite && (
            <button type="button" onClick={() => void archive(...g.ids)} aria-label={`Remove ${g.name}`} className="rounded-md p-1 text-w-muted hover:bg-w-sand hover:text-w-danger">
              <Trash size={14} weight="bold" />
            </button>
          )}
        </li>
      ))}
    </ul>
  );

  const listsEmptyHasCreate = shown === "lists" && !focusId && !creating && !filter.trim() && lists.length === 0 && yours.length === 0 && canWrite;

  return (
    <div role="dialog" aria-modal="true" aria-label="Your lists" className={cn(WINDOW, "pointer-events-auto relative flex h-full w-full flex-col overflow-hidden @container")}>
      <WindowHeader
        title={focused?.name ?? "Lists"}
        className={cn(!focusId && "group-data-tabs/app:hidden")}
        subtitle={focusId ? "A checklist from your Lists board." : 'To-dos and timers. Type "stretch 20m" to add one with a timer.'}
        onClose={onClose}
        actions={
          <>
            {focusId && (
              <button type="button" onClick={() => { setView("lists"); (onNavigateList ?? onFocusChange)?.(null); }} aria-label="All lists" title="All lists" className={cn(BTN_SECONDARY, "w-8 px-0! touch:w-10 @md:w-auto @md:px-3!")}>
                <ArrowLeft size={14} weight="bold" />
                <span className="sr-only @md:not-sr-only">All lists</span>
              </button>
            )}
            {focusId && focused?.kind === "timer" && (
              <button type="button" onClick={() => void copyLink(worldUrl("list", focused.id))} title={linkCopied ? "Link copied" : "Copy link"} className={cn(BTN_SECONDARY, "w-8 px-0! touch:w-10 @md:w-auto @md:px-3!")} aria-label={linkCopied ? "Link copied" : `Copy link to ${focused.name}`}>
                {linkCopied ? <Check size={14} weight="bold" /> : <LinkSimple size={14} weight="bold" />}
                <span className="sr-only @md:not-sr-only">{linkCopied ? "Copied" : "Copy link"}</span>
              </button>
            )}
            {!focusId && canWrite && !listsEmptyHasCreate && (
              <button
                type="button"
                aria-label="New list"
                title="New list"
                onClick={() => {
                  onBeginNavigation?.();
                  setCreating(true);
                  setView("lists");
                }}
                className={cn(BTN_PRIMARY, "w-8 px-0! touch:w-10 @lg:w-auto @lg:px-3!")}
              >
                <Plus size={14} weight="bold" />
                <span className="sr-only @lg:not-sr-only">New list</span>
              </button>
            )}
            <ReminderStack groups={reminders} now={now} by={by} canWrite={canWrite} onArchive={(...ids) => void archive(...ids)} />
            {sideToggle}
          </>
        }
      />
      {!focusId && (
        <div className={VIEW_TABS} role="tablist">
          <TabUnderline />
          {(
            [
              ["todos", "To-dos", CheckSquareOffset, 0],
              ["lists", "Lists", Notepad, lists.length + (yours.length > 0 ? 1 : 0)],
            ] as const
          ).map(([id, label, TabIcon, count]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={shown === id}
              onClick={() => {
                setCreating(false);
                setView(id);
                onNavigateList?.(null);
              }}
              title={label}
              className={cn(
                TAB,
                shown === id ? TAB_ON : TAB_OFF,
              )}
            >
              <TabIcon size={15} weight={shown === id ? "fill" : "regular"} />
              <span className={TAB_LABEL}>{label}</span>
              {count > 0 && <span className={cn(TAB_COUNT, "@max-xl:hidden!")}>{count}</span>}
            </button>
          ))}
          <div className="ml-auto flex min-w-0 flex-1 items-center justify-end gap-2 self-center pl-2">
            <ScopeToggle view="lists" others={othersCount} labelClassName="sr-only @4xl:not-sr-only" className="group-data-tabs/app:hidden" />
            <div className="hidden shrink-0 items-center gap-2 group-data-tabs/app:flex">
              <ScopeToggle view="lists" others={othersCount} labelClassName="sr-only @4xl:not-sr-only" />
              <ReminderStack groups={reminders} now={now} by={by} canWrite={canWrite} onArchive={(...ids) => void archive(...ids)} />
            </div>
            {!creating && !(shown === "todos" && todosFailed) && (
              <FilterField value={filter} onChange={setFilter} placeholder={shown === "todos" ? "Filter to-dos" : "Filter lists"} className={BAR_SEARCH} />
            )}
            <div className="hidden shrink-0 items-center gap-2 group-data-tabs/app:flex">
              {canWrite && !listsEmptyHasCreate && (
                <button
                  type="button"
                  aria-label="New list"
                  title="New list"
                  onClick={() => {
                    onBeginNavigation?.();
                    setCreating(true);
                    setView("lists");
                  }}
                  className={cn(BTN_PRIMARY, "w-8 shrink-0 px-0! touch:w-10 @lg:w-auto @lg:px-3!")}
                >
                  <Plus size={14} weight="bold" />
                  <span className="sr-only @lg:not-sr-only">New list</span>
                </button>
              )}
              {sideToggle}
            </div>
          </div>
        </div>
      )}
      <div key={focusId ? `item:${focusId}` : shown} className="flex min-h-0 flex-1 flex-col overflow-y-auto p-4 motion-safe:animate-w-view-in @xl:p-5 @4xl:overflow-hidden">
        {itemError && (
          <InlineError className="mb-3 shrink-0" onDismiss={() => setItemError(null)}>
            {itemError}
          </InlineError>
        )}
        {focusId ? (
          <StateReveal stateKey={focused === undefined ? "loading" : focused === null ? "missing" : `focused:${focused.id}`}>
          {focused === undefined ? (
            <div className="mx-auto w-full max-w-2xl">
              <ListSkeleton rows={4} label="Opening list" />
            </div>
          ) : focused === null || (focused.kind !== "list" && focused.kind !== "timer") ? (
            <EmptyStage className="min-h-72">
              <EmptyState size="lg" icon={Notepad} title="List unavailable" description="It may have been removed or shared with someone else." />
            </EmptyStage>
          ) : focused.kind === "list" ? (
            <div className="mx-auto w-full max-w-2xl">
              <StickyNote
                list={focused}
                index={0}
                maker={by(focused.created_by_agent)?.name}
                meId={meId}
                canWrite={canWrite}
                dragging={dragging}
                onToggle={(index) => void toggle(focused, index)}
                onRestyle={(change) => void restyle(focused, change)}
                onArchive={() => void archive(focused.id)}
              />
            </div>
          ) : (
            <div {...quoteProps(`list:${focused.id}`, `Timer "${focused.name}"`)} className="mx-auto flex w-full max-w-xl items-center gap-3 rounded-xl border-2 border-w-line bg-w-card p-4 select-text">
              <Alarm size={20} weight="bold" className={focused.status === "active" ? "text-w-alert" : "text-w-muted"} />
              <div className="min-w-0 flex-1">
                <p className="font-semibold text-w-strong">{focused.name}</p>
                <p className="text-w-sm text-w-muted">{focused.status === "active" && focused.fires_at ? left(new Date(focused.fires_at).getTime() - now) : "Finished"}</p>
              </div>
              {canWrite && (
                <button type="button" onClick={() => void archive(focused.id)} aria-label={`Remove ${focused.name}`} className="rounded-md p-1 text-w-muted hover:bg-w-sand hover:text-w-danger">
                  <Trash size={16} weight="bold" />
                </button>
              )}
            </div>
          )}
          </StateReveal>
        ) : shown === "todos" ? (
          <div className="flex min-h-96 min-w-0 flex-1 flex-col @4xl:min-h-0">
            <TodoBoard active={active} agents={agents} filter={filter} focus={todoFocus} onNavigate={onNavigateTodo} onFailed={setTodosFailed} />
          </div>
        ) : (
          <div className="min-h-0 flex-1 @4xl:overflow-y-auto [scrollbar-gutter:stable]">
            <div className="min-h-full rounded-xl border-2 border-w-line bg-w-sand/60 bg-[radial-gradient(rgb(var(--w-line2))_1px,transparent_1.2px)] p-5 shadow-[inset_0_2px_10px_-4px_rgb(var(--w-ink)/0.25)] bg-size-[1.25rem_1.25rem] @xl:p-7">
            <DndContext
              sensors={noteSensors}
              collisionDetection={closestCenter}
              onDragStart={(e) => setDragging(String(e.active.id))}
              onDragEnd={(e: DragEndEvent) => {
                const draggedId = String(e.active.id);
                const targetId = e.over ? String(e.over.id) : null;
                setDragging(null);
                if (targetId && targetId !== draggedId) void moveBefore(draggedId, targetId);
              }}
              onDragCancel={() => setDragging(null)}
            >
            <div className="grid grid-flow-row-dense grid-cols-[repeat(auto-fill,minmax(min(18rem,100%),18rem))] items-start justify-center gap-x-6 gap-y-8 @3xl:justify-start">
              {lists.map((l, n) => (
                <StickyNote
                  key={l.id}
                  list={l}
                  index={n}
                  board
                  maker={by(l.created_by_agent)?.name}
                  meId={meId}
                  canWrite={canWrite}
                  dragging={dragging}
                  onToggle={(i) => void toggle(l, i)}
                  onRestyle={(change) => void restyle(l, change)}
                  onArchive={() => void archive(l.id)}
                />
              ))}
              {yours.length > 0 && (
                <div>
                  <Fold title="Older timers" count={yours.length} open={timersOpen} onToggle={() => setTimersOpen((v) => !v)}>
                    {timerList(yours, "Finished timers you set land here.", false)}
                  </Fold>
                </div>
              )}
              {lists.length === 0 && yours.length === 0 && (
                <div className="col-span-full grid min-h-72 w-full place-items-center">
                  {filter.trim() ? (
                    <EmptyState
                      size="lg"
                      icon={Notepad}
                      title="No lists match your search"
                      description={`Nothing matched "${filter.trim()}". Try another keyword or clear the filter.`}
                      action={
                        <button type="button" onClick={() => setFilter("")} className={BTN_SECONDARY_SM}>
                          Clear filter
                        </button>
                      }
                    />
                  ) : (
                    <EmptyState
                      size="lg"
                      icon={Notepad}
                      title="Your checklists will live here"
                      description="Ask any agent to keep a list, or create your own sticky checklist here."
                      action={
                        canWrite ? (
                          <button type="button" onClick={() => setCreating(true)} className={BTN_PRIMARY_SM}>
                            <Plus size={13} weight="bold" />
                            New list
                          </button>
                        ) : undefined
                      }
                    />
                  )}
                </div>
              )}
            </div>
            <DragOverlay dropAnimation={null}>
              {draggedList && (
                <div className="w-[min(18rem,90vw)] rotate-[1.5deg]">
                  <StickyNote
                    list={draggedList}
                    index={draggedListIndex}
                    board
                    maker={by(draggedList.created_by_agent)?.name}
                    meId={meId}
                    canWrite={false}
                    dragging={null}
                    overlay
                    onToggle={() => {}}
                    onRestyle={() => {}}
                    onArchive={() => {}}
                  />
                </div>
              )}
            </DragOverlay>
            </DndContext>
            </div>
          </div>
        )}
      </div>
      <AnimatePresence>
        {creating && !focusId && (
          <NewListForm
            key="new-list"
            onCancel={() => { onBeginNavigation?.(); setCreating(false); }}
            onBeginNavigation={onBeginNavigation}
            onChanged={onChanged}
            onCreated={(item, request) => {
              if (request && !request.current()) return;
              setCreating(false);
              setFocused(item);
              if (onNavigateList) onNavigateList(item, request);
              else onFocusChange?.(item.id);
            }}
          />
        )}
      </AnimatePresence>
    </div>
  );
}

function ListPeek({ id, meId, canWrite, onClose }: { id: string; meId: string | null; canWrite: boolean; onClose: () => void }) {
  const [list, setList] = useState<WorldItem | null | undefined>(undefined);
  const [failed, setFailed] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const detailLoader = useRef(guardedDetailLoader()).current;
  useEffect(() => {
    const intent = detailLoader.begin();
    void navigationDetails
      .item(intent, id)
      .then((found) => {
        if (intent.current()) setList(found && found.kind === "list" ? found : null);
      })
      .catch(() => {
        if (intent.current()) setList(null);
      });
    return () => detailLoader.invalidate();
  }, [id, detailLoader]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e)) return;
      takeEscape(e);
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  useEffect(() => box.current?.focus(), []);
  const save = async (next: WorldItem, previous: WorldItem) => {
    setList(next);
    setFailed(false);
    const updated = await worldApi.updateItem(next.id, { data: next.data }).catch(() => null);
    if (updated) {
      setList(updated);
      window.dispatchEvent(new Event("world:items-stale"));
    } else {
      setList(previous);
      setFailed(true);
    }
  };
  const toggle = (index: number) => {
    if (!list) return;
    const entries = ((list.data.items as Entry[] | undefined) ?? []).map((e, i) => (i === index ? { ...e, done: !e.done } : e));
    void save({ ...list, data: { ...list.data, items: entries } }, list);
  };
  const restyle = (change: Partial<NoteStyle>) => {
    if (!list) return;
    void save({ ...list, data: { ...list.data, note: { ...noteOf(list), ...change } } }, list);
  };
  const expand = () => {
    onClose();
    openWorldLink("list", id);
  };
  return (
    <motion.div
      {...SCRIM_MOTION}
      className="fixed inset-0 z-40 grid place-items-center bg-w-scrim/40 p-3 sm:p-6"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <motion.div
        {...MODAL_MOTION}
        ref={box}
        tabIndex={-1}
        role="dialog"
        aria-label={list?.name ?? "List"}
        className={cn(MODAL, "flex max-h-[min(88dvh,46rem)] max-w-2xl flex-col overflow-hidden p-0 outline-hidden @container")}
      >
        <div className="flex h-12 shrink-0 items-center gap-1 border-b border-w-line pl-4 pr-2">
          <nav aria-label="Breadcrumb" className="flex min-w-0 flex-1 items-center gap-2 text-w-sm">
            <span className="flex shrink-0 items-center gap-1.5 text-w-muted">
              <Notepad size={16} weight="duotone" />
              Lists
            </span>
            <CaretRight size={12} weight="bold" className="shrink-0 text-w-faint" />
            <span className="truncate font-semibold text-w-strong">{list?.name ?? "List"}</span>
          </nav>
          <button type="button" aria-label="Open in Lists" title="Open in Lists" onClick={expand} className={GHOST_ICON_BTN}>
            <ArrowsOut size={16} weight="bold" />
          </button>
          <span aria-hidden className="mx-1 h-5 w-px bg-w-line" />
          <button type="button" onClick={onClose} aria-label="Close" title="Close (Esc)" className={GHOST_ICON_BTN}>
            <X size={16} weight="bold" />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable] p-5 @xl:p-6">
          {failed && (
            <InlineError className="mb-3" onDismiss={() => setFailed(false)}>
              Could not update that list. Try again.
            </InlineError>
          )}
          <StateReveal stateKey={list === undefined ? "loading" : list === null ? "missing" : `list:${list.id}`}>
          {list === undefined ? (
            <ListSkeleton rows={4} label="Opening list" />
          ) : list === null ? (
            <EmptyState icon={Notepad} title="List unavailable" description="It may have been removed or shared with someone else." />
          ) : (
            <StickyNote
              list={list}
              index={0}
              meId={meId}
              canWrite={canWrite && ownsItem(list, meId)}
              dragging={null}
              onToggle={toggle}
              onRestyle={restyle}
              onArchive={() => {
                void worldApi
                  .updateItem(list.id, { status: "archived", group: true })
                  .then(() => {
                    window.dispatchEvent(new Event("world:items-stale"));
                    onClose();
                  })
                  .catch(() => setFailed(true));
              }}
            />
          )}
          </StateReveal>
        </div>
      </motion.div>
    </motion.div>
  );
}

export function ListPeekHost({ meId, canWrite }: { meId: string | null; canWrite: boolean }) {
  const [id, setId] = useState<string | null>(null);
  useEffect(() => {
    const open = (e: Event) => {
      const wanted = (e as CustomEvent<{ id?: string }>).detail?.id;
      if (wanted) setId(wanted);
    };
    window.addEventListener(LIST_PEEK, open);
    return () => window.removeEventListener(LIST_PEEK, open);
  }, []);
  const close = useCallback(() => setId(null), []);
  return <AnimatePresence>{id && <ListPeek key={id} id={id} meId={meId} canWrite={canWrite} onClose={close} />}</AnimatePresence>;
}
