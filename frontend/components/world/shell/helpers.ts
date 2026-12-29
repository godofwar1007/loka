"use client";

import { useEffect, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { takeEscape } from "@/lib/escape";
export { OPEN_ACTIONS, type OpenAction } from "./types";
import type { Beside, CompanionTab } from "@/lib/companion";
import { escapeTaken } from "@/lib/escape";
import type { MixSlot } from "@/lib/quest-board";
import { cleanVariants } from "@/lib/quest-room-api";
import type { AgentMessage, QuestOptions, WorldAgent, WorldEvent } from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import { SHELL_TOP, STAGE_BOTTOM, STAGE_LEFT, STAGE_TOP } from "../app-rail";
import type { Me } from "../hud";
import type { SoundKind } from "../sounds";
import { NO_KEEP_VIEWS, REPORT_WORTHY_CHARS, TAB_POP_EASE, TAB_POP_MS } from "./types";

export function approachOptions(approach: string, crew?: { size: number; variants: MixSlot[] }): QuestOptions {
  if (approach === "crew" && crew) return { asking: "crew", crew_size: crew.size, crew_variants: cleanVariants(crew.variants, crew.size) };
  if (approach === "ask") return { asking: "ask_agent" };
  if (approach === "quick" || approach === "urgent") return { pace: approach };
  if (approach === "plan") return { plan_first: true };
  if (approach === "2" || approach === "3") return { attempts: Number(approach) };
  return {};
}

export function bellWorthy(ev: WorldEvent, me: string | undefined): boolean {
  const p = ev.payload;
  if (p.quiet === true || p.quiet === "true") return false;
  switch (ev.type) {
    case "attention.requested":
      return !("thread_user_id" in p);
    case "message.created":
      return p.author_kind === "agent" && p.author_agent_id == null && p.ask !== true;
    case "channel.message":
    case "channel.edited":
      return !!me && Array.isArray(p.mentions_users) && (p.mentions_users as unknown[]).includes(me);
    case "todo.nudge":
    case "timer.done":
      return true;
    case "report.shared":
      return !!me && p.user_id === me;
    case "task.finished":
      return typeof p.error === "string" && p.error !== "";
    case "task.assigned":
    case "task.updated":
      return (
        !!me &&
        p.assignee_user_id === me &&
        p.from_user_id !== me &&
        (p.by_kind === "agent" || p.by_user_id !== me)
      );
    case "agent.budget":
      return p.paused === true;
    case "agent.status":
      return p.status === "error";
    case "runner.disk_low":
    case "action.ran":
    case "action.skipped":
    case "action.failed":
      return true;
    default:
      return false;
  }
}

export function budgetPaused(agent: WorldAgent): boolean {
  return Boolean(agent.paused_reason?.startsWith("Daily budget of"));
}

export function jobKinds(agent: WorldAgent): string[] {
  return dedupeAgentJobs(agent.jobs).map((j) => j.kind);
}

export function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !escapeTaken(e) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

export function normalizeTag(value: string): string | null {
  const tag = value.trim().replace(/^#+/, "");
  return tag || null;
}

export function notificationSound(e: WorldEvent, talkingTo: string | null): SoundKind | null {
  if (e.payload.quiet) return null;
  switch (e.type) {
    case "timer.done":
    case "todo.nudge":
      return null;
    case "task.finished":
      return e.payload.error ? "failed" : "done";
    case "task.merged":
    case "action.ran":
      return "done";
    case "task.pr_closed":
    case "agent.status":
    case "action.failed":
      return "failed";
    case "message.created":
      return e.agent_id && e.agent_id === talkingTo ? null : "notify";
    default:
      return "notify";
  }
}

export function describe(e: WorldEvent, names: Map<string, string>): string | null {
  const who = (e.agent_id && names.get(e.agent_id)) || "Someone";
  const p = e.payload as Record<string, string | null | undefined>;
  switch (e.type) {
    case "task.started":
      return `${who} set off on a task: ${p.title ?? "a task"}`;
    case "task.finished":
      if (p.error) return `${who}'s task needs attention: ${p.error}`;
      return `${who} came back from a task${p.pr_url ? " with a pull request" : ""}`;
    case "task.merged":
      return `${who}'s pull request was merged: ${p.title ?? "a task"}`;
    case "task.pr_closed":
      return `${who}'s pull request was closed without merging`;
    case "action.ran":
    case "action.skipped":
    case "action.failed":
      return `${who}: ${p.line ?? "a pull request action finished"}`;
    case "task.review_feedback":
      return `${who} is working through review comments on ${p.title ?? "a task"}`;
    case "task.ci_failed":
      return `${who} is fixing failing checks on ${p.title ?? "a task"}`;
    case "task.plan_ready":
      return `${who} has a plan for ${p.title ?? "a task"} waiting for your approval`;
    case "run.failed":
    case "run.timed_out":
      return `${who} ran into trouble`;
    case "agent.created":
      return `${p.name ?? who} moved into Loka`;
    case "aside.answered":
      return `${who} answered an aside`;
    case "message.created":
      return p.author_kind === "agent" && !p.onboarding ? `${p.author ?? who} said something to ${who}` : null;
    case "tick":
      return `${who} woke up for "${p.name ?? "a schedule"}"`;
    default:
      return null;
  }
}

export function stageInset(bare: boolean, rail = true): CSSProperties {
  const top = bare ? "0rem" : rail ? STAGE_TOP : SHELL_TOP;
  const left = bare || !rail ? "0rem" : STAGE_LEFT;
  const bottom = bare || !rail ? "0rem" : STAGE_BOTTOM;
  return { top, left, bottom };
}

export function besideSide(): Beside {
  return window.innerWidth < 1024 && window.innerHeight > window.innerWidth ? "down" : "right";
}

export function focusCompanionTabButton(key: string): void {
  window.requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-companion-tab="${CSS.escape(key)}"]`)?.focus({ preventScroll: true }));
}

export function slideAfterNewTabs(track: HTMLElement, seen: WeakSet<Element>, outer: HTMLElement | null, widthBefore: number | null): number | null {
  const fresh = [...track.querySelectorAll<HTMLElement>("[data-tab-shell][data-entering]")].filter((shell) => !seen.has(shell));
  if (fresh.length === 0) return null;
  for (const shell of fresh) seen.add(shell);
  const widthNow = outer?.querySelector<HTMLElement>("[data-tab-scroller]")?.getBoundingClientRect().width ?? null;
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return widthNow;
  const timing: KeyframeAnimationOptions = { duration: TAB_POP_MS, easing: TAB_POP_EASE };
  const moved = new Map<HTMLElement, number>();
  for (const shell of fresh) {
    const parent = shell.parentElement;
    const gap = parent ? parseFloat(getComputedStyle(parent).columnGap || "0") || 0 : 0;
    const shift = shell.getBoundingClientRect().width + gap;
    let node: HTMLElement | null = shell;
    while (node && node !== track) {
      for (let sib = node.nextElementSibling; sib; sib = sib.nextElementSibling) {
        if (sib instanceof HTMLElement && !fresh.includes(sib)) moved.set(sib, (moved.get(sib) ?? 0) + shift);
      }
      node = node.parentElement;
    }
  }
  for (const [el, shift] of moved) el.animate([{ transform: `translateX(${-shift}px)` }, { transform: "translateX(0)" }], timing);
  const delta = widthNow !== null && widthBefore !== null ? widthNow - widthBefore : 0;
  if (outer && Math.abs(delta) > 0.5) {
    for (let sib = outer.nextElementSibling; sib; sib = sib.nextElementSibling) {
      if (sib instanceof HTMLElement) sib.animate([{ transform: `translateX(${-delta}px)` }, { transform: "translateX(0)" }], timing);
    }
  }
  return widthNow;
}

export function keepsAlive(tab: CompanionTab): boolean {
  if (tab.kind === "view") return !NO_KEEP_VIEWS.has(tab.id ?? "");
  return tab.kind === "report" || tab.kind === "quest" || tab.kind === "patch" || tab.kind === "agent" || tab.kind === "channel" || tab.kind === "thread" || tab.kind === "session";
}

export function reportWorthy(body: string): boolean {
  return body.length >= REPORT_WORTHY_CHARS || /^#{1,3} \S/m.test(body);
}

export function reportTitleFrom(body: string, author: string): string {
  const heading = body.match(/^#{1,3} +(.+)$/m)?.[1];
  const first = body.split("\n").map((l) => l.replace(/[*_`#>]/g, "").trim()).find((l) => l.length > 0);
  const title = (heading ?? first ?? "").trim();
  if (!title) return `Notes from ${author}`;
  return title.length > 80 ? `${title.slice(0, 77).trimEnd()}...` : title;
}

export function keepSameById<T extends { id: string }>(cur: T[], next: T[]): T[] {
  const known = new Map(cur.map((x) => [x.id, x]));
  let changed = next.length !== cur.length;
  const merged = next.map((x, i) => {
    const old = known.get(x.id);
    const kept = old && JSON.stringify(old) === JSON.stringify(x) ? old : x;
    if (kept !== cur[i]) changed = true;
    return kept;
  });
  return changed ? merged : cur;
}

export function mergeLatestMessages(cur: AgentMessage[], fresh: AgentMessage[], agentId: string): AgentMessage[] {
  const oldest = fresh[0] ? Date.parse(fresh[0].created_at) : null;
  const known = new Map(cur.map((m) => [m.id, m]));
  const same = (m: AgentMessage) => {
    const old = known.get(m.id);
    return old && JSON.stringify(old) === JSON.stringify(m) ? old : m;
  };
  const latest = fresh.map(same);
  const keep = oldest === null ? [] : cur.filter((m) => (m.agent_id === agentId || m.author_agent_id === agentId) && Date.parse(m.created_at) < oldest);
  const next = keep.length ? [...keep, ...latest] : latest;
  return next.length === cur.length && next.every((m, i) => m === cur[i]) ? cur : next;
}


export { isAppVisible as documentIsVisible, subscribeAppVisibility as subscribeDocumentVisibility } from "@/lib/app-visibility";

export function documentVisibleOnServer(): boolean {
  return true;
}

export function blurOnEscape(e: ReactKeyboardEvent) {
  const el = e.target as HTMLElement;
  if (e.key === "Escape" && el.matches("input, textarea, select, [contenteditable='true']")) {
    takeEscape(e);
    el.blur();
  }
}
