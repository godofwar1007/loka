"use client";

import { SOLO } from "@/lib/edition";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import {
  activeKey,
  allTabs,
  centerColumns,
  centerIndex,
  centerTabsCount,
  closeTab,
  isViewId,
  VIEW_LABELS,
  MAIN_TAB,
  makeTab,
  makeViewTab,
  newWebTab,
  openBeside,
  openChatSplit,
  openInPlace,
  openTab,
  paneOf,
  rehomeHiddenMain,
  restoreSplit,
  showMain,
  showTab,
  splitLabel,
  tabLabel,
  tabShown,
  type Companion,
  type CompanionTab,
} from "@/lib/companion";
import { markChangelogSeen, takeChangelogToast } from "@/lib/changelog";
import { CLOSE_TAB_EVENT, desktopApi, isDesktopApp } from "@/lib/desktop";
import { formatDocumentTitle, keepDocumentTitle } from "@/lib/document-title";
import type { ConversationForeground } from "@/lib/exact-world-navigation";
import {
  configureWorldPresence,
  disposeWorldPresence,
  emitWorldPresence,
  type PresenceScopeKind,
} from "@/lib/presence";
import { useFeature } from "../setup-hint";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import { channelLabel, channelSide, sideTarget, tabQuoteTarget } from "@/lib/side-target";
import { presenceMounted, terminalOnScreen } from "@/lib/terminal-close";
import { deviceChoices } from "@/lib/terminal-layout";
import { isViewTab, OPEN_VIEW_EVENT, type ViewTab } from "@/lib/view-tabs";
import { residentFor, worldApi, type WorldAgent } from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import type { WorldStartupSnapshot } from "@/lib/world-startup";
import { CALL_ABOUT_EVENT } from "@/lib/canvas-quote";
import { useDesktopApp } from "@/lib/use-desktop";
import { usePortrait } from "../channel-ui";
import { PLAYER_LOOK, type LokaEngine } from "../engine";
import { atLeast, SLOT_ICONS, type Me, type Slot } from "../hud";
import { OPEN_BROWSER, useBrowserShow } from "../in-app-browser";
import { preloadPanels } from "../lazy";
import { useMediaQuery } from "../mobile-shell";
import { MODAL_MOTION, VIEW_MOTION } from "../motion";
import { parseOpens } from "../places";
import { setTerminalShown, useAppRunner } from "../run-command";
import { HEARTH } from "../world";
import { useCompanionStore } from "./companion-store";
import { useAppVisible } from "@/lib/app-visibility";
import { useLokaEvents, useWorldEvents } from "./event-stream";
import { besideSide, OPEN_ACTIONS } from "./helpers";
import { useWorldNavigation, VIEW_SLOT } from "./navigation-store";
import { WELCOMED_KEY, WINDOW_NAMES } from "./types";
import { useWorldData } from "./use-world-data";
import { useWorldEngine } from "./use-world-engine";
import { useWorldVoice } from "./use-world-voice";
const ACCESS_TABLE = Array.from({ length: 8 }, (_, mask) => ({
  read: Boolean(mask & 1),
  use: Boolean(mask & 2),
  manage: Boolean(mask & 4),
}));

