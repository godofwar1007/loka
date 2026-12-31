"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Command } from "cmdk";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { CaretDown, CaretRight, MagnifyingGlass, Robot, Scroll, User, UserCircleDashed, WarningCircle, X } from "@phosphor-icons/react";
import { formatDuration } from "@/lib/duration";
import { cn } from "@/lib/utils";
import { worldApi, WorldApiError, type Person, type QuestPatch, type QuestTiming, type TaskBrief, type WorldAgent } from "@/lib/world";
import { usePeopleQuery } from "@/lib/world-queries";
import { SOLO } from "@/lib/edition";
import type { Role } from "./hud";
import { BOTTOM_TOAST_MOTION, MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { BTN, BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, FOCUS, INPUT, MODAL, PILL_DANGER, PILL_INFO, PILL_NEUTRAL, PILL_OK, PILL_WARN, SCRIM, SEGMENT, SEGMENT_ITEM, SEGMENT_OFF, SEGMENT_ON } from "./styles";
import { Keycap } from "./keycap";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { TOAST_CARD, TOAST_INNER, TOAST_TILE } from "./toast-kit";
import { CloseButton, Switch } from "./settings-shell";
import { WSelect, TextArea } from "./controls";

export interface QuestViewer {
  id: string | null;
  role: Role;
}

export const QUEST_STATUSES: { id: string; label: string; match: string[] }[] = [
  { id: "todo", label: "To do", match: ["todo", "planning", "plan_review"] },
  { id: "in_progress", label: "In progress", match: ["in_progress"] },
  { id: "review", label: "Needs you", match: ["review"] },
  { id: "done", label: "Done", match: ["done"] },
  { id: "failed", label: "Stuck", match: ["failed"] },
  { id: "cancelled", label: "Cancelled", match: ["cancelled"] },
];

export function statusGroup(status: string): string {
  return QUEST_STATUSES.find((s) => s.match.includes(status))?.id ?? "todo";
}

export function statusLabel(status: string): string {
  return QUEST_STATUSES.find((s) => s.id === statusGroup(status))?.label ?? status;
}

export function paceLabel(pace: string | null | undefined): string {
  return pace === "quick" ? "Quick" : pace === "urgent" ? "Urgent" : "Normal";
}

function secs(value: unknown): string {
  return formatDuration(typeof value === "number" ? Math.round(value) : 0);
}

export function formatTiming(timing: QuestTiming | null | undefined): string {
  if (!timing || typeof timing !== "object") return "";
  const parts = [
    ["waited", timing.queued_secs],
    ["worked", timing.work_secs],
    ["review", timing.review_secs],
    ["publish", timing.publish_secs],
  ]
    .filter(([, v]) => typeof v === "number" && v > 0)
    .map(([label, v]) => `${label} ${secs(v)}`);
  if (typeof timing.total_secs !== "number" || timing.total_secs <= 0) return parts.join(", ");
  return `${secs(timing.total_secs)} in all${parts.length ? ` (${parts.join(", ")})` : ""}`;
}

export function StatusIcon({ status, size = 14 }: { status: string; size?: number }) {
  const group = statusGroup(status);
  const ring =
    {
      todo: "rgb(var(--w-muted))",
      in_progress: "rgb(var(--w-link))",
      review: "rgb(var(--w-warn))",
      done: "rgb(var(--w-ok))",
      failed: "rgb(var(--w-danger))",
      cancelled: "rgb(var(--w-faint))",
    }[group] ?? "rgb(var(--w-muted))";
  return (
    <svg viewBox="0 0 14 14" width={size} height={size} aria-hidden className="shrink-0">
      {group === "todo" && <circle cx="7" cy="7" r="5.5" style={{ fill: "rgb(var(--w-card))" }} stroke={ring} strokeWidth="1.8" strokeDasharray={status === "todo" ? undefined : "2 1.6"} />}
      {(group === "in_progress" || group === "review") && (
        <>
          <circle cx="7" cy="7" r="5.5" style={{ fill: "rgb(var(--w-card))" }} stroke={ring} strokeWidth="1.8" />
          <path d={group === "in_progress" ? "M7 3.2 A3.8 3.8 0 0 1 7 10.8 Z" : "M7 3.2 A3.8 3.8 0 1 1 3.2 7 L7 7 Z"} fill={ring} />
        </>
      )}
      {(group === "done" || group === "failed" || group === "cancelled") && <circle cx="7" cy="7" r="6.2" fill={ring} />}
      {group === "done" && <path d="M4.2 7.2 L6.2 9.1 L9.9 5.1" fill="none" style={{ stroke: "rgb(var(--w-card))" }} strokeWidth="1.8" strokeLinecap="square" />}
      {group === "failed" && <path d="M7 3.6 V7.8 M7 9.4 V10.4" style={{ stroke: "rgb(var(--w-card))" }} strokeWidth="1.8" />}
      {group === "cancelled" && <path d="M4.8 4.8 L9.2 9.2 M9.2 4.8 L4.8 9.2" style={{ stroke: "rgb(var(--w-card))" }} strokeWidth="1.7" />}
    </svg>
  );
}

export function statusTone(status: string): string {
  const group = statusGroup(status);
  return {
    todo: PILL_NEUTRAL,
    in_progress: PILL_INFO,
    review: PILL_WARN,
    done: PILL_OK,
    failed: PILL_DANGER,
    cancelled: PILL_NEUTRAL,
  }[group] ?? PILL_NEUTRAL;
}

export function StatusBadge({ status, label, size = 11, className, title }: { status: string; label?: string; size?: number; className?: string; title?: string }) {
  return (
    <span className={cn(statusTone(status), "shrink-0", className)} title={title}>
      <StatusIcon status={status} size={size} />
      {label ?? statusLabel(status)}
    </span>
  );
}

function usable(viewer: QuestViewer | null, agent: WorldAgent): boolean {
  if (!viewer) return false;
  if (viewer.role === "admin") return true;
  return viewer.role === "write" && agent.owner_user_id === viewer.id;
}

export function canEditQuest(viewer: QuestViewer | null, task: TaskBrief, byId: Map<string, WorldAgent>): boolean {
  if (!viewer) return false;
  if (viewer.role === "admin") return true;
  if (viewer.role !== "write") return false;
  if (!task.assigned_agent_id) return true;
  const agent = byId.get(task.assigned_agent_id);
  return agent ? usable(viewer, agent) : false;
}

export function personName(p: Person): string {
  return p.name || p.email?.split("@")[0] || "Someone";
}
export function personHandle(p: Person): string {
  const raw = p.name?.trim() || p.email?.split("@")[0] || "someone";
  const words = raw
    .split(/\s+/)
    .map((w) => w.replace(/[^a-zA-Z0-9]/g, "").toLowerCase())
    .filter(Boolean);
  return words.join("-") || "someone";
}

export function AssigneeBadge({ task, byId, people }: { task: TaskBrief; byId: Map<string, WorldAgent>; people: Person[] }) {
  const agent = task.assigned_agent_id ? byId.get(task.assigned_agent_id) : undefined;
  if (agent) return <AgentFace agent={agent} size={20} />;
  const person = task.assignee_user_id ? people.find((p) => p.id === task.assignee_user_id) : undefined;
  if (person) return <PersonAvatar id={person.id} name={personName(person)} size={20} soft />;
  return <UserCircleDashed size={18} weight="bold" className="text-w-faint" aria-hidden />;
}

export function assigneeName(task: TaskBrief, byId: Map<string, WorldAgent>, people: Person[]): string {
  const agent = task.assigned_agent_id ? byId.get(task.assigned_agent_id) : undefined;
  if (agent) return agent.name;
  const person = task.assignee_user_id ? people.find((p) => p.id === task.assignee_user_id) : undefined;
  return person ? personName(person) : "Unassigned";
}

interface Option {
  id: string;
  label: string;
  icon: ReactNode;
  keywords: string;
  patch: QuestPatch;
  hint?: string;
  group?: string;
}

function Popover({ anchor, onClose, children }: { anchor: DOMRect; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  useEffect(() => {
    const el = ref.current;
    const h = el?.offsetHeight ?? 300;
    const w = el?.offsetWidth ?? 260;
    const below = anchor.bottom + 6;
    const top = below + h > window.innerHeight - 8 ? Math.max(8, anchor.top - h - 6) : below;
    const left = Math.min(Math.max(8, anchor.left), window.innerWidth - w - 8);
    setPos({ top, left });
  }, [anchor]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      onClose();
    };
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
    };
  }, [onClose]);
  return createPortal(
    <div
      ref={ref}
      style={{ top: pos?.top ?? anchor.bottom + 6, left: pos?.left ?? anchor.left, opacity: pos ? undefined : 0 }}
      className="pointer-events-auto fixed z-95 w-64 overflow-hidden rounded-xl border-[3px] border-w-ink bg-w-paper text-w-text shadow-[0_5px_0_rgb(var(--w-ink))] animate-[pop-in_120ms_ease-out_both] motion-reduce:animate-none"
    >
      {children}
    </div>,
    document.body,
  );
}

