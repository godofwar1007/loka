import { orgStorageKey } from "./org-storage.ts";
export type ViewTab = string;

export const MAX_VIEW_TABS = 12;

const VIEW = /^(chat|inbox|lists|pages|workspaces|browser|terminal|academy|quests|agents|quick|workshop|schedules|usage|feeds|history|changelog|marketplace|agent:[0-9a-f-]{36})$/;

export function isViewTab(value: unknown): value is ViewTab {
  return typeof value === "string" && VIEW.test(value);
}

export function viewTabsKey(userId: string | null, orgId?: string | null): string {
  return orgStorageKey("world.viewtabs", userId, orgId);
}

export function readViewTabs(raw: string | null): ViewTab[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return [...new Set(parsed.filter(isViewTab))].slice(-MAX_VIEW_TABS);
  } catch {
    return [];
  }
}

export function addViewTab(tabs: readonly ViewTab[], view: ViewTab): ViewTab[] {
  if (!isViewTab(view)) return [...tabs];
  if (tabs.includes(view)) return [...tabs];
  return [...tabs, view].slice(-MAX_VIEW_TABS);
}

export function closeViewTab(tabs: readonly ViewTab[], view: ViewTab, current: ViewTab | null): { tabs: ViewTab[]; next: ViewTab | null } {
  const at = tabs.indexOf(view);
  if (at < 0) return { tabs: [...tabs], next: current };
  const rest = tabs.filter((tab) => tab !== view);
  if (view !== current) return { tabs: rest, next: current };
  return { tabs: rest, next: rest[at] ?? rest[at - 1] ?? null };
}

export const OPEN_VIEW_EVENT = "world:open-view";

export function requestView(view: ViewTab) {
  window.dispatchEvent(new CustomEvent<ViewTab>(OPEN_VIEW_EVENT, { detail: view }));
}