function useWorldShellValue({
  initialMe,
  initialWorld,
}: {
  initialMe: Me | null;
  initialWorld?: Promise<WorldStartupSnapshot | null>;
}) {
  const documentVisible = useAppVisible();
  const [wide, setWide] = useState(false);
  useEffect(() => {
    const query = window.matchMedia("(min-width: 1024px)");
    const update = () => setWide(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  const [tabbed, setTabbed] = useState(false);
  useEffect(() => {
    const query = window.matchMedia("(min-width: 768px)");
    const update = () => setTabbed(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  const phoneScreen = useMediaQuery("(max-width: 767px)", false);
  const desktopApp = useDesktopApp();
  const [returning] = useState(() => {
    try {
      return window.localStorage.getItem(WELCOMED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [callMe, setCallMe] = useState("");
  const [naming, setNaming] = useState(false);
  const [nameProblem, setNameProblem] = useState<string | null>(null);

  const data = useWorldData({ initialMe, initialWorld });
  const { me, agents, allAgents, mainId, assistant, canRead, canWrite, isAdmin, loaded, items, notes, chatUnread, channelList, runners, openTargetsRef, dismissToasts, pushToast, refreshSnapshot, reloadMe, rename } = data;
  useEffect(() => {
    if (loaded) return preloadPanels();
  }, [loaded]);
  useBrowserShow(me?.id ?? null);

  const engineRefBridge = useRef<LokaEngine | null>(null);
  const canvasRefBridge = useRef<HTMLCanvasElement | null>(null);
  const travelRefBridge = useRef<(to: string, label?: string) => Promise<void>>(async () => {});
  const setSceneBridge = useRef<React.Dispatch<React.SetStateAction<{ placeId: string; title: string; room?: string; at?: { x: number; y: number } } | null>>>(() => {});
  const setImmersiveBridge = useRef<(on: boolean) => void>(() => {});
  const clearInjectedBridge = useRef<() => void>(() => {});
  const insideRefBridge = useRef(false);
  const voiceAgentIdRefBridge = useRef<string | null>(null);
  const shellSlotsRef = useRef<Slot[]>([]);
  const openSlotsRef = useRef<Slot[]>([]);

  const nav = useWorldNavigation({
    initialMe,
    data,
    tabbed,
    inside: insideRefBridge.current,
    setImmersive: useCallback((on: boolean) => setImmersiveBridge.current(on), []),
    engineRef: engineRefBridge,
    canvasRef: canvasRefBridge,
    voiceAgentId: voiceAgentIdRefBridge.current,
    travelRef: travelRefBridge,
    setScene: useCallback((arg) => setSceneBridge.current(arg), []),
    shellSlotsRef,
    onClearInjected: useCallback(() => clearInjectedBridge.current(), []),
  });

  const agentAccess = useCallback(
    (agent: WorldAgent) => {
      const read = canRead;
      const use = canWrite && (isAdmin || agent.visibility === "public" || agent.owner_user_id === me?.id);
      const manage = isAdmin || (canWrite && agent.owner_user_id === me?.id);
      return ACCESS_TABLE[(read ? 1 : 0) | (use ? 2 : 0) | (manage ? 4 : 0)];
    },
    [canRead, canWrite, isAdmin, me?.id],
  );
  const chatAgents = useMemo(
    () =>
      agents
        .filter((a) => agentAccess(a).use)
        .sort((a, b) => {
          const rank = (x: WorldAgent) => (x.id === mainId ? 0 : x.status === "waiting" || x.status === "error" ? 1 : x.owner_user_id === me?.id ? 2 : 3);
          return rank(a) - rank(b) || a.name.localeCompare(b.name);
        }),
    [agents, agentAccess, mainId, me?.id],
  );
  nav.chatAgentsRef.current = chatAgents;

  const companionStore = useCompanionStore({
    me,
    initialMe,
    activeScope: data.activeScope,
    allAgents,
    tabbed,
    canWrite,
    cancelPendingNavigation: nav.cancelPendingNavigation,
    onStartTerminalTab: (device) => nav.startTerminalTab(device),
    onRequestTerminalClose: () => {
      const request = nav.terminalCloser.current;
      if (!request) return false;
      request("window");
      return true;
    },
    onMessageJump: (link, tabKey, request) => {
      if (link.agent_id) nav.setAgentMessageFocus({ agentId: link.agent_id, nonce: request.request, surface: "agent" });
      nav.setMessageJump({ link, current: request.current, tabKey });
    },
    onCloseAllWindows: () => nav.closeAllWindows(),
    onCloseWindow: () => nav.closeWindow(companionHost),
    onClearHostedWindowFlags: () => nav.clearHostedWindowFlags(),
    onClearViewFlag: (key) => nav.clearViewFlag(key),
  });
  nav.attachCompanion(companionStore);

  const { companion, companionRef, changeCompanion, liveTitles, setLiveTitles, titleClears, centerHosted, setCenterHosted, hintPane, stashSplit, openWithPaneHint, openTabHere, closeCompanionTab, tabLibrary } = companionStore;

  const engine = useWorldEngine({
    loaded,
    restoreSettled: companionStore.restoreSettled,
    art: data.art,
    roster: data.roster,
    mapKey: data.mapKey,
    mainId,
    me,
    meRef: data.meRef,
    agents,
    agentsRef: data.agentsRef,
    items,
    itemsRef: data.itemsRef,
    regionId: data.regionId,
    setRegionId: data.setRegionId,
    regionRef: data.regionRef,
    regionDetail: data.regionDetail,
    setRegionDetail: data.setRegionDetail,
    regionDetailRef: data.regionDetailRef,
    setVisited: data.setVisited,
    runners,
    notesUnread: notes.unread,
    chatUnread,
    totalUnread: data.titleUnread,
    sightingAt: data.sightingAt,
    budgetAlarmAt: data.budgetAlarmAt,
    worldTeams: data.worldTeams,
    myAgents: data.myAgents,
    canWrite,
    agentAccess,
    documentVisible,
    overlay: nav.overlay,
    menu: nav.menu,
    benchOver: nav.benchOver,
    loka: nav.loka,
    lokaRef: nav.lokaRef,
    linkedMap: nav.linkedMap,
    setLinkedMap: nav.setLinkedMap,
    worldLinkRequest: nav.worldLinkRequest,
    linkedTravelPending: nav.linkedTravelPending,
    traveling: nav.traveling,
    travelRun: nav.travelRun,
    navigationRequest: nav.navigationRequest,
    clearWorldLink: nav.clearWorldLink,
    onOpenNpc: nav.openNpc,
    pushToast,
    windowOpenRef: nav.windowOpenRef,
  });

  engineRefBridge.current = engine.engineRef.current;
  canvasRefBridge.current = engine.canvasRef.current;
  travelRefBridge.current = engine.travelRef.current;
  setSceneBridge.current = engine.setScene;
  setImmersiveBridge.current = engine.setImmersive;
  insideRefBridge.current = engine.inside;

  const voice = useWorldVoice({
    agents,
    allAgents,
    assistant,
    mainId,
    dialog: nav.dialog,
    focus: engine.focus,
    quick: nav.quick,
    inside: engine.inside,
    canWrite,
    otherMenu: nav.otherMenu,
    cancelPendingNavigation: nav.cancelPendingNavigation,
    onInjectVoiceToAgent: nav.injectVoiceToAgent,
    onOpenVoiceDialog: nav.openVoiceDialog,
    onRestoreCall: (id, quickId, callSlot) => {
      if (callSlot?.isConnected) return;
      if (quickId) {
        if (nav.quick === false) nav.openQuickForCall(id, quickId);
        return;
      }
      const agentTab = `agent:${id}`;
      if (tabbed && paneOf(companion, agentTab) >= 0) {
        const existing = paneOf(companion, agentTab);
        changeCompanion((c) => {
          const at = paneOf(c, agentTab);
          return at < 0 ? c : showTab(c, at, agentTab);
        });
        if (centerColumns(companion).flat().length > 1) hintPane(existing);
        return;
      }
      if (nav.dialog?.kind === "resident" && nav.dialog.id === id && !nav.reports && !nav.listsOpen && !nav.terminalFront) return;
      nav.openAgent(id);
    },
    pushToast,
  });
  voiceAgentIdRefBridge.current = voice.voiceAgentId;
  clearInjectedBridge.current = () => voice.setInjected(null);

  useWorldEvents({
    activeScope: data.activeScope,
    setControlPlane: data.setControlPlane,
    setAgents: data.setAgents,
    setAsides: data.setAsides,
    setFeed: data.setFeed,
    setSightingAt: data.setSightingAt,
    setBudgetAlarmAt: data.setBudgetAlarmAt,
    agentsRef: data.agentsRef,
    meRef: data.meRef,
    engineRef: engine.engineRef,
    scopeIdentityRef: data.scopeIdentityRef,
    loadInFlight: data.loadInFlight,
    agentRefreshInFlight: data.agentRefreshInFlight,
    voiceRepliesRef: data.voiceRepliesRef,
    inCallRef: voice.inCallRef,
    talkingToRef: data.talkingToRef,
    navigateRef: nav.navigateRef,
    onOpenUsageSheet: nav.openUsageSheet,
    onOpenLists: nav.openListsSurface,
    pushToast,
    dismissToasts,
    load: data.load,
    refreshItems: data.refreshItems,
    refreshSnapshot,
    scheduleItems: data.scheduleItems,
    refreshAgents: data.refreshAgents,
    invalidateAgentReads: data.invalidateAgentReads,
    loadNotes: data.loadNotes,
    loadChatUnread: data.loadChatUnread,
    scheduleChatUnread: data.scheduleChatUnread,
    reloadMe,
    progress: data.progress,
  });

  useLokaEvents({
    meRef: data.meRef,
    agentsRef: data.agentsRef,
    regionRef: data.regionRef,
    lokaRef: nav.lokaRef,
    offerRef: engine.offerRef,
    academyOn: data.academyOn,
    engineRef: engine.engineRef,
    travelRef: engine.travelRef,
    navigateRef: nav.navigateRef,
    loadRegions: data.loadRegions,
    loadRegion: data.loadRegion,
    showOffer: engine.showOffer,
    setWaitingOn: nav.setWaitingOn,
    onOpenHistoryForAgent: nav.openHistoryForAgent,
    pushToast,
  });

  useEffect(() => {
    const reports = nav.reports;
    if (!reports) return;
    const isWorkspace = reports.collection === "workspaces" || reports.workspace;
    const viewKey = isWorkspace ? "view:workspaces" : "view:pages";
    if (isWorkspace) nav.setWorkspacesReport(reports);
    else nav.setPagesReport(reports);
    const title = reports.id ? (reports.detail?.report.title ?? reports.title ?? null) : null;
    const pending = titleClears.current.get(viewKey);
    if (pending) {
      window.clearTimeout(pending);
      titleClears.current.delete(viewKey);
    }
    setLiveTitles((current) => {
      if (title) return current[viewKey] === title ? current : { ...current, [viewKey]: title };
      if (!reports.id && viewKey in current) {
        const next = { ...current };
        delete next[viewKey];
        return next;
      }
      return current;
    });
  }, [nav.reports]);

  const terminalHasTab = tabbed && !nav.benchOver && paneOf(companion, "terminal") >= 0;
  const terminalInPane = tabbed && tabShown(companion, "terminal") && presenceMounted(nav.terminalPresence);
  const terminalActive = nav.terminalOpen || (terminalHasTab && presenceMounted(nav.terminalPresence));
  nav.terminalTabShown.current = terminalInPane && !nav.terminalFront;
  nav.terminalHasTabRef.current = terminalHasTab && presenceMounted(nav.terminalPresence);
  nav.tabbedTerminalHostRef.current = tabbed && !nav.benchOver;
  useEffect(() => {
    setTerminalShown(nav.terminalOpen || terminalInPane);
    return () => setTerminalShown(false);
  }, [nav.terminalOpen, terminalInPane]);
  useEffect(() => {
    if (terminalActive) return;
    nav.terminalQuote.current = null;
    nav.setTerminalCommand(null);
    nav.setTerminalRequest(null);
    nav.setTerminalTalk(null);
  }, [terminalActive]);

  nav.reportsVisible.current = nav.windowKey === "reports" || (tabbed && !nav.benchOver && !nav.hasNonTabModal && (tabShown(companion, "view:pages") || tabShown(companion, "view:workspaces")));
  nav.browserFrontRef.current = nav.windowKey === "browser" || (tabbed && !nav.benchOver && !nav.hasNonTabModal && tabShown(companion, "browser"));

  const chatInitialTitle = (() => {
    const canTalk = (a: WorldAgent) => canWrite && (isAdmin || a.visibility === "public" || a.owner_user_id === me?.id);
    const agentTarget = nav.chatChannel ? null : nav.chatAgent ?? (nav.chatLast.agentId && agents.some((a) => a.id === nav.chatLast.agentId && canTalk(a)) ? nav.chatLast.agentId : nav.chatLast.channelId ? null : mainId);
    if (agentTarget) return allAgents.find((a) => a.id === agentTarget)?.name ?? null;
    const channelTarget = nav.chatChannel ?? nav.chatLast.channelId;
    const ch = channelTarget ? channelList.find((c) => c.id === channelTarget) : null;
    return ch ? channelLabel(ch) : null;
  })();
  const reportInitialTitle = nav.reports?.id ? (nav.reports.detail?.report.title ?? nav.reports.title ?? tabLibrary.find((r) => r.id === nav.reports?.id)?.title ?? null) : null;

  const viewTabForWindow: CompanionTab | null =
    !tabbed || nav.benchOver || nav.hasNonTabModal || nav.questRoomInMain
      ? null
      : nav.windowKey === "chat"
        ? makeViewTab("chat", chatInitialTitle)
        : nav.windowKey === "lists"
          ? makeViewTab("lists")
          : nav.windowKey === "inbox"
            ? makeViewTab("inbox")
          : nav.windowKey === "reports"
            ? makeViewTab(nav.reports?.collection === "workspaces" ? "workspaces" : "pages", reportInitialTitle)
            : nav.windowKey === "browser"
              ? makeTab("browser", null, "Browser")
              : nav.windowKey === "terminal"
                ? makeTab("terminal", null, "Terminal")
                : nav.windowKey === "loka:academy"
                  ? makeViewTab("academy")
                  : nav.windowKey === "board"
                    ? makeViewTab(nav.board === "quests" ? "quests" : "agents")
                    : nav.windowKey === "home"
                        ? makeViewTab("home")
                          : nav.windowKey === "you" && !!me
                            ? makeViewTab("settings")
                            : nav.windowKey === "quick"
                              ? makeViewTab("quick")
                              : nav.windowKey === "workshop"
                                ? makeViewTab("workshop")
                                : nav.windowKey === "history"
                                  ? makeViewTab("history")
                                  : nav.windowKey === "changelog"
                                    ? makeViewTab("changelog")
                                    : nav.windowKey === "marketplace"
                                      ? makeViewTab("marketplace")
                                      : nav.windowKey === "sheet" && nav.sheet?.kind === "agents"
                                        ? makeViewTab(nav.sheet.surface)
                                        : nav.windowKey.startsWith("agent:") && nav.dialogAgent
                                          ? makeTab("agent", nav.dialogAgent.id, nav.dialogAgent.name)
                                        : null;

  const companionHost = tabbed && !nav.benchOver && !nav.hasNonTabModal && (Boolean(viewTabForWindow) || centerHosted || nav.questRoomInMain);
  const showMainTab = nav.questRoomInMain;
  companionStore.syncRuntimeRefs({
    showMainTab,
    questRoomInMain: nav.questRoomInMain,
    companionHost,
    viewTabForWindowKey: viewTabForWindow?.key,
    lastWindowSync: nav.lastWindowSync,
  });

  const viewIdOfTab = (tab: CompanionTab | null | undefined): ViewTab | null => {
    if (!tab) return null;
    if (tab.kind === "view" && isViewId(tab.id)) return tab.id;
    if (tab.kind === "browser") return "browser";
    if (tab.kind === "terminal") return "terminal";
    if (tab.kind === "agent" && tab.id) return `agent:${tab.id}`;
    return null;
  };
  const activeTabInPane = (p: { tabs: CompanionTab[]; active: string | null }): CompanionTab | null => {
    const visible = p.tabs.filter((t) => t.key !== MAIN_TAB || showMainTab);
    return visible.find((t) => t.key === p.active) ?? visible[0] ?? null;
  };
  const focusedCenterTab: CompanionTab | null = !companionHost
    ? null
    : (() => {
        const focused = companion.panes[companion.focus];
        if (focused && focused.region === "center") {
          const tab = activeTabInPane(focused);
          if (tab) return tab;
        }
        for (const p of companion.panes) {
          if (p.region !== "center") continue;
          const tab = activeTabInPane(p);
          if (tab) return tab;
        }
        return null;
      })();
  const focusedView = viewIdOfTab(focusedCenterTab);
  const windowTitleKey = viewTabForWindow?.key ?? MAIN_TAB;
  const benchInFront = Boolean(nav.workbench) && tabbed && (focusedView === "workshop" || (nav.windowKey === "workshop" && (!focusedCenterTab || focusedCenterTab.key === MAIN_TAB)));
  const strayBenchSession = !benchInFront && allTabs(companion).some((t) => t.kind === "session");
  useEffect(() => {
    if (!strayBenchSession) return;
    changeCompanion((c) => allTabs(c).filter((t) => t.kind === "session").reduce((state, t) => closeTab(state, t.key), c));
  }, [strayBenchSession, changeCompanion]);

  const presenceScope = useMemo((): { kind: PresenceScopeKind; id: string } | null => {
    if (companionHost && focusedCenterTab) {
      if (focusedCenterTab.kind === "agent" && focusedCenterTab.id) {
        return { kind: "agent", id: focusedCenterTab.id };
      }
      if (focusedCenterTab.kind === "channel" && focusedCenterTab.id) {
        return { kind: "channel", id: focusedCenterTab.id };
      }
      if (focusedCenterTab.kind === "view" && focusedCenterTab.id === "chat") {
        const agentId = nav.chatAgent ?? nav.chatLast.agentId;
        if (agentId) return { kind: "agent", id: agentId };
        const channelId = nav.chatChannel ?? nav.chatLast.channelId;
        if (channelId) return { kind: "channel", id: channelId };
        return null;
      }
      if (focusedCenterTab.kind === "thread" && focusedCenterTab.target) {
        if (focusedCenterTab.target.startsWith("agent:")) {
          return { kind: "agent", id: focusedCenterTab.target.slice("agent:".length) };
        }
        if (focusedCenterTab.target.startsWith("channel:")) {
          return { kind: "channel", id: focusedCenterTab.target.slice("channel:".length) };
        }
        return null;
      }
      if (focusedCenterTab.key !== MAIN_TAB) return null;
    }
    if (nav.windowKey.startsWith("agent:")) {
      const id = nav.dialogAgent?.id ?? nav.windowKey.slice("agent:".length);
      if (id) return { kind: "agent", id };
    }
    if (nav.windowKey === "chat") {
      const agentId = nav.chatAgent ?? nav.chatLast.agentId;
      if (agentId) return { kind: "agent", id: agentId };
      const channelId = nav.chatChannel ?? nav.chatLast.channelId;
      if (channelId) return { kind: "channel", id: channelId };
    }
    return null;
  }, [companionHost, focusedCenterTab, nav.windowKey, nav.dialogAgent, nav.chatAgent, nav.chatChannel, nav.chatLast]);

  useEffect(() => {
    configureWorldPresence(!SOLO && Boolean(me?.id), desktopApp ? "desktop" : "web");
    return () => disposeWorldPresence();
  }, [me?.id, desktopApp]);

  useEffect(() => {
    if (!me?.id) return;
    emitWorldPresence(documentVisible, presenceScope?.kind ?? null, presenceScope?.id ?? null);
  }, [me?.id, desktopApp, documentVisible, presenceScope?.kind, presenceScope?.id]);

  const mainQuestTaskId = nav.questRoomInMain ? nav.historyFocus?.taskId ?? null : null;
  useEffect(() => {
    if (mainQuestTaskId) return;
    const pending = titleClears.current.get(MAIN_TAB);
    if (pending) {
      window.clearTimeout(pending);
      titleClears.current.delete(MAIN_TAB);
    }
    setLiveTitles((current) => {
      if (!(MAIN_TAB in current)) return current;
      const next = { ...current };
      delete next[MAIN_TAB];
      return next;
    });
  }, [mainQuestTaskId, setLiveTitles, titleClears]);

  const sheetName = (() => {
    if (!nav.sheet) return null;
    if (nav.sheet.kind === "agents") {
      return nav.sheet.surface === "schedules" ? "Schedules" : nav.sheet.surface === "usage" ? "Usage" : "Feeds";
    }
    if (nav.sheet.kind === "setup") return nav.sheet.title;
    if (nav.sheet.kind === "skills") return "Skills";
    if (nav.sheet.kind === "notes" || nav.sheet.kind === "notes-all") return "Notes";
    if (nav.sheet.kind === "kit") return "Setup";
    return null;
  })();

  const windowName = nav.workbench
    ? "Folders"
    : nav.questRoomInMain
      ? liveTitles[MAIN_TAB] ?? "Task"
      : nav.windowKey.startsWith("agent:")
        ? liveTitles[windowTitleKey] ?? nav.dialogAgent?.name ?? null
        : nav.windowKey === "chat"
          ? liveTitles["view:chat"] ??
            allAgents.find((a) => a.id === nav.chatAgent)?.name ??
            (() => {
              const channel = nav.chatChannel ? channelList.find((c) => c.id === nav.chatChannel) : null;
              return channel ? channelLabel(channel) : "Chat";
            })()
          : nav.windowKey === "board"
            ? nav.board === "quests"
              ? "Tasks"
              : nav.board === "teams"
                ? "Teams"
                : "Agents"
            : nav.windowKey === "reports"
              ? liveTitles[windowTitleKey] ??
                reportInitialTitle ??
                (nav.reports?.collection === "workspaces" || nav.reports?.workspace ? "Workspaces" : "Pages")
              : nav.windowKey === "sheet"
                ? sheetName
                : nav.windowKey === "plot"
                  ? "Plot"
                  : liveTitles[windowTitleKey] ?? WINDOW_NAMES[nav.windowKey] ?? null;
  const tabName = (() => {
    if (!focusedCenterTab) return null;
    if (focusedCenterTab.kind === "main") return liveTitles[MAIN_TAB] ?? (nav.questRoomInMain ? "Task" : null);
    if (focusedCenterTab.kind === "terminal" && nav.terminalCount > 1) return `${nav.terminalCount} terminals`;
    const name = liveTitles[focusedCenterTab.key] ?? tabLabel(focusedCenterTab);
    if (focusedCenterTab.kind !== "view" || !isViewId(focusedCenterTab.id)) return name;
    const section = VIEW_LABELS[focusedCenterTab.id];
    return name && name !== section && focusedCenterTab.id !== "home" ? `${section} \u203a ${name}` : section;
  })();
  const titleName = !nav.windowOpen && !nav.workbench && !tabName ? null : tabName ?? windowName;
  useEffect(() => {
    const wanted = formatDocumentTitle(titleName, data.titleUnread);
    return keepDocumentTitle(document, wanted);
  }, [data.titleUnread, titleName]);

  useEffect(() => {
    if (companionStore.viewStore.endsWith(".anon") || !companionStore.viewRestored.current) return;
    const key = `${companionStore.viewStore}.active`;
    try {
      if (companionHost && focusedView) window.localStorage.setItem(key, focusedView);
      else if (!nav.windowOpen) window.localStorage.removeItem(key);
    } catch {}
  }, [companionHost, focusedView, nav.windowOpen, companionStore.viewStore]);

  useEffect(() => {
    const syncId = nav.questRoomInMain ? `quest-main:${nav.historyFocus?.taskId ?? ""}:${nav.windowSyncNonce}` : viewTabForWindow ? `${viewTabForWindow.key}:${nav.windowSyncNonce}` : "";
    if (nav.lastWindowSync.current === syncId) return;
    nav.lastWindowSync.current = syncId;
    if (nav.questRoomInMain) {
      changeCompanion((c) => showMain(c));
      return;
    }
    if (!viewTabForWindow) return;
    setCenterHosted(true);
    const allowHint = nav.hintOnSync.current;
    nav.hintOnSync.current = false;
    const inPlace = nav.railNavigation.current;
    nav.railNavigation.current = false;
    if (inPlace) stashSplit();
    const prev = companionRef.current;
    const existing = paneOf(prev, viewTabForWindow.key);
    const apply = (c: Companion) => rehomeHiddenMain(inPlace ? openInPlace(c, viewTabForWindow) : openTab(c, viewTabForWindow, centerIndex(c)));
    if (allowHint && !inPlace && existing >= 0) {
      const landed = paneOf(apply(prev), viewTabForWindow.key);
      if (landed >= 0 && centerColumns(prev).flat().length > 1) {
        hintPane(landed);
      }
    }
    changeCompanion(apply);
  }, [nav.questRoomInMain, nav.historyFocus?.taskId, viewTabForWindow, nav.windowSyncNonce, changeCompanion, hintPane, stashSplit]);

  const openTargets = useMemo(() => {
    const open = new Set<string>();
    if (nav.dialog?.kind === "resident") open.add(`agent:${nav.dialog.id}`);
    if (nav.chatOpen && nav.chatAgent) open.add(`agent:${nav.chatAgent}`);
    if (nav.chatOpen && nav.chatChannel) open.add(`channel:${nav.chatChannel}`);
    if (nav.reports) open.add("reports");
    if (nav.listsOpen) open.add("lists");
    if (nav.inboxOpen) open.add("inbox");
    if (nav.loka?.kind === "academy") open.add("academy");
    if (nav.changelogOpen) open.add("changelog");
    if (nav.marketplaceOpen) open.add("marketplace");
    if (typeof nav.history === "string") open.add(`history:${nav.history}`);
    if (tabbed && !nav.benchOver) {
      for (const pane of companion.panes) {
        for (const tab of pane.tabs) {
          if (!tabShown(companion, tab.key)) continue;
          if (tab.key === "view:lists") open.add("lists");
          else if (tab.key === "view:inbox") open.add("inbox");
          else if (tab.key === "view:pages" || tab.key === "view:workspaces") open.add("reports");
          else if (tab.key === "view:academy") open.add("academy");
          else if (tab.kind === "agent" && tab.id) open.add(`agent:${tab.id}`);
          else if (tab.kind === "channel" && tab.id) open.add(`channel:${tab.id}`);
        }
      }
    }
    return open;
  }, [nav.dialog, nav.chatOpen, nav.chatAgent, nav.chatChannel, nav.reports, nav.listsOpen, nav.inboxOpen, nav.loka, nav.changelogOpen, nav.marketplaceOpen, nav.history, tabbed, nav.benchOver, companion]);
  openTargetsRef.current = openTargets;
  useEffect(() => {
    if (openTargets.size) dismissToasts((t) => !!t.target && openTargets.has(t.target));
  }, [openTargets, dismissToasts]);
  useEffect(() => {
    if (nav.notesOpen) dismissToasts((t) => !!t.bell);
  }, [nav.notesOpen, dismissToasts]);
  useEffect(() => {
    if (!notes.items) return;
    const open = new Set(notes.items.filter((item) => !item.cleared_at).map((item) => item.seq));
    const settled = Date.now() - 4000;
    dismissToasts((t) => t.kind === "attention.requested" && (t.at ?? 0) < settled && !open.has(t.id));
  }, [notes, dismissToasts]);

  nav.terminalBesideRef.current = (nav.windowKey === "chat" || nav.windowKey.startsWith("agent:")) && !nav.terminalOpen;
  nav.sideHostRef.current = !!nav.reports || nav.listsOpen || nav.terminalFront || nav.loka?.kind === "academy" || nav.windowKey === "browser" || nav.questRoomOpen;
  const activeChatViewTarget = nav.chatChannel ? `channel:${nav.chatChannel}` : nav.chatAgent ? `agent:${nav.chatAgent}` : nav.chatLast.channelId ? `channel:${nav.chatLast.channelId}` : nav.chatLast.agentId ? `agent:${nav.chatLast.agentId}` : null;
  const activeRoomChannels = nav.boardId && nav.railDetail?.report.channel_id ? { [nav.boardId]: nav.railDetail.report.channel_id } : {};
  if (focusedCenterTab && tabQuoteTarget(focusedCenterTab, activeChatViewTarget, activeRoomChannels)) {
    nav.lastChatTabKeyRef.current = focusedCenterTab.key;
  }
  nav.quoteStateRef.current = {
    companion,
    companionHost,
    lastChatTabKey: nav.lastChatTabKeyRef.current,
    chatViewTarget: activeChatViewTarget,
    roomChannels: activeRoomChannels,
    openDialogAgentId: nav.dialog?.kind === "resident" ? nav.dialog.id : null,
    chatOpenTarget: nav.chatOpen ? activeChatViewTarget : null,
    sideHost: nav.sideHostRef.current,
    mainAgentId: me?.main_agent_id ?? null,
  };

  const chatTabFor = (target: string | null): CompanionTab | null => {
    const aim = sideTarget(target);
    const channel = aim?.kind === "channel" ? channelList.find((c) => c.id === aim.id) : undefined;
    if (channel) return makeTab("channel", channel.id, channelLabel(channel));
    const agent = (aim?.kind === "agent" ? chatAgents.find((a) => a.id === aim.id) : undefined) ?? chatAgents.find((a) => a.id === mainId) ?? chatAgents[0];
    return agent ? makeTab("agent", agent.id, agent.name) : null;
  };
  const openChatBeside = (target: string | null, anchor?: number) => {
    const tab = chatTabFor(target);
    if (!tab?.id) return;
    nav.rememberSide(tab.kind === "channel" ? channelSide(tab.id) : tab.id);
    const request = nav.cancelPendingNavigation();
    if (!tabbed) {
      if (tab.kind === "agent") nav.openAgent(tab.id);
      else void nav.navigate({ kind: "channel", id: tab.id }, request);
      return;
    }
    setCenterHosted(true);
    openWithPaneHint(tab, anchor, (c) => openChatSplit(c, tab, besideSide(), anchor !== undefined && c.panes[anchor] ? anchor : centerIndex(c)));
  };
  nav.chatBesideRef.current = openChatBeside;
  nav.quoteHintRef.current = (pane) => {
    if (centerColumns(companionRef.current).flat().length > 1) hintPane(pane);
  };
  nav.quoteTabRef.current = (tabKey, pane, splitBeside) => {
    const tab = allTabs(companionRef.current).find((t) => t.key === tabKey);
    if (!tab) return;
    if (splitBeside) {
      setCenterHosted(true);
      openWithPaneHint(tab, pane, (c) => openBeside(c, tab, besideSide(), pane));
    } else {
      changeCompanion((c) => showTab(c, pane, tabKey));
      if (centerColumns(companionRef.current).flat().length > 1) hintPane(pane);
    }
  };
  const openTerminalTab = (device: string | null, pane?: number) => {
    if (!tabbed || nav.benchOver) {
      nav.openTerminal(device ? "new_tab" : "focus", undefined, device ?? undefined);
      return;
    }
    const tab = makeTab("terminal", null, "Terminal")!;
    nav.cancelPendingNavigation();
    setCenterHosted(true);
    openWithPaneHint(tab, pane, (c) => openTab(c, tab, pane !== undefined && pane >= 0 ? pane : centerIndex(c)));
    nav.startTerminalTab(device);
  };
  const openWebBeside = () => {
    const tab = newWebTab(companionRef.current);
    if (!tab) return;
    nav.cancelPendingNavigation();
    setCenterHosted(true);
    openWithPaneHint(tab, undefined, (c) => openBeside(c, tab, besideSide()));
  };
  const watchAgentBrowser = (agentId: string) => {
    const tab = makeTab("agentbrowser", agentId, `${allAgents.find((a) => a.id === agentId)?.name ?? "Agent"}'s browser`);
    if (!tab) return;
    nav.cancelPendingNavigation();
    setCenterHosted(true);
    openWithPaneHint(tab, undefined, (c) => openBeside(c, tab, besideSide()));
  };
  const benchSessionKey = allTabs(companion).find((t) => t.kind === "session")?.key ?? null;
  const openBenchSession = (sessionId: string, _agentId: string | null, title: string, show: boolean) => {
    const tab = makeTab("session", sessionId, title);
    if (!tab) return;
    if (show) changeCompanion((c) => rehomeHiddenMain(openBeside(c, tab, besideSide())));
    else changeCompanion((c) => closeTab(c, tab.key));
  };
  const roomTabFor = (reportId: string) => {
    const title = reportId === nav.boardId ? nav.railDetail?.report.title ?? nav.boardSelection.title ?? null : tabLibrary.find((r) => r.id === reportId)?.title ?? null;
    return makeTab("room", reportId, title ? `${title} room` : "Room");
  };
  const showWorkspaceRoom = (anchor?: number) => {
    if (!nav.boardId) return;
    nav.cancelPendingNavigation();
    const tab = roomTabFor(nav.boardId);
    if (!tab || !tabbed) return;
    setCenterHosted(true);
    openWithPaneHint(tab, anchor, (c) => openChatSplit(c, tab, besideSide(), anchor !== undefined && c.panes[anchor] ? anchor : centerIndex(c)));
  };

  const appRunner = useAppRunner();
  const terminalDevices = useMemo(
    () => deviceChoices(runners.filter((r) => r.status === "online" && r.owner_user_id === me?.id).map((r) => ({ id: r.id, name: r.name })), appRunner?.homeTerminal ? appRunner.id : null),
    [runners, me?.id, appRunner],
  );
  companionStore.newTabReady.current = !!me && canRead && !nav.benchOver;
  companionStore.tabShortcut.current = (action, newTab) => {
    if (action === "newTab") return newTab();
    if (action === "browserTab") return openTabHere(newWebTab(companionRef.current));
    if (action === "terminalTab") {
      openTerminalTab(terminalDevices[0]?.id ?? null);
      return;
    }
    if (action === "closeTab") {
      const key = activeKey(companionRef.current);
      if (key && companionStore.canCloseTab(companionRef.current, key)) closeCompanionTab(key);
      return;
    }
    const last = companionStore.closedTabs.current[companionStore.closedTabs.current.length - 1];
    if (!last) return;
    companionStore.closedTabs.current = companionStore.closedTabs.current.slice(0, -1);
    changeCompanion((c) => rehomeHiddenMain(openTab(c, last)));
  };
  const closeFrontTab = useRef<() => void>(() => {});
  closeFrontTab.current = () => {
    const state = companionRef.current;
    const pane = state.panes[state.focus];
    const key = tabbed && companionStore.newTabReady.current && pane ? activeTabInPane(pane)?.key : null;
    if (key && companionStore.canCloseTab(state, key)) closeCompanionTab(key);
    else void desktopApi.closeWindow().catch(() => {});
  };
  useEffect(() => {
    const onCloseFrontTab = () => closeFrontTab.current();
    window.addEventListener(CLOSE_TAB_EVENT, onCloseFrontTab);
    return () => window.removeEventListener(CLOSE_TAB_EVENT, onCloseFrontTab);
  }, []);

  engine.interactRef.current = (t) => {
    const navigation = nav.cancelPendingNavigation();
    if (t.kind === "board") {
      nav.openBoardForInteract(navigation);
      return;
    }
    if (t.kind === "thing") {
      const action = engine.roomActions.current[t.id];
      if (action) nav.runAction(action, navigation);
      return;
    }
    if (t.kind === "place") {
      const place = engine.engineRef.current?.placeOf(t.id);
      if (!place) return;
      if (place.kind === "portal" || place.kind === "exit") {
        void engine.travel(place.to ?? HEARTH, place.name);
        return;
      }
      if (place.kind === "academy") {
        void nav.navigate({ kind: "academy", target: {} }, navigation);
        return;
      }
      if (place.kind === "campus") {
        engine.setScene({ placeId: t.id, title: place.name, room: "hall" });
        return;
      }
      if (place.kind === "building") {
        const item = data.itemsRef.current.find((i) => i.id === place.ref) ?? data.regionDetailRef.current?.items.find((i) => i.id === place.ref);
        const opens = parseOpens(item?.data.opens);
        if (item && opens) nav.followOpens(opens, item.name, navigation);
        return;
      }
      if (!engine.roomFor(t.id)) return;
      const agent = place.kind === "house" ? data.agentsRef.current.find((a) => a.id === place.ref) : null;
      if (agent) engine.loadKit(agent);
      engine.setScene({ placeId: t.id, title: place.name });
      return;
    }
    if (t.kind === "folk") {
      const item = data.itemsRef.current.find((i) => i.id === t.id) ?? data.regionDetailRef.current?.items.find((i) => i.id === t.id);
      if (item) nav.openNpc(item, navigation);
      return;
    }
    if (t.kind === "resident") nav.openAgent(t.id, navigation);
    else nav.openDialogTarget(t, navigation);
  };

  const changelogChecked = useRef(false);
  useEffect(() => {
    if (!me || changelogChecked.current) return;
    if (me.onboarding) {
      changelogChecked.current = true;
      markChangelogSeen();
      return;
    }
    if (!engine.inside) return;
    changelogChecked.current = true;
    const headline = takeChangelogToast()?.title;
    if (headline) pushToast({ id: Date.now(), text: "What's new", detail: headline, kind: "changelog", target: "changelog", onClick: () => window.dispatchEvent(new CustomEvent("world:open-changelog")) });
  }, [me, engine.inside, pushToast]);

  const onboardingStarted = useRef(false);
  useEffect(() => {
    if (!engine.inside || !me?.onboarding || !canWrite || onboardingStarted.current) return;
    onboardingStarted.current = true;
    const request = nav.cancelPendingNavigation();
    void worldApi
      .startOnboarding()
      .then(async ({ pending, agent_id }) => {
        if (!pending || !agent_id) return;
        const [list] = await Promise.all([refreshSnapshot(), reloadMe()]);
        const agent = list?.find((item) => item.id === agent_id);
        if (agent && request.current()) void nav.navigate({ kind: "agent", id: agent.id, agent }, request);
      })
      .catch(() => {
        onboardingStarted.current = false;
      });
  }, [nav.cancelPendingNavigation, engine.inside, me?.onboarding, canWrite, refreshSnapshot, nav.navigate, reloadMe]);

  useEffect(() => {
    if (!companionStore.resumeMain.current || !mainId || !me) return;
    companionStore.resumeMain.current = false;
    if (me.onboarding) return;
    if (atLeast(me, "write")) {
      if (!returning && !me.name?.trim()) return;
      nav.openHomeDefault();
      try {
        window.localStorage.setItem(WELCOMED_KEY, "1");
      } catch {}
    } else if (returning) void nav.summonRef.current(undefined, false);
  }, [mainId, me, returning]);

  useEffect(() => {
    if (!me || me.onboarding || !atLeast(me, "write") || !mainId || !me.name?.trim()) return;
    if (engine.started || engine.immersive || nav.windowOpen || companionStore.resumeMain.current || engine.onboardingFinishing.current) return;
    nav.openHomeDefault();
  }, [me, mainId, engine.started, engine.immersive, nav.windowOpen]);

  useEffect(() => {
    const onOpenView = (event: Event) => {
      const view = (event as CustomEvent<ViewTab>).detail;
      if (isViewTab(view) || view === "settings") nav.openViewRef.current(view);
    };
    window.addEventListener(OPEN_VIEW_EVENT, onOpenView);
    return () => window.removeEventListener(OPEN_VIEW_EVENT, onOpenView);
  }, []);

  useEffect(() => {
    if (!loaded) return;
    const params = new URLSearchParams(window.location.search);
    const rawView = params.get("view")?.trim().toLowerCase() ?? null;
    const viewAliases: Record<string, ViewTab> = {
      tasks: "quests",
      folders: "workshop",
      todos: "lists",
    };
    const resolvedView = rawView ? (viewAliases[rawView] ?? (isViewTab(rawView) ? rawView : null)) : null;
    const wanted = params.get("open") || resolvedView;
    companionStore.viewRestored.current = true;
    const settle = () => window.requestAnimationFrame(() => window.requestAnimationFrame(() => companionStore.setRestoreSettled(true)));
    if (!wanted) {
      let last: string | null = null;
      try {
        last = window.localStorage.getItem(`${companionStore.viewStore}.active`);
      } catch {}
      const lastKey = !last ? null : last === "browser" || last === "terminal" ? last : last.startsWith("agent:") ? last : isViewId(last) ? `view:${last}` : null;
      if (isViewTab(last) && lastKey && (paneOf(companionRef.current, lastKey) >= 0 || centerTabsCount(companionRef.current) > 0) && window.matchMedia("(min-width: 768px)").matches) {
        setCenterHosted(true);
        nav.openViewRef.current(last);
      }
      settle();
      return;
    }
    if (params.has("open")) {
      params.delete("open");
      const rest = params.toString();
      window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
    }
    if (resolvedView) {
      setCenterHosted(true);
      nav.openViewRef.current(resolvedView);
      settle();
      return;
    }
    const action = OPEN_ACTIONS[wanted];
    if (action) {
      nav.openActionRef.current(action);
      settle();
      return;
    }
    if (wanted.startsWith("section:")) {
      nav.openSection(wanted.slice(8));
      settle();
      return;
    }
    const slot = openSlotsRef.current.find((s) => s.key === wanted.toUpperCase());
    if (slot?.onClick) slot.onClick();
    settle();
  }, [loaded]);

  useEffect(() => {
    if (!loaded || !companionStore.restoreSettled) return;
    if (!focusedView || focusedView.startsWith("agent:")) return;
    const params = new URLSearchParams(window.location.search);
    const desired = focusedView === "home" ? null : focusedView;
    const current = params.get("view");
    if (current === desired) return;
    if (desired) params.set("view", desired);
    else params.delete("view");
    const rest = params.toString();
    window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
  }, [loaded, companionStore.restoreSettled, focusedView]);

  const callReady = useFeature("live_voice")?.state === "ready";
  const assistantLook = useMemo(() => (assistant ? residentFor(assistant).look : null), [assistant]);
  const assistantPortrait = usePortrait(assistantLook, 4);
  const playerPortrait = usePortrait(PLAYER_LOOK, 4);

  const railActive = nav.benchOver
    ? "O"
    : companionHost
      ? nav.questRoomInMain && focusedCenterTab?.key === MAIN_TAB
        ? "Q"
        : focusedView
          ? focusedView.startsWith("agent:")
            ? mainId && focusedView === `agent:${mainId}`
              ? "P"
              : null
            : VIEW_SLOT[focusedView] ?? null
          : null
      : nav.windowKey === "board"
        ? nav.board === "quests"
          ? "Q"
          : "G"
        : nav.windowKey === "history"
          ? "Q"
        : nav.windowKey === "chat"
          ? "C"
          : nav.windowKey === "inbox"
          ? "N"
          : nav.windowKey === "reports"
              ? nav.reports?.collection === "workspaces"
                ? "B"
                : "R"
              : mainId && nav.windowKey === `agent:${mainId}`
                ? "P"
                : nav.windowKey === "quick"
                  ? "K"
                  : nav.windowKey === "workshop"
                    ? "O"
                    : nav.windowKey === "browser"
                      ? "I"
                      : nav.windowKey === "terminal"
                        ? "T"
                            : nav.windowKey === "home"
                              ? "H"
                              : null;

  const taskBadgeCount = useMemo(() => agents.reduce((n, a) => n + dedupeAgentJobs(a.jobs).length, 0), [agents]);
  const navRefForSlots = useRef(nav);
  navRefForSlots.current = nav;
  const voiceRefForSlots = useRef(voice);
  voiceRefForSlots.current = voice;
  const dockSlots: Slot[] = useMemo(
    () => [
      ...(canWrite ? [{ key: "N", label: "Inbox", hint: "Everything waiting on you", group: 0, icon: SLOT_ICONS.Inbox, badge: notes.unread, onClick: () => navRefForSlots.current.openInboxSurface() }] : []),
      { key: "C", label: "Chat", group: 0, icon: SLOT_ICONS.Chat, badge: chatUnread, onClick: () => navRefForSlots.current.openChatSurface() },
      ...(canWrite
        ? [
            {
              key: "P",
              label: assistant ? assistant.name : "Main agent",
              hint: assistant ? `${assistant.name}, your main agent` : "Summon your main agent",
              group: 0,
              icon: SLOT_ICONS.Main,
              image: assistant ? assistantPortrait : undefined,
              tone: "gold" as const,
              onClick: () => void navRefForSlots.current.summonAssistant(undefined, false),
            },
          ]
        : []),
      ...(canWrite ? [{ key: "K", label: "Quick chat", hint: "A side chat with an agent's memory", group: 0, icon: SLOT_ICONS.Quick, onClick: () => navRefForSlots.current.openQuickSurface() }] : []),
      { key: "Q", label: "Tasks", group: 1, icon: SLOT_ICONS.Quests, badge: taskBadgeCount, onClick: () => navRefForSlots.current.openBoardQuestsSurface() },
      { key: "G", label: "Agents", group: 1, icon: SLOT_ICONS.Agents, onClick: () => navRefForSlots.current.openBoardAgentsSurface() },
      { key: "B", label: "Workspaces", hint: SOLO ? "Boards with a room for your agents" : "Shared boards with a room for your people and agents", group: 4, icon: SLOT_ICONS.Workspace, onClick: () => window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE, { detail: { keepConversations: false } })) },
      { key: "R", label: "Pages", group: 4, icon: SLOT_ICONS.Reports, onClick: () => void navRefForSlots.current.navigate({ kind: "report", id: null, loaded: true, keepConversations: false }) },
      ...(canWrite ? [{ key: "O", label: "Folders", group: 2, icon: SLOT_ICONS.Workshop, onClick: () => navRefForSlots.current.openFolderShopSurface() }] : []),
      ...(canRead && isDesktopApp() ? [{ key: "I", label: "Browser", hint: "Browse the web with your agents beside you", group: 2, icon: SLOT_ICONS.Browser, onClick: () => window.dispatchEvent(new CustomEvent(OPEN_BROWSER, { detail: { keepConversations: false } })) }] : []),
      ...(canWrite && nav.terminalFeature?.state !== "unavailable"
        ? [
            {
              key: "T",
              label: "Terminal",
              hint: !nav.terminalOpen && nav.terminalsRunning ? `Terminal, ${nav.terminalsRunning} still running` : undefined,
              group: 2,
              icon: SLOT_ICONS.Terminal,
              badge: nav.terminalOpen ? 0 : nav.terminalsRunning,
              badgeLabel: "running",
              onClick: () => navRefForSlots.current.openTerminal(),
            },
          ]
        : []),
      ...(canWrite
        ? [
            {
              key: "V",
              label: callReady ? "Call" : voice.talk.state === "listening" ? "Listening" : "Talk",
              hint: callReady ? "Call your agent" : "Hold to talk, tap for voice chat",
              group: 3,
              icon: SLOT_ICONS.Talk,
              tone: voice.talk.state === "listening" ? ("live" as const) : ("plain" as const),
              onClick: () => voiceRefForSlots.current.openVoice(),
              ...(callReady
                ? {}
                : {
                    onPress: () => {
                      voiceRefForSlots.current.talkPressedAt.current = Date.now();
                      voiceRefForSlots.current.talkNavigation.current = navRefForSlots.current.cancelPendingNavigation();
                      voiceRefForSlots.current.talk.start();
                    },
                    onRelease: () => {
                      const pressedAt = voiceRefForSlots.current.talkPressedAt.current;
                      voiceRefForSlots.current.talkPressedAt.current = 0;
                      const tap = pressedAt > 0 && Date.now() - pressedAt < 300;
                      void voiceRefForSlots.current.talk.stop();
                      if (tap) voiceRefForSlots.current.openVoice();
                    },
                    onCancel: () => {
                      voiceRefForSlots.current.talkPressedAt.current = 0;
                      voiceRefForSlots.current.talkNavigation.current = null;
                      voiceRefForSlots.current.talk.cancel();
                    },
                  }),
            },
          ]
        : []),
    ],
    [
      chatUnread,
      canWrite,
      canRead,
      isAdmin,
      assistant,
      assistantPortrait,
      taskBadgeCount,
      notes.unread,
      nav.terminalFeature?.state,
      nav.terminalOpen,
      nav.terminalsRunning,
      callReady,
      voice.talk.state,
    ],
  );
  openSlotsRef.current = dockSlots;

  const workspaceDetailOpen = nav.inWorkspace || (focusedView === "workspaces" && Boolean(nav.workspacesReport.id));
  const taskDetailOpen = Boolean(nav.questsTask) || nav.questRoomInMain;
  const pageDetailOpen = focusedView === "pages" && Boolean(nav.pagesReport.id);
  const talkSlot = useMemo(() => dockSlots.find((slot) => slot.group === 3) ?? null, [dockSlots]);
  const railStateRef = useRef({ windowOpen: nav.windowOpen, railActive, workspaceDetailOpen, taskDetailOpen, pageDetailOpen });
  railStateRef.current = { windowOpen: nav.windowOpen, railActive, workspaceDetailOpen, taskDetailOpen, pageDetailOpen };
  const shellSlots = useMemo(
    () =>
      dockSlots
        .filter((slot) => slot.group !== 3)
        .map((slot) => ({
          ...slot,
          onClick: () => {
            const state = railStateRef.current;
            const detailOpen =
              (slot.key === "B" && state.workspaceDetailOpen) ||
              (slot.key === "Q" && state.taskDetailOpen) ||
              (slot.key === "R" && state.pageDetailOpen);
            if (state.windowOpen && state.railActive === slot.key && !detailOpen) {
              navRefForSlots.current.railNavigation.current = false;
              return;
            }
            slot.onClick?.();
          },
        })),
    [dockSlots],
  );
  shellSlotsRef.current = shellSlots;

  const railSlots = useMemo(
    () =>
      shellSlots
        .filter((slot) => slot.key !== "P" && slot.key !== "U")
        .map((slot) => ({
          ...slot,
          onClick: () => {
            navRefForSlots.current.railNavigation.current = true;
            window.setTimeout(() => {
              navRefForSlots.current.railNavigation.current = false;
            }, 600);
            slot.onClick?.();
          },
        })),
    [shellSlots],
  );

  const homeFront = !nav.benchOver && nav.windowOpen && railActive === "H";
  const homeInFront = useRef(false);
  homeInFront.current = focusedView === "home" || nav.windowKey === "home";
  const bare = engine.immersive && engine.started && !nav.windowOpen;
  const chromeHidden = bare || engine.onboardingFull;
  const stageFull = bare || engine.onboardingFull;
  const townOn = !(nav.menu && !engine.onboardingStageHidden) && !engine.townHandoff;
  const viewMotion = nav.menu ? VIEW_MOTION : MODAL_MOTION;
  const hudHide = nav.overlay ? "invisible opacity-0" : "visible opacity-100";
  const questIdentity = me?.id ?? null;
  const conversationUncovered = !nav.proOpen && !nav.paletteOpen && !nav.shortcutsOpen && !nav.notesOpen;
  const conversationTop = !conversationUncovered ? "covered" : nav.workbench ? "workbench" : nav.windowKey;
  const conversationForeground: ConversationForeground = useMemo(
    () => ({ documentVisible, top: conversationTop, wide }),
    [documentVisible, conversationTop, wide],
  );
  const terminalVisible = terminalOnScreen({ inPane: terminalInPane, tabsShown: companionHost, front: nav.terminalFront });
  const activeTerminalAttach = useMemo(
    () =>
      terminalVisible
        ? {
            on: "Sends your terminal selection, or its last lines",
            off: "Terminal not sent",
            read: () => navRefForSlots.current.terminalReader.current?.() ?? null,
          }
        : undefined,
    [terminalVisible],
  );
  const besideChat = useMemo(() => chatTabFor(nav.sideId), [nav.sideId, channelList, chatAgents, mainId]);
  const besideShown = tabbed && !!besideChat && tabShown(companion, besideChat.key);
  const roomTab = useMemo(() => (nav.boardId ? roomTabFor(nav.boardId) : null), [nav.boardId, nav.railDetail?.report.title, nav.boardSelection.title, tabLibrary]);
  const roomShown = !!roomTab && tabShown(companion, roomTab.key);
  const ownWorkspace = Boolean(nav.railDetail && me?.id && nav.railDetail.report.owner_user_id === me.id);
  const canCallAboutWorkspace = Boolean(nav.inWorkspace && ownWorkspace && mainId && nav.boardId);
  const callAboutRef = useRef({ mainId, boardId: nav.boardId, openChatBeside });
  callAboutRef.current = { mainId, boardId: nav.boardId, openChatBeside };
  const callAboutWorkspace = useMemo(
    () =>
      canCallAboutWorkspace
        ? () => {
            const current = callAboutRef.current;
            if (!current.mainId || !current.boardId) return;
            current.openChatBeside(current.mainId);
            window.dispatchEvent(new CustomEvent(CALL_ABOUT_EVENT, { detail: { about: `report:${current.boardId}` } }));
          }
        : null,
    [canCallAboutWorkspace],
  );

  const surfaceActionsRef = useRef({
    chatTabFor,
    roomTabFor,
    openChatBeside,
    openTerminalTab,
    openWebBeside,
    watchAgentBrowser,
    openBenchSession,
    showWorkspaceRoom,
    restoreSavedSplit: (id: string) => {
      const split = companionStore.savedSplits.find((x) => x.id === id);
      if (!split) return;
      companionStore.writeSplits((all) => all.filter((x) => x.id !== split.id));
      setCenterHosted(true);
      changeCompanion((c) => rehomeHiddenMain(restoreSplit(c, split)));
    },
  });
  surfaceActionsRef.current = {
    chatTabFor,
    roomTabFor,
    openChatBeside,
    openTerminalTab,
    openWebBeside,
    watchAgentBrowser,
    openBenchSession,
    showWorkspaceRoom,
    restoreSavedSplit: (id: string) => {
      const split = companionStore.savedSplits.find((x) => x.id === id);
      if (!split) return;
      companionStore.writeSplits((all) => all.filter((x) => x.id !== split.id));
      setCenterHosted(true);
      changeCompanion((c) => rehomeHiddenMain(restoreSplit(c, split)));
    },
  };
  const stableSurfaceActions = useMemo(
    () => ({
      chatTabFor: (target: string | null) => surfaceActionsRef.current.chatTabFor(target),
      roomTabFor: (reportId: string) => surfaceActionsRef.current.roomTabFor(reportId),
      openChatBeside: (target: string | null, anchor?: number) => surfaceActionsRef.current.openChatBeside(target, anchor),
      openTerminalTab: (device: string | null, pane?: number) => surfaceActionsRef.current.openTerminalTab(device, pane),
      openWebBeside: () => surfaceActionsRef.current.openWebBeside(),
      watchAgentBrowser: (agentId: string) => surfaceActionsRef.current.watchAgentBrowser(agentId),
      openBenchSession: (sessionId: string, agentId: string | null, title: string, show: boolean) => surfaceActionsRef.current.openBenchSession(sessionId, agentId, title, show),
      showWorkspaceRoom: (anchor?: number) => surfaceActionsRef.current.showWorkspaceRoom(anchor),
      restoreSavedSplit: (id: string) => surfaceActionsRef.current.restoreSavedSplit(id),
    }),
    [],
  );

  const welcomeMain = useMemo(() => (mainId ? agents.find((a) => a.id === mainId) ?? null : null), [agents, mainId]);
  const welcomeRef = useRef({ welcomeMain, callMe, enterLoka: engine.enterLoka, openAgent: nav.openAgent, rename });
  welcomeRef.current = { welcomeMain, callMe, enterLoka: engine.enterLoka, openAgent: nav.openAgent, rename };
  const openWelcomeMain = useCallback(() => {
    const current = welcomeRef.current;
    current.enterLoka(current.welcomeMain ? () => current.openAgent(current.welcomeMain!.id) : undefined);
  }, []);
  const startNamed = useCallback(async (event: React.FormEvent) => {
    event.preventDefault();
    const name = welcomeRef.current.callMe.trim();
    if (!name) return;
    setNaming(true);
    const ok = await welcomeRef.current.rename(name);
    setNaming(false);
    if (!ok) {
      setNameProblem("Use letters or numbers, up to 40 characters.");
      return;
    }
    openWelcomeMain();
  }, [openWelcomeMain]);

  const chrome = useMemo(
    () => ({
      documentVisible,
      wide,
      tabbed,
      phoneScreen,
      desktopApp,
      railActive,
      dockSlots,
      talkSlot,
      shellSlots,
      railSlots,
      homeFront,
      bare,
      chromeHidden,
      stageFull,
      townOn,
      viewMotion,
      hudHide,
      questIdentity,
    }),
    [
      documentVisible,
      wide,
      tabbed,
      phoneScreen,
      desktopApp,
      railActive,
      dockSlots,
      talkSlot,
      shellSlots,
      railSlots,
      homeFront,
      bare,
      chromeHidden,
      stageFull,
      townOn,
      viewMotion,
      hudHide,
      questIdentity,
    ],
  );

  const welcome = useMemo(
    () => ({
      returning,
      callMe,
      setCallMe,
      naming,
      nameProblem,
      setNameProblem,
      startNamed,
      openWelcomeMain,
      welcomeMain,
      assistantLook,
      onboardingStarted,
      playerPortrait,
    }),
    [
      returning,
      callMe,
      naming,
      nameProblem,
      startNamed,
      openWelcomeMain,
      welcomeMain,
      assistantLook,
      playerPortrait,
    ],
  );

  const surface = useMemo(
    () => ({
      agentAccess,
      chatAgents,
      chatInitialTitle,
      viewTabForWindow,
      companionHost,
      showMainTab,
      focusedCenterTab,
      focusedView,
      windowTitleKey,
      terminalInPane,
      terminalActive,
      activeTerminalAttach,
      conversationForeground,
      besideChat,
      besideShown,
      roomTab,
      roomShown,
      callAboutWorkspace,
      openTabHere,
      openWithPaneHint,
      closeCompanionTab,
      closeCompanionTabs: companionStore.closeCompanionTabs,
      homeInFront,
      benchSessionKey,
      terminalDevices,
      callReady,
      ...stableSurfaceActions,
    }),
    [
      agentAccess,
      chatAgents,
      chatInitialTitle,
      viewTabForWindow,
      companionHost,
      showMainTab,
      focusedCenterTab,
      focusedView,
      windowTitleKey,
      terminalInPane,
      terminalActive,
      activeTerminalAttach,
      conversationForeground,
      besideChat,
      besideShown,
      roomTab,
      roomShown,
      callAboutWorkspace,
      openTabHere,
      openWithPaneHint,
      closeCompanionTab,
      companionStore.closeCompanionTabs,
      benchSessionKey,
      terminalDevices,
      callReady,
      stableSurfaceActions,
    ],
  );

  return { data, nav, companionStore, engine, voice, chrome, welcome, surface };
}

type WorldShellSlices = ReturnType<typeof useWorldShellValue>;
export type WorldChromeSlice = WorldShellSlices["chrome"];
export type WorldWelcomeSlice = WorldShellSlices["welcome"];
export type WorldSurfaceSlice = WorldShellSlices["surface"];
export type WorldShellContextValue = {
  data: WorldShellSlices["data"];
  nav: WorldShellSlices["nav"];
  companionStore: WorldShellSlices["companionStore"];
  engine: WorldShellSlices["engine"];
  voice: WorldShellSlices["voice"];
} & WorldChromeSlice & WorldWelcomeSlice & WorldSurfaceSlice;

const WorldDataContext = createContext<WorldShellSlices["data"] | null>(null);
const WorldNavContext = createContext<WorldShellSlices["nav"] | null>(null);
const WorldCompanionContext = createContext<WorldShellSlices["companionStore"] | null>(null);
const WorldEngineContext = createContext<WorldShellSlices["engine"] | null>(null);
const WorldVoiceContext = createContext<WorldShellSlices["voice"] | null>(null);
const WorldChromeContext = createContext<WorldChromeSlice | null>(null);
const WorldWelcomeContext = createContext<WorldWelcomeSlice | null>(null);
const WorldSurfaceContext = createContext<WorldSurfaceSlice | null>(null);

export function WorldShellProvider({
  initialMe,
  initialWorld,
  children,
}: {
  initialMe: Me | null;
  initialWorld?: Promise<WorldStartupSnapshot | null>;
  children: ReactNode;
}) {
  const slices = useWorldShellValue({ initialMe, initialWorld });
  return (
    <WorldDataContext.Provider value={slices.data}>
      <WorldNavContext.Provider value={slices.nav}>
        <WorldCompanionContext.Provider value={slices.companionStore}>
          <WorldEngineContext.Provider value={slices.engine}>
            <WorldVoiceContext.Provider value={slices.voice}>
              <WorldChromeContext.Provider value={slices.chrome}>
                <WorldWelcomeContext.Provider value={slices.welcome}>
                  <WorldSurfaceContext.Provider value={slices.surface}>{children}</WorldSurfaceContext.Provider>
                </WorldWelcomeContext.Provider>
              </WorldChromeContext.Provider>
            </WorldVoiceContext.Provider>
          </WorldEngineContext.Provider>
        </WorldCompanionContext.Provider>
      </WorldNavContext.Provider>
    </WorldDataContext.Provider>
  );
}

export function useWorldDataSlice(): WorldShellSlices["data"] {
  const value = useContext(WorldDataContext);
  if (!value) throw new Error("useWorldDataSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldNavSlice(): WorldShellSlices["nav"] {
  const value = useContext(WorldNavContext);
  if (!value) throw new Error("useWorldNavSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldCompanionSlice(): WorldShellSlices["companionStore"] {
  const value = useContext(WorldCompanionContext);
  if (!value) throw new Error("useWorldCompanionSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldEngineSlice(): WorldShellSlices["engine"] {
  const value = useContext(WorldEngineContext);
  if (!value) throw new Error("useWorldEngineSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldVoiceSlice(): WorldShellSlices["voice"] {
  const value = useContext(WorldVoiceContext);
  if (!value) throw new Error("useWorldVoiceSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldChromeSlice(): WorldChromeSlice {
  const value = useContext(WorldChromeContext);
  if (!value) throw new Error("useWorldChromeSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldWelcomeSlice(): WorldWelcomeSlice {
  const value = useContext(WorldWelcomeContext);
  if (!value) throw new Error("useWorldWelcomeSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldSurfaceSlice(): WorldSurfaceSlice {
  const value = useContext(WorldSurfaceContext);
  if (!value) throw new Error("useWorldSurfaceSlice must be used inside WorldShellProvider");
  return value;
}

export function useWorldShell(): WorldShellContextValue {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const engine = useWorldEngineSlice();
  const voice = useWorldVoiceSlice();
  const chrome = useWorldChromeSlice();
  const welcome = useWorldWelcomeSlice();
  const surface = useWorldSurfaceSlice();
  return useMemo(
    () => ({ data, nav, companionStore, engine, voice, ...chrome, ...welcome, ...surface }),
    [data, nav, companionStore, engine, voice, chrome, welcome, surface],
  );
}
