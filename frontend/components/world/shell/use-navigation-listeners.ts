"use client";

import { useEffect, useRef, type RefObject } from "react";
import type { BrowserShow } from "@/lib/in-app-browser";
import type { Beside } from "@/lib/companion";
import type { ExactWorldLink } from "@/lib/exact-world-navigation";
import { validFeatureItem } from "@/lib/feature-links";
import { OPEN_ACADEMY, type AcademyTarget } from "@/lib/loka";
import { OPEN_CHANGELOG, primeChangelog } from "@/lib/changelog";
import { resolveQuoteTarget, type QuoteTargetState } from "@/lib/side-target";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import type { SetupAction, WorldAgent } from "@/lib/world";
import type { LokaEngine, Target } from "../engine";
import { atLeast, type Me, type Toast } from "../hud";
import { OPEN_BROWSER } from "../in-app-browser";
import { loadWorkbench } from "../lazy";
import type { LinkedMessage } from "../message-links";
import { QUICK_CHAT_EVENT } from "../quick-chat";
import { MAIN_TARGET, QUOTE_EVENT, sendQuote, type MessageQuote } from "../quote";
import { OPEN_TERMINAL_EVENT, type OpenTerminal } from "../run-command";
import { SETUP_EVENT } from "../setup-hint";
import type { TerminalCommand, TerminalRequest } from "../terminal";
import type { OpenWorkshopDetail } from "../workbench/bridge";
import type { CompanionStore } from "./companion-store";
import type { OpenAction } from "./helpers";
import { ATTEMPT_ID, type NavigationRequest, type NavigationTarget, type ReportTarget } from "./types";

export interface NavigationListenersDeps {
  loaded: boolean;
  inside: boolean;
  canRead: boolean;
  canWrite: boolean;
  isAdmin: boolean;
  overlay: boolean;
  paletteOpen: boolean;
  notesOpen: boolean;
  proOpen: boolean;
  shortcutsOpen: boolean;
  benchOver: unknown;
  reports: ReportTarget | null;
  dialog: Target | null;
  terminalFeatureState: string | undefined;
  meRef: RefObject<Me | null>;
  agentsRef: RefObject<WorldAgent[]>;
  engineRef: RefObject<LokaEngine | null>;
  companionStoreRef: RefObject<CompanionStore | null>;
  navigationRequest: { current: (request: number) => boolean; cancel: () => void };
  worldLinkRequest: RefObject<number>;
  navigateRef: RefObject<(target: NavigationTarget, navigation?: NavigationRequest) => Promise<void>>;
  browserFrontRef: RefObject<boolean>;
  terminalBesideRef: RefObject<boolean>;
  terminalTabShown: RefObject<boolean>;
  terminalHasTabRef: RefObject<boolean>;
  tabbedTerminalHostRef: RefObject<boolean>;
  terminalSplitRef: RefObject<(side: Beside, then?: () => void) => boolean>;
  showAgentBrowsersRef: RefObject<(show: BrowserShow) => void>;
  terminalQuote: RefObject<{ id: number; writer: string; quote: MessageQuote } | null>;
  reportsVisible: RefObject<boolean>;
  quoteStateRef: RefObject<Omit<QuoteTargetState, "wide">>;
  quoteHintRef: RefObject<(pane: number) => void>;
  quoteTabRef: RefObject<(tabKey: string, pane: number, splitBeside: boolean) => void>;
  chatBesideRef: RefObject<(target: string | null) => void>;
  summonRef: RefObject<() => Promise<void>>;
  openActionRef: RefObject<(action: OpenAction) => void>;
  keyboardOpen: RefObject<boolean>;
  recent: { ids: string[]; open: (id: string) => void; close: (id: string) => void };
  setBrowserUrl: (url: string | null) => void;
  setTerminalCommand: (cmd: TerminalCommand | null) => void;
  setTerminalRequest: (req: TerminalRequest | null) => void;
  setTerminalTalk: (talk: string | null) => void;
  setTodoPeek: (id: string | null) => void;
  cancelPendingNavigation: () => NavigationRequest;
  navigate: (target: NavigationTarget, navigation?: NavigationRequest) => Promise<void>;
  openAgent: (id: string, request?: NavigationRequest, tab?: "work") => void;
  openSettings: () => void;
  openSection: (id: string, recordId?: string, navigation?: NavigationRequest) => void;
  openTerminal: (command?: TerminalCommand["action"], tab?: string, device?: string) => void;
  openPalette: () => void;
  closePalette: () => void;
  openShortcuts: () => void;
  openNotes: () => void;
  openListsFromEvent: () => void;
  openBrowserFromEvent: (url: string | null, keepConversations?: boolean) => void;
  openChangelogFromEvent: () => void;
  openScheduleFromEvent: (agentId: string, focusId: string) => void;
  openTerminalFromEvent: (request: NavigationRequest, command: string | undefined, asked: OpenTerminal | undefined) => void;
  openQuickFromEvent: (detail: { agentId?: string; sessionId?: string }) => void;
  openWorkbenchFromEvent: (detail: OpenWorkshopDetail, stripUrlParam?: URLSearchParams) => void;
  openBoardFromShortcut: () => void;
  openAgentsFromShortcut: () => void;
  openChatFromShortcut: () => void;
  openHistoryFromShortcut: () => void;
  openQuickFromShortcut: () => void;
  openListsFromShortcut: () => void;
  openFolderShopFromShortcut: () => void;
  toggleMinimapFromShortcut: () => void;
  closeDialogFromDesktop: () => void;
  pushToast: (toast: Toast) => void;
}

