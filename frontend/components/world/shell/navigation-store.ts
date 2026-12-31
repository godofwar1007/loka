"use client";

import { useCallback, useEffect, useMemo, useReducer, useRef, useState, type RefObject } from "react";
import { browserApi, isDesktopApp } from "@/lib/desktop";
import type { BrowserShow } from "@/lib/in-app-browser";
import {
  centerColumns,
  EMPTY_COMPANION,
  makeTab,
  openBeside,
  paneOf,
  placeBeside,
  rehomeHiddenMain,
  type Beside,
} from "@/lib/companion";
import {
  applyNavigationDestination,
  foregroundWindowLayer,
  guardedDetailLoader,
  navigationRequests,
  raiseWindowLayer,
  runNavigation,
  type ExactMapDestination,
  type ExactWorldLink,
  type WindowLayer,
} from "@/lib/exact-world-navigation";
import { OPEN_ACADEMY, type AcademyTarget, type Opens, type Surface } from "@/lib/loka";
import { ReportError, type ReportDetail } from "@/lib/reports";
import type { QuoteTargetState } from "@/lib/side-target";
import { nextPresence } from "@/lib/terminal-close";
import type { ViewTab } from "@/lib/view-tabs";
import type { ChannelDetail, ChannelMessage, QuestRoomPage, Todo, WorldAgent, WorldItem } from "@/lib/world";
import { opensAsWorkspace } from "@/lib/workspace-layout";
import type { AwayState } from "../away-card";
import type { TerminalPaletteCommand } from "../desktop-command-palette";
import { useRecentAgentTabs } from "../desktop-recent-tabs";
import type { LokaEngine, Target } from "../engine";
import type { Me, ProfileAction, Slot } from "../hud";
import type { LokaSheet } from "../loka-ui";
import { requestJump, type LinkedMessage } from "../message-links";
import { readMinimapShown, saveMinimapShown } from "../minimap";
import type { PlaceAction } from "../places";
import type { PlaceSheet } from "../places-ui";
import { useFeature } from "../setup-hint";
import type { TerminalCommand } from "../terminal";
import type { OpenWorkshopDetail } from "../workbench/bridge";
import type { CompanionStore } from "./companion-store";
import { besideSide, type OpenAction } from "./helpers";
import { resolveNavigationTarget } from "./navigation-resolver";
import type {
  AgentMessageFocus,
  BoardView,
  NavigationRequest,
  NavigationTarget,
  ReportTarget,
  ResolvedNavigation,
  SessionFocus,
} from "./types";
import { useNavigationListeners } from "./use-navigation-listeners";
import { useChatMemory, useTerminalHost } from "./use-terminal-host";
import type { WorldData } from "./use-world-data";

const useForegroundState = useState;
const useForegroundAction = useCallback;

export const VIEW_SLOT: Record<string, string> = {
  home: "H",
  inbox: "N",
  chat: "C",
  pages: "R",
  workspaces: "B",
  browser: "I",
  terminal: "T",
  quests: "Q",
  agents: "G",
  quick: "K",
  workshop: "O",
  marketplace: "M",
};

export interface WorldNavigationDeps {
  initialMe: Me | null;
  data: WorldData;
  tabbed: boolean;
  inside: boolean;
  setImmersive: (on: boolean) => void;
  engineRef: RefObject<LokaEngine | null>;
  canvasRef: RefObject<HTMLCanvasElement | null>;
  voiceAgentId: string | null;
  travelRef: RefObject<(to: string, label?: string) => Promise<void>>;
  setScene: React.Dispatch<React.SetStateAction<{ placeId: string; title: string; room?: string; at?: { x: number; y: number } } | null>>;
  shellSlotsRef: RefObject<Slot[]>;
  onClearInjected: () => void;
}

