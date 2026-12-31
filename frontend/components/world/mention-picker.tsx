"use client";

import { Fragment, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { cn } from "@/lib/utils";
import { scrollWithin } from "@/lib/scroll";
import {
  findMentionMarks,
  mentionQuery,
  type MentionMarkKind,
  type MentionTrigger,
} from "@/lib/composer-markdown";
import type { ChannelDetail, Person, WorldAgent } from "@/lib/world";
import { AgentAvatar, PersonAvatar, type Portrait } from "./channel-ui";
import Glide from "./glide";
import { Hash } from "@phosphor-icons/react";
import { useChannelNames } from "./embeds";
import { EASE_SMOOTH } from "./motion";

export interface MentionCandidate {
  key: string;
  handle: string;
  label: string;
  hint: string;
  icon: ReactNode;
  member?: boolean;
  section?: string;
}

export interface MentionSets {
  people: Set<string>;
  broadcasts: Set<string>;
  channels: Set<string>;
  labels?: Map<string, string>;
}

export interface MentionInsert {
  trigger: MentionTrigger;
  handle: string;
  label: string;
  kind: MentionMarkKind;
}

export interface MentionRange {
  from: number;
  to: number;
  query: string;
  trigger: MentionTrigger;
}

export interface MentionPickerHandle {
  popover: ReactNode;
  onKey: (e: KeyboardEvent<HTMLElement> | globalThis.KeyboardEvent) => boolean;
  marks: (text: string) => [number, number][];
  sets: MentionSets;
  onQuery: (range: MentionRange | null) => void;
  open: boolean;
}

export function mentionHandle(name: string): string {
  return name.replace(/[^a-zA-Z0-9]/g, "").toLowerCase();
}

function personDisplayName(p: Person): string {
  return p.name || p.email?.split("@")[0] || "someone";
}

export function buildMentionCandidates({
  agents,
  people = [],
  detail = null,
  meId,
  portraits,
}: {
  agents: WorldAgent[];
  people?: Person[];
  detail?: ChannelDetail | null;
  meId: string | null;
  portraits?: Record<string, Portrait | null>;
}): MentionCandidate[] {
  const members = new Set((detail?.members ?? []).map((m) => `${m.member_kind}:${m.member_id}`));
  const list: MentionCandidate[] = [];
  for (const a of agents) {
    if (!(a.visibility === "public" || a.owner_user_id === meId || a.is_main)) continue;
    const owner = a.owner_user_id && a.owner_user_id !== meId ? people.find((p) => p.id === a.owner_user_id) : undefined;
    list.push({
      key: `agent:${a.id}`,
      handle: mentionHandle(a.slug || a.name),
      label: a.name,
      hint: a.is_main && owner ? `${personDisplayName(owner)}'s main agent` : owner ? `${personDisplayName(owner)}'s agent` : a.is_main ? "Your main agent" : "",
      icon: <AgentAvatar portrait={portraits?.[a.id]} emoji={a.avatar_emoji} size={24} soft />,
      member: members.has(`agent:${a.id}`),
      section: "Agents",
    });
  }
  for (const p of people) {
    if (p.id === meId) continue;
    list.push({
      key: `user:${p.id}`,
      handle: mentionHandle(p.name || p.email?.split("@")[0] || ""),
      label: personDisplayName(p),
      hint: "",
      icon: <PersonAvatar id={p.id} name={personDisplayName(p)} size={24} soft />,
      member: members.has(`user:${p.id}`),
      section: "People",
    });
  }
  if (detail?.kind === "channel" || detail?.kind === "team") {
    const at = <span className="inline-flex h-6 w-6 items-center justify-center rounded-md bg-w-gold/25 text-w-xs font-bold text-w-warn ring-1 ring-inset ring-w-gold/40">@</span>;
    list.push({ key: "here", handle: "here", label: "Everyone here", hint: "Agents around now", icon: at, section: "Everyone" });
    list.push({ key: "channel", handle: "channel", label: "Whole channel", hint: "Every agent, away ones too", icon: at, section: "Everyone" });
  }
  return list.filter((c) => c.handle);
}

const mentionTargets = new WeakMap<HTMLElement, (from: number, to: number, item: MentionInsert) => void>();

export function registerMentionTarget(
  el: HTMLElement,
  replace: (from: number, to: number, item: MentionInsert) => void,
) {
  mentionTargets.set(el, replace);
}

const LIMIT = 8;

const PICKER_MOTION_ABOVE = {
  initial: { opacity: 0, transform: "translateY(6px) scale(0.98)" },
  animate: { opacity: 1, transform: "translateY(0px) scale(1)", transition: { type: "spring", bounce: 0, visualDuration: 0.18, opacity: { duration: 0.12, ease: "linear" } } },
  exit: { opacity: 0, transform: "translateY(4px) scale(0.985)", transition: { duration: 0.12, ease: EASE_SMOOTH } },
} as const;

const PICKER_MOTION_BELOW = {
  initial: { opacity: 0, transform: "translateY(-6px) scale(0.98)" },
  animate: { opacity: 1, transform: "translateY(0px) scale(1)", transition: { type: "spring", bounce: 0, visualDuration: 0.18, opacity: { duration: 0.12, ease: "linear" } } },
  exit: { opacity: 0, transform: "translateY(-4px) scale(0.985)", transition: { duration: 0.12, ease: EASE_SMOOTH } },
} as const;

interface PortalBox {
  left: number;
  width: number;
  top?: number;
  bottom?: number;
  above: boolean;
  maxH: number;
}

function grouped(list: MentionCandidate[]): MentionCandidate[] {
  const order: string[] = [];
  const bySection = new Map<string, MentionCandidate[]>();
  for (const c of list) {
    const key = c.section ?? "";
    if (!bySection.has(key)) {
      bySection.set(key, []);
      order.push(key);
    }
    bySection.get(key)!.push(c);
  }
  return order.flatMap((key) => bySection.get(key)!);
}

export function mentionMarks(text: string, people: Set<string>, channels: Set<string>): [number, number][] {
  return findMentionMarks(text, people, channels).map((span) => [span.start, span.end]);
}

function channelIcon() {
  return <span className="inline-flex h-6 w-6 items-center justify-center rounded-md bg-w-aqua text-w-link ring-1 ring-inset ring-w-teal/40"><Hash size={14} weight="bold" /></span>;
}

function isTextInput(el: HTMLElement | null): el is HTMLTextAreaElement | HTMLInputElement {
  return el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement;
}

export function useMentionPicker({
  value,
  onChange,
  inputRef,
  candidates,
  portal = false,
  anchorRef,
}: {
  value: string;
  onChange: (value: string) => void;
  inputRef: RefObject<HTMLElement | null>;
  candidates: MentionCandidate[];
  portal?: boolean;
  anchorRef?: RefObject<HTMLElement | null>;
}): MentionPickerHandle {
  const channelNames = useChannelNames();
  const channelCandidates = useMemo<MentionCandidate[]>(
    () => [...channelNames.keys()].sort().map((name) => ({ key: `channel:${name}`, handle: name, label: `#${name}`, hint: "", icon: channelIcon(), section: "Channels" })),
    [channelNames],
  );
  const sets = useMemo<MentionSets>(() => {
    const people = new Set<string>();
    const broadcasts = new Set<string>();
    const labels = new Map<string, string>();
    for (const c of candidates) {
      const h = c.handle.toLowerCase();
      if (c.key === "here" || c.key === "channel") broadcasts.add(h);
      else {
        people.add(h);
        if (c.label) labels.set(h, c.label);
      }
    }
    return { people, broadcasts, channels: new Set(channelNames.keys()), labels };
  }, [candidates, channelNames]);
  const marks = useCallback(
    (text: string): [number, number][] => findMentionMarks(text, sets.people, sets.channels, sets.broadcasts).map((s) => [s.start, s.end]),
    [sets],
  );
  const [moved, setMoved] = useState(0);
  const [index, setIndex] = useState(0);
  const [dismissed, setDismissed] = useState<number | null>(null);
  const [editorRange, setEditorRange] = useState<MentionRange | null>(null);
  const activeQueryRef = useRef<boolean>(false);

  useEffect(() => {
    const el = inputRef.current;
    if (!isTextInput(el)) return;
    let frame = 0;
    const later = () => {
      const current = el.value;
      const pos = el.selectionStart ?? current.length;
      const query = mentionQuery(current, Math.min(pos, current.length));
      if (!query && !activeQueryRef.current) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => setMoved((n) => n + 1));
    };
    el.addEventListener("click", later);
    el.addEventListener("keyup", later);
    el.addEventListener("focus", later);
    return () => {
      cancelAnimationFrame(frame);
      el.removeEventListener("click", later);
      el.removeEventListener("keyup", later);
      el.removeEventListener("focus", later);
    };
  }, [inputRef]);
  const placeCaret = useRef<number | null>(null);
  useLayoutEffect(() => {
    const at = placeCaret.current;
    const node = inputRef.current;
    if (at === null || !isTextInput(node) || node.value !== value) return;
    placeCaret.current = null;
    node.focus();
    node.setSelectionRange(at, at);
  }, [value, inputRef]);

  const el = inputRef.current;
  const textMode = isTextInput(el);
  const caret = textMode && el.value === value ? (el.selectionStart ?? value.length) : value.length;
  const textActive = useMemo(
    () => (textMode ? mentionQuery(value, Math.min(caret, value.length)) : null),
    [textMode, value, caret, moved],
  );
  const active = editorRange
    ? { start: editorRange.from, end: editorRange.to, query: editorRange.query, trigger: editorRange.trigger }
    : textActive
      ? { start: textActive.start, end: textActive.start + 1 + textActive.query.length, query: textActive.query, trigger: textActive.trigger }
      : null;
  activeQueryRef.current = Boolean(active);
  const matches = useMemo(() => {
    if (!active) return [];
    const q = active.query;
    const scored = (active.trigger === "#" ? channelCandidates : candidates)
      .map((c) => {
        const label = c.label.toLowerCase();
        const score = !q
          ? 1
          : c.handle.startsWith(q)
            ? 3
            : label.split(/\s+/).some((w) => w.startsWith(q))
              ? 2
              : c.handle.includes(q) || label.includes(q)
                ? 1
                : 0;
        return { c, score: score + (c.member ? 0.5 : 0) };
      })
      .filter((s) => s.score > 0.5 || (!q && s.score > 0));
    scored.sort((a, b) => b.score - a.score || a.c.label.localeCompare(b.c.label));
    return grouped(scored.slice(0, LIMIT).map((s) => s.c));
  }, [active, candidates, channelCandidates]);

  const open = !!active && matches.length > 0 && dismissed !== active.start;

  useEffect(() => setIndex(0), [active?.query, active?.start]);
  useEffect(() => {
    if (!active && dismissed !== null) setDismissed(null);
  }, [active, dismissed]);

  const pick = useCallback(
    (candidate: MentionCandidate) => {
      if (!active) return;
      const kind: MentionMarkKind =
        active.trigger === "#"
          ? "channel"
          : candidate.key === "here" || candidate.key === "channel"
            ? "broadcast"
            : "mention";
      const label = kind === "mention" ? candidate.label : candidate.handle;
      const target = inputRef.current;
      const replace = target ? mentionTargets.get(target) : undefined;
      if (replace) {
        replace(active.start, active.end, { trigger: active.trigger, handle: candidate.handle, label, kind });
        setEditorRange(null);
        return;
      }
      const inserted = `${active.trigger}${candidate.handle} `;
      const before = value.slice(0, active.start);
      const after = value.slice(active.end).replace(/^\s*/, "");
      placeCaret.current = before.length + inserted.length;
      onChange(`${before}${inserted}${after}`);
      setMoved((n) => n + 1);
    },
    [active, inputRef, value, onChange],
  );

  const onKey = useCallback(
    (e: KeyboardEvent<HTMLElement> | globalThis.KeyboardEvent): boolean => {
      if (!open) return false;
      const composing = "nativeEvent" in e ? e.nativeEvent.isComposing : e.isComposing;
      if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) {
        e.preventDefault();
        setIndex((i) => (i + 1) % matches.length);
        return true;
      }
      if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) {
        e.preventDefault();
        setIndex((i) => (i - 1 + matches.length) % matches.length);
        return true;
      }
      if ((e.key === "Tab" || e.key === "Enter") && !e.shiftKey && !composing) {
        e.preventDefault();
        pick(matches[Math.min(index, matches.length - 1)]);
        return true;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        if (active) setDismissed(active.start);
        return true;
      }
      return false;
    },
    [open, matches, index, pick, active],
  );

  const shown = useRef<MentionCandidate[]>([]);
  if (open) shown.current = matches;
  const rows = open ? matches : shown.current;
  const selected = Math.min(index, Math.max(rows.length - 1, 0));
  const popoverRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [listMaxH, setListMaxH] = useState<number | null>(null);
  const [portalBox, setPortalBox] = useState<PortalBox | null>(null);
  useLayoutEffect(() => {
    if (!open) {
      setListMaxH(null);
      setPortalBox(null);
      return;
    }
    const measure = () => {
      if (portal) {
        const anchor = anchorRef?.current ?? inputRef.current;
        if (!anchor) return;
        const rect = anchor.getBoundingClientRect();
        const clip = anchor.closest<HTMLElement>("[data-companion-pane], .app-window, [role='dialog'], main");
        const clipRect = clip?.getBoundingClientRect();
        const clipTop = Math.max(8, clipRect ? clipRect.top + 8 : 8);
        const clipBottom = Math.min(window.innerHeight - 8, clipRect ? clipRect.bottom - 8 : window.innerHeight - 8);
        const spaceAbove = Math.floor(rect.top - clipTop - 12);
        const spaceBelow = Math.floor(clipBottom - rect.bottom - 12);
        const above = spaceAbove >= 220 || spaceAbove >= spaceBelow;
        const maxH = Math.max(96, Math.min(352, above ? spaceAbove : spaceBelow));
        const width = Math.max(224, Math.min(rect.width, window.innerWidth - 16));
        const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
        setPortalBox(
          above
            ? { left, width, bottom: Math.max(8, window.innerHeight - rect.top + 8), above: true, maxH }
            : { left, width, top: Math.max(8, rect.bottom + 8), above: false, maxH },
        );
        return;
      }
      const pop = popoverRef.current;
      if (!pop) return;
      const anchor = pop.parentElement ?? pop;
      const anchorRect = anchor.getBoundingClientRect();
      const clip = anchor.closest<HTMLElement>("[data-companion-pane], .app-window, [role='dialog'], main");
      const clipTop = Math.max(8, clip ? clip.getBoundingClientRect().top + 8 : 8);
      const available = Math.floor(anchorRect.top - clipTop - 12);
      setListMaxH(Math.max(96, Math.min(352, available)));
    };
    measure();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
    const anchor = portal ? (anchorRef?.current ?? inputRef.current) : popoverRef.current?.parentElement;
    if (ro && anchor) {
      ro.observe(anchor);
      const clip = anchor.closest<HTMLElement>("[data-companion-pane], .app-window, [role='dialog'], main");
      if (clip) ro.observe(clip);
    }
    const vv = window.visualViewport;
    window.addEventListener("resize", measure);
    if (portal) window.addEventListener("scroll", measure, true);
    vv?.addEventListener("resize", measure);
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", measure);
      if (portal) window.removeEventListener("scroll", measure, true);
      vv?.removeEventListener("resize", measure);
    };
  }, [open, portal, anchorRef, inputRef]);
  useEffect(() => {
    if (!open) return;
    scrollWithin(listRef.current?.querySelector('[aria-selected="true"]'), { block: "nearest" });
  }, [open, selected]);
  const sectioned = rows.some((c) => c.section);
  const shownTrigger = useRef<MentionTrigger>("@");
  if (open && active) shownTrigger.current = active.trigger;
  const channelMode = shownTrigger.current === "#";
  const maxHeight = portal ? portalBox?.maxH ?? null : listMaxH;
  const openAbove = !portal || (portalBox?.above ?? true);

  const popup = (
    <AnimatePresence>
      {open && (!portal || portalBox) && (
        <motion.div
          ref={popoverRef}
          key="mentions"
          {...(openAbove ? PICKER_MOTION_ABOVE : PICKER_MOTION_BELOW)}
          style={
            portal && portalBox
              ? {
                  position: "fixed",
                  left: portalBox.left,
                  width: portalBox.width,
                  top: portalBox.top,
                  bottom: portalBox.bottom,
                }
              : undefined
          }
          className={cn(
            portal
              ? "@container/composer z-60 overflow-hidden rounded-lg border border-w-line2 bg-w-paper text-w-text shadow-[0_1px_2px_rgb(var(--w-ink)/0.1),0_12px_32px_-10px_rgb(var(--w-ink)/0.4)]"
              : "absolute inset-x-0 bottom-full z-30 mb-2 overflow-hidden rounded-lg border border-w-line2 bg-w-paper text-w-text shadow-[0_1px_2px_rgb(var(--w-ink)/0.1),0_12px_32px_-10px_rgb(var(--w-ink)/0.4)]",
            openAbove ? "origin-bottom" : "origin-top",
          )}
        >
          <div
            ref={listRef}
            role="listbox"
            aria-label={channelMode ? "Link a channel" : "Mention someone"}
            style={maxHeight !== null ? { maxHeight: `${maxHeight}px` } : undefined}
            className="relative max-h-[min(22rem,42dvh)] overflow-y-auto overscroll-contain p-1.5 scrollbar-thin"
          >
            <Glide target='[role="option"][aria-selected="true"]' className="rounded-lg bg-w-sand shadow-[inset_0_0_0_1px_rgb(var(--w-line2))]" />
            {rows.map((c, i) => (
              <Fragment key={c.key}>
                {sectioned && c.section && c.section !== rows[i - 1]?.section && (
                  <p className={cn("relative z-1 px-2.5 pb-1 text-w-2xs font-semibold text-w-muted", i === 0 ? "pt-1" : "pt-2.5")}>{c.section}</p>
                )}
                <button
                  type="button"
                  role="option"
                  aria-selected={i === selected}
                  tabIndex={-1}
                  onMouseDown={(e) => e.preventDefault()}
                  onMouseMove={() => i !== selected && setIndex(i)}
                  onClick={() => pick(c)}
                  className="relative z-1 flex min-h-9 w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left outline-hidden @[22rem]/composer:h-10 @[22rem]/composer:gap-2.5 @[22rem]/composer:px-2.5 @[22rem]/composer:py-0 touch:min-h-11"
                >
                  <span className="flex shrink-0">{c.icon}</span>
                  <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">{c.label}</span>
                  {c.hint && (
                    <span className="hidden max-w-[45%] shrink-0 truncate text-w-2xs text-w-faint @[26rem]/composer:block">{c.hint}</span>
                  )}
                </button>
              </Fragment>
            ))}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );

  const popover = portal && typeof document !== "undefined" ? createPortal(popup, document.body) : popup;

  return { popover, onKey, marks, sets, onQuery: setEditorRange, open };
}