function Picker({ title, options, current, anchor, onPick, onClose }: { title: string; options: Option[]; current: string | null; anchor: DOMRect; onPick: (o: Option) => void; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const id = window.requestAnimationFrame(() => input.current?.focus());
    return () => window.cancelAnimationFrame(id);
  }, []);
  const groups = useMemo(() => {
    const out: { name: string; items: Option[] }[] = [];
    for (const o of options) {
      const name = o.group ?? "";
      const last = out[out.length - 1];
      if (last && last.name === name) last.items.push(o);
      else out.push({ name, items: [o] });
    }
    return out;
  }, [options]);
  return (
    <Popover anchor={anchor} onClose={onClose}>
      <Command label={title} loop>
        <div className="flex items-center gap-2 border-b border-w-line px-2.5">
          <MagnifyingGlass size={14} weight="bold" className="text-w-muted" />
          <Command.Input
            ref={input}
            autoFocus
            value={query}
            onValueChange={setQuery}
            placeholder={title}
            onKeyDown={(e) => {
              if (query || e.metaKey || e.ctrlKey || e.altKey || !/^[0-9]$/.test(e.key)) return;
              const hit = options.find((o) => o.hint === e.key);
              if (!hit) return;
              e.preventDefault();
              onPick(hit);
            }}
            className="h-9 min-w-0 flex-1 bg-transparent text-w-sm outline-hidden placeholder:text-w-faint"
          />
        </div>
        <Command.List className="max-h-72 overflow-y-auto p-1.5">
          <Command.Empty className="px-2 py-4 text-center text-w-sm text-w-muted">Nothing matches.</Command.Empty>
          {groups.map((g) => (
            <Command.Group
              key={g.name || "main"}
              heading={g.name || undefined}
              className="**:[[cmdk-group-heading]]:px-2 **:[[cmdk-group-heading]]:pb-0.5 **:[[cmdk-group-heading]]:pt-1.5 **:[[cmdk-group-heading]]:text-w-xs **:[[cmdk-group-heading]]:font-medium **:[[cmdk-group-heading]]:text-w-muted"
            >
              {g.items.map((o) => (
                <Command.Item
                  key={o.id}
                  value={`${o.id} ${o.label} ${o.keywords}`}
                  onSelect={() => onPick(o)}
                  className="flex cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-w-sm outline-hidden data-[selected=true]:bg-w-sand"
                >
                  <span className="flex w-5 justify-center">{o.icon}</span>
                  <span className="min-w-0 flex-1 truncate">{o.label}</span>
                  {current === o.id && <span className="text-w-2xs text-w-link">current</span>}
                  {o.hint && <kbd className="rounded-md border border-w-line2 bg-w-field px-1 font-mono text-w-3xs text-w-muted">{o.hint}</kbd>}
                </Command.Item>
              ))}
            </Command.Group>
          ))}
        </Command.List>
      </Command>
    </Popover>
  );
}

