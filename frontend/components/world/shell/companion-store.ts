"use client";

import { useCallback, useDeferredValue, useEffect, useMemo, useReducer, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import type { AgentTabPlacement, AgentTabTarget } from "@/lib/agent-tabs";
import { parseAgentTabCommand } from "@/lib/agent-tabs";
import {
  activeKey,
  allTabs,
  canGroup,
  centerColumns,
  centerIndex,
  centerTabsCount,
  closeTab,
  companionForStorage,
  closeOrgScopedTabs,
  companionKey,
  cycleTab,
  EMPTY_COMPANION,
  groupTabKeys,
  groupWith,
  isViewId,
  MAIN_TAB,
  makeTab,
  makeThreadTab,
  makeViewTab,
  MAX_PANES,
  moveTab,
  newWebTab,
  openBeside,
  openTab,
  paneOf,
  placeBeside,
  readCompanion,
  readSavedSplits,
  rehomeHiddenMain,
  rememberSplit,
  showTab,
  snapshotSplit,
  splitsKey,
  stageCompanionTab,
  tabLabel,
  updateGroup,
  webSlot,
  type Beside,
  type Companion,
  type CompanionKind,
  type CompanionPane,
  type CompanionTab,
  type SavedSplit,
} from "@/lib/companion";
import {
  COMPANION_SOURCE_DRAG,
  COMPANION_SOURCE_EVENT,
  companionWebSource,
  type CompanionSource,
  type CompanionSourceEvent,
} from "../companion-source";
import { isDesktopApp } from "@/lib/desktop";
import type { LinkedMessage } from "../message-links";
import { OPEN_PATCH, type PatchPresentation } from "../ui-patch";
import { reportsApi, type ReportBrief } from "@/lib/reports";
import { scrollInlineWithin } from "@/lib/scroll";
import { isTabShortcut, matchShortcut, type TabShortcutId } from "@/lib/shortcuts";
import { readViewTabs, viewTabsKey } from "@/lib/view-tabs";
import type { WorldAgent, WorldEvent } from "@/lib/world";
import type { ConfirmRequest } from "../confirm-dialog";
import type { DockMenuAt, NewTabAt, TabGroupMenuAt, TabListAt } from "../dock-menu";
import type { Me } from "../hud";
import { isMac } from "../keycap";
import { useWorldEvent } from "../loka-client";
import { besideSide, focusCompanionTabButton, keepsAlive } from "./helpers";
import {
  PANE_SEP,
  TAB_DRAG,
  TAB_GROW_MS,
  TAB_OUT_MS,
  TAB_POP_HOLD_MS,
  TAB_RELEASE_MS,
  type CompanionSourceMenuState,
  type NavigationRequest,
  type PreparedCompanionSource,
} from "./types";

export interface CompanionStoreDeps {
  me: Me | null;
  initialMe: Me | null;
  activeScope: string | null;
  allAgents: WorldAgent[];
  tabbed: boolean;
  canWrite: boolean;
  cancelPendingNavigation: () => NavigationRequest;
  onStartTerminalTab: (device: string | null) => void;
  onRequestTerminalClose: () => boolean;
  onMessageJump: (link: LinkedMessage, tabKey: string, request: NavigationRequest) => void;
  onCloseAllWindows: () => void;
  onCloseWindow: () => void;
  onClearHostedWindowFlags: () => void;
  onClearViewFlag: (key: string) => void;
}

export function useCompanionStore(deps: CompanionStoreDeps) {
  const {
    me,
    initialMe,
    activeScope,
    allAgents,
    tabbed,
    canWrite,
    cancelPendingNavigation,
  } = deps;

  const callbacksRef = useRef({
    onStartTerminalTab: deps.onStartTerminalTab,
    onRequestTerminalClose: deps.onRequestTerminalClose,
    onMessageJump: deps.onMessageJump,
    onCloseAllWindows: deps.onCloseAllWindows,
    onCloseWindow: deps.onCloseWindow,
    onClearHostedWindowFlags: deps.onClearHostedWindowFlags,
    onClearViewFlag: deps.onClearViewFlag,
  });
  callbacksRef.current = {
    onStartTerminalTab: deps.onStartTerminalTab,
    onRequestTerminalClose: deps.onRequestTerminalClose,
    onMessageJump: deps.onMessageJump,
    onCloseAllWindows: deps.onCloseAllWindows,
    onCloseWindow: deps.onCloseWindow,
    onClearHostedWindowFlags: deps.onClearHostedWindowFlags,
    onClearViewFlag: deps.onClearViewFlag,
  };

  const companionStore = companionKey(me?.id ?? null, me?.org?.id ?? null);
  const viewStore = viewTabsKey(me?.id ?? null, me?.org?.id ?? null);
  const anonStore = !me?.id;
  const [renamingGroup, setRenamingGroup] = useState<number | null>(null);
  const [confirmRequest, setConfirmRequest] = useState<ConfirmRequest | null>(null);
  const [centerHosted, setCenterHosted] = useState(false);
  const resumed = useRef(false);
  const resumeMain = useRef(false);
  const viewRestored = useRef(false);
  const [restoreSettled, setRestoreSettled] = useState(false);
  const [companion, setCompanionState] = useState<Companion>(EMPTY_COMPANION);
  const companionRef = useRef(companion);
  companionRef.current = companion;

  const [liveTitles, setLiveTitles] = useState<Record<string, string>>({});
  const titleReporters = useRef(new Map<string, (title: string) => void>());
  const titleClears = useRef(new Map<string, number>());
  useEffect(() => {
    const clears = titleClears.current;
    return () => clears.forEach((id) => window.clearTimeout(id));
  }, []);
  const titleReporter = (key: string) => {
    let report = titleReporters.current.get(key);
    if (!report) {
      report = (title: string) => {
        const clean = title.replace(/\s+/g, " ").trim().slice(0, 80);
        const pending = titleClears.current.get(key);
        if (pending) window.clearTimeout(pending);
        titleClears.current.delete(key);
        const apply = () =>
          setLiveTitles((current) => {
            if ((current[key] ?? "") === clean) return current;
            const next = { ...current };
            if (clean) next[key] = clean;
            else delete next[key];
            return next;
          });
        if (clean) apply();
        else
          titleClears.current.set(
            key,
            window.setTimeout(() => {
              titleClears.current.delete(key);
              apply();
            }, 300),
          );
      };
      titleReporters.current.set(key, report);
    }
    return report;
  };

  const [paneHint, setPaneHint] = useState<{ pane: number; seq: number } | null>(null);
  const paneHintTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (paneHintTimer.current) window.clearTimeout(paneHintTimer.current);
    },
    [],
  );
  const hintPane = useCallback((pane: number) => {
    if (pane < 0) return;
    if (paneHintTimer.current) window.clearTimeout(paneHintTimer.current);
    setPaneHint((current) => ({ pane, seq: (current?.seq ?? 0) + 1 }));
    paneHintTimer.current = window.setTimeout(() => setPaneHint(null), 1200);
  }, []);

  const [savedSplits, setSavedSplits] = useState<SavedSplit[]>([]);
  const splitsStore = splitsKey(me?.id ?? initialMe?.id ?? null, me?.org?.id ?? initialMe?.org?.id ?? null);
  useEffect(() => {
    try {
      setSavedSplits(readSavedSplits(window.localStorage.getItem(splitsStore)));
    } catch {
      setSavedSplits([]);
    }
  }, [splitsStore]);
  const writeSplits = useCallback(
    (change: (list: SavedSplit[]) => SavedSplit[]) =>
      setSavedSplits((list) => {
        const next = change(list);
        try {
          window.localStorage.setItem(splitsStore, JSON.stringify(next));
        } catch {}
        return next;
      }),
    [splitsStore],
  );
  const stashSplit = useCallback(() => {
    const split = snapshotSplit(companionRef.current, Math.random().toString(16).slice(2, 10).padEnd(8, "0"));
    if (split) writeSplits((list) => rememberSplit(list, split));
  }, [writeSplits]);

  const prevPanesRef = useRef<CompanionPane[]>([]);
  const prevPaneIdsRef = useRef<string[]>([]);
  const nextPaneIdRef = useRef(0);
  const paneKeys = useMemo(() => {
    const used = new Set<string>();
    const prevPanes = prevPanesRef.current;
    const prevIds = prevPaneIdsRef.current;
    const ids: (string | undefined)[] = companion.panes.map(() => undefined);
    const pairs: { i: number; j: number; shared: number }[] = [];
    companion.panes.forEach((p, i) => {
      const keys = new Set(p.tabs.map((t) => t.key));
      prevPanes.forEach((candidate, j) => {
        if (candidate.region !== p.region || !prevIds[j]) return;
        const shared = candidate.tabs.reduce((n, t) => n + (keys.has(t.key) ? (t.key === MAIN_TAB ? 1 : 100) : 0), 0);
        if (shared > 0) pairs.push({ i, j, shared: shared + (candidate.active === p.active ? 100_000 : 0) });
      });
    });
    pairs.sort((a, b) => b.shared - a.shared || Math.abs(a.i - a.j) - Math.abs(b.i - b.j));
    for (const pair of pairs) {
      if (ids[pair.i] || used.has(prevIds[pair.j])) continue;
      ids[pair.i] = prevIds[pair.j];
      used.add(prevIds[pair.j]);
    }
    if (!ids[0] && prevIds[0] && !used.has(prevIds[0]) && companion.panes[0] && prevPanes[0]?.region === companion.panes[0].region) {
      ids[0] = prevIds[0];
      used.add(prevIds[0]);
    }
    return ids.map((id) => {
      if (id) return id;
      const fresh = `p-${++nextPaneIdRef.current}`;
      used.add(fresh);
      return fresh;
    });
  }, [companion.panes]);

  const prevColsRef = useRef<string[][]>([]);
  const prevColIdsRef = useRef<string[]>([]);
  const nextColIdRef = useRef(0);
  const centerCols = useMemo(() => centerColumns(companion), [companion]);
  const colKeys = useMemo(() => {
    const cols = centerCols.map((col) => col.map((i) => paneKeys[i] ?? ""));
    const prevCols = prevColsRef.current;
    const prevIds = prevColIdsRef.current;
    const used = new Set<string>();
    const ids: (string | undefined)[] = cols.map(() => undefined);
    const pairs: { i: number; j: number; shared: number }[] = [];
    cols.forEach((col, i) => {
      const keys = new Set(col);
      prevCols.forEach((candidate, j) => {
        if (!prevIds[j]) return;
        const shared = candidate.filter((k) => keys.has(k)).length;
        if (shared > 0) pairs.push({ i, j, shared });
      });
    });
    pairs.sort((a, b) => b.shared - a.shared || Math.abs(a.i - a.j) - Math.abs(b.i - b.j));
    for (const pair of pairs) {
      if (ids[pair.i] || used.has(prevIds[pair.j])) continue;
      ids[pair.i] = prevIds[pair.j];
      used.add(prevIds[pair.j]);
    }
    return ids.map((id) => {
      if (id) return id;
      const fresh = `c-${++nextColIdRef.current}`;
      used.add(fresh);
      return fresh;
    });
  }, [centerCols, paneKeys]);

  const tabSeenAt = useRef(new Map<string, number>());
  const tabSeenReady = useRef(false);
  const centerActive = companion.panes.map((p) => (p.region === "center" ? p.active : "")).join(PANE_SEP);
  const settledCenter = useDeferredValue(centerActive);
  const keptTabs = useRef<string[]>([]);
  const stripSwap = useRef(new Map<string | number, { at: number; key: string; keys: string[] }>());
  const dyingTabs = useRef(new Map<string, { tab: CompanionTab; pane: number }>());
  const [, bumpDying] = useReducer((n: number) => n + 1, 0);

  useEffect(() => {
    prevPanesRef.current = companion.panes;
    prevPaneIdsRef.current = paneKeys;
    prevColsRef.current = centerCols.map((col) => col.map((i) => paneKeys[i] ?? ""));
    prevColIdsRef.current = colKeys;
    tabSeenReady.current = true;
    const live = new Set(
      companion.panes.flatMap((p, i) => [
        ...p.tabs
          .filter((t) => {
            const group = t.group ? p.groups?.find((g) => g.id === t.group) : undefined;
            return !group?.collapsed || p.active === t.key;
          })
          .map((t) => `${paneKeys[i]}:${t.key}`),
      ]),
    );
    for (const place of tabSeenAt.current.keys()) if (!live.has(place)) tabSeenAt.current.delete(place);
  }, [companion.panes, paneKeys, centerCols, colKeys]);

  const tabScrollSig = companion.panes.map((p) => `${p.active ?? ""}:${p.tabs.map((t) => t.key).join(",")}`).join("|");
  const prevTabScrollSigRef = useRef("");
  useEffect(() => {
    const prevSig = prevTabScrollSigRef.current;
    prevTabScrollSigRef.current = tabScrollSig;
    if (!tabScrollSig) return;
    const smooth = Boolean(prevSig) && restoreSettled;
    const reveal = (smoothly: boolean) => {
      for (const tab of document.querySelectorAll<HTMLElement>('[role="tablist"] [role="tab"][aria-selected="true"]')) {
        const holder = tab.closest<HTMLElement>("[data-tab-shell]") ?? tab.parentElement ?? tab;
        if (getComputedStyle(holder).position === "absolute") continue;
        scrollInlineWithin(holder, { smooth: smoothly });
      }
    };
    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      raf2 = window.requestAnimationFrame(() => reveal(smooth));
    });
    const settled = prevSig ? window.setTimeout(() => reveal(smooth), TAB_GROW_MS) : 0;
    return () => {
      window.cancelAnimationFrame(raf1);
      window.cancelAnimationFrame(raf2);
      window.clearTimeout(settled);
    };
  }, [tabScrollSig, restoreSettled]);
  const hydratedStoreRef = useRef<string | null>(null);
  const hydratedScopeRef = useRef<string | null>(null);
  const lastPersistedRef = useRef<Companion | null>(null);
  useEffect(() => {
    const switchingStore = hydratedStoreRef.current !== null && hydratedStoreRef.current !== companionStore;
    if (switchingStore) {
      resumed.current = false;
      closedTabs.current = [];
      setLiveTitles({});
      setWebStarts({});
      setPatchPresentations({});
    }
    try {
      let loaded = readCompanion(window.localStorage.getItem(companionStore));
      const legacy = readViewTabs(window.localStorage.getItem(viewStore));
      if (legacy.length > 0) {
        const cols = centerColumns(loaded);
        const target = cols[0]?.[0] ?? centerIndex(loaded);
        for (const v of legacy) {
          const tab =
            v === "browser"
              ? makeTab("browser", null, "Browser")
              : v === "terminal"
                ? makeTab("terminal", null, "Terminal")
                : v.startsWith("agent:")
                  ? makeTab("agent", v.slice("agent:".length))
                  : isViewId(v)
                    ? makeViewTab(v)
                    : null;
          if (tab && paneOf(loaded, tab.key) < 0) loaded = openTab(loaded, tab, target);
        }
        loaded = rehomeHiddenMain(loaded);
        if (!anonStore) {
          window.localStorage.setItem(companionStore, JSON.stringify(companionForStorage(loaded)));
          window.localStorage.removeItem(viewStore);
        }
      }
      hydratedStoreRef.current = companionStore;
      hydratedScopeRef.current = activeScope;
      lastPersistedRef.current = loaded;
      setCompanionState(loaded);
      if (!resumed.current && !anonStore) {
        resumed.current = true;
        if (window.matchMedia("(min-width: 768px)").matches && centerTabsCount(loaded) > 0) setCenterHosted(true);
        else resumeMain.current = true;
      }
    } catch {
      hydratedStoreRef.current = companionStore;
      hydratedScopeRef.current = activeScope;
      lastPersistedRef.current = EMPTY_COMPANION;
      setCompanionState(EMPTY_COMPANION);
    }
  }, [companionStore, viewStore, anonStore, activeScope]);

  useEffect(() => {
    if (hydratedStoreRef.current !== companionStore || anonStore) return;
    if (lastPersistedRef.current === companion) return;
    const persist = () => {
      if (lastPersistedRef.current === companion) return;
      lastPersistedRef.current = companion;
      try {
        window.localStorage.setItem(companionStore, JSON.stringify(companionForStorage(companion)));
      } catch {}
    };
    const timer = window.setTimeout(persist, 150);
    window.addEventListener("pagehide", persist);
    window.addEventListener("blur", persist);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pagehide", persist);
      window.removeEventListener("blur", persist);
      persist();
    };
  }, [companion, companionStore, anonStore]);

  const changeCompanion = useCallback(
    (change: (current: Companion) => Companion) => setCompanionState(change),
    [],
  );

  const companionOrigin = useRef(false);
  useEffect(() => {
    const mark = (e: Event) => {
      companionOrigin.current = e.target instanceof Element && e.target.closest("[data-companion]") !== null;
    };
    window.addEventListener("pointerdown", mark, true);
    window.addEventListener("keydown", mark, true);
    return () => {
      window.removeEventListener("pointerdown", mark, true);
      window.removeEventListener("keydown", mark, true);
    };
  }, []);

  const openBesideRef = useRef<(kind: CompanionKind, id: string | null, title?: string | null) => boolean>(() => false);
  const [patchPresentations, setPatchPresentations] = useState<Record<string, { scope: string | null; presentation: PatchPresentation }>>({});
  useEffect(() => {
    const open = (event: Event) => {
      const patch = (event as CustomEvent<PatchPresentation>).detail;
      if (!patch || !openBesideRef.current("patch", patch.uploadId, patch.title)) return;
      setPatchPresentations((current) => ({ ...current, [patch.uploadId]: { scope: activeScope, presentation: patch } }));
      event.preventDefault();
    };
    window.addEventListener(OPEN_PATCH, open);
    return () => window.removeEventListener(OPEN_PATCH, open);
  }, [activeScope]);
  useEffect(() => {
    const live = new Set(companion.panes.flatMap((pane) => pane.tabs.filter((tab) => tab.kind === "patch" && tab.id).map((tab) => tab.id!)));
    setPatchPresentations((current) => {
      const entries = Object.entries(current).filter(([id, patch]) => live.has(id) && patch.scope === activeScope);
      return entries.length === Object.keys(current).length ? current : Object.fromEntries(entries);
    });
  }, [activeScope, companion]);
  const prevScopeRef = useRef<string | null>(activeScope);
  useEffect(() => {
    const prev = prevScopeRef.current;
    prevScopeRef.current = activeScope;
    setPatchPresentations({});
    if (prev !== null && prev !== activeScope) {
      closedTabs.current = [];
      setLiveTitles({});
      setWebStarts({});
      callbacksRef.current.onCloseAllWindows();
      if (hydratedScopeRef.current !== activeScope) {
        changeCompanion(closeOrgScopedTabs);
      }
      return;
    }
    changeCompanion((current) => current.panes.flatMap((pane) => pane.tabs).filter((tab) => tab.kind === "patch").reduce((next, tab) => closeTab(next, tab.key), current));
  }, [activeScope, changeCompanion]);

  const [draggingTab, setDraggingTab] = useState<string | null>(null);
  const [reorderHint, setReorderHint] = useState<{ pane: number; position: number } | null>(null);
  const [groupHint, setGroupHint] = useState<string | null>(null);
  const [tabGroupMenu, setTabGroupMenu] = useState<TabGroupMenuAt | null>(null);
  useEffect(() => {
    if (!draggingTab) setReorderHint(null);
  }, [draggingTab]);

  const sourceDrag = useRef<PreparedCompanionSource | null>(null);
  const [sourceMenu, setSourceMenu] = useState<CompanionSourceMenuState | null>(null);
  const [tabList, setTabList] = useState<TabListAt | null>(null);
  const [webStarts, setWebStarts] = useState<Record<string, string>>({});
  const webUrlsRef = useRef<Record<string, string>>({});
  const [dockMenu, setDockMenu] = useState<DockMenuAt | null>(null);
  const [newTabAt, setNewTabAt] = useState<NewTabAt | null>(null);
  const [tabLibrary, setTabLibrary] = useState<ReportBrief[]>([]);
  const tabLibraryOpen = newTabAt !== null;
  useEffect(() => {
    if (!tabLibraryOpen) return;
    let live = true;
    reportsApi
      .list({ limit: 40 })
      .then((list) => live && setTabLibrary([...list].filter((r) => !r.practice).sort((a, b) => b.updated_at.localeCompare(a.updated_at))))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [tabLibraryOpen]);

  const [dropHint, setDropHint] = useState<{ pane: number; zone: "here" | "left" | "right" | "down" } | null>(null);
  const closedTabs = useRef<CompanionTab[]>([]);
  const dockHostRef = useRef(false);
  const newTabReady = useRef(false);
  const tabShortcut = useRef<(action: TabShortcutId, newTab: () => void) => void>(() => {});
  const showMainTabRef = useRef(false);
  const questRoomInMainRef = useRef(false);
  const companionHostRef = useRef(false);
  const viewTabForWindowKeyRef = useRef<string | undefined>(undefined);
  const lastWindowSyncRef = useRef<RefObject<string>>({ current: "" });

  useEffect(() => {
    sourceDrag.current = null;
    setSourceMenu(null);
    setTabList(null);
    setWebStarts({});
  }, [activeScope]);

  useEffect(() => {
    const openCentered = () => setNewTabAt({ x: Math.max(16, window.innerWidth / 2 - 140), y: 72, pane: -1 });
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.defaultPrevented) return;
      const inside = e.target instanceof Element ? e.target : null;
      if (inside?.closest(".cm-editor, .xterm")) return;
      const bound = window.innerWidth >= 1024 && newTabReady.current ? matchShortcut(e, isMac()) : null;
      const action = isTabShortcut(bound) ? bound : null;
      if (action) {
        const typing = Boolean(inside?.closest("input, textarea, select, [contenteditable=true], .ProseMirror"));
        if (typing && !e.altKey && !e.shiftKey && action !== "newTab") return;
        e.preventDefault();
        tabShortcut.current(action, openCentered);
        return;
      }
      if (!e.altKey || e.code !== "KeyT" || !dockHostRef.current) return;
      if (inside?.closest("[data-companion]")) return;
      e.preventDefault();
      openCentered();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("world:new-tab", openCentered);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("world:new-tab", openCentered);
    };
  }, []);

  const prepareCompanionSource = (source: CompanionSource, state: Companion, onPlaced?: () => void): PreparedCompanionSource | null => {
    let tab: CompanionTab | null = null;
    let patch: PatchPresentation | undefined;
    let startUrl: string | undefined;
    let message: LinkedMessage | undefined;
    if (source.kind === "web") {
      if (!isDesktopApp()) return null;
      const web = companionWebSource(source.url, source.title);
      if (!web) return null;
      startUrl = web.url;
      tab = newWebTab(state, source.title ?? null);
    } else if (source.kind === "thread") {
      tab = makeThreadTab(source.scope, source.scopeId, source.rootId, source.title ?? null);
    } else if (source.kind === "message") {
      const link = source.link;
      if (link.task_id || link.room_kind) return null;
      message = link;
      if (link.agent_id) tab = makeTab("agent", link.agent_id, allAgents.find((agent) => agent.id === link.agent_id)?.name ?? link.author);
      else if (link.channel_id) tab = makeTab("channel", link.channel_id, link.channel_name);
    } else {
      tab = makeTab(source.kind, source.id, source.title ?? null, source.kind === "report" && source.canvas ? "canvas" : null);
      if (source.kind === "patch") patch = { uploadId: source.id, title: source.title, summary: source.summary };
    }
    if (!tab || !stageCompanionTab(state, tab)) return null;
    return { source, tab, ...(patch ? { patch } : {}), ...(startUrl ? { startUrl } : {}), ...(message ? { message } : {}), ...(onPlaced ? { onPlaced } : {}) };
  };

  const placePreparedSource = (prepared: PreparedCompanionSource, move: (state: Companion, key: string) => Companion | null) => {
    const prev = companionRef.current;
    const existing = paneOf(prev, prepared.tab.key);
    let landed = false;
    let landedPane = -1;
    flushSync(() =>
      changeCompanion((current) => {
        if (prepared.tab.kind === "web" && prepared.tab.target && allTabs(current).some((tab) => tab.key !== prepared.tab.key && tab.kind === "web" && tab.target === prepared.tab.target)) return current;
        const existed = paneOf(current, prepared.tab.key) >= 0;
        const staged = stageCompanionTab(current, prepared.tab);
        if (!staged) return current;
        const next = move(staged, prepared.tab.key);
        const at = next ? paneOf(next, prepared.tab.key) : -1;
        if (!next || (next === staged && !existed) || at < 0) return current;
        landed = true;
        landedPane = at;
        return rehomeHiddenMain(next);
      }),
    );
    if (!landed) return false;
    const isChatTab = prepared.tab.kind === "agent" || prepared.tab.kind === "channel" || prepared.tab.kind === "thread";
    if (isChatTab && existing >= 0 && landedPane >= 0 && centerColumns(prev).flat().length > 1) {
      hintPane(landedPane);
    }
    prepared.onPlaced?.();
    if (prepared.patch) setPatchPresentations((current) => ({ ...current, [prepared.patch!.uploadId]: { scope: activeScope, presentation: prepared.patch! } }));
    if (prepared.startUrl) setWebStarts((current) => ({ ...current, [prepared.tab.key]: prepared.startUrl! }));
    if (prepared.message) {
      const request = cancelPendingNavigation();
      callbacksRef.current.onMessageJump(prepared.message, prepared.tab.key, request);
    }
    focusCompanionTabButton(prepared.tab.key);
    return true;
  };

  useEffect(() => {
    const onSource = (event: Event) => {
      const detail = (event as CustomEvent<CompanionSourceEvent>).detail;
      if (!detail) return;
      if (detail.type === "end") {
        sourceDrag.current = null;
        setDraggingTab(null);
        setDropHint(null);
        return;
      }
      if (!dockHostRef.current) return;
      const prepared = prepareCompanionSource(detail.source, companionRef.current, detail.onPlaced);
      if (!prepared) return;
      event.preventDefault();
      if (detail.type === "open") {
        placePreparedSource(prepared, (state, key) => (detail.center ? moveTab(state, key, centerIndex(state)) : placeBeside(state, key, besideSide())));
        return;
      }
      if (detail.type === "drag") {
        sourceDrag.current = prepared;
        window.requestAnimationFrame(() => {
          if (sourceDrag.current !== prepared) return;
          setDraggingTab(prepared.tab.key);
          setDropHint(null);
        });
        return;
      }
      const holder = detail.trigger.closest<HTMLElement>("[data-companion-pane]");
      const value = Number(holder?.dataset.companionPane);
      const pane = Number.isInteger(value) && companionRef.current.panes[value] ? value : centerIndex(companionRef.current);
      setSourceMenu({ at: { x: detail.x, y: detail.y, pane, trigger: detail.trigger, canHere: true, canCenter: true }, prepared });
    };
    const onDragEnd = () => {
      if (!sourceDrag.current) return;
      sourceDrag.current = null;
      setDraggingTab(null);
      setDropHint(null);
    };
    window.addEventListener(COMPANION_SOURCE_EVENT, onSource);
    window.addEventListener("dragend", onDragEnd, true);
    return () => {
      window.removeEventListener(COMPANION_SOURCE_EVENT, onSource);
      window.removeEventListener("dragend", onDragEnd, true);
    };
  });

  const moveForPlacement = (state: Companion, key: string, placement: AgentTabPlacement | undefined): Companion => {
    if (placement === "left" || placement === "split_left") return placeBeside(state, key, "left");
    if (placement === "right" || placement === "split_right") return placeBeside(state, key, "right");
    if (placement === "bottom" || placement === "split_down") return placeBeside(state, key, "down");
    return moveTab(state, key, placement === "center" ? centerIndex(state) : state.focus);
  };

  const preparedAgentTarget = (target: AgentTabTarget, state: Companion): PreparedCompanionSource | null => {
    if (target.kind === "report" || target.kind === "quest" || target.kind === "agent" || target.kind === "channel") return prepareCompanionSource({ kind: target.kind, id: target.id!, title: target.title }, state);
    if (target.kind === "patch") return prepareCompanionSource({ kind: "patch", id: target.id!, title: target.title ?? "Git patch", summary: target.summary ?? "" }, state);
    if (target.kind === "web") return prepareCompanionSource({ kind: "web", url: target.url!, title: target.title }, state);
    let tab: CompanionTab | null = null;
    if (target.kind === "agentbrowser") tab = allAgents.some((agent) => agent.id === target.id) ? makeTab("agentbrowser", target.id!, target.title ?? null) : null;
    else if (target.kind === "terminal") tab = makeTab("terminal", null, "Terminal");
    else if (target.kind === "browser") tab = makeTab("browser", null, target.title ?? null);
    else if (target.kind === "marketplace") tab = makeViewTab("marketplace");
    if (!tab || !stageCompanionTab(state, tab)) return null;
    return target.kind === "terminal" ? { tab, onPlaced: () => callbacksRef.current.onStartTerminalTab(target.id ?? null) } : { tab };
  };

  const existingAgentTargetKey = (target: AgentTabTarget, state: Companion): string | null => {
    if (target.kind === "tab") return target.id && paneOf(state, target.id) >= 0 ? target.id : null;
    const kind = target.kind;
    if (kind === "marketplace") {
      const key = makeViewTab("marketplace").key;
      return paneOf(state, key) >= 0 ? key : null;
    }
    if (kind === "web") {
      const matches = allTabs(state).filter((tab) => tab.kind === "web" && target.title && tab.title === target.title);
      return matches.length === 1 ? matches[0].key : null;
    }
    const tab = makeTab(kind, target.id ?? null, target.title ?? null);
    return tab && paneOf(state, tab.key) >= 0 ? tab.key : null;
  };

  const openWithPaneHint = (tab: CompanionTab, _fromPane: number | undefined, apply: (current: Companion) => Companion) => {
    const prev = companionRef.current;
    const existing = paneOf(prev, tab.key);
    changeCompanion((c) => rehomeHiddenMain(apply(c)));
    const isChatTab = tab.kind === "agent" || tab.kind === "channel" || tab.kind === "thread";
    if (isChatTab && existing >= 0) {
      const next = rehomeHiddenMain(apply(prev));
      const landed = paneOf(next, tab.key);
      if (landed >= 0 && centerColumns(prev).flat().length > 1) {
        hintPane(landed);
      }
    }
  };

  const openTabHere = (tab: CompanionTab | null, pane?: number) => {
    if (!tab) return;
    cancelPendingNavigation();
    if (tabbed && (pane === undefined || pane < 0 || companionRef.current.panes[pane]?.region === "center")) {
      setCenterHosted(true);
    }
    openWithPaneHint(tab, pane, (current) => openTab(current, tab, pane !== undefined && pane >= 0 ? pane : centerIndex(current)));
  };

  const paneSelections = useRef(new Map<string, { id: string; collection: "reports" }>());
  const paneSelection = (id: string) => {
    const known = paneSelections.current.get(id);
    if (known) return known;
    const made = { id, collection: "reports" as const };
    paneSelections.current.set(id, made);
    return made;
  };

  const canCloseTab = (state: Companion, key: string): boolean => {
    if (key === MAIN_TAB) return questRoomInMainRef.current;
    const at = paneOf(state, key);
    if (at < 0) return false;
    if (!canWrite || state.panes[at].region !== "center") return true;
    return centerTabsCount(state, showMainTabRef.current) > 1;
  };

  const closableTabKeys = (state: Companion, keys: string[]): string[] => {
    const targets = keys.filter((k) => k !== MAIN_TAB && paneOf(state, k) >= 0);
    if (!canWrite) return targets;
    let next = state;
    const allowed: string[] = [];
    for (const k of targets) {
      const at = paneOf(next, k);
      if (at < 0) continue;
      if (next.panes[at].region === "center" && centerTabsCount(next, showMainTabRef.current) <= 1) continue;
      allowed.push(k);
      next = closeTab(next, k);
    }
    return allowed;
  };

  const canCloseAllTabs = (state: Companion, keys: string[]): boolean => {
    if (!keys.length) return false;
    if (keys.length === 1 && keys[0] === MAIN_TAB) return questRoomInMainRef.current;
    const targets = keys.filter((k) => k !== MAIN_TAB);
    if (!targets.length) return false;
    if (!canWrite) return true;
    let next = state;
    for (const k of targets) next = closeTab(next, k);
    const hadCenter = targets.some((k) => {
      const at = paneOf(state, k);
      return at >= 0 && state.panes[at].region === "center";
    });
    return !hadCenter || centerTabsCount(next, showMainTabRef.current) > 0;
  };

  const closeCompanionTabs = (keys: string[]) => {
    const targets = closableTabKeys(companionRef.current, keys);
    if (!targets.length) return;
    const all = allTabs(companionRef.current);
    const closingList = targets.map((k) => all.find((t) => t.key === k)).filter((t): t is CompanionTab => Boolean(t));
    for (const closing of closingList) {
      if (closing.kind !== "patch") closedTabs.current = [...closedTabs.current.filter((t) => t.key !== closing.key), closing].slice(-12);
    }
    const current = companionRef.current;
    for (const closing of closingList) {
      if (keepsAlive(closing) && keptTabs.current.includes(closing.key)) dyingTabs.current.set(closing.key, { tab: closing, pane: paneOf(current, closing.key) });
    }
    if (dyingTabs.current.size) {
      window.setTimeout(() => {
        for (const k of targets) dyingTabs.current.delete(k);
        bumpDying();
      }, TAB_RELEASE_MS);
    }
    keptTabs.current = keptTabs.current.filter((k) => !targets.includes(k));
    for (const k of targets) {
      const pending = titleClears.current.get(k);
      if (pending) {
        window.clearTimeout(pending);
        titleClears.current.delete(k);
      }
    }
    setLiveTitles((cur) => {
      let changed = false;
      const copy = { ...cur };
      for (const k of targets) {
        if (k in copy) {
          delete copy[k];
          changed = true;
        }
      }
      return changed ? copy : cur;
    });
    let next = current;
    for (const k of targets) next = closeTab(next, k);
    if (!showMainTabRef.current) next = rehomeHiddenMain(next);
    const nextCenterCount = centerTabsCount(next, showMainTabRef.current);
    changeCompanion(() => next);
    setWebStarts((cur) => {
      const copy = { ...cur };
      let changed = false;
      for (const k of targets) {
        if (k in copy) {
          delete copy[k];
          changed = true;
        }
      }
      return changed ? copy : cur;
    });
    for (const closing of closingList) {
      if (closing.kind === "web" && isDesktopApp()) {
        const slot = webSlot(closing);
        if (slot !== null) void import("@/lib/desktop").then((m) => m.browserApi.close(slot)).catch(() => {});
      }
      if (closing.kind === "browser" && isDesktopApp()) void import("@/lib/desktop").then((m) => m.browserApi.close(0)).catch(() => {});
      if (closing.key.startsWith("patch:")) {
        const id = closing.key.slice(6);
        setPatchPresentations((cur) => {
          if (!(id in cur)) return cur;
          const copy = { ...cur };
          delete copy[id];
          return copy;
        });
      }
    }
    if (nextCenterCount === 0 && companionHostRef.current) {
      callbacksRef.current.onCloseAllWindows();
      return;
    }
    if (nextCenterCount > 0 && companionHostRef.current) setCenterHosted(true);
    const activeWindowTab = viewTabForWindowKeyRef.current;
    if (activeWindowTab && targets.includes(activeWindowTab)) {
      lastWindowSyncRef.current.current = "";
      if (nextCenterCount > 0 && companionHostRef.current) callbacksRef.current.onClearHostedWindowFlags();
      else callbacksRef.current.onClearViewFlag(activeWindowTab);
    }
  };

  const animateTabsOut = (shells: HTMLElement[], commit: () => void) => {
    if (!shells.length || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      commit();
      return;
    }
    const closingViews = new Set<HTMLElement>();
    for (const shell of shells) {
      shell.dataset.closing = shell.nextElementSibling ? "gap" : "end";
      if (shell.querySelector('[role="tab"][aria-selected="true"]')) {
        const body = shell.closest('[role="tablist"]')?.nextElementSibling;
        if (body instanceof HTMLElement && body.dataset.companionBody !== undefined) {
          const activeView = body.querySelector<HTMLElement>(":scope > [data-companion-active]");
          if (activeView) {
            activeView.dataset.closing = "";
            closingViews.add(activeView);
          }
        }
      }
    }
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      commit();
      window.setTimeout(() => {
        for (const view of closingViews) {
          if (view.isConnected) delete view.dataset.closing;
        }
        for (const shell of shells) {
          if (shell.isConnected) delete shell.dataset.closing;
        }
      }, 250);
    };
    const lead = shells[0];
    const ended = (e: AnimationEvent) => {
      if (e.target !== lead || (e.animationName !== "w-tab-out" && e.animationName !== "w-tab-out-last")) return;
      lead.removeEventListener("animationend", ended);
      finish();
    };
    lead.addEventListener("animationend", ended);
    window.setTimeout(finish, TAB_OUT_MS + 80);
  };

  const tabShellsFor = (keys: string[], scope: ParentNode = document) =>
    keys
      .filter((k) => k !== MAIN_TAB)
      .map((k) => scope.querySelector(`[data-companion-tab="${CSS.escape(k)}"]`)?.closest<HTMLElement>("[data-tab-shell]") ?? null)
      .filter((el): el is HTMLElement => el !== null && el.dataset.closing === undefined);

  const closeTabSet = (keys: string[]) => {
    const handedOver = keys.includes("terminal") && callbacksRef.current.onRequestTerminalClose();
    const rest = handedOver ? keys.filter((k) => k !== "terminal") : keys;
    if (rest.length) animateTabsOut(tabShellsFor(rest), () => closeCompanionTabs(rest));
  };

  const shutTab = (from: Element, key: string) => {
    if (!canCloseTab(companionRef.current, key)) return;
    if (key === "terminal" && callbacksRef.current.onRequestTerminalClose()) return;
    const shell = from.closest<HTMLElement>("[data-tab-shell]");
    if (!shell || key === MAIN_TAB) {
      if (key === MAIN_TAB) callbacksRef.current.onCloseWindow();
      else closeCompanionTabs([key]);
      return;
    }
    if (shell.dataset.closing !== undefined) return;
    animateTabsOut([shell], () => closeCompanionTabs([key]));
  };

  const closeCompanionTab = (key: string) => {
    if (!canCloseTab(companionRef.current, key)) return;
    if (key === MAIN_TAB) {
      callbacksRef.current.onCloseWindow();
      return;
    }
    const target = document.querySelector(`[data-companion-tab="${CSS.escape(key)}"]`);
    if (target) {
      shutTab(target, key);
      return;
    }
    closeTabSet([key]);
  };

  useWorldEvent(
    useCallback(
      (event: WorldEvent) => {
        if (event.type !== "tabs.manage" || event.replayed || document.hidden || !document.hasFocus() || !dockHostRef.current || !me?.id) return;
        const command = parseAgentTabCommand(event.payload, me.id, String(event.payload.org_id ?? ""));
        if (!command) return;
        const state = companionRef.current;
        if (command.action === "list") {
          const entries = allTabs(state).map((tab) => ({ key: tab.key, label: tabLabel(tab) }));
          setTabList({ x: window.innerWidth / 2, y: Math.min(96, window.innerHeight / 4), trigger: document.activeElement instanceof HTMLElement ? document.activeElement : null, entries });
          return;
        }
        const target = command.target!;
        if (command.action === "open") {
          const prepared = preparedAgentTarget(target, state);
          if (prepared) placePreparedSource(prepared, (current, key) => moveForPlacement(current, key, command.placement ?? "center"));
          return;
        }
        const key = existingAgentTargetKey(target, state);
        if (!key) return;
        if (command.action === "focus") {
          const pane = paneOf(state, key);
          if (pane >= 0)
            changeCompanion((current) => {
              const at = paneOf(current, key);
              if (at < 0) return current;
              return showTab(current, at, key);
            });
          focusCompanionTabButton(key);
          return;
        }
        if (key === MAIN_TAB) return;
        if (command.action === "close") {
          if (key !== "terminal") closeCompanionTab(key);
          else if (canCloseTab(state, key)) animateTabsOut(tabShellsFor([key]), () => closeCompanionTabs([key]));
          return;
        }
        changeCompanion((current) => moveForPlacement(current, key, command.placement));
      },
      [me?.id, activeScope, allAgents],
    ),
  );

  const visiblePaneTabs = (p: CompanionPane) => p.tabs.filter((t) => t.key !== MAIN_TAB || showMainTabRef.current);
  const splitTabTo = (key: string, side: Beside) => changeCompanion((c) => rehomeHiddenMain(placeBeside(c, key, side, paneOf(c, key))));
  const openDockMenu = (key: string, x: number, y: number) => {
    const from = paneOf(companion, key);
    const pane = companion.panes[from];
    if (!pane) return;
    const tab = pane.tabs.find((t) => t.key === key);
    const stacked = companion.panes.some((p, i) => i !== from && p.region === "center" && p.column === pane.column);
    const canSplit = key !== MAIN_TAB && (companion.panes.length < MAX_PANES || visiblePaneTabs(pane).length < 2) && (visiblePaneTabs(pane).length >= 2 || stacked);
    setDockMenu({ x, y, key, grouped: Boolean(tab?.group), main: tab?.kind === "agent" && tab.id ? tab.id : null, canSplit, canClose: canCloseTab(companion, key) });
  };
  const dockKeys = (e: React.KeyboardEvent): boolean => {
    const mod = e.metaKey || e.ctrlKey;
    const key = activeKey(companion);
    if (mod && e.altKey && key && (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "ArrowDown")) {
      e.preventDefault();
      splitTabTo(key, e.key === "ArrowLeft" ? "left" : e.key === "ArrowDown" ? "down" : "right");
      return true;
    }
    if (mod && e.altKey && e.code === "KeyT") {
      e.preventDefault();
      const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
      setNewTabAt({ x: box.left + 16, y: box.top + 48, pane: companion.focus });
      return true;
    }
    const bound = matchShortcut(e.nativeEvent, isMac());
    if (bound === "reopenTab" || bound === "closeTab") {
      e.preventDefault();
      tabShortcut.current(bound, () => {});
      return true;
    }
    if (e.ctrlKey && !e.metaKey && e.key === "Tab") {
      e.preventDefault();
      changeCompanion((c) => cycleTab(c, e.shiftKey ? -1 : 1));
      return true;
    }
    if (mod && e.altKey && e.code === "Backslash" && key) {
      e.preventDefault();
      const from = paneOf(companion, key);
      const pane = companion.panes[from];
      if (!pane || visiblePaneTabs(pane).length < 2) return true;
      splitTabTo(key, e.shiftKey ? "down" : "right");
      return true;
    }
    return false;
  };

  const closeGroup = (index: number) => {
    const group = companion.panes[index];
    if (!group) return;
    const keys = visiblePaneTabs(group).map((t) => t.key);
    if (!canCloseAllTabs(companion, keys)) return;
    const shut = () => {
      if (keys.length === 1 && keys[0] === MAIN_TAB) {
        callbacksRef.current.onCloseWindow();
        return;
      }
      closeTabSet(keys);
    };
    if (keys.length === 1) return shut();
    setConfirmRequest({
      title: group.name ? `Close the ${group.name} group?` : "Close this group?",
      body: `Its ${keys.length} tabs close. You can open any of them again from the sidebar or the + button.`,
      confirm: "Close group",
      cancel: "Keep it",
      danger: true,
      onConfirm: shut,
    });
  };

  const tabEntering = (groupKey: string | number, tabKey: string, within = TAB_GROW_MS) => {
    const place = `${groupKey}:${tabKey}`;
    const seen = tabSeenAt.current;
    const now = performance.now();
    if (!seen.has(place)) seen.set(place, tabSeenReady.current ? now : 0);
    return now - seen.get(place)! < within;
  };
  const dyingOf = (pane: number) => [...dyingTabs.current.values()].filter((d) => d.pane === pane && paneOf(companion, d.tab.key) < 0).map((d) => d.tab);
  const noteStrip = (groupKey: string | number, keys: string[]) => {
    const prev = stripSwap.current.get(groupKey);
    const now = performance.now();
    let at = prev?.at ?? -Infinity;
    let key = prev?.key ?? "";
    if (prev && prev.keys.join(PANE_SEP) !== keys.join(PANE_SEP)) {
      const added = keys.filter((k) => !prev.keys.includes(k));
      const removed = prev.keys.filter((k) => !keys.includes(k));
      if (added.length === 1 && removed.length === 1 && keys.indexOf(added[0]) === prev.keys.indexOf(removed[0])) {
        at = now;
        key = added[0];
        tabSeenAt.current.set(`${groupKey}:${added[0]}`, 0);
      }
    }
    stripSwap.current.set(groupKey, { at, key, keys });
    return now - at < TAB_POP_HOLD_MS ? key : null;
  };
  const swappedIn = (groupKey: string | number) => {
    const swap = stripSwap.current.get(groupKey);
    return swap && performance.now() - swap.at < TAB_POP_HOLD_MS ? swap.key : null;
  };

  const setGroupCollapsed = (id: string, collapsed: boolean, scope: ParentNode = document) => {
    if (!collapsed) {
      changeCompanion((c) => updateGroup(c, id, { collapsed: false }));
      return;
    }
    const pane = companionRef.current.panes.find((p) => p.groups?.some((g) => g.id === id));
    const visible = pane ? visiblePaneTabs(pane) : [];
    const current = pane ? (visible.some((t) => t.key === pane.active) ? pane.active : (visible[0]?.key ?? null)) : null;
    const keys = groupTabKeys(companionRef.current, id).filter((k) => k !== current);
    animateTabsOut(tabShellsFor(keys, scope), () => changeCompanion((c) => updateGroup(c, id, { collapsed: true })));
  };

  const completeTabDrop = (e: React.DragEvent, move: (state: Companion, key: string) => Companion | null) => {
    const key = e.dataTransfer.getData(TAB_DRAG);
    const prepared = e.dataTransfer.types.includes(COMPANION_SOURCE_DRAG) || !key ? sourceDrag.current : null;
    setGroupHint(null);
    setDraggingTab(null);
    setDropHint(null);
    setReorderHint(null);
    sourceDrag.current = null;
    if (!key && !prepared) return;
    e.preventDefault();
    e.stopPropagation();
    if (prepared) {
      placePreparedSource(prepared, move);
      return;
    }
    changeCompanion((current) => {
      const next = move(current, key);
      if (!next) return current;
      return showMainTabRef.current ? next : rehomeHiddenMain(next);
    });
  };
  const dropTab = (e: React.DragEvent, pane: number, position?: number) => {
    completeTabDrop(e, (current, key) => moveTab(current, key, pane, position));
  };
  const allowTabDrop = (e: React.DragEvent) => {
    const tab = e.dataTransfer.types.includes(TAB_DRAG);
    const source = sourceDrag.current !== null && (e.dataTransfer.types.includes(COMPANION_SOURCE_DRAG) || !tab);
    if (!tab && !source) return false;
    e.preventDefault();
    e.dataTransfer.dropEffect = source ? "copy" : "move";
    return true;
  };

  const syncRuntimeRefs = useCallback((opts: {
    showMainTab: boolean;
    questRoomInMain: boolean;
    companionHost: boolean;
    viewTabForWindowKey: string | undefined;
    lastWindowSync: RefObject<string>;
  }) => {
    showMainTabRef.current = opts.showMainTab;
    questRoomInMainRef.current = opts.questRoomInMain;
    companionHostRef.current = opts.companionHost;
    dockHostRef.current = opts.companionHost;
    viewTabForWindowKeyRef.current = opts.viewTabForWindowKey;
    lastWindowSyncRef.current = opts.lastWindowSync;
  }, []);

  const stableMethodsRef = useRef({
    prepareCompanionSource,
    placePreparedSource,
    openWithPaneHint,
    openTabHere,
    paneSelection,
    canCloseTab,
    closableTabKeys,
    canCloseAllTabs,
    closeCompanionTabs,
    closeTabSet,
    animateTabsOut,
    tabShellsFor,
    shutTab,
    closeCompanionTab,
    visiblePaneTabs,
    splitTabTo,
    openDockMenu,
    dockKeys,
    closeGroup,
    tabEntering,
    dyingOf,
    noteStrip,
    swappedIn,
    setGroupCollapsed,
    completeTabDrop,
    dropTab,
    allowTabDrop,
  });
  stableMethodsRef.current = {
    prepareCompanionSource,
    placePreparedSource,
    openWithPaneHint,
    openTabHere,
    paneSelection,
    canCloseTab,
    closableTabKeys,
    canCloseAllTabs,
    closeCompanionTabs,
    closeTabSet,
    animateTabsOut,
    tabShellsFor,
    shutTab,
    closeCompanionTab,
    visiblePaneTabs,
    splitTabTo,
    openDockMenu,
    dockKeys,
    closeGroup,
    tabEntering,
    dyingOf,
    noteStrip,
    swappedIn,
    setGroupCollapsed,
    completeTabDrop,
    dropTab,
    allowTabDrop,
  };
  const stableMethods = useMemo(
    () => ({
      prepareCompanionSource: (...args: Parameters<typeof prepareCompanionSource>) => stableMethodsRef.current.prepareCompanionSource(...args),
      placePreparedSource: (...args: Parameters<typeof placePreparedSource>) => stableMethodsRef.current.placePreparedSource(...args),
      openWithPaneHint: (...args: Parameters<typeof openWithPaneHint>) => stableMethodsRef.current.openWithPaneHint(...args),
      openTabHere: (...args: Parameters<typeof openTabHere>) => stableMethodsRef.current.openTabHere(...args),
      paneSelection: (...args: Parameters<typeof paneSelection>) => stableMethodsRef.current.paneSelection(...args),
      canCloseTab: (...args: Parameters<typeof canCloseTab>) => stableMethodsRef.current.canCloseTab(...args),
      closableTabKeys: (...args: Parameters<typeof closableTabKeys>) => stableMethodsRef.current.closableTabKeys(...args),
      canCloseAllTabs: (...args: Parameters<typeof canCloseAllTabs>) => stableMethodsRef.current.canCloseAllTabs(...args),
      closeCompanionTabs: (...args: Parameters<typeof closeCompanionTabs>) => stableMethodsRef.current.closeCompanionTabs(...args),
      closeTabSet: (...args: Parameters<typeof closeTabSet>) => stableMethodsRef.current.closeTabSet(...args),
      animateTabsOut: (...args: Parameters<typeof animateTabsOut>) => stableMethodsRef.current.animateTabsOut(...args),
      tabShellsFor: (...args: Parameters<typeof tabShellsFor>) => stableMethodsRef.current.tabShellsFor(...args),
      shutTab: (...args: Parameters<typeof shutTab>) => stableMethodsRef.current.shutTab(...args),
      closeCompanionTab: (...args: Parameters<typeof closeCompanionTab>) => stableMethodsRef.current.closeCompanionTab(...args),
      visiblePaneTabs: (...args: Parameters<typeof visiblePaneTabs>) => stableMethodsRef.current.visiblePaneTabs(...args),
      splitTabTo: (...args: Parameters<typeof splitTabTo>) => stableMethodsRef.current.splitTabTo(...args),
      openDockMenu: (...args: Parameters<typeof openDockMenu>) => stableMethodsRef.current.openDockMenu(...args),
      dockKeys: (...args: Parameters<typeof dockKeys>) => stableMethodsRef.current.dockKeys(...args),
      closeGroup: (...args: Parameters<typeof closeGroup>) => stableMethodsRef.current.closeGroup(...args),
      tabEntering: (...args: Parameters<typeof tabEntering>) => stableMethodsRef.current.tabEntering(...args),
      dyingOf: (...args: Parameters<typeof dyingOf>) => stableMethodsRef.current.dyingOf(...args),
      noteStrip: (...args: Parameters<typeof noteStrip>) => stableMethodsRef.current.noteStrip(...args),
      swappedIn: (...args: Parameters<typeof swappedIn>) => stableMethodsRef.current.swappedIn(...args),
      setGroupCollapsed: (...args: Parameters<typeof setGroupCollapsed>) => stableMethodsRef.current.setGroupCollapsed(...args),
      completeTabDrop: (...args: Parameters<typeof completeTabDrop>) => stableMethodsRef.current.completeTabDrop(...args),
      dropTab: (...args: Parameters<typeof dropTab>) => stableMethodsRef.current.dropTab(...args),
      allowTabDrop: (...args: Parameters<typeof allowTabDrop>) => stableMethodsRef.current.allowTabDrop(...args),
    }),
    [],
  );

  return useMemo(
    () => ({
      companionStore,
      viewStore,
      renamingGroup,
      setRenamingGroup,
      confirmRequest,
      setConfirmRequest,
      centerHosted,
      setCenterHosted,
      resumed,
      resumeMain,
      viewRestored,
      restoreSettled,
      setRestoreSettled,
      companion,
      companionRef,
      changeCompanion,
      liveTitles,
      setLiveTitles,
      titleClears,
      titleReporter,
      paneHint,
      hintPane,
      savedSplits,
      writeSplits,
      stashSplit,
      paneKeys,
      centerCols,
      colKeys,
      settledCenter,
      keptTabs,
      dyingTabs,
      companionOrigin,
      openBesideRef,
      patchPresentations,
      setPatchPresentations,
      draggingTab,
      setDraggingTab,
      reorderHint,
      setReorderHint,
      groupHint,
      setGroupHint,
      tabGroupMenu,
      setTabGroupMenu,
      sourceDrag,
      sourceMenu,
      setSourceMenu,
      tabList,
      setTabList,
      webStarts,
      setWebStarts,
      webUrlsRef,
      dockMenu,
      setDockMenu,
      newTabAt,
      setNewTabAt,
      tabLibrary,
      dropHint,
      setDropHint,
      closedTabs,
      dockHostRef,
      newTabReady,
      tabShortcut,
      ...stableMethods,
      syncRuntimeRefs,
    }),
    [
      companionStore,
      viewStore,
      renamingGroup,
      confirmRequest,
      centerHosted,
      restoreSettled,
      companion,
      changeCompanion,
      liveTitles,
      titleReporter,
      paneHint,
      hintPane,
      savedSplits,
      writeSplits,
      stashSplit,
      paneKeys,
      centerCols,
      colKeys,
      settledCenter,
      keptTabs,
      dyingTabs,
      patchPresentations,
      draggingTab,
      reorderHint,
      groupHint,
      tabGroupMenu,
      sourceMenu,
      tabList,
      webStarts,
      dockMenu,
      newTabAt,
      tabLibrary,
      dropHint,
      stableMethods,
      syncRuntimeRefs,
    ],
  );
}

export type CompanionStore = ReturnType<typeof useCompanionStore>;