export function useWorldNavigation(deps: WorldNavigationDeps) {
  const {
    initialMe,
    data,
    tabbed,
    inside,
    setImmersive,
    engineRef,
    canvasRef,
    voiceAgentId,
    travelRef,
    setScene,
    shellSlotsRef,
    onClearInjected,
  } = deps;

  const {
    me,
    meRef,
    agents,
    allAgents,
    agentsRef,
    allAgentsRef,
    loaded,
    rosterIdentity,
    scopeIdentity,
    assistant,
    myAgents,
    canRead,
    canWrite,
    isAdmin,
    worldTeams,
    activeTeams,
    workspaceStoreRef,
    rememberWorkspaceRef,
    pushToast,
    storeAgent,
    refreshSnapshot,
    reloadMe,
    load,
    itemsRef,
    regionDetailRef,
    focusedTeam,
    setFocusedTeam,
    focusedTeamRef,
    teamAccess,
    teamListTrusted,
    rejectedTeam,
    syncTeamReauthorization,
  } = data;

  const [dialog, setDialog] = useForegroundState<Target | null>(null);
  const [board, setBoard] = useForegroundState<BoardView | false>(false);
  const [creatingAgent, setCreatingAgent] = useForegroundState(false);
  const [history, setHistory] = useForegroundState<string | null | false>(false);
  const [quick, setQuick] = useForegroundState<{ agentId?: string; sessionId?: string } | false>(false);
  const [historyFocus, setHistoryFocus] = useState<(SessionFocus & { page?: QuestRoomPage; request?: number }) | null>(null);
  const questRoomOpen = history !== false && !!historyFocus?.taskId && !historyFocus.sessionId;
  const [notesOpen, setNotesOpen] = useForegroundState(false);
  const [windowLayers, setWindowLayers] = useForegroundState<WindowLayer[]>(["terminal", "agent", "chat"]);
  const raiseLayer = useForegroundAction((layer: WindowLayer) => setWindowLayers((order) => raiseWindowLayer(order, layer)), []);
  const [chatOpen, setChatOpen] = useForegroundState(false);
  const chatOpenRef = useRef(chatOpen);
  chatOpenRef.current = chatOpen;
  const chatAgentsRef = useRef<WorldAgent[]>([]);
  const [homeOpen, setHomeOpen] = useForegroundState<boolean>(false);
  const [awayDigest, setAwayDigest] = useState<AwayState | null>(null);
  const [awayRequest, setAwayRequest] = useState(0);
  const [proOpen, setProOpen] = useForegroundState(false);
  const [listsOpen, setListsOpen] = useForegroundState(false);
  const [questsTask, setQuestsTask] = useForegroundState<{ id: string; agentId: string | null } | null>(null);
  const [todoPeek, setTodoPeek] = useState<string | null>(null);
  const listsOpenRef = useRef(false);
  listsOpenRef.current = listsOpen;
  const [worldLink, setWorldLink] = useState<ExactWorldLink | null>(null);
  const [linkedPlaceName, setLinkedPlaceName] = useState<string | null>(null);
  const [linkedMap, setLinkedMap] = useState<{ destination: ExactMapDestination; request: number } | null>(null);
  const navigationRequest = useRef(navigationRequests()).current;
  const navigationDetailLoader = useRef(guardedDetailLoader()).current;
  const worldLinkRef = useRef(worldLink);
  worldLinkRef.current = worldLink;
  const navigateRef = useRef<(target: NavigationTarget, navigation?: NavigationRequest) => Promise<void>>(async () => {});
  const worldLinkRequest = useRef(0);
  const linkedTravelPending = useRef<number | null>(null);
  const traveling = useRef(false);
  const travelRun = useRef(0);
  const [reports, setReports] = useForegroundState<ReportTarget | null>(null);
  const [focusedList, setFocusedList] = useState<WorldItem>();
  const reportLeaveRequest = useRef<((current: () => boolean) => Promise<boolean>) | null>(null);
  const [todoFocus, setTodoFocus] = useState<{ todo: Todo; nonce: number } | null>(null);
  const reportsVisible = useRef(false);
  const [sheet, setSheet] = useForegroundState<PlaceSheet | null>(null);
  const [loka, setLoka] = useForegroundState<LokaSheet | null>(null);
  const lokaRef = useRef<LokaSheet | null>(null);
  lokaRef.current = loka;
  const [waitingOn, setWaitingOn] = useState<string | null>(null);
  const [mapOpen, setMapOpen] = useState(false);
  const [mapShown, setMapShown] = useState<boolean | null>(null);
  useEffect(() => {
    if (mapShown === null) setMapShown(readMinimapShown());
    else saveMinimapShown(mapShown);
  }, [mapShown]);
  const [musicOpen, setMusicOpen] = useState(false);

  const updateWorldLink = useCallback((kind: "team" | "list" | "place" | "region", id: string | null) => {
    setWorldLink(id ? { kind, id } : null);
    const params = new URLSearchParams(window.location.search);
    for (const key of ["team", "list", "place", "region"]) params.delete(key);
    if (id) params.set(kind, id);
    const rest = params.toString();
    window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
  }, []);

  const cancelPendingNavigation = useCallback(() => {
    const { request, current } = navigationRequest.begin();
    worldLinkRequest.current = request;
    travelRun.current += 1;
    traveling.current = false;
    linkedTravelPending.current = null;
    engineRef.current?.cancelWalk();
    setLinkedMap(null);
    return { request, current };
  }, [navigationRequest, engineRef]);

  const commitForeground = useCallback(
    (apply: (request: number) => void, navigation?: NavigationRequest) => {
      const request = navigation ?? cancelPendingNavigation();
      if (request.current()) apply(request.request);
      return request;
    },
    [cancelPendingNavigation],
  );

  const clearWorldLink = useCallback(() => {
    commitForeground(() => {
      setLinkedPlaceName(null);
      updateWorldLink("place", null);
    });
  }, [commitForeground, updateWorldLink]);

  const [terminalPresence, moveTerminal] = useReducer(nextPresence, "closed");
  const terminalOpen = terminalPresence === "open";
  const terminalWindowed = terminalOpen;
  const terminalHost = useTerminalHost(me?.id ?? initialMe?.id ?? null, me?.org?.id ?? initialMe?.org?.id ?? null);
  const {
    terminalCommand, setTerminalCommand, terminalRequest, setTerminalRequest,
    terminalTalk, setTerminalTalk, terminalQuote, terminalCloser,
  } = terminalHost;
  const showTerminal = useForegroundAction(() => {
    raiseLayer("terminal");
    moveTerminal("open");
    setTerminalCommand({ id: Date.now(), action: "focus" });
  }, [raiseLayer]);

  const [browserOpen, setBrowserOpen] = useForegroundState(false);
  const browserFrontRef = useRef(false);
  const terminalBesideRef = useRef(false);
  const [browserUrl, setBrowserUrl] = useState<string | null>(null);
  const [browserShow, setBrowserShow] = useState<BrowserShow | null>(null);
  const showAgentBrowsersRef = useRef<(show: BrowserShow) => void>(() => {});
  const { sideId, rememberSide, sideRef, chatLast, rememberChat, recentAgents, rememberRecentAgent } = useChatMemory(me?.id ?? null, me?.org?.id ?? null);
  const chatLastRef = useRef(chatLast);
  chatLastRef.current = chatLast;
  const terminalSplitRef = useRef<(side: Beside, then?: () => void) => boolean>(() => false);
  const terminalTabShown = useRef(false);
  const terminalHasTabRef = useRef(false);
  const tabbedTerminalHostRef = useRef(false);
  const [changelogOpen, setChangelogOpen] = useForegroundState(false);
  const [marketplaceOpen, setMarketplaceOpen] = useForegroundState(false);
  const [inboxOpen, setInboxOpen] = useForegroundState(false);
  const [folderShop, setFolderShop] = useForegroundState(false);
  const terminalFeature = useFeature("terminal");
  const browserFeature = useFeature("browser");
  const [youOpen, setYouOpen] = useForegroundState(false);
  const [focusSection, setFocusSection] = useState<{ id: string; at: number; recordId?: string } | null>(null);
  const [paletteOpen, setPaletteOpen] = useForegroundState(false);
  const [shortcutsOpen, setShortcutsOpen] = useForegroundState(false);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [workbench, setWorkbench] = useForegroundState<OpenWorkshopDetail | null>(null);
  const closeWorkbench = useRef<(() => Promise<boolean>) | null>(null);
  const workbenchCloseNavigation = useRef<NavigationRequest | null>(null);
  const benchOver = tabbed ? null : workbench;
  const benchSeen = useRef(workbench);
  const shopWas = useRef(folderShop);
  const benchOpening = useRef(false);

  useEffect(() => {
    if (workbench === benchSeen.current) return;
    benchSeen.current = workbench;
    if (workbench && tabbed) {
      benchOpening.current = true;
      commitForeground(() => setFolderShop(true));
    }
  }, [workbench, tabbed, setFolderShop, commitForeground]);
  useEffect(() => {
    const was = shopWas.current;
    shopWas.current = folderShop;
    if (folderShop) benchOpening.current = false;
    if (was && !folderShop && tabbed && !benchOpening.current) commitForeground(() => setWorkbench(null));
  }, [folderShop, tabbed, setWorkbench, commitForeground]);

  const [chatChannel, setChatChannel] = useState<string | null>(null);
  const chatChannelRef = useRef(chatChannel);
  chatChannelRef.current = chatChannel;
  const [chatAgent, setChatAgent] = useState<string | null>(null);
  const chatAgentRef = useRef(chatAgent);
  chatAgentRef.current = chatAgent;
  const [agentMessageFocus, setAgentMessageFocus] = useState<AgentMessageFocus>();
  const [agentTabRequest, setAgentTabRequest] = useState<{ agentId: string; nonce: number; tab: "work" } | null>(null);
  const [messageJump, setMessageJump] = useState<{ link: LinkedMessage; current: () => boolean; tabKey?: string } | null>(null);
  useEffect(() => {
    if (messageJump?.current()) requestJump(messageJump.link, messageJump.current, messageJump.tabKey);
  }, [messageJump]);
  const [chatFocus, setChatFocus] = useState<{ id: string; nonce: number } | null>(null);
  const [chatChannelFocus, setChatChannelFocus] = useState<{ id: string; nonce: number; thread?: { root: number; reply: number }; message?: ChannelMessage; detail?: ChannelDetail } | null>(null);
  const talkingTo = dialog?.kind === "resident" ? dialog.id : chatOpen ? chatLast.agentId : null;
  data.talkingToRef.current = talkingTo;
  useEffect(() => {
    if (!talkingTo) return;
    rememberRecentAgent(talkingTo);
  }, [talkingTo, rememberRecentAgent]);

  const [windowSyncNonce, setWindowSyncNonce] = useState(0);
  const [pagesReport, setPagesReport] = useState<ReportTarget>({ id: null, loaded: true, collection: "reports" });
  const [workspacesReport, setWorkspacesReport] = useState<ReportTarget>({ id: null, loaded: true, collection: "workspaces" });
  const [lastAgentsView, setLastAgentsView] = useState<"residents" | "teams">("residents");
  const [lastAcademy, setLastAcademy] = useState<{ tab?: "courses" | "progress" } & AcademyTarget>({});
  const openViewRef = useRef<(view: ViewTab) => void>(() => {});
  const lastWindowSync = useRef<string>("");
  const railNavigation = useRef(false);
  const hintOnSync = useRef(false);
  const openActionRef = useRef<(action: OpenAction) => void>(() => {});
  const windowOpenRef = useRef(false);
  const sideHostRef = useRef(false);
  const chatBesideRef = useRef<(target: string | null) => void>(() => {});
  const lastChatTabKeyRef = useRef<string | null>(null);
  const quoteStateRef = useRef<Omit<QuoteTargetState, "wide">>({
    companion: EMPTY_COMPANION,
    companionHost: false,
    lastChatTabKey: null,
    chatViewTarget: null,
    roomChannels: {},
    openDialogAgentId: null,
    chatOpenTarget: null,
    sideHost: false,
    mainAgentId: null,
  });
  const quoteHintRef = useRef<(pane: number) => void>(() => {});
  const quoteTabRef = useRef<(tabKey: string, pane: number, splitBeside: boolean) => void>(() => {});

  const boardSelection = reports && (reports.collection === "workspaces" || reports.workspace) ? reports : workspacesReport;
  const boardId = boardSelection.id ?? null;
  const [workspaceDetail, setWorkspaceDetail] = useState<ReportDetail | null>(null);
  const railDetail = workspaceDetail && workspaceDetail.report.id === boardId ? workspaceDetail : null;
  const inWorkspace = Boolean(boardId) && !railDetail?.report.practice;
  const recent = useRecentAgentTabs(me?.id, me?.org?.id ?? null, agents, Boolean(me && rosterIdentity === scopeIdentity));

  const focusedTeamRecord = worldLink?.kind === "team" && focusedTeam?.access === teamAccess.current && focusedTeam.team.id === worldLink.id ? focusedTeam.team : null;
  useEffect(() => {
    teamListTrusted.current = true;
    const rejected = rejectedTeam.current;
    const link = worldLinkRef.current;
    if (link?.kind !== "team") {
      rejectedTeam.current = null;
      return;
    }
    const viewer = meRef.current?.id;
    const team = worldTeams.find((item) => item.id === link.id && (item.owner_user_id === viewer || item.members.some((member) => member.member_kind === "user" && member.member_id === viewer)));
    if (rejected?.id === link.id) {
      rejectedTeam.current = null;
      if (!rejected.denied && team) setFocusedTeam({ team, access: teamAccess.current });
      else updateWorldLink("team", null);
      return;
    }
    const focused = focusedTeamRef.current;
    if (team && focused?.access === teamAccess.current && focused.team.id === link.id) setFocusedTeam({ team, access: focused.access });
  }, [updateWorldLink, worldTeams]);
  useEffect(() => syncTeamReauthorization(worldLinkRef, updateWorldLink), [syncTeamReauthorization, updateWorldLink]);

  const companionStoreRef = useRef<CompanionStore | null>(null);
  const setCenterHostedRef = useCallback((value: boolean) => {
    companionStoreRef.current?.setCenterHosted(value);
  }, []);

  const clearMessageFocus = useCallback(() => {
    setAgentMessageFocus(undefined);
    setChatFocus(null);
    setChatChannelFocus(null);
    setMessageJump(null);
  }, []);
  const dismissMessageFocus = useCallback(() => {
    setAgentMessageFocus(undefined);
    setMessageJump(null);
  }, []);

  const closeCoveringPanels = useCallback(
    (navigation?: NavigationRequest) => {
      commitForeground(() => {
        setCreatingAgent(false);
        setYouOpen(false);
        setFolderShop(false);
        setChangelogOpen(false);
        setMarketplaceOpen(false);
        setInboxOpen(false);
        setBrowserOpen(false);
        setQuick(false);
        setNotesOpen(false);
        setPaletteOpen(false);
        setShortcutsOpen(false);
      }, navigation);
    },
    [commitForeground],
  );

  const showAuxiliary = useCallback(
    (show: (request: number) => void, navigation?: NavigationRequest) => {
      return commitForeground((request) => {
        setProOpen(false);
        setNotesOpen(false);
        setPaletteOpen(false);
        setShortcutsOpen(false);
        show(request);
      }, navigation);
    },
    [commitForeground],
  );

  const closeChat = useCallback(() => {
    const request = cancelPendingNavigation();
    clearMessageFocus();
    commitForeground(() => {
      setChatOpen(false);
      setChatChannel(null);
      setChatAgent(null);
    }, request);
  }, [cancelPendingNavigation, clearMessageFocus, commitForeground]);

  const keyboardOpen = useRef(false);
  const closePanelsForNavigation = useCallback(
    (keepConversations = false, navigation?: NavigationRequest) => {
      commitForeground(() => {
        closeCoveringPanels(navigation);
        setDialog((current) => (keepConversations && current?.kind === "resident" ? current : null));
        setBoard(false);
        setHistory(false);
        setHistoryFocus(null);
        setQuick(false);
        setNotesOpen(false);
        if (!keepConversations) {
          setChatOpen(false);
          setChatChannel(null);
          setChatAgent(null);
        }
        setAgentTabRequest(null);
        clearMessageFocus();
        setTodoFocus(null);
        setFocusedList(undefined);
        setFocusedTeam(null);
        setHomeOpen(false);
        setListsOpen(false);
        setReports(null);
        setPaletteOpen(false);
        setSheet(null);
        setLoka(null);
        if (!keepConversations) {
          lastWindowSync.current = "";
          setCenterHostedRef(false);
        }
        setLinkedPlaceName(null);
        updateWorldLink("place", null);
      }, navigation);
    },
    [clearMessageFocus, closeCoveringPanels, commitForeground, updateWorldLink, setCenterHostedRef],
  );

  const navigate = useCallback(
    async (target: NavigationTarget, navigation?: NavigationRequest) => {
      const request = navigation ?? cancelPendingNavigation();
      if (!request.current()) return;
      const details = navigationDetailLoader.begin(request.current);
      await runNavigation<ResolvedNavigation>(
        details.current,
        () =>
          resolveNavigationTarget(target, request, details, {
            meRef,
            agentsRef,
            allAgentsRef,
            activeTeams,
            teamAccess,
            teamListTrusted,
            rejectedTeam,
            storeAgent,
            refreshSnapshot,
            reloadMe,
          }),
        async () => {
          if (reportsVisible.current && reportLeaveRequest.current && !(await reportLeaveRequest.current(request.current))) return false;
          if (!request.current()) return false;
          workbenchCloseNavigation.current = request;
          try {
            return (await closeWorkbench.current?.()) !== false;
          } finally {
            workbenchCloseNavigation.current = null;
          }
        },
        (resolved) => {
          if (resolved.kind === "team" && resolved.teamAccess !== teamAccess.current) return;
          const wasChatOpen = chatOpenRef.current;
          const prevChatTarget = chatChannelRef.current
            ? `channel:${chatChannelRef.current}`
            : chatAgentRef.current
              ? `agent:${chatAgentRef.current}`
              : chatLastRef.current.channelId
                ? `channel:${chatLastRef.current.channelId}`
                : chatLastRef.current.agentId
                  ? `agent:${chatLastRef.current.agentId}`
                  : null;
          const quiet = "quiet" in target && Boolean(target.quiet);
          const sameChatTarget =
            !quiet &&
            (resolved.kind === "agent"
              ? true
              : resolved.kind === "channel"
                ? prevChatTarget === `channel:${resolved.id}`
                : resolved.kind === "chat-agent"
                  ? prevChatTarget === `agent:${resolved.id}`
                  : resolved.kind === "message"
                    ? resolved.link.kind === "agent" && resolved.link.agent_id
                      ? !(wasChatOpen && chatAgentsRef.current.some((agent) => agent.id === resolved.link.agent_id)) || prevChatTarget === `agent:${resolved.link.agent_id}`
                      : Boolean(resolved.link.channel_id && prevChatTarget === `channel:${resolved.link.channel_id}`)
                    : false);
          applyNavigationDestination(
            resolved,
            {
              closePanels: (keepConversations) => closePanelsForNavigation(keepConversations, request),
              closeTerminal: () => moveTerminal("cover"),
              showBoard: setBoard,
              prepare: () => {
                setShortcutsOpen(false);
                const params = new URLSearchParams(window.location.search);
                const before = params.toString();
                for (const key of ["msg", "quest", "report", "item", "todo", "practice", "agent"]) params.delete(key);
                if (resolved.kind === "agent") {
                  const slug = resolved.agent?.slug ?? allAgentsRef.current.find((agent) => agent.id === resolved.id)?.slug;
                  if (slug) params.set("agent", slug);
                }
                const rest = params.toString();
                if (rest !== before) window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
              },
              surface: (destination) => destination.show(request),
              agent: (destination) => {
                if (destination.agent) storeAgent(destination.agent);
                setAgentTabRequest(destination.tab ? { agentId: destination.id, nonce: request.request, tab: destination.tab } : null);
                raiseLayer("agent");
                setDialog({ kind: "resident", id: destination.id });
              },
              quest: (destination) => {
                setHistory(destination.agentId ?? null);
                setHistoryFocus({ taskId: destination.id, page: destination.page, request: request.request, item: destination.item ?? null });
              },
              reports: (destination) => {
                closeCoveringPanels(request);
                setDialog((current) => (current?.kind === "plot" ? null : current));
                setHomeOpen(false);
                setSheet(null);
                setLoka(null);
                setWaitingOn(null);
                const params = new URLSearchParams(window.location.search);
                const before = params.toString();
                params.delete("report");
                params.delete("item");
                params.delete("workspace");
                const rest = params.toString();
                if (rest !== before) window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
                const workspace = destination.workspace ?? opensAsWorkspace(workspaceStoreRef.current, destination.id, destination.collection === "workspaces" && !destination.detail?.report.practice);
                if (destination.workspace !== undefined) rememberWorkspaceRef.current(destination.id, destination.workspace ? { workspace: true } : { workspace: false });
                else if (workspace) rememberWorkspaceRef.current(destination.id, { workspace: true });
                setReports({ id: destination.id, item: destination.item, detail: destination.detail, request: request.request, workspace, collection: destination.collection, draft: destination.draft });
              },
              academy: (destination) => {
                if (destination.kind === "academy") setLoka({ kind: "academy", ...destination.target, request: request.request });
                else setLoka({ kind: "academy", reportId: destination.reportId, attemptId: destination.attemptId, request: request.request });
              },
              todo: (destination) => {
                setTodoFocus({ todo: destination.todo, nonce: request.request });
                setListsOpen(true);
              },
              person: () => undefined,
              channel: (destination) => {
                raiseLayer("chat");
                setChatAgent(null);
                setChatChannel(destination.id);
                setChatChannelFocus({ id: destination.id, nonce: request.request, detail: destination.detail });
                setChatOpen(true);
              },
              chatAgent: (destination) => {
                raiseLayer("chat");
                setChatChannel(null);
                setChatAgent(destination.id);
                setChatFocus({ id: destination.id, nonce: request.request });
                setChatOpen(true);
              },
              messageAgent: (destination) => {
                const link = destination.link;
                if (!link.agent_id) return;
                if (wasChatOpen && chatAgentsRef.current.some((agent) => agent.id === link.agent_id)) {
                  setAgentMessageFocus({ agentId: link.agent_id, nonce: request.request, surface: "chat", message: destination.agentMessage, thread: destination.agentThread });
                  raiseLayer("chat");
                  setChatChannel(null);
                  setChatAgent(link.agent_id);
                  setChatFocus({ id: link.agent_id, nonce: request.request });
                  setChatOpen(true);
                } else {
                  setAgentMessageFocus({ agentId: link.agent_id, nonce: request.request, surface: "agent", message: destination.agentMessage, thread: destination.agentThread });
                  raiseLayer("agent");
                  setDialog({ kind: "resident", id: link.agent_id });
                }
              },
              messageChannel: (destination) => {
                const link = destination.link;
                if (!link.channel_id) return;
                raiseLayer("chat");
                setChatAgent(null);
                setChatChannel(link.channel_id);
                setChatChannelFocus({ id: link.channel_id, nonce: request.request, thread: destination.thread, message: destination.message });
                setChatOpen(true);
              },
              message: (destination) => {
                if (!destination.thread && !destination.agentThread) setMessageJump({ link: destination.link, current: request.current });
              },
              team: (destination) => {
                updateWorldLink(destination.kind, destination.id);
                if (destination.team) setFocusedTeam({ team: destination.team, access: destination.teamAccess ?? teamAccess.current });
              },
              list: (destination) => {
                updateWorldLink(destination.kind, destination.id);
                setFocusedList(destination.item);
                setListsOpen(true);
              },
              map: (destination) => {
                setCenterHostedRef(false);
                updateWorldLink(destination.kind, destination.id);
                if (!destination.map) return;
                setLinkedPlaceName(destination.map.place?.name ?? null);
                setLinkedMap({ destination: destination.map, request: request.request });
              },
            },
            {
              keepConversations: "keepConversations" in target ? target.keepConversations : undefined,
              preservePanels: resolved.kind === "surface" && resolved.preservePanels,
              loadedList: target.kind === "list" && Boolean(target.item),
              messageTarget: resolved.kind === "message" ? (resolved.link.kind === "agent" && resolved.link.agent_id ? "agent" : resolved.link.channel_id ? "channel" : undefined) : undefined,
              threadedMessage: resolved.kind === "message" && Boolean(resolved.thread || resolved.agentThread),
            },
          );
          hintOnSync.current = sameChatTarget;
          setWindowSyncNonce((n) => n + 1);
        },
        (error) => {
          if (target.kind === "report" || target.kind === "canvas") {
            if (error instanceof ReportError && error.status === 404) {
              if (target.missing) target.missing();
              else pushToast({ id: Date.now(), text: "Link unavailable" });
              return;
            }
            pushToast({
              id: Date.now(),
              text: `Couldn't open ${target.kind === "canvas" ? "workspace" : "page"}`,
              onClick: () => {
                if (request.current()) void navigateRef.current(target);
              },
            });
            return;
          }
          pushToast({ id: Date.now(), text: target.kind === "practice" ? "Practice not found" : "Link unavailable" });
        },
      );
    },
    [cancelPendingNavigation, closeCoveringPanels, closePanelsForNavigation, load, navigationDetailLoader, reloadMe, storeAgent, updateWorldLink, setCenterHostedRef, pushToast],
  );
  navigateRef.current = navigate;

  const navigateSurface = (show: (request: NavigationRequest) => void, navigation?: NavigationRequest, keepConversations?: boolean) =>
    void navigate({ kind: "surface", show, keepConversations }, navigation);

  const openTerminal = (command?: TerminalCommand["action"], tab?: string, device?: string) => {
    const next = { id: Date.now(), action: command ?? "focus", tab, device } satisfies TerminalCommand;
    if (terminalTabShown.current && terminalSplitRef.current("right", () => setTerminalCommand(next))) return;
    navigateSurface(
      () => {
        raiseLayer("terminal");
        moveTerminal("open");
        setTerminalCommand(next);
      },
      undefined,
      false,
    );
  };
  const runTerminalCommand = (command: TerminalPaletteCommand) => {
    if ("beside" in command) {
      if (!terminalSplitRef.current(command.beside, () => setTerminalCommand({ id: Date.now(), action: "focus" }))) openTerminal();
      return;
    }
    if ("focus" in command) openTerminal("focus", command.focus);
    else openTerminal(command.action, undefined, command.device);
  };
  const openSettings = useCallback(() => {
    void navigate({
      kind: "surface",
      show: () => {
        setFocusSection(null);
        setYouOpen(true);
      },
    });
  }, [navigate]);
  const openAgent = useCallback(
    (id: string, request?: NavigationRequest, tab?: "work") => {
      void navigate({ kind: "agent", id, tab }, request);
    },
    [navigate],
  );
  const openSection = useCallback(
    (id: string, recordId?: string, navigation?: NavigationRequest) => {
      void navigate(
        {
          kind: "surface",
          show: (request) => {
            setYouOpen(true);
            setFocusSection({ id, at: request.request, recordId });
          },
        },
        navigation,
      );
    },
    [navigate],
  );
  const openDevices = useCallback(() => openSection("world-devices"), [openSection]);
  const openCreateAgent = useCallback(() => {
    void navigate({ kind: "surface", show: () => setCreatingAgent(true) });
  }, [navigate]);
  const openPalette = () =>
    showAuxiliary(() => {
      setPaletteQuery("");
      setPaletteOpen(true);
    });
  const openNotes = () => {
    if (notesOpen) commitForeground(() => setNotesOpen(false));
    else showAuxiliary(() => setNotesOpen(true));
  };
  const summonAssistant = (request?: NavigationRequest, keepConversations?: boolean) => navigate({ kind: "assistant", keepConversations }, request);
  const summonRef = useRef(summonAssistant);
  summonRef.current = summonAssistant;

  useEffect(() => {
    if (board === "residents" || board === "teams") setLastAgentsView(board);
  }, [board]);
  useEffect(() => {
    if (loka?.kind === "academy") setLastAcademy(loka);
  }, [loka]);

  const hasNonTabModal = creatingAgent || (loka !== null && loka.kind !== "academy") || (Boolean(sheet) && sheet?.kind !== "agents") || dialog?.kind === "plot";
  const questRoomInMain = history !== false && Boolean(historyFocus?.taskId) && !historyFocus?.sessionId;
  const centerHosted = companionStoreRef.current?.centerHosted ?? false;
  const windowOpen =
    Boolean(dialog) ||
    Boolean(sheet) ||
    Boolean(loka) ||
    Boolean(board) ||
    creatingAgent ||
    history !== false ||
    quick !== false ||
    chatOpen ||
    homeOpen ||
    listsOpen ||
    inboxOpen ||
    Boolean(reports) ||
    changelogOpen ||
    marketplaceOpen ||
    browserOpen ||
    terminalWindowed ||
    youOpen ||
    folderShop ||
    (tabbed && !benchOver && centerHosted);
  const overlay = windowOpen || paletteOpen || Boolean(benchOver);
  const menu = windowOpen && (Boolean(reports) || creatingAgent || (centerHosted && !hasNonTabModal) || dialog?.kind !== "plot");
  const otherMenu = Boolean(board) || creatingAgent || Boolean(voiceAgentId) || history !== false || quick !== false || chatOpen || notesOpen || listsOpen || inboxOpen || youOpen || dialog?.kind === "plot" || paletteOpen;
  windowOpenRef.current = windowOpen;

  const dialogAgent = dialog?.kind === "resident" ? allAgents.find((a) => a.id === dialog.id) ?? null : null;
  const lowerWindow = foregroundWindowLayer(windowLayers, { terminal: terminalWindowed, agent: Boolean(dialogAgent), chat: chatOpen });
  const baseWindowKey = creatingAgent
    ? "create"
    : youOpen
      ? "you"
      : folderShop
        ? "workshop"
        : changelogOpen
          ? "changelog"
          : marketplaceOpen
            ? "marketplace"
            : inboxOpen
              ? "inbox"
              : browserOpen
              ? "browser"
              : loka?.kind === "academy"
                ? "loka:academy"
                : listsOpen
                ? "lists"
                : homeOpen
                      ? "home"
                      : quick !== false
                        ? "quick"
                        : history !== false
                          ? "history"
                          : board
                            ? "board"
                            : loka
                              ? `loka:${loka.kind}`
                              : sheet
                                ? "sheet"
                                : dialog?.kind === "plot"
                                  ? "plot"
                                  : lowerWindow === "agent"
                                    ? `agent:${dialogAgent?.id}`
                                    : lowerWindow ?? "none";
  const windowKey = reports ? "reports" : baseWindowKey;
  const terminalFront = windowKey === "terminal";

  const openSlug = baseWindowKey.startsWith("agent:") ? dialogAgent?.slug ?? null : null;
  const previousSlug = useRef<string | null>(null);
  useEffect(() => {
    const previous = previousSlug.current;
    previousSlug.current = openSlug;
    if (!openSlug && !previous) return;
    const params = new URLSearchParams(window.location.search);
    if (params.get("agent") === openSlug) return;
    if (openSlug) params.set("agent", openSlug);
    else params.delete("agent");
    const rest = params.toString();
    window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
  }, [openSlug]);

  const closeDialog = useCallback(() => {
    const request = cancelPendingNavigation();
    clearMessageFocus();
    setAgentTabRequest(null);
    commitForeground(() => setDialog(null), request);
    onClearInjected();
    canvasRef.current?.focus();
  }, [cancelPendingNavigation, clearMessageFocus, commitForeground, onClearInjected, canvasRef]);
  const closeReports = async () => {
    const request = cancelPendingNavigation();
    if (reportLeaveRequest.current && !(await reportLeaveRequest.current(request.current))) return;
    commitForeground(() => setReports(null), request);
  };
  const closeLists = () => {
    const request = cancelPendingNavigation();
    commitForeground(() => {
      setListsOpen(false);
      setTodoFocus(null);
      setFocusedList(undefined);
      if (worldLink?.kind === "list") updateWorldLink("list", null);
    }, request);
  };
  const closeBoard = useCallback(() => {
    const request = cancelPendingNavigation();
    commitForeground(() => {
      setBoard(false);
      setFocusedTeam(null);
      if (worldLink?.kind === "team") updateWorldLink("team", null);
      canvasRef.current?.focus();
    }, request);
  }, [cancelPendingNavigation, commitForeground, updateWorldLink, worldLink, canvasRef]);

  const clearHostedWindowFlags = () => {
    commitForeground(() => {
      setChatOpen(false);
      setChatChannel(null);
      setChatAgent(null);
      setListsOpen(false);
      setTodoFocus(null);
      setFocusedList(undefined);
      setReports(null);
      setBoard(false);
      setFocusedTeam(null);
      setHomeOpen(false);
      setYouOpen(false);
      setQuick(false);
      setFolderShop(false);
      setLoka((current) => (current?.kind === "academy" ? null : current));
      setSheet((current) => (current?.kind === "agents" ? null : current));
      setHistory(false);
      setHistoryFocus(null);
      setChangelogOpen(false);
      setMarketplaceOpen(false);
      setInboxOpen(false);
      setBrowserOpen(false);
      moveTerminal("cover");
      clearMessageFocus();
      setAgentTabRequest(null);
      setDialog((current) => (current?.kind === "resident" ? null : current));
    });
  };
  const clearViewFlag = (key: string) => {
    commitForeground(() => {
      if (key === "view:chat") {
        setChatOpen(false);
        setChatChannel(null);
        setChatAgent(null);
      } else if (key === "view:lists") {
        setListsOpen(false);
        setTodoFocus(null);
        setFocusedList(undefined);
      } else if (key === "view:pages" || key === "view:workspaces") {
        setReports(null);
      } else if (key === "view:quests" || key === "view:agents") {
        setBoard(false);
        setFocusedTeam(null);
        if (key === "view:quests") setQuestsTask(null);
      } else if (key === "view:home") setHomeOpen(false);
      else if (key === "view:settings") {
        setYouOpen(false);
        setFocusSection(null);
      } else if (key === "view:quick") setQuick(false);
      else if (key === "view:workshop") setFolderShop(false);
      else if (key === "view:academy") setLoka(null);
      else if (key === "view:schedules" || key === "view:usage" || key === "view:feeds") setSheet((current) => (current?.kind === "agents" ? null : current));
      else if (key === "view:history") {
        setHistory(false);
        setHistoryFocus(null);
      } else if (key === "view:changelog") setChangelogOpen(false);
      else if (key === "view:marketplace") setMarketplaceOpen(false);
      else if (key === "view:inbox") setInboxOpen(false);
      else if (key === "browser") setBrowserOpen(false);
      else if (key === "terminal") moveTerminal("cover");
      else if (key.startsWith("agent:")) {
        clearMessageFocus();
        setAgentTabRequest(null);
        setDialog(null);
      }
    });
  };

  const closeAllWindows = () => {
    lastWindowSync.current = "";
    setCenterHostedRef(false);
    closePanelsForNavigation();
    commitForeground(() => {
      setChangelogOpen(false);
      setMarketplaceOpen(false);
      setInboxOpen(false);
      setBrowserOpen(false);
      setFolderShop(false);
      setYouOpen(false);
      setCreatingAgent(false);
      moveTerminal("cover");
    });
    canvasRef.current?.focus();
  };
  const clearStage = () => {
    lastWindowSync.current = "";
    closePanelsForNavigation();
    commitForeground(() => {
      setLoka(null);
      setSheet(null);
      moveTerminal("cover");
    });
  };
  const closeWindow = (companionHost: boolean) => {
    if (companionHost && !questRoomInMain) {
      closeAllWindows();
      return;
    }
    if (windowKey === "board") closeBoard();
    else if (windowKey === "quick") commitForeground(() => setQuick(false));
    else if (windowKey === "history")
      commitForeground(() => {
        setHistory(false);
        setHistoryFocus(null);
      });
    else if (windowKey === "chat") closeChat();
    else if (windowKey === "home") commitForeground(() => setHomeOpen(false));
    else if (windowKey === "lists") closeLists();
    else if (windowKey === "reports") void closeReports();
    else if (windowKey === "changelog") commitForeground(() => setChangelogOpen(false));
    else if (windowKey === "marketplace") commitForeground(() => setMarketplaceOpen(false));
    else if (windowKey === "inbox") commitForeground(() => setInboxOpen(false));
    else if (windowKey === "browser") commitForeground(() => setBrowserOpen(false));
    else if (windowKey === "workshop") commitForeground(() => setFolderShop(false));
    else if (windowKey === "you") commitForeground(() => setYouOpen(false));
    else if (windowKey === "create") commitForeground(() => setCreatingAgent(false));
    else if (windowKey.startsWith("loka:")) commitForeground(() => setLoka(null));
    else if (windowKey === "sheet") commitForeground(() => setSheet(null));
    else if (terminalFront) terminalCloser.current?.("outside");
    else closeDialog();
  };

  const openWorkshopFor = (agentId: string | null, navigation?: NavigationRequest) => {
    commitForeground(() => {
      if (!agentId) {
        setWorkbench({});
        return;
      }
      const agent = agentsRef.current.find((a) => a.id === agentId);
      const sessions = [...new Set((agent?.jobs ?? []).filter((j) => j.kind !== "review" && j.session_id).map((j) => j.session_id as string))];
      setWorkbench(sessions.length === 1 ? sessions[0] : { agentId });
    }, navigation);
  };
  const openSurface = (surface: Surface, navigation: NavigationRequest) => {
    if (surface === "inbox") {
      if (!notesOpen) showAuxiliary(() => setNotesOpen(true), navigation);
      return;
    }
    if (surface === "reports") {
      void navigate({ kind: "report", id: null, loaded: true }, navigation);
      return;
    }
    commitForeground(() => {
      if (surface === "timers") setListsOpen(true);
      else if (surface === "schedules" || surface === "usage" || surface === "feeds") setSheet({ kind: "agents", surface });
      else if (surface === "sessions") setHistory(null);
      else if (surface === "workshop") openWorkshopFor(null, navigation);
      else if (surface === "terminal") {
        if (terminalFeature?.state === "unavailable") setSheet({ kind: "setup", feature: "terminal", title: "Terminal" });
        else showTerminal();
      } else if (surface === "devices") openDevices();
    }, navigation);
  };
  const followOpens = (opens: Opens, name: string, navigation: NavigationRequest) => {
    if (opens.kind === "channel") void navigate({ kind: "channel", id: opens.ref }, navigation);
    else if (opens.kind === "quest") void navigate({ kind: "quest", id: opens.ref }, navigation);
    else if (opens.kind === "list") void navigate({ kind: "list", id: opens.ref }, navigation);
    else if (opens.kind === "url") window.open(opens.ref, "_blank", "noopener,noreferrer");
    else if (opens.kind === "surface" && opens.ref === "reports") void navigate({ kind: "report", id: null, loaded: true }, navigation);
    else if (opens.kind === "surface") void navigate({ kind: "surface", show: (request) => openSurface(opens.ref, request) }, navigation);
    else if (opens.kind === "challenge") void navigate({ kind: "academy", target: { challengeId: opens.ref } }, navigation);
    else void travelRef.current(opens.ref, name);
  };
  const runAction = (a: PlaceAction, navigation: NavigationRequest) => {
    if (a.kind === "room") {
      setScene((s) => (s ? { ...s, room: a.room, at: undefined } : s));
      return;
    }
    if (a.kind === "academy") {
      void navigate({ kind: "academy", target: { challengeId: a.challengeId ?? null } }, navigation);
      return;
    }
    if (a.kind === "npc") {
      const item = itemsRef.current.find((i) => i.id === a.id) ?? regionDetailRef.current?.items.find((i) => i.id === a.id);
      if (item) commitForeground(() => setLoka({ kind: "npc", id: item.id, name: item.name, data: item.data }), navigation);
      return;
    }
    if (a.kind === "surface" && a.surface === "reports") void navigate({ kind: "report", id: null, loaded: true }, navigation);
    else if (a.kind === "surface") void navigate({ kind: "surface", show: (request) => openSurface(a.surface, request) }, navigation);
    else if (a.kind === "agent") openAgent(a.agentId, navigation);
    else if (a.kind === "skills" || a.kind === "notes" || a.kind === "kit") void navigate({ kind: "surface", show: () => setSheet({ kind: a.kind, agentId: a.agentId }) }, navigation);
    else if (a.kind === "notes-all") void navigate({ kind: "surface", show: () => setSheet({ kind: "notes-all" }) }, navigation);
    else if (a.kind === "workbench") void navigate({ kind: "surface", show: (request) => openWorkshopFor(a.agentId, request) }, navigation);
    else if (a.kind === "history") void navigate({ kind: "surface", show: () => setHistory(a.agentId) }, navigation);
    else if (a.kind === "chat")
      void navigate({ kind: "surface", show: () => { raiseLayer("chat"); setChatOpen(true); } }, navigation);
    else if (a.kind === "slack") openSection("world-slack", undefined, navigation);
    else {
      const target = assistant ?? myAgents[0];
      if (target) openAgent(target.id, navigation);
      else void navigate({ kind: "surface", show: () => { raiseLayer("chat"); setChatOpen(true); } }, navigation);
    }
  };
  const fixRefusal = (fix: "budget" | "keys") => {
    if (fix === "budget") navigateSurface(() => { setLoka(null); setSheet({ kind: "agents", surface: "usage" }); });
    else openSection("world-environment");
  };
  const profileAction = (action: ProfileAction) => {
    if (action === "status") openSection("page:profile");
    else if (action === "settings") openSettings();
    else if (action === "appearance") openSection("page:appearance");
    else if (action === "shortcuts") openSection("page:shortcuts");
    else if (action === "progress") void navigate({ kind: "academy", target: { tab: "progress" } });
    else navigateSurface(() => setChangelogOpen(true));
  };
  openActionRef.current = (action: OpenAction) => {
    if (action === "settings") openSettings();
    else if (action === "notes") openNotes();
    else if (action === "search") openPalette();
    else if (action === "devices") openDevices();
    else if (action === "marketplace") commitForeground(() => setMarketplaceOpen(true));
    else if (action === "inbox") commitForeground(() => setInboxOpen(true));
    else profileAction(action);
  };
  const openView = (view: ViewTab) => {
    if (view.startsWith("agent:")) {
      clearStage();
      openAgent(view.slice("agent:".length));
      return;
    }
    if (view === "academy") {
      clearStage();
      window.dispatchEvent(new CustomEvent(OPEN_ACADEMY, { detail: {} }));
      return;
    }
    if (view === "schedules" || view === "usage" || view === "feeds") {
      commitForeground(() => setSheet({ kind: "agents", surface: view }));
      return;
    }
    if (view === "history") {
      commitForeground(() => {
        setHistoryFocus(null);
        setHistory(null);
      });
      return;
    }
    if (view === "changelog") {
      commitForeground(() => setChangelogOpen(true));
      return;
    }
    if (view === "marketplace") {
      commitForeground(() => setMarketplaceOpen(true));
      return;
    }
    if (view === "inbox") {
      commitForeground(() => setInboxOpen(true));
      return;
    }
    if (view === "lists") {
      openListsKeepSurface();
      return;
    }
    if (view === "settings") {
      openSettings();
      return;
    }
    shellSlotsRef.current.find((slot) => slot.key === VIEW_SLOT[view])?.onClick?.();
  };
  openViewRef.current = openView;

  const openHome = (homeFront: boolean) => {
    if (homeFront) return;
    railNavigation.current = true;
    window.setTimeout(() => {
      railNavigation.current = false;
    }, 600);
    if (workbench) closeWorkbench.current?.();
    navigateSurface(() => setHomeOpen(true), undefined, false);
  };
  const shellHome = (explore: boolean) => {
    if (workbench) {
      closeWorkbench.current?.();
      if (windowOpen) {
        setCenterHostedRef(false);
        clearStage();
      }
    } else if (windowOpen) {
      setCenterHostedRef(false);
      clearStage();
    } else if (explore) setImmersive(true);
    canvasRef.current?.focus();
  };
  const startTerminalTab = (device: string | null) => {
    const command = { id: Date.now(), action: device ? "new_tab" : "focus", ...(device ? { device } : {}) } satisfies TerminalCommand;
    if (terminalFront) {
      setTerminalCommand(command);
      return;
    }
    commitForeground(() => {
      moveTerminal("open");
      moveTerminal("minimize");
      setTerminalCommand(command);
    });
  };

  useNavigationListeners({
    loaded,
    inside,
    canRead,
    canWrite,
    isAdmin,
    overlay,
    paletteOpen,
    notesOpen,
    proOpen,
    shortcutsOpen,
    benchOver,
    reports,
    dialog,
    terminalFeatureState: terminalFeature?.state,
    meRef,
    agentsRef,
    engineRef,
    companionStoreRef,
    navigationRequest,
    worldLinkRequest,
    navigateRef,
    browserFrontRef,
    terminalBesideRef,
    terminalTabShown,
    terminalHasTabRef,
    tabbedTerminalHostRef,
    terminalSplitRef,
    showAgentBrowsersRef,
    terminalQuote,
    reportsVisible,
    quoteStateRef,
    quoteHintRef,
    quoteTabRef,
    chatBesideRef,
    summonRef,
    openActionRef,
    keyboardOpen,
    recent,
    setBrowserUrl,
    setTerminalCommand,
    setTerminalRequest,
    setTerminalTalk,
    setTodoPeek,
    cancelPendingNavigation,
    navigate,
    openAgent,
    openSettings,
    openSection,
    openTerminal,
    openPalette,
    closePalette: () => commitForeground(() => setPaletteOpen(false)),
    openShortcuts: () => showAuxiliary(() => setShortcutsOpen(true)),
    openNotes,
    openListsFromEvent: () => void navigateRef.current({ kind: "surface", show: () => setListsOpen(true) }),
    openBrowserFromEvent: (url, keepConversations) =>
      void navigateRef.current({
        kind: "surface",
        keepConversations,
        show: () => {
          setBrowserUrl(url);
          setBrowserOpen(true);
        },
      }),
    openChangelogFromEvent: () => void navigateRef.current({ kind: "surface", show: () => setChangelogOpen(true) }),
    openScheduleFromEvent: (agentId, focusId) => void navigateRef.current({ kind: "surface", show: () => setSheet({ kind: "agents", surface: "schedules", agentId, focusId }) }),
    openTerminalFromEvent: (request, command, asked) => {
      if (!command) {
        void navigateRef.current(
          {
            kind: "surface",
            show: () => {
              showTerminal();
              if (asked?.runnerId && !terminalHasTabRef.current) setTerminalCommand({ id: Date.now(), action: "new_tab", device: asked.runnerId });
            },
          },
          request,
        );
        return;
      }
      const writer = asked?.agentId ?? null;
      const id = Date.now();
      void navigateRef.current(
        {
          kind: "surface",
          show: () => {
            terminalQuote.current = writer && asked?.quote ? { id, writer, quote: asked.quote } : null;
            setTerminalTalk(null);
            showTerminal();
            setTerminalRequest({ id, command, shell: asked?.shell ?? null, runnerId: asked?.runnerId ?? null });
          },
        },
        request,
      );
    },
    openQuickFromEvent: (detail) => void navigate({ kind: "surface", show: () => setQuick({ agentId: detail.agentId, sessionId: detail.sessionId }) }),
    openWorkbenchFromEvent: (detail, stripParams) =>
      void navigateRef.current({
        kind: "surface",
        show: () => {
          if (stripParams) {
            stripParams.delete("workbench");
            const rest = stripParams.toString();
            window.history.replaceState(null, "", `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`);
          }
          setWorkbench(detail);
        },
      }),
    openBoardFromShortcut: () => navigateSurface(() => setBoard("quests")),
    openAgentsFromShortcut: () => navigateSurface(() => setBoard("residents")),
    openChatFromShortcut: () => navigateSurface(() => { raiseLayer("chat"); setChatOpen(true); }),
    openHistoryFromShortcut: () => navigateSurface(() => setHistory(null)),
    openQuickFromShortcut: () => navigateSurface(() => setQuick({})),
    openListsFromShortcut: () => navigateSurface(() => setListsOpen(true)),
    openFolderShopFromShortcut: () => navigateSurface(() => setFolderShop(true)),
    toggleMinimapFromShortcut: () => commitForeground(() => setMapShown((o) => !o)),
    closeDialogFromDesktop: () => {
      const request = cancelPendingNavigation();
      clearMessageFocus();
      commitForeground(() => setDialog(null), request);
    },
    pushToast,
  });

  const attachCompanionImpl = useRef<(cs: CompanionStore) => void>(() => {});
  attachCompanionImpl.current = (cs: CompanionStore) => {
    companionStoreRef.current = cs;
    cs.openBesideRef.current = (kind, id, title) => {
      if (!cs.dockHostRef.current || (cs.companionOrigin.current && kind !== "patch") || (kind === "browser" && browserOpen)) return false;
      if (kind === "report" && windowKey === "reports" && reports?.id === id) return false;
      if (kind === "quest" && windowKey === "history" && historyFocus?.taskId === id) return false;
      const tab = makeTab(kind, id, title);
      if (!tab) return false;
      commitForeground(() => {
        setNotesOpen(false);
        const prev = cs.companionRef.current;
        const existing = paneOf(prev, tab.key);
        cs.changeCompanion((current) => rehomeHiddenMain(openBeside(current, tab, besideSide())));
        if (existing >= 0 && (tab.kind === "agent" || tab.kind === "channel" || tab.kind === "thread")) {
          const landed = paneOf(rehomeHiddenMain(openBeside(prev, tab, besideSide())), tab.key);
          if (landed >= 0 && centerColumns(prev).flat().length > 1) cs.hintPane(landed);
        }
      }, cancelPendingNavigation());
      return true;
    };
    terminalSplitRef.current = (side, then) => {
      if (!tabbed || benchOver) return false;
      const tab = makeTab("terminal", null, "Terminal")!;
      if (terminalFront) {
        cs.changeCompanion((c) => rehomeHiddenMain(placeBeside(c, tab.key, side, paneOf(c, tab.key))));
        then?.();
        return true;
      }
      commitForeground(() => {
        moveTerminal("open");
        moveTerminal("minimize");
        cs.setCenterHosted(true);
        cs.changeCompanion((c) => rehomeHiddenMain(openBeside(c, tab, side)));
        then?.();
      }, cancelPendingNavigation());
      return true;
    };
    showAgentBrowsersRef.current = (show) => {
      const tabs = show.panes.flatMap((p) => {
        const tab = makeTab("agentbrowser", p.agent, p.title ?? `${allAgents.find((a) => a.id === p.agent)?.name ?? "Agent"}'s browser`);
        return tab ? [tab] : [];
      });
      if (!tabs.length) return;
      setBrowserShow(show);
      cs.setCenterHosted(true);
      commitForeground(() => {
        cs.changeCompanion((c) => {
          let next = openBeside(c, tabs[0]);
          tabs.slice(1).forEach((tab, i) => {
            const anchor = paneOf(next, (i % 2 === 0 ? tabs[i] : tabs[i - 1]).key);
            next = openBeside(next, tab, i % 2 === 0 ? "down" : "right", anchor < 0 ? undefined : anchor);
          });
          return rehomeHiddenMain(next);
        });
      }, cancelPendingNavigation());
    };
  };
  const attachCompanion = useCallback((cs: CompanionStore) => attachCompanionImpl.current(cs), []);
  const openUsageSheet = useCallback(() => void navigateRef.current({ kind: "surface", show: () => setSheet({ kind: "agents", surface: "usage" }) }), []);
  const openListsSurface = useCallback(() => void navigateRef.current({ kind: "surface", show: () => setListsOpen(true) }), []);
  const openHistoryForAgent = useCallback((agentId: string) => void navigateRef.current({ kind: "surface", show: () => setHistory(agentId) }), []);
  const openNpc = useCallback((item: { id: string; name: string; data: Record<string, unknown> }, navigation: NavigationRequest) => commitForeground(() => setLoka({ kind: "npc", id: item.id, name: item.name, data: item.data }), navigation), [commitForeground]);
  const openDialogTarget = useCallback((target: Target, navigation: NavigationRequest) => commitForeground(() => setDialog(target), navigation), [commitForeground]);
  const injectVoiceToAgent = useCallback((agentId: string, _text: string, request: NavigationRequest) => commitForeground(() => { raiseLayer("agent"); setDialog({ kind: "resident", id: agentId }); }, request), [commitForeground, raiseLayer]);
  const openVoiceDialog = useCallback((agentId: string, navigation: NavigationRequest) => {
    closePanelsForNavigation(true, navigation);
    commitForeground(() => { raiseLayer("agent"); setDialog({ kind: "resident", id: agentId }); }, navigation);
    hintOnSync.current = true;
    setWindowSyncNonce((n) => n + 1);
  }, [closePanelsForNavigation, commitForeground, raiseLayer]);
  const openQuickForCall = useCallback((agentId: string, sessionId: string) => commitForeground(() => setQuick({ agentId, sessionId })), [commitForeground]);
  const openChatSurface = useCallback(() => navigateSurface(() => { raiseLayer("chat"); setChatOpen(true); }, undefined, false), [raiseLayer]);
  const openQuickSurface = useCallback(() => navigateSurface(() => setQuick({}), undefined, false), []);
  const openBoardQuestsSurface = useCallback(() => navigateSurface(() => { setQuestsTask(null); setBoard("quests"); }, undefined, false), []);
  const openBoardAgentsSurface = useCallback(() => navigateSurface(() => setBoard("residents"), undefined, false), []);
  const openListsKeepSurface = useCallback(() => navigateSurface(() => setListsOpen(true), undefined, false), []);
  const openInboxSurface = useCallback(() => navigateSurface(() => setInboxOpen(true), undefined, false), []);
  const openMarketplaceSurface = useCallback(() => navigateSurface(() => setMarketplaceOpen(true), undefined, false), []);
  const openFolderShopSurface = useCallback(() => navigateSurface(() => setFolderShop(true), undefined, false), []);
  const openHomeDefault = useCallback(() => commitForeground(() => setHomeOpen(true)), [commitForeground]);
  const closePalette = useCallback(() => commitForeground(() => setPaletteOpen(false)), [commitForeground]);
  const closePro = useCallback(() => commitForeground(() => setProOpen(false)), [commitForeground]);
  const closeNotes = useCallback(() => commitForeground(() => setNotesOpen(false)), [commitForeground]);
  const closeShortcuts = useCallback(() => commitForeground(() => setShortcutsOpen(false)), [commitForeground]);
  const closeCreatingAgent = useCallback(() => commitForeground(() => setCreatingAgent(false)), [commitForeground]);
  const closeYou = useCallback(() => commitForeground(() => setYouOpen(false)), [commitForeground]);
  const closeFolderShop = useCallback(() => commitForeground(() => setFolderShop(false)), [commitForeground]);
  const closeChangelog = useCallback(() => commitForeground(() => setChangelogOpen(false)), [commitForeground]);
  const closeMarketplace = useCallback(() => commitForeground(() => setMarketplaceOpen(false)), [commitForeground]);
  const closeInbox = useCallback(() => commitForeground(() => setInboxOpen(false)), [commitForeground]);
  const closeBrowser = useCallback(
    () =>
      commitForeground(() => {
        setBrowserOpen(false);
        if (isDesktopApp()) void browserApi.close(0).catch(() => {});
      }),
    [commitForeground],
  );
  const closeQuick = useCallback(() => commitForeground(() => setQuick(false)), [commitForeground]);
  const closeLoka = useCallback(() => commitForeground(() => setLoka(null)), [commitForeground]);
  const closeSheet = useCallback(() => commitForeground(() => setSheet(null)), [commitForeground]);
  const closeWorkbenchModal = useCallback((request?: NavigationRequest) => commitForeground(() => { setWorkbench(null); canvasRef.current?.focus(); }, request), [commitForeground, canvasRef]);
  const openHistorySession = useCallback((agentId: string | null, focus: (SessionFocus & { page?: QuestRoomPage; request?: number }) | null) => commitForeground(() => { setHistory(agentId); setHistoryFocus(focus); }), [commitForeground]);
  const openHistorySurface = useCallback((agentId: string | null, focus: SessionFocus | null) => navigateSurface(() => { setHistory(agentId); setHistoryFocus(focus); }), []);
  const closeHistory = useCallback(() => commitForeground(() => { setHistory(false); setHistoryFocus(null); }), [commitForeground]);
  const selectBoardView = useCallback((view: BoardView) => { if (view === "residents" || view === "teams") setLastAgentsView(view); navigateSurface(() => setBoard(view)); }, []);
  const selectBoardTeams = useCallback(() => navigateSurface(() => setBoard("teams")), []);
  const selectReportsTarget = useCallback((target: ReportTarget | null) => commitForeground(() => setReports(target)), [commitForeground]);
  const selectQuestsTask = useCallback((next: { id: string; agentId: string | null } | null) => commitForeground(() => setQuestsTask(next)), [commitForeground]);
  const selectPagesReport = useCallback((next: ReportTarget, request?: NavigationRequest) => commitForeground(() => { setPagesReport(next); setReports(next); }, request), [commitForeground]);
  const selectWorkspacesReport = useCallback((next: ReportTarget, request?: NavigationRequest) => commitForeground(() => { setWorkspacesReport(next); setReports(next); }, request), [commitForeground]);
  const openSheetAgents = useCallback((surface: "schedules" | "usage" | "feeds", agentId?: string) => navigateSurface(() => setSheet({ kind: "agents", surface, agentId })), []);
  const setSheetForeground = useCallback((next: PlaceSheet | null) => commitForeground(() => setSheet(next)), [commitForeground]);
  const closeSheetFocus = useCallback(() => commitForeground(() => { setSheet(null); canvasRef.current?.focus(); }), [commitForeground, canvasRef]);
  const closeLokaFocus = useCallback(() => commitForeground(() => { setLoka(null); setWaitingOn(null); canvasRef.current?.focus(); }), [commitForeground, canvasRef]);
  const closeYouFull = useCallback(() => commitForeground(() => { setYouOpen(false); setFocusSection(null); }), [commitForeground]);
  const closeFolderShopToHistory = useCallback(() => navigateSurface(() => { setFolderShop(false); setHistory(null); }), []);
  const openTravelFromMap = useCallback(() => commitForeground(() => { setMapOpen(false); setLoka({ kind: "travel" }); }), [commitForeground]);
  const openPaletteState = useCallback((open: boolean, request?: NavigationRequest) => { if (open) showAuxiliary(() => setPaletteOpen(true), request); else commitForeground(() => setPaletteOpen(false), request); }, [showAuxiliary, commitForeground]);
  const openProAuxiliary = useCallback((request?: NavigationRequest) => showAuxiliary(() => setProOpen(true), request), [showAuxiliary]);
  const openShortcutsAuxiliary = useCallback((request?: NavigationRequest) => showAuxiliary(() => setShortcutsOpen(true), request), [showAuxiliary]);
  const openNotesAuxiliary = useCallback((request?: NavigationRequest) => showAuxiliary(() => setNotesOpen(true), request), [showAuxiliary]);
  const openWorkshopFromPalette = useCallback((target: string | null) => navigateSurface(() => setWorkbench(target ? { agentId: target } : {})), []);
  const openHomeFromPalette = useCallback(() => navigateSurface(() => setHomeOpen(true)), []);
  const openQuestsFromPalette = useCallback(() => navigateSurface(() => setBoard("quests")), []);
  const openChatFromPalette = useCallback(() => navigateSurface(() => { raiseLayer("chat"); setChatOpen(true); }), [raiseLayer]);
  const openHistoryFromPalette = useCallback(() => navigateSurface(() => setHistory(null)), []);
  const openFolderShopFromPalette = useCallback(() => navigateSurface(() => setFolderShop(true)), []);
  const openListsFromPalette = useCallback(() => navigateSurface(() => setListsOpen(true)), []);
  const openYouPageFromPalette = useCallback((focusId: string, navigation: NavigationRequest) => void navigate({ kind: "surface", show: (accepted) => { setYouOpen(true); setFocusSection({ id: focusId, at: accepted.request }); } }, navigation), [navigate]);
  const toggleMapFromPalette = useCallback((navigation: NavigationRequest) => commitForeground(() => setMapShown((o) => !o), navigation), [commitForeground]);
  const openMusicFromPalette = useCallback((navigation: NavigationRequest) => commitForeground(() => setMusicOpen(true), navigation), [commitForeground]);
  const openPaletteSheetJump = useCallback((apply: () => PlaceSheet | "agents" | "teams" | "travel" | "new-agent", navigation: NavigationRequest) => {
    navigateSurface(() => {
      const target = apply();
      if (target === "agents") setBoard("residents");
      else if (target === "teams") setBoard("teams");
      else if (target === "travel") setLoka({ kind: "travel" });
      else if (target === "new-agent") setCreatingAgent(true);
      else setSheet(target);
    }, navigation);
  }, []);
  const startTerminalInTab = useCallback((after?: () => void) => commitForeground(() => { moveTerminal("open"); moveTerminal("minimize"); after?.(); }, after ? cancelPendingNavigation() : undefined), [commitForeground, cancelPendingNavigation]);
  const minimizeTerminalForeground = useCallback(() => commitForeground(() => moveTerminal("minimize")), [commitForeground]);
  const closeTerminalForeground = useCallback(() => commitForeground(() => moveTerminal("close")), [commitForeground]);
  const openBoardForInteract = useCallback((navigation: NavigationRequest) => void navigate({ kind: "surface", show: () => setBoard("quests") }, navigation), [navigate]);
  const showAcademyFromOffer = useCallback((challengeId: string) => navigateSurface(() => setLoka({ kind: "academy", challengeId })), []);
  const minimizeTerminal = useCallback(() => moveTerminal("minimize"), []);
  const closeTerminal = useCallback(() => moveTerminal("close"), []);
  const coverTerminal = useCallback(() => moveTerminal("cover"), []);

  return useMemo(
    () => ({
      dialog, board, creatingAgent, history, quick, historyFocus, setHistoryFocus, questRoomOpen, notesOpen,
      chatOpen, homeOpen, awayDigest, setAwayDigest, awayRequest, setAwayRequest,
      proOpen, listsOpen, questsTask, selectQuestsTask, todoPeek, setTodoPeek, worldLink, linkedPlaceName, linkedMap, setLinkedMap,
      navigationRequest, worldLinkRequest, linkedTravelPending, traveling, travelRun,
      reports, focusedList, setFocusedList, reportLeaveRequest, todoFocus, setTodoFocus, reportsVisible,
      sheet, loka, lokaRef, waitingOn, setWaitingOn, mapOpen, setMapOpen, mapShown, setMapShown, musicOpen, setMusicOpen,
      updateWorldLink, cancelPendingNavigation, commitForeground, clearWorldLink,
      terminalPresence, terminalOpen, terminalWindowed, ...terminalHost,
      browserOpen, browserFrontRef, terminalBesideRef, browserUrl, setBrowserUrl, browserShow, setBrowserShow,
      sideId, rememberSide, terminalTabShown, terminalHasTabRef, tabbedTerminalHostRef, sideRef,
      changelogOpen, marketplaceOpen, inboxOpen, folderShop, terminalFeature, browserFeature, youOpen, focusSection, setFocusSection,
      paletteOpen, shortcutsOpen, paletteQuery, setPaletteQuery, workbench, closeWorkbench, workbenchCloseNavigation, benchOver,
      chatChannel, chatAgent, agentMessageFocus, setAgentMessageFocus, agentTabRequest, setAgentTabRequest,
      messageJump, setMessageJump, chatFocus, chatChannelFocus, chatLast, rememberChat, chatAgentsRef, recentAgents, recent,
      windowSyncNonce, setWindowSyncNonce, pagesReport, setPagesReport, workspacesReport, setWorkspacesReport,
      lastAgentsView, setLastAgentsView, lastAcademy, lastWindowSync, railNavigation, hintOnSync, openViewRef, windowOpenRef,
      boardSelection, boardId, workspaceDetail, setWorkspaceDetail, railDetail, inWorkspace, focusedTeamRecord,
      clearMessageFocus, dismissMessageFocus, showAuxiliary, closeChat, closePanelsForNavigation,
      navigate, navigateRef, navigateSurface, openTerminal, runTerminalCommand, openSettings, openAgent, openSection,
      openDevices, openCreateAgent, openPalette, openNotes, summonAssistant, summonRef,
      sideHostRef, chatBesideRef, lastChatTabKeyRef, quoteStateRef, quoteHintRef, quoteTabRef,
      hasNonTabModal, questRoomInMain, windowOpen, overlay, menu, otherMenu, dialogAgent, lowerWindow, baseWindowKey, windowKey, terminalFront, keyboardOpen,
      closeDialog, closeReports, closeLists, closeBoard, clearHostedWindowFlags, clearViewFlag,
      closeAllWindows, clearStage, closeWindow, openWorkshopFor, openSurface, followOpens, runAction,
      fixRefusal, profileAction, openView, openHome, shellHome, startTerminalTab, openActionRef, attachCompanion,
      openUsageSheet, openListsSurface, openHistoryForAgent, openNpc, openDialogTarget, injectVoiceToAgent, openVoiceDialog,
      openQuickForCall, openChatSurface, openQuickSurface, openBoardQuestsSurface, openBoardAgentsSurface, openListsKeepSurface, openInboxSurface, openMarketplaceSurface,
      openFolderShopSurface, openHomeDefault, closePalette, closePro, closeNotes, closeShortcuts,
      closeCreatingAgent, closeYou, closeFolderShop, closeChangelog, closeMarketplace, closeInbox, closeBrowser, closeQuick,
      closeLoka, closeSheet, closeWorkbenchModal, openHistorySession, openHistorySurface, closeHistory, selectBoardView,
      selectBoardTeams, selectReportsTarget, selectPagesReport, selectWorkspacesReport, openSheetAgents, setSheetForeground,
      closeSheetFocus, closeLokaFocus, closeYouFull, closeFolderShopToHistory, openTravelFromMap, openPaletteState,
      openProAuxiliary, openShortcutsAuxiliary, openNotesAuxiliary, openWorkshopFromPalette, openHomeFromPalette,
      openQuestsFromPalette, openChatFromPalette, openHistoryFromPalette, openFolderShopFromPalette,
      openListsFromPalette, openYouPageFromPalette, toggleMapFromPalette, openMusicFromPalette, openPaletteSheetJump,
      startTerminalInTab, minimizeTerminalForeground, closeTerminalForeground, openBoardForInteract, showAcademyFromOffer,
      minimizeTerminal, closeTerminal, coverTerminal,
    }),
    [
      dialog, board, creatingAgent, history, quick, historyFocus, questRoomOpen, notesOpen,
      chatOpen, homeOpen, awayDigest, awayRequest,
      proOpen, listsOpen, questsTask, selectQuestsTask, todoPeek, worldLink, linkedPlaceName, linkedMap,
      reports, focusedList, reportLeaveRequest, todoFocus,
      sheet, loka, waitingOn, mapOpen, mapShown, musicOpen,
      updateWorldLink, cancelPendingNavigation, commitForeground, clearWorldLink,
      terminalPresence, terminalOpen, terminalWindowed, terminalHost,
      browserOpen, browserUrl, browserShow,
      sideId, rememberSide,
      changelogOpen, marketplaceOpen, inboxOpen, folderShop, terminalFeature, browserFeature, youOpen, focusSection,
      paletteOpen, shortcutsOpen, paletteQuery, workbench, closeWorkbench, benchOver,
      chatChannel, chatAgent, agentMessageFocus, agentTabRequest,
      messageJump, chatFocus, chatChannelFocus, chatLast, rememberChat, recent,
      windowSyncNonce, pagesReport, workspacesReport,
      lastAgentsView, boardSelection, boardId, workspaceDetail, railDetail, inWorkspace, focusedTeamRecord,
      clearMessageFocus, dismissMessageFocus, showAuxiliary, closeChat, closePanelsForNavigation,
      navigate, navigateSurface, openTerminal, runTerminalCommand, openSettings, openAgent, openSection,
      openDevices, openCreateAgent, openPalette, openNotes, summonAssistant,
      hasNonTabModal, questRoomInMain, windowOpen, overlay, menu, otherMenu, dialogAgent, lowerWindow, baseWindowKey, windowKey, terminalFront,
      closeDialog, closeReports, closeLists, closeBoard, clearHostedWindowFlags, clearViewFlag,
      closeAllWindows, clearStage, closeWindow, openWorkshopFor, openSurface, followOpens, runAction,
      fixRefusal, profileAction, openView, openHome, shellHome, startTerminalTab, attachCompanion,
      openUsageSheet, openListsSurface, openHistoryForAgent, openNpc, openDialogTarget, injectVoiceToAgent, openVoiceDialog,
      openQuickForCall, openChatSurface, openQuickSurface, openBoardQuestsSurface, openBoardAgentsSurface, openListsKeepSurface, openInboxSurface, openMarketplaceSurface,
      openFolderShopSurface, openHomeDefault, closePalette, closePro, closeNotes, closeShortcuts,
      closeCreatingAgent, closeYou, closeFolderShop, closeChangelog, closeMarketplace, closeInbox, closeBrowser, closeQuick,
      closeLoka, closeSheet, closeWorkbenchModal, openHistorySession, openHistorySurface, closeHistory, selectBoardView,
      selectBoardTeams, selectReportsTarget, selectPagesReport, selectWorkspacesReport, openSheetAgents, setSheetForeground,
      closeSheetFocus, closeLokaFocus, closeYouFull, closeFolderShopToHistory, openTravelFromMap, openPaletteState,
      openProAuxiliary, openShortcutsAuxiliary, openNotesAuxiliary, openWorkshopFromPalette, openHomeFromPalette,
      openQuestsFromPalette, openChatFromPalette, openHistoryFromPalette, openFolderShopFromPalette,
      openListsFromPalette, openYouPageFromPalette, toggleMapFromPalette, openMusicFromPalette, openPaletteSheetJump,
      startTerminalInTab, minimizeTerminalForeground, closeTerminalForeground, openBoardForInteract, showAcademyFromOffer,
      minimizeTerminal, closeTerminal, coverTerminal,
    ],
  );
}

export type WorldNavigation = ReturnType<typeof useWorldNavigation>;
