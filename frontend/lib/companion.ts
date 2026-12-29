import { orgStorageKey } from "./org-storage.ts";
export const COMPANION_KINDS = ["main", "view", "report", "quest", "browser", "terminal", "patch", "agent", "channel", "thread", "agentbrowser", "web", "session", "room"] as const;

export const VIEW_IDS = ["home", "inbox", "chat", "lists", "pages", "workspaces", "quests", "agents", "people", "admin", "settings", "quick", "workshop", "academy", "schedules", "usage", "feeds", "history", "changelog", "marketplace"] as const;

export type ViewId = (typeof VIEW_IDS)[number];

export type CompanionKind = (typeof COMPANION_KINDS)[number];
export const ORG_SCOPED_TAB_KINDS: Partial<Record<CompanionKind, true>> = {
  agent: true,
  channel: true,
  report: true,
  quest: true,
  thread: true,
  session: true,
  room: true,
  patch: true,
  agentbrowser: true,
};

export interface CompanionTab {
  key: string;
  kind: CompanionKind;
  id: string | null;
  title: string | null;
  target?: string | null;
  group?: string;
}

export const GROUP_COLORS = ["teal", "coral", "gold", "seafoam", "honey", "link"] as const;

export type GroupColor = (typeof GROUP_COLORS)[number];

export interface TabGroup {
  id: string;
  name: string | null;
  color: GroupColor;
  collapsed: boolean;
}

export const DOCK_REGIONS = ["center", "right", "left", "bottom"] as const;

export type DockRegion = (typeof DOCK_REGIONS)[number];

export type SplitDir = "right" | "down";

export interface CompanionPane {
  tabs: CompanionTab[];
  active: string;
  region: DockRegion;
  column: number;
  w: number;
  h: number;
  name?: string | null;
  groups?: TabGroup[];
}

export interface Companion {
  panes: CompanionPane[];
  focus: number;
  open: boolean;
}

export const CHAT_TAB = "chat";

export const MAIN_TAB = "main";

export const MAX_TABS = 24;

export const MAX_PANES = 8;

export const WEB_SLOTS = [4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15] as const;

const ID = /^[A-Za-z0-9-]{6,64}$/;

const THREAD_ID = /^(\d{1,20}|[0-9a-f-]{36})$/i;

const THREAD_TARGET = /^(channel|agent):[0-9a-f-]{36}$/i;

const GROUP_ID = /^[0-9a-f]{6,32}$/;

export const VIEW_LABELS: Record<ViewId, string> = {
  home: "Home",
  inbox: "Inbox",
  chat: "Chat",
  lists: "Lists",
  pages: "Pages",
  workspaces: "Workspaces",
  quests: "Tasks",
  agents: "Agents",
  people: "People",
  admin: "Admin",
  settings: "Settings",
  quick: "Quick chat",
  workshop: "Folders",
  academy: "Learn",
  schedules: "Schedules",
  usage: "Usage",
  feeds: "Feeds",
  history: "Session history",
  changelog: "What's new",
  marketplace: "Marketplace",
};

const SINGLE: readonly CompanionKind[] = ["main", "browser", "terminal"];

const MAIN: CompanionTab = { key: MAIN_TAB, kind: "main", id: null, title: null };

export function isViewId(value: unknown): value is ViewId {
  return typeof value === "string" && (VIEW_IDS as readonly string[]).includes(value);
}

function pane(region: DockRegion, tabs: CompanionTab[] = [], active: string = CHAT_TAB, column = 0): CompanionPane {
  return { tabs, active, region, column, w: 1, h: 1 };
}

export const EMPTY_COMPANION: Companion = { panes: [pane("right"), pane("center", [MAIN], MAIN_TAB)], focus: 1, open: false };

export function companionKey(userId: string | null, orgId?: string | null): string {
  return orgStorageKey("world.companion", userId, orgId);
}

export function closeOrgScopedTabs(state: Companion): Companion {
  return allTabs(state)
    .filter((tab) => Boolean(ORG_SCOPED_TAB_KINDS[tab.kind]))
    .reduce((next, tab) => closeTab(next, tab.key), state);
}

export function tabKey(kind: CompanionKind, id: string | null, target?: string | null): string {
  if (SINGLE.includes(kind)) return kind;
  if (kind === "thread") return `thread:${target ?? ""}:${id ?? ""}`;
  return `${kind}:${id ?? ""}`;
}

function cleanTitle(title: unknown): string | null {
  const clean = typeof title === "string" ? title.replace(/\s+/g, " ").trim().slice(0, 80) : "";
  return clean || null;
}

function validId(kind: CompanionKind, id: string | null): boolean {
  if (!id) return false;
  if (kind === "view") return isViewId(id);
  if (kind === "thread") return THREAD_ID.test(id);
  return ID.test(id);
}

function validTarget(kind: CompanionKind, target: string | null | undefined): boolean {
  if (kind === "web") return !!target && (WEB_SLOTS as readonly number[]).includes(Number(target)) && String(Number(target)) === target;
  if (kind === "thread") return !!target && THREAD_TARGET.test(target);
  return true;
}