function optimistic(task: TaskBrief, patch: QuestPatch): TaskBrief {
  const next = { ...task };
  if (patch.status) next.status = patch.status;
  if ("assigned_agent_id" in patch || "assignee_user_id" in patch) {
    next.assigned_agent_id = patch.assigned_agent_id ?? null;
    next.assignee_user_id = patch.assigned_agent_id ? null : patch.assignee_user_id ?? null;
    if (!patch.status && next.assigned_agent_id && next.assigned_agent_id !== task.assigned_agent_id && ["done", "cancelled", "failed"].includes(task.status)) {
      next.status = "todo";
    }
  }
  if ("handoff_note" in patch) {
    next.handoff_note = patch.handoff_note ?? null;
  }
  return next;
}

function isTyping(el: EventTarget | null): boolean {
  const t = el as HTMLElement | null;
  return Boolean(t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable));
}

type PickerState = { kind: "status" | "assignee"; ids: string[]; anchor: DOMRect } | null;

export function useQuestControls({
  active = true,
  tasks,
  setTasks,
  agents,
  viewer,
  order,
}: {
  active?: boolean;
  tasks: TaskBrief[];
  setTasks: (update: (prev: TaskBrief[]) => TaskBrief[]) => void;
  agents: WorldAgent[];
  viewer: QuestViewer | null;
  order: string[];
}) {
  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const people = usePeopleQuery(Boolean(viewer && (viewer.role === "write" || viewer.role === "admin")));
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [picker, setPicker] = useState<PickerState>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const hovered = useRef<string | null>(null);
  const lastHovered = useRef<string | null>(null);
  const anchorId = useRef<string | null>(null);
  const tasksRef = useRef(tasks);
  tasksRef.current = tasks;
  useEffect(() => {
    if (!notice) return;
    const id = window.setTimeout(() => setNotice(null), 5000);
    return () => window.clearTimeout(id);
  }, [notice]);

  useEffect(() => {
    const live = new Set(tasks.map((t) => t.id));
    setSelected((prev) => {
      const next = new Set([...prev].filter((id) => live.has(id)));
      return next.size === prev.size ? prev : next;
    });
  }, [tasks]);

  const editable = useCallback((t: TaskBrief) => canEditQuest(viewer, t, byId), [viewer, byId]);

  const apply = useCallback(
    async (ids: string[], patch: QuestPatch) => {
      const targets = tasksRef.current.filter((t) => ids.includes(t.id) && editable(t));
      if (!targets.length) return;
      const before = new Map(targets.map((t) => [t.id, t]));
      setTasks((prev) => prev.map((t) => (before.has(t.id) ? optimistic(t, patch) : t)));
      const results = await Promise.allSettled(targets.map((t) => worldApi.updateQuest(t.id, patch)));
      const failed = targets.filter((_, i) => results[i].status === "rejected");
      if (!failed.length) return;
      setTasks((prev) => prev.map((t) => before.get(t.id) && failed.some((f) => f.id === t.id) ? (before.get(t.id) as TaskBrief) : t));
      setNotice(failed.length === 1 ? `Could not update "${failed[0].title}".` : `Could not update ${failed.length} tasks.`);
    },
    [editable, setTasks],
  );

  const targetsFor = useCallback(
    (id: string | null): string[] => {
      if (selected.size && (!id || selected.has(id))) return [...selected];
      return id ? [id] : [];
    },
    [selected],
  );

  const open = useCallback(
    (kind: "status" | "assignee", id: string | null, el?: Element | null) => {
      if (!active) return;
      const ids = targetsFor(id).filter((x) => {
        const t = tasksRef.current.find((q) => q.id === x);
        return t && editable(t);
      });
      if (!ids.length) return;
      const lead = id && ids.includes(id) ? id : ids[0];
      const node = el ?? document.querySelector(`[data-quest-${kind}="${lead}"]`) ?? document.querySelector(`[data-quest="${lead}"]`);
      const anchor = node?.getBoundingClientRect() ?? new DOMRect(window.innerWidth / 2 - 128, window.innerHeight / 3, 0, 0);
      setPicker({ kind, ids, anchor });
    },
    [active, targetsFor, editable],
  );

  const toggle = useCallback(
    (id: string, range = false) => {
      setSelected((prev) => {
        const next = new Set(prev);
        if (range && anchorId.current && order.includes(anchorId.current)) {
          const a = order.indexOf(anchorId.current);
          const b = order.indexOf(id);
          for (const x of order.slice(Math.min(a, b), Math.max(a, b) + 1)) next.add(x);
        } else if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      });
      anchorId.current = id;
    },
    [order],
  );

  const clear = useCallback(() => setSelected(new Set()), []);

  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (picker || isTyping(e.target) || e.metaKey || e.ctrlKey || e.altKey) return;
      const k = e.key.toLowerCase();
      const id = hovered.current;
      if (k === "s" || k === "a") {
        if (!id && !selected.size) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        open(k === "s" ? "status" : "assignee", id);
      } else if (k === "x" && id) {
        e.preventDefault();
        e.stopImmediatePropagation();
        toggle(id, e.shiftKey);
      } else if (k === "escape" && selected.size) {
        e.preventDefault();
        e.stopImmediatePropagation();
        clear();
      }
    };
    const onCommand = (e: Event) => {
      const kind = (e as CustomEvent<string>).detail;
      if (kind === "status" || kind === "assignee") window.setTimeout(() => open(kind, hovered.current ?? lastHovered.current), 0);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("world:quest-command", onCommand);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("world:quest-command", onCommand);
    };
  }, [active, picker, selected, open, toggle, clear]);

  useEffect(() => {
    if (!active) return;
    window.dispatchEvent(new CustomEvent("world:quest-controls", { detail: true }));
    return () => {
      window.dispatchEvent(new CustomEvent("world:quest-controls", { detail: false }));
    };
  }, [active]);

  const pickerTasks = picker ? tasks.filter((t) => picker.ids.includes(t.id)) : [];
  const single = pickerTasks.length === 1 ? pickerTasks[0] : null;

  const statusOptions: Option[] = QUEST_STATUSES.map((s, i) => ({
    id: s.id,
    label: s.label,
    icon: <StatusIcon status={s.id} />,
    keywords: s.match.join(" "),
    patch: { status: s.id },
    hint: String(i + 1),
  }));

  const assigneeOptions: Option[] = useMemo(() => {
    const out: Option[] = [{ id: "none", label: "Unassigned", icon: <UserCircleDashed size={16} weight="bold" className="text-w-faint" />, keywords: "nobody none", patch: { assigned_agent_id: null, assignee_user_id: null }, hint: "0" }];
    const usableAgents = agents.filter((a) => usable(viewer, a)).sort((a, b) => a.name.localeCompare(b.name));
    usableAgents.forEach((a, i) =>
      out.push({
        id: `agent:${a.id}`,
        label: a.name,
        icon: <AgentFace agent={a} size={20} />,
        keywords: `${a.slug} ${(a.tags ?? []).join(" ")} ${a.expertise ?? ""}`,
        patch: { assigned_agent_id: a.id },
        hint: i < 9 ? String(i + 1) : undefined,
        group: "Agents",
      }),
    );
    const me = people.find((p) => p.id === viewer?.id);
    const rest = people.filter((p) => p.id !== viewer?.id).sort((a, b) => personName(a).localeCompare(personName(b)));
    for (const p of me ? [me, ...rest] : rest) {
      out.push({
        id: `person:${p.id}`,
        label: p.id === viewer?.id ? `${personName(p)} (you)` : personName(p),
        icon: <User size={15} weight="bold" className="text-w-warn" />,
        keywords: p.email ?? "",
        patch: { assignee_user_id: p.id },
        group: "People",
      });
    }
    return out;
  }, [agents, people, viewer]);

  const currentAssignee = single
    ? single.assigned_agent_id
      ? `agent:${single.assigned_agent_id}`
      : single.assignee_user_id
        ? `person:${single.assignee_user_id}`
        : "none"
    : null;

  const overlay = (
    <>
      {active && picker && (
        <Picker
          key={`${picker.kind}:${picker.ids.join(",")}`}
          title={picker.kind === "status" ? (picker.ids.length > 1 ? `Status for ${picker.ids.length} tasks` : "Change status") : picker.ids.length > 1 ? `Assign ${picker.ids.length} tasks` : "Assign to"}
          options={picker.kind === "status" ? statusOptions : assigneeOptions}
          current={picker.kind === "status" ? (single ? statusGroup(single.status) : null) : currentAssignee}
          anchor={picker.anchor}
          onPick={(o) => {
            const ids = picker.ids;
            setPicker(null);
            void apply(ids, o.patch);
          }}
          onClose={() => setPicker(null)}
        />
      )}
      <MotionConfig reducedMotion="user">
        <AnimatePresence>
          {active && notice && (
            <motion.div
              key="selection-notice"
              role="status"
              {...BOTTOM_TOAST_MOTION}
              className="pointer-events-none fixed inset-x-0 bottom-[max(5.5rem,calc(5rem+env(safe-area-inset-bottom)))] z-94 flex justify-center px-3 sm:bottom-24"
            >
              <div className={cn(TOAST_CARD, "max-w-[min(25rem,calc(100vw-1.5rem))] sm:w-auto")}>
                <div className={TOAST_INNER}>
                  <div className="flex items-center gap-2.5 p-2 text-w-sm font-medium text-w-strong">
                    <span aria-hidden className={cn(TOAST_TILE, "bg-w-lemon text-w-warn")}>
                      <WarningCircle size={15} weight="duotone" />
                    </span>
                    <span className="min-w-0 pr-1 leading-snug">{notice}</span>
                  </div>
                </div>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </MotionConfig>
    </>
  );

  return {
    byId,
    people,
    selected,
    editable,
    apply,
    open,
    toggle,
    clear,
    notify: (message: string) => setNotice(message),
    hover: (id: string | null) => {
      hovered.current = id;
      if (id) lastHovered.current = id;
    },
    overlay,
  };
}

export function SelectionBar({ count, onStatus, onAssignee, onClear }: { count: number; onStatus: (el: Element) => void; onAssignee: (el: Element) => void; onClear: () => void }) {
  return (
    <MotionConfig reducedMotion="user">
      <div className="pointer-events-none absolute inset-x-0 bottom-[max(0.75rem,env(safe-area-inset-bottom))] z-10 flex justify-center px-3 sm:bottom-3">
        <AnimatePresence>
          {count > 0 && (
            <motion.div
              key="selection-bar"
              {...BOTTOM_TOAST_MOTION}
              className={cn(TOAST_CARD, "w-auto max-w-[calc(100vw-1.5rem)] bg-w-paper/95 backdrop-blur-md")}
            >
              <div className={cn(TOAST_INNER, "flex flex-wrap items-center gap-2 px-3 py-2")}>
                <span className="pl-1 pr-1 text-w-sm font-semibold tabular-nums text-w-strong">{count} selected</span>
                <button type="button" onClick={(e) => onStatus(e.currentTarget)} className={BTN_SECONDARY_SM}>
                  Status <Keycap size="sm">S</Keycap>
                </button>
                <button type="button" onClick={(e) => onAssignee(e.currentTarget)} className={BTN_SECONDARY_SM}>
                  Assignee <Keycap size="sm">A</Keycap>
                </button>
                <button type="button" onClick={onClear} aria-label="Clear selection" className={cn(BTN, "h-8 w-8 bg-w-card hover:bg-w-sand")}>
                  <X size={13} weight="bold" />
                </button>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </MotionConfig>
  );
}
export interface NewTaskDraft {
  title: string;
  description: string;
  assigned_agent_id: string | null;
  assignee_user_id: string | null;
  handoff_note: string | null;
  persistent?: boolean;
  deadline_minutes?: number;
  verify_command?: string | null;
}

const PERSISTENT_DEADLINES = [
  { value: "120", label: "2 hours" },
  { value: "360", label: "6 hours" },
  { value: "720", label: "12 hours" },
  { value: "1440", label: "24 hours" },
];

export function NewTaskDialog(props: {
  open: boolean;
  agents: WorldAgent[];
  people: Person[];
  viewer: QuestViewer | null;
  defaultKind?: "agent" | "person";
  defaultPersonId?: string | null;
  onClose: () => void;
  onCreate: (draft: NewTaskDraft) => Promise<void> | void;
}) {
  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>
      {props.open && <NewTaskDialogBody key="new-task" {...props} />}
    </AnimatePresence>,
    document.body,
  );
}

function NewTaskDialogBody({
  agents,
  people,
  viewer,
  defaultKind = "agent",
  defaultPersonId = null,
  onClose,
  onCreate,
}: {
  agents: WorldAgent[];
  people: Person[];
  viewer: QuestViewer | null;
  defaultKind?: "agent" | "person";
  defaultPersonId?: string | null;
  onClose: () => void;
  onCreate: (draft: NewTaskDraft) => Promise<void> | void;
}) {
  const usableAgents = useMemo(
    () => agents.filter((a) => usable(viewer, a)),
    [agents, viewer],
  );
  const [kind, setKind] = useState<"agent" | "person">(() =>
    !SOLO && (defaultKind === "person" || usableAgents.length === 0) ? "person" : "agent",
  );
  const [agentId, setAgentId] = useState<string>(() => usableAgents[0]?.id ?? "");
  const [personId, setPersonId] = useState<string>(
    () => defaultPersonId ?? (people.some((p) => p.id === viewer?.id) ? viewer?.id : people[0]?.id) ?? "",
  );
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [handoffNote, setHandoffNote] = useState("");
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [persistent, setPersistent] = useState(false);
  const [deadlineMinutes, setDeadlineMinutes] = useState("360");
  const [verifyCommand, setVerifyCommand] = useState("");
  const [error, setError] = useState<string | null>(null);
  const titleRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const id = window.requestAnimationFrame(() => titleRef.current?.focus());
    return () => window.cancelAnimationFrame(id);
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const trimmedTitle = title.trim();
  const resolvedAgent = kind === "agent" ? (usableAgents.some((a) => a.id === agentId) ? agentId : usableAgents[0]?.id ?? null) : null;
  const resolvedPerson = kind === "person" ? (people.some((p) => p.id === personId) ? personId : people[0]?.id ?? null) : null;
  const canSubmit = Boolean(trimmedTitle && (resolvedAgent || resolvedPerson));

  const submit = (e?: React.FormEvent) => {
    e?.preventDefault();
    if (!trimmedTitle) {
      setError("Give this task a title.");
      titleRef.current?.focus();
      return;
    }
    if (!resolvedAgent && !resolvedPerson) {
      setError(kind === "agent" ? "Pick an agent to assign this task to." : "Pick a person to assign this task to.");
      return;
    }
    const draft: NewTaskDraft = {
      title: trimmedTitle,
      description: description.trim(),
      assigned_agent_id: resolvedAgent,
      assignee_user_id: resolvedPerson,
      handoff_note: handoffNote.trim() || null,
      persistent: kind === "agent" && persistent,
      deadline_minutes: kind === "agent" && persistent ? Number(deadlineMinutes) : undefined,
      verify_command: kind === "agent" ? verifyCommand.trim() || null : null,
    };
    onClose();
    void Promise.resolve(onCreate(draft)).catch(() => {});
  };

  return (
    <motion.div
      {...SCRIM_MOTION}
      className={cn(SCRIM, "z-95")}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <motion.div
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label="New task"
        className={cn(MODAL, "flex max-h-[calc(100svh-2rem)] max-w-lg flex-col overflow-hidden")}
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
            <Scroll size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-w-lg font-semibold leading-tight text-w-strong">New task</h2>
            <p className="mt-0.5 text-w-xs text-w-muted">Assign work to an agent or hand it directly to a teammate.</p>
          </div>
          <CloseButton onClose={onClose} />
        </header>

        <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
          <div className="min-h-0 flex-1 space-y-3.5 overflow-y-auto p-5">
          <div>
            <label htmlFor="new-task-title" className="mb-1 block text-w-xs font-semibold text-w-text2">Title</label>
            <input
              id="new-task-title"
              ref={titleRef}
              type="text"
              value={title}
              onChange={(e) => {
                setTitle(e.target.value);
                if (error) setError(null);
              }}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") submit();
              }}
              placeholder="What needs to get done?"
              className={cn(INPUT, "w-full")}
            />
          </div>

          <div>
            <div className="mb-1.5 flex items-center justify-between gap-2">
              <span className="text-w-xs font-semibold text-w-text2">Assign to</span>
              {!SOLO && (
                <div role="radiogroup" aria-label="Assignee type" className={SEGMENT}>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={kind === "agent"}
                    disabled={usableAgents.length === 0}
                    onClick={() => setKind("agent")}
                    className={cn(SEGMENT_ITEM, "inline-flex items-center gap-1.5", kind === "agent" ? SEGMENT_ON : SEGMENT_OFF, usableAgents.length === 0 && "opacity-45")}
                  >
                    <Robot size={12} weight="bold" />
                    Agent
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={kind === "person"}
                    disabled={people.length === 0}
                    onClick={() => setKind("person")}
                    className={cn(SEGMENT_ITEM, "inline-flex items-center gap-1.5", kind === "person" ? SEGMENT_ON : SEGMENT_OFF, people.length === 0 && "opacity-45")}
                  >
                    <User size={12} weight="bold" />
                    Person
                  </button>
                </div>
              )}
            </div>

            {kind === "agent" ? (
              <div role="radiogroup" aria-label="Pick an agent" className="flex max-h-32 flex-wrap gap-1.5 overflow-y-auto rounded-lg border-2 border-w-line bg-w-field/60 p-2">
                {usableAgents.map((a) => {
                  const active = resolvedAgent === a.id;
                  return (
                    <button
                      key={a.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      onClick={() => setAgentId(a.id)}
                      className={cn(
                        "inline-flex items-center gap-1.5 rounded-lg border-2 px-2 py-1 text-w-xs font-medium transition-colors",
                        FOCUS,
                        active ? "border-w-ink bg-w-teal/35 font-semibold text-w-strong" : "border-w-line bg-w-card text-w-text2 hover:border-w-line2 hover:text-w-text",
                      )}
                    >
                      <AgentFace agent={a} size={18} />
                      <span className="truncate">{a.name}</span>
                    </button>
                  );
                })}
                {usableAgents.length === 0 && <p className="px-1 py-1 text-w-xs text-w-muted">No agents available yet.</p>}
              </div>
            ) : (
              <div role="radiogroup" aria-label="Pick a person" className="flex max-h-32 flex-wrap gap-1.5 overflow-y-auto rounded-lg border-2 border-w-line bg-w-field/60 p-2">
                {people.map((p) => {
                  const active = resolvedPerson === p.id;
                  const label = personName(p);
                  return (
                    <button
                      key={p.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      onClick={() => setPersonId(p.id)}
                      className={cn(
                        "inline-flex items-center gap-1.5 rounded-lg border-2 px-2 py-1 text-w-xs font-medium transition-colors",
                        FOCUS,
                        active ? "border-w-ink bg-w-teal/35 font-semibold text-w-strong" : "border-w-line bg-w-card text-w-text2 hover:border-w-line2 hover:text-w-text",
                      )}
                    >
                      <PersonAvatar id={p.id} name={label} size={18} soft />
                      <span className="truncate">{label}</span>
                      <span className="text-w-2xs text-w-muted">@{personHandle(p)}</span>
                    </button>
                  );
                })}
                {people.length === 0 && <p className="px-1 py-1 text-w-xs text-w-muted">Loading people...</p>}
              </div>
            )}
          </div>

          <div>
            <label htmlFor="new-task-details" className="mb-1 block text-w-xs font-semibold text-w-text2">Details <span className="font-normal text-w-muted">(optional)</span></label>
            <TextArea
              minRows={3}
              id="new-task-details"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") submit();
              }}
              placeholder="What done looks like, links or context"
              className={cn(INPUT, "w-full")}
            />
          </div>

          {kind === "agent" && (
            <div className="rounded-lg border border-w-line2 bg-w-card/55">
              <button
                type="button"
                aria-expanded={advancedOpen}
                onClick={() => setAdvancedOpen((open) => !open)}
                className={cn(
                  "flex w-full items-center justify-between gap-2 rounded-lg px-3 py-2.5 text-left transition-colors hover:bg-w-sand/30",
                  FOCUS,
                )}
              >
                <span className="inline-flex items-center gap-1.5 text-w-xs font-semibold text-w-text2">
                  {advancedOpen ? <CaretDown size={13} weight="bold" /> : <CaretRight size={13} weight="bold" />}
                  Advanced options
                </span>
                {!advancedOpen && (verifyCommand.trim() || persistent) && (
                  <span className="truncate text-w-2xs text-w-muted">
                    {[verifyCommand.trim() ? "Verify command" : null, persistent ? "Persistent" : null].filter(Boolean).join(", ")}
                  </span>
                )}
              </button>
              {advancedOpen && (
                <div className="space-y-3 border-t border-w-line px-3 py-3">
                  <label htmlFor="new-task-verify" className="block">
                    <span className="mb-1 block text-w-xs font-semibold text-w-text2">Verify command <span className="font-normal text-w-muted">(optional)</span></span>
                    <input
                      id="new-task-verify"
                      type="text"
                      maxLength={1000}
                      value={verifyCommand}
                      onChange={(e) => setVerifyCommand(e.target.value)}
                      placeholder="cargo test or npm test"
                      className={cn(INPUT, "h-8! w-full py-1! font-mono text-w-xs!")}
                    />
                    <span className="mt-1 block text-w-2xs text-w-muted">Runs in the sandbox after work finishes and blocks completion if it fails.</span>
                  </label>
                  <div className="border-t border-w-line pt-3">
                    <div className="flex items-center justify-between gap-3">
                      <span>
                        <span className="block text-w-sm font-semibold text-w-strong">Persistent reasoning</span>
                        <span className="mt-0.5 block text-w-xs text-w-muted">Keep trying and verifying until the deadline.</span>
                      </span>
                      <Switch checked={persistent} onChange={setPersistent} label="Persistent reasoning" />
                    </div>
                    {persistent && (
                      <div className="mt-3 max-w-40">
                        <label className="block">
                          <span className="mb-1 block text-w-xs font-semibold text-w-text2">Deadline</span>
                          <WSelect
                            size="sm"
                            ariaLabel="Persistent reasoning deadline"
                            value={deadlineMinutes}
                            onChange={setDeadlineMinutes}
                            options={PERSISTENT_DEADLINES}
                            className="w-full"
                          />
                        </label>
                      </div>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}

          <div>
            <label htmlFor="new-task-handoff" className="mb-1 block text-w-xs font-semibold text-w-text2">Handoff note <span className="font-normal text-w-muted">(optional)</span></label>
            <input
              id="new-task-handoff"
              type="text"
              value={handoffNote}
              onChange={(e) => setHandoffNote(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") submit();
              }}
              placeholder={kind === "person" ? "Shown in their notification and on the card" : "Short note for the handoff"}
              className={cn(INPUT, "w-full")}
            />
          </div>

          {error && <p className="text-w-xs font-medium text-w-danger">{error}</p>}
          </div>

          <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
            <button type="button" onClick={onClose} className={BTN_SECONDARY}>Cancel</button>
            <button type="submit" disabled={!canSubmit} className={BTN_PRIMARY}>
              Create task
            </button>
          </div>
        </form>
      </motion.div>
    </motion.div>
  );
}

export function formatCreateTaskError(error: unknown): string {
  if (error instanceof WorldApiError) return error.message;
  return "Could not create that task.";
}