export function useNavigationListeners(deps: NavigationListenersDeps) {
  const {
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
    terminalFeatureState,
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
    closePalette,
    openShortcuts,
    openNotes,
    openListsFromEvent,
    openBrowserFromEvent,
    openChangelogFromEvent,
    openScheduleFromEvent,
    openTerminalFromEvent,
    openQuickFromEvent,
    openWorkbenchFromEvent,
    openBoardFromShortcut,
    openAgentsFromShortcut,
    openChatFromShortcut,
    openHistoryFromShortcut,
    openQuickFromShortcut,
    openListsFromShortcut,
    openFolderShopFromShortcut,
    toggleMinimapFromShortcut,
    closeDialogFromDesktop,
    pushToast,
  } = deps;

  const actionsRef = useRef({
    openListsFromEvent,
    openBrowserFromEvent,
    openChangelogFromEvent,
    openScheduleFromEvent,
    openTerminalFromEvent,
    openQuickFromEvent,
    openWorkbenchFromEvent,
    openBoardFromShortcut,
    openAgentsFromShortcut,
    openChatFromShortcut,
    openHistoryFromShortcut,
    openQuickFromShortcut,
    openListsFromShortcut,
    openFolderShopFromShortcut,
    toggleMinimapFromShortcut,
    closeDialogFromDesktop,
    openTerminal,
    openPalette,
    closePalette,
    openShortcuts,
    openNotes,
  });
  actionsRef.current = {
    openListsFromEvent,
    openBrowserFromEvent,
    openChangelogFromEvent,
    openScheduleFromEvent,
    openTerminalFromEvent,
    openQuickFromEvent,
    openWorkbenchFromEvent,
    openBoardFromShortcut,
    openAgentsFromShortcut,
    openChatFromShortcut,
    openHistoryFromShortcut,
    openQuickFromShortcut,
    openListsFromShortcut,
    openFolderShopFromShortcut,
    toggleMinimapFromShortcut,
    closeDialogFromDesktop,
    openTerminal,
    openPalette,
    closePalette,
    openShortcuts,
    openNotes,
  };

  useEffect(() => {
    const openLists = () => actionsRef.current.openListsFromEvent();
    window.addEventListener("world:open-lists", openLists);
    const onOpenBrowser = (e: Event) => {
      const detail = (e as CustomEvent<{ url?: string; show?: BrowserShow; offer?: boolean; keepConversations?: boolean }>).detail;
      const url = detail?.url ?? null;
      const shown = detail?.show ?? null;
      if (shown) {
        const count = shown.panes.length;
        if (detail?.offer) pushToast({ id: Date.now(), kind: "browser.show", text: count > 1 ? `${count} agents browsing` : "Agent browsing live", onClick: () => showAgentBrowsersRef.current(shown) });
        else showAgentBrowsersRef.current(shown);
        return;
      }
      if (url && !browserFrontRef.current && companionStoreRef.current?.openBesideRef.current("browser", null)) {
        setBrowserUrl(url);
        return;
      }
      actionsRef.current.openBrowserFromEvent(url, detail?.keepConversations);
    };
    window.addEventListener(OPEN_BROWSER, onOpenBrowser);
    const onOpenReport = (e: Event) => {
      const detail = (e as CustomEvent<{ id?: string | null; item?: string | null; primary?: boolean }>).detail;
      if (detail?.id && !detail.item && !detail.primary && companionStoreRef.current?.openBesideRef.current("report", detail.id)) return;
      void navigateRef.current({ kind: "report", id: detail?.id ?? null, item: detail?.item ?? null });
    };
    window.addEventListener("world:open-report", onOpenReport);
    const onOpenWorkspace = (e: Event) => {
      const detail = (e as CustomEvent<{ id?: string | null; item?: string | null; keepConversations?: boolean } | undefined>).detail;
      const id = detail?.id ?? null;
      if (id) {
        void navigateRef.current({ kind: "report", id, item: detail?.item ?? null, workspace: true, keepConversations: detail?.keepConversations });
        return;
      }
      void navigateRef.current({ kind: "report", id: null, loaded: true, collection: "workspaces", keepConversations: detail?.keepConversations });
    };
    window.addEventListener(OPEN_WORKSPACE, onOpenWorkspace);
    const onOpenChangelog = () => actionsRef.current.openChangelogFromEvent();
    window.addEventListener(OPEN_CHANGELOG, onOpenChangelog);
    primeChangelog();
    return () => {
      window.removeEventListener("world:open-lists", openLists);
      window.removeEventListener(OPEN_BROWSER, onOpenBrowser);
      window.removeEventListener("world:open-report", onOpenReport);
      window.removeEventListener(OPEN_WORKSPACE, onOpenWorkspace);
      window.removeEventListener(OPEN_CHANGELOG, onOpenChangelog);
    };
  }, [pushToast]);

  useEffect(() => {
    const onOpenSchedule = (event: Event) => {
      const detail = (event as CustomEvent<{ agentId?: string; id?: string }>).detail;
      const agentId = detail?.agentId;
      if (!agentId || !detail.id) return;
      if (!agentsRef.current.some((a) => a.id === agentId)) {
        pushToast({ id: Date.now(), text: "Link unavailable" });
        return;
      }
      actionsRef.current.openScheduleFromEvent(agentId, detail.id);
    };
    window.addEventListener("world:open-schedule", onOpenSchedule);
    return () => window.removeEventListener("world:open-schedule", onOpenSchedule);
  }, [pushToast]);

  useEffect(() => {
    const onOpenAcademy = (e: Event) => {
      const target = (e as CustomEvent<AcademyTarget>).detail ?? {};
      const request = target.request;
      if (request === undefined) {
        void navigate({ kind: "academy", target });
        return;
      }
      if (!navigationRequest.current(request)) return;
      void navigate({ kind: "academy", target }, { request, current: () => navigationRequest.current(request) });
    };
    window.addEventListener(OPEN_ACADEMY, onOpenAcademy);
    return () => window.removeEventListener(OPEN_ACADEMY, onOpenAcademy);
  }, [navigate, navigationRequest]);

  useEffect(() => {
    const onOpenAgent = (e: Event) => {
      const wanted = (e as CustomEvent<{ id?: string }>).detail?.id?.toLowerCase();
      if (wanted) void navigate({ kind: "agent", id: wanted });
    };
    window.addEventListener("world:open-agent", onOpenAgent);
    return () => window.removeEventListener("world:open-agent", onOpenAgent);
  }, [navigate]);
  useEffect(() => {
    const onOpenDevice = (e: Event) => {
      const id = (e as CustomEvent<{ id?: string }>).detail?.id;
      if (id) openSection("world-devices", id);
    };
    window.addEventListener("world:open-device", onOpenDevice);
    return () => window.removeEventListener("world:open-device", onOpenDevice);
  }, [openSection]);

  useEffect(() => {
    const onOpenLink = (e: Event) => {
      const detail = (e as CustomEvent<ExactWorldLink>).detail;
      if (!detail?.kind || !detail.id) return;
      void navigate(detail);
    };
    window.addEventListener("world:open-link", onOpenLink);
    return () => {
      window.removeEventListener("world:open-link", onOpenLink);
      navigationRequest.cancel();
    };
  }, [navigate, navigationRequest]);

  const initialWorldLink = useRef(false);
  useEffect(() => {
    if (!loaded || initialWorldLink.current) return;
    initialWorldLink.current = true;
    if (worldLinkRequest.current) return;
    const params = new URLSearchParams(window.location.search);
    for (const kind of ["team", "list", "place", "region", "quest", "report", "todo", "practice", "msg", "agent", "device"] as const) {
      const id = params.get(kind);
      if (!id) continue;
      if (kind === "msg") void navigate({ kind: "message", ref: id });
      else if (kind === "device") openSection("world-devices", id.toLowerCase());
      else if (kind === "report") {
        const item = params.get("item");
        void navigate({ kind, id, item: validFeatureItem(item) ? item : null, workspace: params.get("workspace") === "1" ? true : undefined });
      } else if (kind === "practice") {
        if (!ATTEMPT_ID.test(id)) continue;
        void navigate({ kind, id: id.toLowerCase() });
      } else void navigate({ kind, id: id.toLowerCase() });
      break;
    }
  }, [loaded, navigate, openSection]);

  useEffect(() => {
    const onQuote = (e: Event) => {
      const detail = (e as CustomEvent<{ target: string; quote: MessageQuote }>).detail;
      if (detail?.target !== MAIN_TARGET) return;
      const resolved = resolveQuoteTarget({
        ...quoteStateRef.current,
        wide: window.matchMedia("(min-width: 1024px)").matches,
      });
      if (!resolved) return;
      if (resolved.open.kind === "none") {
        if (resolved.open.pane !== undefined) quoteHintRef.current(resolved.open.pane);
      } else if (resolved.open.kind === "tab") {
        quoteTabRef.current(resolved.open.tabKey, resolved.open.pane, resolved.open.splitBeside);
      } else if (resolved.open.kind === "beside") {
        chatBesideRef.current(resolved.open.sideTarget);
      } else {
        openAgent(resolved.open.agentId);
      }
      sendQuote(resolved.quoteTarget, detail.quote);
    };
    window.addEventListener(QUOTE_EVENT, onQuote);
    return () => window.removeEventListener(QUOTE_EVENT, onQuote);
  }, [openAgent]);

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const connected = params.get("connected");
    const connectError = params.get("connect_error");
    if (!connected && !connectError) return;
    params.delete("connected");
    params.delete("connect_error");
    window.history.replaceState(null, "", `${window.location.pathname}${params.toString() ? `?${params.toString()}` : ""}${window.location.hash}`);
    const names: Record<string, string> = {
      google_calendar: "Google Calendar",
      gmail: "Gmail",
      linear: "Linear",
      notion: "Notion",
    };
    if (connected) {
      pushToast({ id: Date.now(), kind: "connection.ok", text: `Connected ${names[connected] ?? connected}.` });
    } else if (connectError) {
      pushToast({ id: Date.now(), kind: "connection.err", text: `Could not finish connecting: ${connectError}` });
      openSection("page:connections");
    }
  }, [openSection, pushToast]);

  useEffect(() => {
    const onSetup = (event: Event) => {
      const action = (event as CustomEvent<SetupAction | string>).detail;
      if (typeof action === "string" && (action.startsWith("page:") || action.startsWith("world-"))) openSection(action);
      else if (action === "github") openSection("page:github");
      else if (action === "storage") openSection("page:storage");
      else if (action === "connections") openSection("page:connections");
      else openSection(action === "keys" ? "world-environment" : "world-devices");
    };
    const onTerminal = (event: Event) => {
      const asked = (event as CustomEvent<OpenTerminal | undefined>).detail;
      const workingDir = asked?.workingDir?.trim() ?? "";
      const cdCommand = !asked?.command && /^(\/|~\/)/.test(workingDir) ? `cd '${workingDir.replace(/'/g, "'\\''")}'` : undefined;
      const command = asked?.command || cdCommand;
      const apply = () => {
        if (!command) {
          if (asked?.runnerId && !terminalHasTabRef.current) {
            setTerminalCommand({ id: Date.now(), action: "new_tab", device: asked.runnerId });
          } else {
            setTerminalCommand({ id: Date.now(), action: "focus" });
          }
          return;
        }
        const writer = asked?.agentId ?? null;
        const id = Date.now();
        terminalQuote.current = writer && asked?.quote ? { id, writer, quote: asked.quote } : null;
        setTerminalTalk(null);
        setTerminalRequest({ id, command, shell: asked?.shell ?? null, runnerId: asked?.runnerId ?? null });
      };
      if ((terminalBesideRef.current || terminalTabShown.current || tabbedTerminalHostRef.current) && terminalSplitRef.current(asked?.beside ?? "down", apply)) return;
      const request = cancelPendingNavigation();
      actionsRef.current.openTerminalFromEvent(request, command, asked);
    };
    window.addEventListener(SETUP_EVENT, onSetup);
    window.addEventListener(OPEN_TERMINAL_EVENT, onTerminal);
    return () => {
      window.removeEventListener(SETUP_EVENT, onSetup);
      window.removeEventListener(OPEN_TERMINAL_EVENT, onTerminal);
    };
  }, [cancelPendingNavigation, openSection]);

  useEffect(() => {
    const onQuick = (event: Event) => {
      const detail = (event as CustomEvent<{ agentId?: string; sessionId?: string }>).detail ?? {};
      actionsRef.current.openQuickFromEvent(detail);
    };
    window.addEventListener(QUICK_CHAT_EVENT, onQuick);
    return () => window.removeEventListener(QUICK_CHAT_EVENT, onQuick);
  }, []);

  useEffect(() => {
    if (dialog?.kind === "resident") recent.open(dialog.id);
  }, [dialog, recent.open]);

  useEffect(() => {
    const onOpenMessage = (event: Event) => {
      const link = (event as CustomEvent<LinkedMessage>).detail;
      if (link) void navigate({ kind: "message", ref: link.ref });
    };
    const onOpenQuest = (event: Event) => {
      const detail = (event as CustomEvent<{ taskId: string; agentId: string | null; loaded?: boolean; focus?: string | null; primary?: boolean }>).detail;
      if (!detail) return;
      if (!detail.primary && !detail.focus && companionStoreRef.current?.openBesideRef.current("quest", detail.taskId)) return;
      void navigate({ kind: "quest", id: detail.taskId, agentId: detail.agentId, loaded: detail.loaded && atLeast(meRef.current, "write"), item: detail.focus ?? null });
    };
    const onOpenChannel = (event: Event) => {
      const detail = (event as CustomEvent<{ id: string; loaded?: boolean }>).detail;
      if (detail?.id) void navigate({ kind: "channel", ...detail });
    };
    const onTodoFocus = (event: Event) => {
      const detail = (event as CustomEvent<{ id?: string; full?: boolean }>).detail;
      const id = detail?.id;
      if (!id) return;
      if (!detail?.full) {
        setTodoPeek(id);
        return;
      }
      setTodoPeek(null);
      void navigate({ kind: "todo", id });
    };
    window.addEventListener("world:todo-focus", onTodoFocus);
    window.addEventListener("world:open-quest", onOpenQuest);
    window.addEventListener("world:open-channel", onOpenChannel);
    window.addEventListener("world:open-message", onOpenMessage);
    return () => {
      window.removeEventListener("world:open-message", onOpenMessage);
      window.removeEventListener("world:open-quest", onOpenQuest);
      window.removeEventListener("world:todo-focus", onTodoFocus);
      window.removeEventListener("world:open-channel", onOpenChannel);
    };
  }, [navigate]);

  useEffect(() => {
    const onOpen = (event: Event) => {
      const detail = (event as CustomEvent<OpenWorkshopDetail>).detail;
      if (!detail) return;
      void loadWorkbench().catch(() => undefined);
      actionsRef.current.openWorkbenchFromEvent(detail);
    };
    window.addEventListener("world:open-workbench", onOpen);
    const params = new URLSearchParams(window.location.search);
    const linked = params.get("workbench");
    if (linked && /^[0-9a-f-]{36}$/i.test(linked)) {
      void loadWorkbench().catch(() => undefined);
      actionsRef.current.openWorkbenchFromEvent(linked, params);
    }
    return () => window.removeEventListener("world:open-workbench", onOpen);
  }, []);

  useEffect(() => {
    if (!paletteOpen) return;
    const onEsc = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      actionsRef.current.closePalette();
    };
    window.addEventListener("keydown", onEsc, true);
    return () => window.removeEventListener("keydown", onEsc, true);
  }, [paletteOpen]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const modifier = event.metaKey || event.ctrlKey;
      if (modifier && event.key.toLowerCase() === "k") {
        event.preventDefault();
        if (paletteOpen) actionsRef.current.closePalette();
        else actionsRef.current.openPalette();
        return;
      }
      if (!modifier || event.altKey) return;
      const index = Number(event.key) - 1;
      if (index >= 0 && index < recent.ids.length) {
        event.preventDefault();
        openAgent(recent.ids[index]);
      }
    };
    const onDesktopCommand = (event: Event) => {
      const detail = (event as CustomEvent<string | { command?: string }>).detail;
      const command = typeof detail === "string" ? detail : detail?.command;
      if (command === "palette") {
        if (paletteOpen) actionsRef.current.closePalette();
        else actionsRef.current.openPalette();
      } else if (command === "settings") {
        openSettings();
      } else if (command === "next-tab" || command === "previous-tab") {
        if (!recent.ids.length) return;
        const current = dialog?.kind === "resident" ? recent.ids.indexOf(dialog.id) : -1;
        const direction = command === "next-tab" ? 1 : -1;
        const next = (current + direction + recent.ids.length) % recent.ids.length;
        openAgent(recent.ids[next]);
      } else if (command === "close-tab" && dialog?.kind === "resident") {
        const index = recent.ids.indexOf(dialog.id);
        const remaining = recent.ids.filter((id) => id !== dialog.id);
        recent.close(dialog.id);
        if (remaining.length) openAgent(remaining[Math.min(Math.max(index - 1, 0), remaining.length - 1)]);
        else actionsRef.current.closeDialogFromDesktop();
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("world:desktop-command", onDesktopCommand);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("world:desktop-command", onDesktopCommand);
    };
  }, [dialog, openAgent, openSettings, paletteOpen, recent.ids, recent.close]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable)) return;
      if (e.metaKey || e.ctrlKey || e.altKey || !inside) return;
      const k = e.key.toLowerCase();
      if (e.key === "?" && !paletteOpen && !benchOver) {
        e.preventDefault();
        actionsRef.current.openShortcuts();
        return;
      }
      const shortcutUncovered = !paletteOpen && !benchOver && !notesOpen && !shortcutsOpen;
      const foregroundWorkspaces = Boolean(reports && (reports.collection === "workspaces" || reports.workspace) && reportsVisible.current);
      if (k === "b" && canRead && shortcutUncovered && (!overlay || foregroundWorkspaces)) {
        e.preventDefault();
        window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE));
        return;
      }
      if (overlay) return;
      if (e.key === "Escape" && engineRef.current?.currentPlace()) {
        e.preventDefault();
        engineRef.current.leaveRoom();
        return;
      }
      if (k === "q" && canRead) actionsRef.current.openBoardFromShortcut();
      else if (k === "g" && canRead) actionsRef.current.openAgentsFromShortcut();
      else if (k === "c" && canRead) actionsRef.current.openChatFromShortcut();
      else if (k === "h" && canWrite) actionsRef.current.openHistoryFromShortcut();
      else if (k === "k" && canWrite) actionsRef.current.openQuickFromShortcut();
      else if (k === "n") actionsRef.current.openNotes();
      else if (k === "p" && canWrite) void summonRef.current();
      else if (k === "l" && canWrite) actionsRef.current.openListsFromShortcut();
      else if (k === "r" && canRead) void navigate({ kind: "report", id: null, loaded: true });
      else if (k === "t" && canWrite && terminalFeatureState !== "unavailable") actionsRef.current.openTerminal();
      else if (k === "o" && canWrite) actionsRef.current.openFolderShopFromShortcut();
      else if (k === "y") openSettings();
      else if (k === "m") actionsRef.current.toggleMinimapFromShortcut();
      else return;
      keyboardOpen.current = true;
      window.setTimeout(() => {
        keyboardOpen.current = false;
      }, 500);
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [navigate, notesOpen, overlay, inside, canRead, canWrite, isAdmin, terminalFeatureState, paletteOpen, benchOver, proOpen, reports, shortcutsOpen, openSettings]);
}