export function makeTab(kind: CompanionKind, id: string | null, title?: string | null, target?: string | null): CompanionTab | null {
  const single = SINGLE.includes(kind);
  if (!single && !validId(kind, id)) return null;
  if (!validTarget(kind, target)) return null;
  const tab: CompanionTab = { key: tabKey(kind, single ? null : id, target), kind, id: single ? null : id, title: cleanTitle(title) };
  if (kind === "report" && target === "canvas") return { ...tab, target };
  return kind === "web" || kind === "thread" ? { ...tab, target } : tab;
}

export function makeThreadTab(scope: "channel" | "agent", scopeId: string, rootId: string, title?: string | null): CompanionTab | null {
  return makeTab("thread", rootId, title ?? "Thread", `${scope}:${scopeId}`);
}

export function makeViewTab(view: ViewId, title?: string | null): CompanionTab {
  return makeTab("view", view, title ?? VIEW_LABELS[view])!;
}

function randomId(): string {
  const bytes = new Uint8Array(9);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function webSlot(tab: CompanionTab): number | null {
  return tab.kind === "web" && tab.target ? Number(tab.target) : null;
}

export function newWebTab(state: Companion, title?: string | null): CompanionTab | null {
  const used = new Set(allTabs(state).flatMap((tab) => (tab.kind === "web" && tab.target ? [Number(tab.target)] : [])));
  const slot = WEB_SLOTS.find((n) => !used.has(n));
  return slot === undefined ? null : makeTab("web", randomId(), title ?? "New tab", String(slot));
}

export function allTabs(state: Companion): CompanionTab[] {
  return state.panes.flatMap((p) => p.tabs);
}

export function paneOf(state: Companion, key: string): number {
  return state.panes.findIndex((p) => p.tabs.some((t) => t.key === key));
}

export function stageCompanionTab(state: Companion, tab: CompanionTab): Companion | null {
  if (tab.kind === "main") return null;
  if (paneOf(state, tab.key) >= 0) return state;
  if (allTabs(state).length >= MAX_TABS) return null;
  const right = state.panes[0];
  if (!right) return null;
  return { ...state, panes: [{ ...right, tabs: [...right.tabs, tab] }, ...state.panes.slice(1)] };
}

function ungrouped(tab: CompanionTab): CompanionTab {
  if (!tab.group) return tab;
  const { group: _, ...rest } = tab;
  return rest;
}

function tidyGroups(tabs: CompanionTab[], groups: TabGroup[] | undefined): { tabs: CompanionTab[]; groups: TabGroup[] } {
  const known = new Set((groups ?? []).map((g) => g.id));
  const clean = tabs.map((t) => (t.group && (!known.has(t.group) || t.key === MAIN_TAB) ? ungrouped(t) : t));
  const ordered: CompanionTab[] = [];
  const placed = new Set<string>();
  for (const tab of clean) {
    if (!tab.group) {
      ordered.push(tab);
      continue;
    }
    if (placed.has(tab.group)) continue;
    placed.add(tab.group);
    ordered.push(...clean.filter((t) => t.group === tab.group));
  }
  return { tabs: ordered, groups: (groups ?? []).filter((g) => placed.has(g.id)) };
}

function weight(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? Math.min(Math.max(value, 0.15), 8) : 1;
}

function intoCenter(panes: CompanionPane[]): CompanionPane[] {
  if (panes.every((p, i) => p.tabs.length === 0 || (i > 0 && p.region === "center"))) return panes;
  const columns = panes.filter((p) => p.region === "center").map((p) => p.column);
  let left = columns.length ? Math.min(...columns) : 0;
  let right = columns.length ? Math.max(...columns) : 0;
  const home = panes.find((p) => p.region === "center" && p.tabs.some((t) => t.key === MAIN_TAB))?.column ?? left;
  const moved = (p: CompanionPane): CompanionPane => ({ ...p, region: "center", column: p.region === "left" ? (left -= 1) : p.region === "bottom" ? home : (right += 1) });
  return panes.flatMap((p, i) => {
    const shifted = p.region === "center" ? p : moved(p);
    if (i === 0) return [{ ...p, region: "right" as const, tabs: [], active: CHAT_TAB }, ...(p.tabs.length ? [shifted] : [])];
    return [shifted];
  });
}

function fillSpace(panes: CompanionPane[]): void {
  const columns: number[][] = [];
  panes.forEach((p, i) => {
    if (p.region === "center") (columns[p.column] ??= []).push(i);
  });
  const filled = columns.filter(Boolean);
  for (const col of filled) {
    const sum = col.reduce((n, i) => n + panes[i].h, 0);
    for (const i of col) panes[i] = { ...panes[i], h: weight((panes[i].h * col.length) / sum) };
  }
  const sum = filled.reduce((n, col) => n + panes[col[0]].w, 0);
  for (const col of filled) {
    const w = weight((panes[col[0]].w * filled.length) / sum);
    for (const i of col) panes[i] = { ...panes[i], w };
  }
}

function tidy(panes: CompanionPane[], focus: number, open: boolean): Companion {
  const focused = panes[focus];
  let kept = intoCenter(panes).filter((p, i) => i === 0 || p.tabs.length > 0);
  const right = kept[0] ?? pane("right");
  kept = [{ ...right, region: "right" as const }, ...kept.slice(1)];
  if (!kept.some((p) => p.tabs.some((t) => t.key === MAIN_TAB))) {
    const center = kept.findIndex((p, i) => i > 0 && p.region === "center");
    if (center > 0) kept = kept.map((p, i) => (i === center ? { ...p, tabs: [MAIN, ...p.tabs] } : p));
    else kept = [...kept, pane("center", [MAIN], MAIN_TAB)];
  }
  const columns = [...new Set(kept.filter((p) => p.region === "center").map((p) => p.column))].sort((a, b) => a - b);
  const fixed = kept.map((p, i) => {
    const grouped = tidyGroups(p.tabs, p.groups);
    return {
      tabs: grouped.tabs,
      active: grouped.tabs.some((t) => t.key === p.active) || (i === 0 && p.active === CHAT_TAB) ? p.active : (grouped.tabs[0]?.key ?? CHAT_TAB),
      region: p.region,
      column: p.region === "center" ? columns.indexOf(p.column) : 0,
      w: weight(p.w),
      h: weight(p.h),
      ...(p.name ? { name: p.name } : {}),
      ...(grouped.groups.length ? { groups: grouped.groups } : {}),
    };
  });
  fillSpace(fixed);
  const focusKeys = new Set(focused?.tabs.map((t) => t.key) ?? []);
  const at = focusKeys.size ? fixed.findIndex((p) => p.tabs.some((t) => focusKeys.has(t.key))) : -1;
  const fallback = Math.min(Math.max(focus, 0), fixed.length - 1);
  const landed = at >= 0 ? at : fixed[fallback]?.region === "center" ? fallback : Math.max(fixed.findIndex((p) => p.tabs.some((t) => t.key === MAIN_TAB)), 0);
  return { panes: fixed, focus: landed, open: false };
}

export function normalize(state: Companion): Companion {
  return tidy(state.panes, state.focus, state.open);
}

function dropTab(panes: CompanionPane[], key: string): CompanionPane[] {
  return panes.map((p) => {
    const index = p.tabs.findIndex((t) => t.key === key);
    if (index < 0) return p;
    const tabs = p.tabs.filter((t) => t.key !== key);
    const active = p.active === key ? (tabs[index] ?? tabs[index - 1])?.key ?? CHAT_TAB : p.active;
    return { ...p, tabs, active };
  });
}

function besideActiveIndex(pane: CompanionPane): number {
  const at = pane.tabs.findIndex((t) => t.key === pane.active);
  if (at < 0) return pane.tabs.length;
  const group = pane.tabs[at].group;
  if (!group) return at + 1;
  let end = at;
  while (end + 1 < pane.tabs.length && pane.tabs[end + 1].group === group) end += 1;
  return end + 1;
}

export function openTab(state: Companion, tab: CompanionTab, target?: number): Companion {
  const at = paneOf(state, tab.key);
  if (at >= 0) {
    const panes = state.panes.map((p, i) => (i === at ? { ...p, tabs: p.tabs.map((t) => (t.key === tab.key ? { ...t, title: tab.title ?? t.title } : t)), active: tab.key } : p));
    return tidy(panes, at, state.open || state.panes[at].region !== "center");
  }
  const into = Math.min(Math.max(target ?? state.focus, 0), state.panes.length - 1);
  let panes = state.panes.map((p, i) => {
    if (i !== into) return p;
    const tabs = [...p.tabs];
    tabs.splice(besideActiveIndex(p), 0, tab);
    return { ...p, tabs, active: tab.key };
  });
  while (allTabs({ ...state, panes }).length > MAX_TABS) {
    const oldest = allTabs({ ...state, panes }).find((t) => t.key !== tab.key && t.key !== MAIN_TAB);
    if (!oldest) break;
    panes = dropTab(panes, oldest.key);
  }
  const intoRegion = state.panes[into]?.region;
  return tidy(panes, into, state.open || intoRegion !== "center");
}

export function openInPlace(state: Companion, tab: CompanionTab): Companion {
  const columns = centerColumns(state).flat();
  let next = state;
  if (columns.length > 1) {
    const holder = paneOf(state, tab.key);
    const into = holder >= 0 && columns.includes(holder) ? holder : columns.includes(state.focus) ? state.focus : columns[0];
    next = collapsePanes(state, columns.filter((i) => i !== into), into);
  }
  if (paneOf(next, tab.key) >= 0) return openTab(next, tab);
  const target = centerColumns(next).flat()[0] ?? centerIndex(next);
  const pane = next.panes[target];
  if (!pane || !pane.active || pane.active === MAIN_TAB || !pane.tabs.some((t) => t.key === pane.active)) return openTab(next, tab, target);
  const panes = next.panes.map((p, i) => (i === target ? { ...p, tabs: p.tabs.map((t) => (t.key === p.active ? { ...tab, ...(t.group ? { group: t.group } : {}) } : t)), active: tab.key } : p));
  return tidy(panes, target, next.open);
}

export function closeTab(state: Companion, key: string): Companion {
  if (key === MAIN_TAB) return state;
  const at = paneOf(state, key);
  if (at < 0) return state;
  return tidy(dropTab(state.panes, key), state.focus, state.open);
}

export function showTab(state: Companion, index: number, key: string): Companion {
  const target = state.panes[index];
  if (!target || !(target.tabs.some((t) => t.key === key) || (index === 0 && key === CHAT_TAB))) return state;
  if (target.active === key && state.focus === index) return state;
  const group = target.tabs.find((t) => t.key === key)?.group;
  return { ...state, panes: state.panes.map((p, i) => (i === index ? { ...p, active: key, ...(group && p.groups ? { groups: p.groups.map((g) => (g.id === group ? { ...g, collapsed: false } : g)) } : {}) } : p)), focus: index };
}

export function showMain(state: Companion): Companion {
  const at = paneOf(state, MAIN_TAB);
  return at < 0 ? state : showTab(state, at, MAIN_TAB);
}

export function rehomeHiddenMain(state: Companion): Companion {
  const at = paneOf(state, MAIN_TAB);
  if (at < 0) return state;
  const holder = state.panes[at];
  if (holder.tabs.length !== 1) return state;
  const other = state.panes.findIndex((p, i) => i !== at && p.region === "center" && p.tabs.length > 0);
  if (other < 0) return state;
  const targetActive = state.panes[other].active;
  const panes = state.panes.map((p, i) =>
    i === at ? { ...p, tabs: [] } : i === other ? { ...p, tabs: [MAIN, ...p.tabs], active: targetActive } : p,
  );
  const nextFocus = state.focus === at ? other : state.focus;
  return tidy(panes, nextFocus, state.open);
}

export function centerTabsCount(state: Companion, includeMain = false): number {
  return state.panes.reduce((n, p) => n + (p.region === "center" ? p.tabs.filter((t) => includeMain || t.key !== MAIN_TAB).length : 0), 0);
}

export function moveTab(state: Companion, key: string, index: number, position?: number, region?: DockRegion, column?: number): Companion {
  const from = paneOf(state, key);
  if (from < 0) return state;
  const source = state.panes[from];
  const tab = source.tabs.find((t) => t.key === key)!;
  const opening = index >= state.panes.length;
  if (!opening && from === index && position === undefined) return showTab(state, index, key);
  const intoRegion = opening ? (region ?? source.region) : state.panes[index].region;
  if (key === MAIN_TAB && intoRegion !== "center") return state;
  const emptiesSource = from > 0 && source.tabs.length === 1;
  const oldPos = from === index ? source.tabs.findIndex((t) => t.key === key) : -1;
  const targetPos = position !== undefined && oldPos >= 0 && oldPos < position ? position - 1 : position;
  const sameSpot = intoRegion === source.region && (intoRegion !== "center" || (column ?? source.column) === source.column);
  if (opening && emptiesSource && sameSpot && intoRegion !== "center") return state;
  if (opening && state.panes.length >= MAX_PANES && !emptiesSource) return state;
  let panes = dropTab(state.panes, key);
  let into = index;
  if (opening) {
    const fresh = pane(intoRegion, [], CHAT_TAB, intoRegion === "center" ? (column ?? source.column + 0.5) : 0);
    if (intoRegion === "center" && column === undefined) {
      panes = [...panes.slice(0, from + 1), fresh, ...panes.slice(from + 1)];
      into = from + 1;
    } else {
      panes = [...panes, fresh];
      into = panes.length - 1;
    }
  }
  panes = panes.map((p, i) => {
    if (i !== into) return p;
    const tabs = [...p.tabs];
    const at = Math.min(Math.max(targetPos ?? besideActiveIndex(p), 0), tabs.length);
    const left = tabs[at - 1]?.group;
    const right = tabs[at]?.group;
    const stays = !!tab.group && from === into && (left === tab.group || right === tab.group);
    const joins = left && left === right ? left : stays ? tab.group : undefined;
    tabs.splice(at, 0, joins ? { ...tab, group: joins } : ungrouped(tab));
    const groups = p.groups?.map((g) => (g.id === joins && g.collapsed ? { ...g, collapsed: false } : g));
    return { ...p, tabs, active: key, ...(groups ? { groups } : {}) };
  });
  const landedRegion = panes[into].region;
  const result = tidy(panes, into, state.open || landedRegion !== "center");
  const landed = paneOf(result, key);
  return { ...result, focus: landed < 0 ? result.focus : landed };
}

export function splitTab(state: Companion, key: string, dir: SplitDir = "right"): Companion {
  const from = paneOf(state, key);
  if (from < 0) return state;
  const source = state.panes[from];
  if (source.region !== "center") return moveTab(state, key, state.panes.length);
  if (source.tabs.length === 1) return state;
  return moveTab(state, key, state.panes.length, undefined, "center", dir === "right" ? source.column + 0.5 : source.column);
}

export type Beside = "left" | "right" | "down";

export function placeBeside(state: Companion, key: string, side: Beside, anchor: number = centerIndex(state)): Companion {
  const from = paneOf(state, key);
  const target = state.panes[anchor];
  if (from < 0 || key === MAIN_TAB || !target || target.region !== "center") return state;
  const stacked = state.panes.some((p, i) => i !== anchor && p.region === "center" && p.column === target.column);
  if (from === anchor && target.tabs.length < 2 && (side === "down" || !stacked)) return state;
  const column = side === "left" ? target.column - 0.5 : side === "right" ? target.column + 0.5 : target.column;
  return moveTab(state, key, state.panes.length, undefined, "center", column);
}

export function openBeside(state: Companion, tab: CompanionTab, side: Beside = "right", anchor: number = centerIndex(state)): Companion {
  const at = paneOf(state, tab.key);
  if (at >= 0 && at === anchor && state.panes[at].tabs.length > 1 && state.panes[at].active !== tab.key) return placeBeside(state, tab.key, side, anchor);
  if (at >= 0) return showTab(state, at, tab.key);
  const column = state.panes[anchor]?.column ?? 0;
  const next = side === "right" ? centerColumns(state).find((col) => state.panes[col[0]].column === column + 1) : undefined;
  if (next) return openTab(state, tab, next[0]);
  const staged = stageCompanionTab(state, tab);
  if (!staged || state.panes.length >= MAX_PANES) return openTab(state, tab, anchor);
  return placeBeside(staged, tab.key, side, anchor);
}

const CHAT_KINDS: readonly CompanionKind[] = ["agent", "channel", "room"];

export function openChatSplit(state: Companion, tab: CompanionTab, side: Beside = "right", anchor: number = centerIndex(state)): Companion {
  const at = paneOf(state, tab.key);
  if (at >= 0) return openBeside(state, tab, side, anchor);
  const pane = state.panes[anchor];
  if (side === "right" && pane && pane.region === "center") {
    const nextCol = centerColumns(state).find((col) => state.panes[col[0]].column === pane.column + 1);
    if (nextCol) {
      const nextPane = state.panes[nextCol[0]];
      const active = nextPane?.tabs.find((t) => t.key === nextPane.active);
      if (active && !CHAT_KINDS.includes(active.kind)) {
        const staged = stageCompanionTab(state, tab);
        if (staged && state.panes.length < MAX_PANES) return placeBeside(staged, tab.key, "right", anchor);
      }
    }
  }
  return openBeside(state, tab, side, anchor);
}

export function centerColumns(state: Companion): number[][] {
  const columns: number[][] = [];
  state.panes.forEach((p, i) => {
    if (p.region !== "center") return;
    (columns[p.column] ??= []).push(i);
  });
  return columns.filter(Boolean);
}

export function resizePanes(state: Companion, sizes: { index: number; w?: number; h?: number }[]): Companion {
  const byIndex = new Map(sizes.map((s) => [s.index, s]));
  return { ...state, panes: state.panes.map((p, i) => { const s = byIndex.get(i); return s ? { ...p, w: s.w === undefined ? p.w : weight(s.w), h: s.h === undefined ? p.h : weight(s.h) } : p; }) };
}

export function collapsePanes(state: Companion, fromIndices: number[], intoIndex: number): Companion {
  const target = state.panes[intoIndex];
  if (!target) return state;
  const sources = new Set(fromIndices.filter((i) => i !== intoIndex && i > 0 && state.panes[i]));
  if (sources.size === 0) return state;
  const ordered = [...sources].sort((a, b) => a - b);
  const movedTabs = ordered.flatMap((i) => state.panes[i].tabs);
  const existing = new Set(target.tabs.map((t) => t.key));
  const added = movedTabs.filter((t) => !existing.has(t.key));
  const knownGroups = new Set((target.groups ?? []).map((g) => g.id));
  const movedGroups = ordered.flatMap((i) => state.panes[i].groups ?? []).filter((g) => !knownGroups.has(g.id) && knownGroups.add(g.id));
  const groups = [...(target.groups ?? []), ...movedGroups];
  const alone = state.panes.every((p, i) => i === intoIndex || sources.has(i) || p.region !== target.region || p.tabs.length === 0);
  const panes = state.panes.map((p, i) => {
    if (sources.has(i)) return { ...p, tabs: [] };
    if (i === intoIndex) return { ...p, tabs: [...p.tabs, ...added], ...(groups.length ? { groups } : {}), ...(alone ? { w: 1, h: 1 } : {}) };
    return p;
  });
  return tidy(panes, intoIndex, state.open);
}

export function activeKey(state: Companion): string | null {
  const focused = state.panes[state.focus];
  return focused && focused.active !== CHAT_TAB && focused.tabs.some((t) => t.key === focused.active) ? focused.active : null;
}

export function cycleTab(state: Companion, delta: number): Companion {
  const focused = state.panes[state.focus];
  if (!focused) return state;
  const folded = new Set((focused.groups ?? []).filter((g) => g.collapsed).map((g) => g.id));
  const keys = [...(state.focus === 0 ? [CHAT_TAB] : []), ...focused.tabs.filter((t) => !t.group || !folded.has(t.group) || t.key === focused.active).map((t) => t.key)];
  if (keys.length < 2) return state;
  const at = Math.max(keys.indexOf(focused.active), 0);
  const next = keys[(at + delta + keys.length) % keys.length];
  return { ...state, open: state.open || focused.region !== "center", panes: state.panes.map((p, i) => (i === state.focus ? { ...p, active: next } : p)) };
}

export function focusPane(state: Companion, index: number): Companion {
  if (index < 0 || index >= state.panes.length || index === state.focus) return state;
  return { ...state, focus: index };
}

export function titleTab(state: Companion, key: string, title: string | null | undefined): Companion {
  const clean = cleanTitle(title);
  const at = paneOf(state, key);
  if (!clean || at < 0) return state;
  const tab = state.panes[at].tabs.find((t) => t.key === key)!;
  if (tab.title === clean) return state;
  return { ...state, panes: state.panes.map((p, i) => (i === at ? { ...p, tabs: p.tabs.map((t) => (t.key === key ? { ...t, title: clean } : t)) } : p)) };
}

export function hasTab(state: Companion, key: string): boolean {
  return paneOf(state, key) >= 0;
}

export function tabShown(state: Companion, key: string): boolean {
  const at = paneOf(state, key);
  if (at < 0) return false;
  const holder = state.panes[at];
  return holder.active === key && (holder.region === "center" || state.open);
}

export function tabLabel(tab: CompanionTab): string {
  if (tab.title) return tab.title;
  if (tab.kind === "view" && isViewId(tab.id)) return VIEW_LABELS[tab.id];
  const labels: Record<CompanionKind, string> = { main: "Main", view: "View", report: "Page", quest: "Task", browser: "Browser", terminal: "Terminal", patch: "Patch", agent: "Agent", channel: "Channel", thread: "Thread", agentbrowser: "Agent browser", web: "New tab", session: "Session", room: "Room" };
  return labels[tab.kind];
}

function readTabs(raw: unknown, seen: Set<string>): CompanionTab[] {
  const tabs: CompanionTab[] = [];
  const slots = new Set<string>();
  for (const item of Array.isArray(raw) ? raw : []) {
    if (!item || typeof item !== "object") continue;
    const { kind, id, title, target } = item as { kind?: unknown; id?: unknown; title?: unknown; target?: unknown };
    if (typeof kind !== "string" || !(COMPANION_KINDS as readonly string[]).includes(kind)) continue;
    if (kind === "patch" || kind === "session") continue;
    const tab = makeTab(kind as CompanionKind, typeof id === "string" ? id : null, typeof title === "string" ? title : null, typeof target === "string" ? target : null);
    if (!tab || seen.has(tab.key) || seen.size >= MAX_TABS) continue;
    if (tab.kind === "web" && tab.target) {
      if (slots.has(tab.target)) continue;
      slots.add(tab.target);
    }
    seen.add(tab.key);
    const group = (item as { group?: unknown }).group;
    tabs.push(tab.kind === "main" ? MAIN : typeof group === "string" && GROUP_ID.test(group) ? { ...tab, group } : tab);
  }
  return tabs;
}

export function companionForStorage(state: Companion): Companion {
  const panes = state.panes.map((p) => {
    const tabs = p.tabs.filter((tab) => tab.kind !== "patch" && tab.kind !== "session");
    return { ...p, tabs, active: tabs.some((tab) => tab.key === p.active) ? p.active : CHAT_TAB };
  });
  return tidy(panes, state.focus, state.open);
}

function readGroups(raw: unknown): TabGroup[] {
  const groups: TabGroup[] = [];
  for (const item of Array.isArray(raw) ? raw.slice(0, MAX_TABS) : []) {
    if (!item || typeof item !== "object") continue;
    const { id, name, color, collapsed } = item as { id?: unknown; name?: unknown; color?: unknown; collapsed?: unknown };
    if (typeof id !== "string" || !GROUP_ID.test(id) || groups.some((g) => g.id === id)) continue;
    groups.push({ id, name: cleanTitle(name)?.slice(0, 40) ?? null, color: (GROUP_COLORS as readonly unknown[]).includes(color) ? (color as GroupColor) : "teal", collapsed: collapsed === true });
  }
  return groups;
}

function isRegion(value: unknown): value is DockRegion {
  return typeof value === "string" && (DOCK_REGIONS as readonly string[]).includes(value);
}

export function readCompanion(raw: string | null): Companion {
  if (!raw) return EMPTY_COMPANION;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return EMPTY_COMPANION;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return EMPTY_COMPANION;
  const fields = parsed as { panes?: unknown; tabs?: unknown; active?: unknown; focus?: unknown; open?: unknown };
  const seen = new Set<string>();
  const rawPanes = Array.isArray(fields.panes) ? fields.panes.slice(0, MAX_PANES) : [{ tabs: fields.tabs, active: fields.active }];
  const panes = rawPanes.map((p) => {
    const item = p && typeof p === "object" ? (p as { tabs?: unknown; active?: unknown; region?: unknown; column?: unknown; w?: unknown; h?: unknown; name?: unknown; groups?: unknown }) : {};
    const region = isRegion(item.region) ? item.region : ("right" as const);
    const tabs = readTabs(item.tabs, seen).filter((tab) => tab.kind !== "main" || region === "center");
    return {
      tabs,
      active: typeof item.active === "string" ? item.active : CHAT_TAB,
      region,
      column: typeof item.column === "number" && Number.isFinite(item.column) ? item.column : 0,
      w: weight(item.w),
      h: weight(item.h),
      ...(cleanTitle(item.name) ? { name: cleanTitle(item.name) } : {}),
      groups: readGroups(item.groups),
    };
  });
  return tidy(panes, typeof fields.focus === "number" ? fields.focus : 0, fields.open === true);
}

export function renamePane(state: Companion, index: number, name: string | null): Companion {
  const target = state.panes[index];
  if (!target) return state;
  const clean = cleanTitle(name);
  if ((target.name ?? null) === clean) return state;
  return { ...state, panes: state.panes.map((p, i) => (i === index ? { ...p, name: clean } : p)) };
}

export function centerIndex(state: Companion): number {
  const focused = state.panes[state.focus];
  return focused && focused.region === "center" ? state.focus : Math.max(paneOf(state, MAIN_TAB), 0);
}

export function groupOf(state: Companion, key: string): TabGroup | null {
  const at = paneOf(state, key);
  if (at < 0) return null;
  const id = state.panes[at].tabs.find((t) => t.key === key)?.group;
  return (id && state.panes[at].groups?.find((g) => g.id === id)) || null;
}

function freshColor(groups: TabGroup[] | undefined): GroupColor {
  const used = new Set((groups ?? []).map((g) => g.color));
  return GROUP_COLORS.find((c) => !used.has(c)) ?? GROUP_COLORS[(groups?.length ?? 0) % GROUP_COLORS.length];
}

export function canGroup(state: Companion, key: string, target: string): boolean {
  return key !== target && key !== MAIN_TAB && target !== MAIN_TAB && paneOf(state, key) >= 0 && paneOf(state, target) >= 0;
}

export function groupWith(state: Companion, key: string, target: string): Companion {
  if (!canGroup(state, key, target)) return state;
  const into = paneOf(state, target);
  const holder = state.panes[into];
  const targetTab = holder.tabs.find((t) => t.key === target)!;
  const fresh = targetTab.group ? null : { id: randomId(), name: null, color: freshColor(holder.groups), collapsed: false };
  const id = targetTab.group ?? fresh!.id;
  const panes = state.panes.map((p, i) => {
    const tabs = p.tabs.filter((t) => t.key !== key).map((t) => (t.key === target ? { ...t, group: id } : t));
    if (i !== into) return { ...p, tabs, active: p.active === key ? (tabs[0]?.key ?? CHAT_TAB) : p.active };
    const last = tabs.reduce((end, t, n) => (t.group === id ? n : end), -1);
    const moved = { ...state.panes[paneOf(state, key)].tabs.find((t) => t.key === key)!, group: id };
    tabs.splice(last + 1, 0, moved);
    const groups = [...(p.groups ?? []).map((g) => (g.id === id ? { ...g, collapsed: false } : g)), ...(fresh ? [fresh] : [])];
    return { ...p, tabs, groups, active: key };
  });
  const result = tidy(panes, into, state.open);
  const landed = paneOf(result, key);
  return { ...result, focus: landed < 0 ? result.focus : landed };
}

export function newGroup(state: Companion, key: string): Companion {
  const at = paneOf(state, key);
  if (at < 0 || key === MAIN_TAB) return state;
  const holder = state.panes[at];
  const group: TabGroup = { id: randomId(), name: null, color: freshColor(holder.groups), collapsed: false };
  const tabs = holder.tabs.map((t) => (t.key === key ? { ...t, group: group.id } : t));
  return tidy(state.panes.map((p, i) => (i === at ? { ...p, tabs, groups: [...(p.groups ?? []), group] } : p)), state.focus, state.open);
}

export function ungroupTab(state: Companion, key: string): Companion {
  const at = paneOf(state, key);
  if (at < 0) return state;
  const holder = state.panes[at];
  const tab = holder.tabs.find((t) => t.key === key)!;
  if (!tab.group) return state;
  const rest = holder.tabs.filter((t) => t.key !== key);
  const last = rest.reduce((end, t, n) => (t.group === tab.group ? n : end), -1);
  const tabs = [...rest];
  tabs.splice(last >= 0 ? last + 1 : holder.tabs.indexOf(tab), 0, ungrouped(tab));
  return tidy(state.panes.map((p, i) => (i === at ? { ...p, tabs } : p)), state.focus, state.open);
}

export function dissolveGroup(state: Companion, id: string): Companion {
  return tidy(state.panes.map((p) => (p.groups?.some((g) => g.id === id) ? { ...p, tabs: p.tabs.map((t) => (t.group === id ? ungrouped(t) : t)), groups: p.groups.filter((g) => g.id !== id) } : p)), state.focus, state.open);
}

export function groupTabKeys(state: Companion, id: string): string[] {
  return allTabs(state).filter((t) => t.group === id).map((t) => t.key);
}

export function updateGroup(state: Companion, id: string, patch: Partial<Pick<TabGroup, "name" | "color" | "collapsed">>): Companion {
  const at = state.panes.findIndex((p) => p.groups?.some((g) => g.id === id));
  if (at < 0) return state;
  const holder = state.panes[at];
  const group = holder.groups!.find((g) => g.id === id)!;
  const next: TabGroup = {
    ...group,
    ...(patch.name !== undefined ? { name: cleanTitle(patch.name)?.slice(0, 40) ?? null } : {}),
    ...(patch.color && (GROUP_COLORS as readonly string[]).includes(patch.color) ? { color: patch.color } : {}),
    ...(patch.collapsed !== undefined ? { collapsed: patch.collapsed } : {}),
  };
  return { ...state, panes: state.panes.map((p, i) => (i === at ? { ...p, groups: p.groups!.map((g) => (g.id === id ? next : g)) } : p)) };
}

export interface SavedSplit {
  id: string;
  panes: CompanionPane[];
}

export const MAX_SAVED_SPLITS = 6;

export function splitsKey(userId: string | null, orgId?: string | null): string {
  return orgStorageKey("world.splits", userId, orgId);
}

export function snapshotSplit(state: Companion, id: string): SavedSplit | null {
  const centers = centerColumns(state).flat();
  if (centers.length < 2) return null;
  const panes = centers
    .map((i) => state.panes[i])
    .map((p) => ({ ...p, tabs: p.tabs.filter((t) => t.kind !== "patch" && t.key !== MAIN_TAB) }))
    .filter((p) => p.tabs.length > 0)
    .map((p) => ({ ...p, active: p.tabs.some((t) => t.key === p.active) ? p.active : p.tabs[0].key }));
  return panes.length >= 2 ? { id, panes } : null;
}

export function splitLabel(split: SavedSplit): string {
  return split.panes.map((p) => (p.tabs.find((t) => t.key === p.active) ?? p.tabs[0]).title ?? tabLabel(p.tabs.find((t) => t.key === p.active) ?? p.tabs[0])).join(" | ");
}

export function sameSplit(a: SavedSplit, b: SavedSplit): boolean {
  const keys = (s: SavedSplit) => s.panes.map((p) => p.tabs.map((t) => t.key).join(",")).join("|");
  return keys(a) === keys(b);
}

export function rememberSplit(list: SavedSplit[], split: SavedSplit | null): SavedSplit[] {
  if (!split) return list;
  return [split, ...list.filter((s) => !sameSplit(s, split))].slice(0, MAX_SAVED_SPLITS);
}

export function restoreSplit(state: Companion, split: SavedSplit): Companion {
  const wanted = new Set(split.panes.flatMap((p) => p.tabs.map((t) => t.key)));
  const live = new Map(allTabs(state).map((t) => [t.key, t]));
  const centers = new Set(centerColumns(state).flat());
  const leftovers = [...centers].flatMap((i) => state.panes[i].tabs).filter((t) => !wanted.has(t.key));
  const kept = state.panes
    .map((p, i) => ({ p, i }))
    .filter(({ i }) => !centers.has(i))
    .map(({ p }) => ({ ...p, tabs: p.tabs.filter((t) => !wanted.has(t.key)) }));
  const restored = split.panes.map((p, n) => {
    const tabs = p.tabs.map((t) => live.get(t.key) ?? t);
    const extra = n === 0 ? leftovers : [];
    return { ...p, region: "center" as DockRegion, tabs: [...tabs, ...extra], active: p.active };
  });
  const firstCenter = kept.length;
  return tidy([...kept, ...restored], firstCenter, state.open);
}

export function readSavedSplits(raw: string | null): SavedSplit[] {
  if (!raw) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const out: SavedSplit[] = [];
  for (const item of parsed.slice(0, MAX_SAVED_SPLITS)) {
    if (!item || typeof item !== "object") continue;
    const { id, panes } = item as { id?: unknown; panes?: unknown };
    if (typeof id !== "string" || !GROUP_ID.test(id) || !Array.isArray(panes)) continue;
    const seen = new Set<string>();
    const clean = panes.slice(0, MAX_PANES).map((p) => {
      const pane = p && typeof p === "object" ? (p as { tabs?: unknown; active?: unknown; column?: unknown; w?: unknown; h?: unknown; groups?: unknown }) : {};
      const tabs = readTabs(pane.tabs, seen).filter((t) => t.kind !== "main");
      return {
        tabs,
        active: typeof pane.active === "string" && tabs.some((t) => t.key === pane.active) ? pane.active : (tabs[0]?.key ?? CHAT_TAB),
        region: "center" as DockRegion,
        column: typeof pane.column === "number" && Number.isFinite(pane.column) ? pane.column : 0,
        w: weight(pane.w),
        h: weight(pane.h),
        groups: readGroups(pane.groups),
      };
    }).filter((p) => p.tabs.length > 0);
    if (clean.length >= 2) out.push({ id, panes: clean });
  }
  return out;
}
