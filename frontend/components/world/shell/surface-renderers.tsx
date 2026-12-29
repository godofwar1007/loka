"use client";

import dynamic from "next/dynamic";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Browser as BrowserIcon,
  CalendarDots,
  ChatsCircle,
  ClockCounterClockwise,
  Coins,
  FileCode,
  FileText,
  FolderSimple,
  GearSix,
  Globe,
  GraduationCap,
  House,
  Rss,
  ShieldCheck,
  SquareSplitHorizontal,
  Storefront,
  TerminalWindow,
  User as UserIcon,
  type Icon as PhosphorIcon,
} from "@phosphor-icons/react";
import {
  activeKey,
  centerIndex,
  cycleTab,
  groupTabKeys,
  isViewId,
  MAIN_TAB,
  makeTab,
  makeViewTab,
  MAX_PANES,
  newWebTab,
  paneOf,
  placeBeside,
  rehomeHiddenMain,
  restoreSplit,
  splitLabel,
  tabLabel,
  tabShown,
  titleTab,
  updateGroup,
  webSlot,
  type Beside,
  type CompanionPane,
  type CompanionTab,
} from "@/lib/companion";
import { isDesktopApp } from "@/lib/desktop";
import { conversationIsForeground, type ConversationForeground, type ConversationSurface } from "@/lib/exact-world-navigation";
import { MeaningIcon } from "@/lib/meaning-icons";
import { SUGGESTED_TAB_VIEWS } from "@/lib/new-tab-menu";
import { matchShortcut } from "@/lib/shortcuts";
import { channelLabel, channelSide } from "@/lib/side-target";
import { cn } from "@/lib/utils";
import { worldApi, type WorldAgent, type WorldEvent } from "@/lib/world";
import { AgentFace } from "../channel-ui";
import { ChannelThreadTab, ChatPanel } from "../chat";
import type { NewTabChoice } from "../dock-menu";
import { HomeView, type HomeRecent } from "../home-view";
import { SLOT_ICONS } from "../hud";
import { AgentBrowserTab, InAppBrowser, WebTab } from "../in-app-browser";
import { ListsPanel } from "../items-ui";
import { isMac } from "../keycap";
import {
  ChangelogPanel,
  FolderWorkshop,
  loadWorkbench,
  QuestRoom,
  ReportsPanel,
  WorkspaceRoomTab,
  WorkspaceSummary,
  YouPanel,
} from "../lazy";
import { MarketplacePanel } from "../marketplace-panel";
import { InboxPanel } from "../inbox-view";
import { AcademySheet } from "../loka-ui";
import { HistoryPanel, openNotification, SessionTab } from "../panels";
import { PlaceSheetView } from "../places-ui";
import { QuickChatWindow } from "../quick-chat";
import type { MessageQuote } from "../quote";
import { expectSpokenReply } from "../speech";
import { BTN_SECONDARY } from "../styles";
import { TabTitleContext } from "../tab-title";
import { PatchViewer } from "../ui-patch";
import { Shimmer } from "../work-ui";
import { AgentDialog } from "./agent-dialog";
import { DockedAgentThread } from "./agent-dialog-parts";
import { Board, TerminalSlot } from "./board-view";
import { blurOnEscape, stageInset } from "./helpers";
import { NOOP } from "./types";
import {
  useWorldChromeSlice,
  useWorldCompanionSlice,
  useWorldDataSlice,
  useWorldEngineSlice,
  useWorldNavSlice,
  useWorldSurfaceSlice,
  useWorldVoiceSlice,
} from "./world-shell-provider";

const Workbench = dynamic(() => loadWorkbench().then((m) => m.Workbench), {
  ssr: false,
  loading: () => (
    <div className="absolute inset-0 z-70 grid place-items-center bg-w-term-bg text-w-sm text-w-term-dim">
      <Shimmer className="motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">Opening folders</Shimmer>
    </div>
  ),
});

const VIEW_ICON: Record<string, PhosphorIcon> = {
  home: House,
  inbox: SLOT_ICONS.Inbox,
  chat: SLOT_ICONS.Chat,
  lists: SLOT_ICONS.Lists,
  pages: SLOT_ICONS.Reports,
  workspaces: SLOT_ICONS.Workspace,
  browser: SLOT_ICONS.Browser,
  terminal: SLOT_ICONS.Terminal,
  academy: GraduationCap,
  quests: SLOT_ICONS.Quests,
  agents: SLOT_ICONS.Agents,
  settings: GearSix,
  quick: SLOT_ICONS.Quick,
  workshop: SLOT_ICONS.Workshop,
  schedules: CalendarDots,
  usage: Coins,
  feeds: Rss,
  history: ClockCounterClockwise,
  changelog: MeaningIcon.whatsNew,
  marketplace: Storefront,
};

function TerminalAutoStart({ start }: { start: () => void }) {
  const [stuck, setStuck] = useState(false);
  const startRef = useRef(start);
  startRef.current = start;
  useEffect(() => {
    startRef.current();
    const timer = window.setTimeout(() => setStuck(true), 4000);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <div className="grid flex-1 place-items-center p-4">
      {stuck ? (
        <button type="button" onClick={() => start()} className={BTN_SECONDARY}>
          <TerminalWindow size={14} weight="bold" />
          Start the terminal
        </button>
      ) : (
        <Shimmer className="text-w-sm motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">Starting the terminal</Shimmer>
      )}
    </div>
  );
}

export function useSurfaceRenderers() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const engine = useWorldEngineSlice();
  const voice = useWorldVoiceSlice();
  const { wide, tabbed, bare } = useWorldChromeSlice();
  const {
    agentAccess,
    chatAgents,
    chatInitialTitle,
    companionHost,
    showMainTab,
    activeTerminalAttach,
    conversationForeground,
    callAboutWorkspace,
    openTabHere,
    closeCompanionTab,
    closeCompanionTabs,
    openChatBeside,
    openTerminalTab,
    openWebBeside,
    watchAgentBrowser,
    benchSessionKey,
    openBenchSession,
    showWorkspaceRoom,
    terminalDevices,
  } = useWorldSurfaceSlice();
  const {
    me,
    agents,
    archivedAgents,
    allAgents,
    mainId,
    assistant,
    canRead,
    canWrite,
    isAdmin,
    items,
    notes,
    asides,
    setAsides,
    worldTeams,
    channelList,
    setChannelList,
    sideChannels,
    controlPlane,
    voiceReplies,
    toggleVoiceReplies,
    progress,
    storeAgent,
    refreshSnapshot,
    refreshItems,
    loadNotes,
    loadChatUnread,
    reloadMe,
    makeMain,
    rename,
    setStatus,
    setNewArt,
    setBeforeBigWork,
    dismissTeachMe,
    pushToast,
  } = data;

  const { companion, companionRef, changeCompanion, setCenterHosted, savedSplits, writeSplits, tabLibrary, webStarts, setWebStarts, webUrlsRef, patchPresentations, titleReporter, canCloseTab, canCloseAllTabs, tabShellsFor, animateTabsOut } = companionStore;
  const paneSelections = useRef(new Map<string, { id: string; collection: "reports" }>());
  const paneSelection = (id: string) => {
    const known = paneSelections.current.get(id);
    if (known) return known;
    const made = { id, collection: "reports" as const };
    paneSelections.current.set(id, made);
    return made;
  };

  const tabIconOf = (tab: CompanionTab): PhosphorIcon => {
    const viewIcon = tab.kind === "view" && tab.id ? VIEW_ICON[tab.id] : undefined;
    if (viewIcon) return viewIcon;
    if (tab.kind === "main") return nav.questRoomInMain || nav.windowKey === "history" ? SLOT_ICONS.Quests : Globe;
    if (tab.kind === "report") return tab.target === "canvas" ? SLOT_ICONS.Workspace : FileText;
    if (tab.kind === "quest") return SLOT_ICONS.Quests;
    if (tab.kind === "terminal") return TerminalWindow;
    if (tab.kind === "patch") return FileCode;
    if (tab.kind === "channel" || tab.kind === "room") return SLOT_ICONS.Chat;
    if (tab.kind === "thread") return ChatsCircle;
    if (tab.kind === "agentbrowser") return BrowserIcon;
    if (tab.kind === "session") return FolderSimple;
    return Globe;
  };

  const visiblePaneTabs = (p: CompanionPane) => p.tabs.filter((t) => t.key !== MAIN_TAB || showMainTab);
  const splitTabTo = (key: string, side: Beside) => changeCompanion((c) => rehomeHiddenMain(placeBeside(c, key, side, paneOf(c, key))));

  const openDockMenu = (key: string, x: number, y: number) => {
    const from = paneOf(companion, key);
    const pane = companion.panes[from];
    if (!pane) return;
    const tab = pane.tabs.find((t) => t.key === key);
    const stacked = companion.panes.some((p, i) => i !== from && p.region === "center" && p.column === pane.column);
    const canSplit = key !== MAIN_TAB && (companion.panes.length < MAX_PANES || visiblePaneTabs(pane).length < 2) && (visiblePaneTabs(pane).length >= 2 || stacked);
    companionStore.setDockMenu({ x, y, key, grouped: Boolean(tab?.group), main: tab?.kind === "agent" && tab.id ? tab.id : null, canSplit, canClose: canCloseTab(companion, key) });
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
      companionStore.setNewTabAt({ x: box.left + 16, y: box.top + 48, pane: companion.focus });
      return true;
    }
    const bound = matchShortcut(e.nativeEvent, isMac());
    if (bound === "reopenTab" || bound === "closeTab") {
      e.preventDefault();
      companionStore.tabShortcut.current(bound, () => {});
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

  const closeGroup = (index: number) => {
    const group = companion.panes[index];
    if (!group) return;
    const keys = visiblePaneTabs(group).map((t) => t.key);
    if (!canCloseAllTabs(companion, keys)) return;
    const shut = () => {
      if (keys.length === 1 && keys[0] === MAIN_TAB) {
        nav.closeWindow(companionHost);
        return;
      }
      animateTabsOut(tabShellsFor(keys), () => closeCompanionTabs(keys));
    };
    if (keys.length === 1) return shut();
    companionStore.setConfirmRequest({
      title: group.name ? `Close the ${group.name} group?` : "Close this group?",
      body: `Its ${keys.length} tabs close. You can open any of them again from the sidebar or the + button.`,
      confirm: "Close group",
      cancel: "Keep it",
      danger: true,
      onConfirm: shut,
    });
  };

  const viewer = useMemo(() => (me ? { id: me.id, role: me.role } : null), [me?.id, me?.role]);
  const agentRenderRef = useRef({
    makeMain,
    refreshSnapshot,
    setAsides,
    nav,
    voice,
    storeAgent,
    canWrite,
    engine,
    agents,
    me,
    activeTerminalAttach,
  });
  agentRenderRef.current = {
    makeMain,
    refreshSnapshot,
    setAsides,
    nav,
    voice,
    storeAgent,
    canWrite,
    engine,
    agents,
    me,
    activeTerminalAttach,
  };
  const onAsideStable = useCallback((sid: string) => {
    agentRenderRef.current.setAsides((prev) => new Set(prev).add(sid));
  }, []);
  const onNavigateStable = useCallback((select: () => void) => {
    agentRenderRef.current.nav.commitForeground(() => select());
  }, []);
  const onForkedStable = useCallback((copy: WorldAgent, request?: Parameters<typeof nav.navigate>[1]) => {
    void agentRenderRef.current.nav.navigate({ kind: "agent", id: copy.id, agent: copy }, request);
  }, []);
  const onAgentUpdatedStable = useCallback((updated: WorldAgent) => {
    agentRenderRef.current.storeAgent(updated);
    void agentRenderRef.current.refreshSnapshot();
  }, []);
  const onRequestedTabAppliedStable = useCallback((nonce: number) => {
    agentRenderRef.current.nav.setAgentTabRequest((current) => (current?.nonce === nonce ? null : current));
  }, []);
  const onVoiceSentStable = useCallback((id: string) => {
    expectSpokenReply(`agent:${id}`);
  }, []);
  const perAgentHandlersRef = useRef(
    new Map<
      string,
      {
        onMakeMain: () => Promise<void>;
        onVoice: () => void;
        onHistory: (focus?: { sessionId?: string | null; taskId?: string | null; runId?: string | null }) => void;
      }
    >(),
  );
  const handlersForAgent = useCallback((agentId: string) => {
    let entry = perAgentHandlersRef.current.get(agentId);
    if (!entry) {
      entry = {
        onMakeMain: async () => {
          await agentRenderRef.current.makeMain(agentId);
          void agentRenderRef.current.refreshSnapshot();
        },
        onVoice: () => agentRenderRef.current.voice.openVoice(agentId, true),
        onHistory: (focus) => {
          const cur = agentRenderRef.current;
          if (focus?.taskId && !focus.sessionId) {
            void cur.nav.navigate({ kind: "quest", id: focus.taskId, agentId, loaded: cur.canWrite });
          } else {
            cur.nav.openHistorySurface(agentId, focus ?? null);
          }
        },
      };
      perAgentHandlersRef.current.set(agentId, entry);
    }
    return entry;
  }, []);
  const quickRendererCacheRef = useRef(new Map<string, (agentId: string) => React.ReactNode>());
  const quickRendererFor = useCallback((attachKey: string, attachOverride?: { on: string; off: string; read: () => MessageQuote | null }) => {
    let fn = quickRendererCacheRef.current.get(attachKey);
    if (!fn) {
      fn = (agentId: string) => {
        const cur = agentRenderRef.current;
        return (
          <QuickChatWindow
            embedded
            attach={attachOverride ?? cur.activeTerminalAttach}
            key={`quick:${agentId}`}
            agents={cur.engine.myAgents.filter((a) => a.id === agentId)}
            mentionAgents={cur.agents}
            mainAgentId={agentId}
            meId={cur.me?.id ?? null}
            initialAgentId={agentId}
            onOpenAgent={cur.nav.openAgent}
            onClose={NOOP}
            onBeginNavigation={cur.nav.cancelPendingNavigation}
            onNavigate={(show) => show()}
            call={{ quickId: cur.voice.call.quickId, minimised: cur.voice.call.minimised }}
            onCall={cur.voice.openQuickCall}
            onHangUp={cur.voice.hangUpCall}
            onCallSlot={cur.voice.onCallSlot}
          />
        );
      };
      quickRendererCacheRef.current.set(attachKey, fn);
    }
    return fn;
  }, []);
  const closeTabCacheRef = useRef(new Map<string, () => void>());
  const closeTabFor = useCallback((tabKey: string) => {
    let fn = closeTabCacheRef.current.get(tabKey);
    if (!fn) {
      fn = () => closeCompanionTab(tabKey);
      closeTabCacheRef.current.set(tabKey, fn);
    }
    return fn;
  }, [closeCompanionTab]);
  const fgCacheRef = useRef(new Map<string, ConversationForeground>());
  const foregroundFor = useCallback(
    (top: string) => {
      const cacheKey = `${conversationForeground.documentVisible ? 1 : 0}:${conversationForeground.wide ? 1 : 0}:${top}`;
      let cached = fgCacheRef.current.get(cacheKey);
      if (!cached) {
        cached = { documentVisible: conversationForeground.documentVisible, wide: conversationForeground.wide, top };
        if (fgCacheRef.current.size > 64) fgCacheRef.current.clear();
        fgCacheRef.current.set(cacheKey, cached);
      }
      return cached;
    },
    [conversationForeground.documentVisible, conversationForeground.wide],
  );
  const renderAgentDialog = (
    agent: WorldAgent,
    opts: {
      foreground: ConversationForeground;
      surface: ConversationSurface;
      onClose: () => void;
      key: string;
      onOpenAgent: (id: string) => void;
      embedded?: boolean;
      compact?: boolean;
      companionTabKey?: string;
      headerSearch?: React.ReactNode;
      attach?: { on: string; off: string; read: () => MessageQuote | null };
    },
  ) => {
    const perAgent = handlersForAgent(agent.id);
    return (
      <AgentDialog
        key={opts.key}
        renderQuick={opts.attach ? quickRendererFor(`custom:${opts.key}`, opts.attach) : quickRendererFor("default")}
        attach={opts.attach ?? activeTerminalAttach}
        embedded={opts.embedded}
        compact={opts.compact}
        companionTabKey={opts.companionTabKey}
        headerSearch={opts.headerSearch}
        foreground={opts.foreground}
        surface={opts.surface}
        onClearMessageFocus={nav.agentMessageFocus?.surface === opts.surface && nav.agentMessageFocus.agentId === agent.id ? nav.dismissMessageFocus : undefined}
        progress={progress}
        meId={me?.id ?? null}
        viewer={viewer}
        isMain={agent.id === mainId}
        onMakeMain={perAgent.onMakeMain}
        agent={agent}
        asides={asides}
        onAside={onAsideStable}
        agents={agents}
        onOpenAgent={opts.onOpenAgent}
        onNavigate={onNavigateStable}
        onBeginNavigation={nav.cancelPendingNavigation}
        onForked={onForkedStable}
        canInstall={isAdmin}
        onVoice={perAgent.onVoice}
        onCallSlot={conversationIsForeground(opts.foreground, opts.surface) && agent.id === voice.call.agentId && !voice.call.quickId && !voice.call.minimised && (!opts.compact || wide) ? voice.onCallSlot : undefined}
        onAgentUpdated={onAgentUpdatedStable}
        onHistory={perAgent.onHistory}
        injected={voice.injected}
        messageFocus={opts.surface === nav.agentMessageFocus?.surface && nav.agentMessageFocus.agentId === agent.id ? nav.agentMessageFocus : undefined}
        requestedTab={opts.surface === "agent" && nav.agentTabRequest?.agentId === agent.id ? nav.agentTabRequest : undefined}
        onRequestedTabApplied={onRequestedTabAppliedStable}
        onVoiceSent={onVoiceSentStable}
        access={agentAccess(agent)}
        onClose={opts.onClose}
      />
    );
  };
  const benchView = (inline: boolean, focused = true) =>
    nav.workbench ? (
      <Workbench
        inline={inline}
        onSession={inline ? openBenchSession : undefined}
        sessionShown={Boolean(benchSessionKey)}
        frame={inline || bare ? undefined : stageInset(false, canRead)}
        framed={canRead}
        request={nav.workbench}
        agents={agents}
        meId={me?.id ?? null}
        closeRequest={nav.closeWorkbench}
        renderAgent={(agent, attach) =>
          renderAgentDialog(agent, {
            key: `workbench:${agent.id}`,
            embedded: true,
            attach,
            surface: "workbench",
            foreground: { ...conversationForeground, workbenchOpen: Boolean(nav.workbench) && focused },
            onClose: () => {},
            onOpenAgent: nav.openAgent,
          })
        }
        onOpenAgent={nav.openAgent}
        onClose={() => nav.closeWorkbenchModal(nav.workbenchCloseNavigation.current ?? undefined)}
      />
    ) : null;

  const renderRailChannel = (channelId: string, readOnly: boolean, tabKey: string, focused = true) => (
    <ChatPanel
      key={`room:${channelId}`}
      compact
      locked
      meId={me?.id ?? null}
      agents={agents}
      teams={worldTeams}
      canPost={canWrite && !readOnly}
      initialChannel={channelId}
      initialAgent={null}
      talkable={chatAgents}
      mainId={mainId}
      renderAgent={(agent, navArg) =>
        renderAgentDialog(agent, { key: `room:${agent.id}`, embedded: true, foreground: navArg.foreground, surface: "chat", onClose: navArg.back, onOpenAgent: navArg.open })
      }
      foreground={foregroundFor(focused ? "chat" : "covered")}
      onClose={() => closeCompanionTab(tabKey)}
      onOpenAgent={nav.openAgent}
      onUnreadChange={() => {
        loadChatUnread();
        loadNotes();
      }}
      agentUnread={notes.by_agent}
      onSelect={({ agentId }) => {
        if (agentId) openChatBeside(agentId);
      }}
    />
  );

  const renderDockChannel = (channelId: string, tabKey: string, focused = true) => (
    <ChatPanel
      key={`dock-channel:${channelId}`}
      companionTabKey={tabKey}
      compact
      docked
      meId={me?.id ?? null}
      agents={agents}
      teams={worldTeams}
      canPost={canWrite}
      initialChannel={channelId}
      initialAgent={null}
      talkable={chatAgents}
      mainId={mainId}
      renderAgent={(agent, navArg) =>
        renderAgentDialog(agent, { key: `dock-room:${channelId}:${agent.id}`, embedded: true, foreground: navArg.foreground, surface: "chat", onClose: navArg.back, onOpenAgent: navArg.open })
      }
      foreground={foregroundFor(focused ? "chat" : "covered")}
      onClose={() => closeCompanionTab(tabKey)}
      onOpenAgent={nav.openAgent}
      onUnreadChange={() => {
        loadChatUnread();
        loadNotes();
      }}
      agentUnread={notes.by_agent}
      onSelect={({ agentId, channelId: picked, channel }) => {
        if (agentId) return openTabHere(makeTab("agent", agentId, allAgents.find((a) => a.id === agentId)?.name ?? null));
        if (!picked || picked === channelId) return;
        if (channel) setChannelList((current) => (current.some((item) => item.id === channel.id) ? current : [...current, channel]));
        openTabHere(makeTab("channel", picked, channel ? channelLabel(channel) : null));
      }}
    />
  );

  const renderRoomTab = (tab: CompanionTab, focused = true) => {
    const reportId = tab.id!;
    return (
      <TabTitleContext.Provider value={null}>
        <WorkspaceRoomTab
          reportId={reportId}
          detail={reportId === nav.boardId ? nav.railDetail : null}
          agents={agents}
          meId={me?.id ?? null}
          viewerRole={me?.role ?? null}
          renderChannel={(channelId, readOnly) => renderRailChannel(channelId, readOnly, tab.key, focused)}
          onOpenAgent={nav.openAgent}
          onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
          onOpenQuest={(id) => void nav.navigate({ kind: "quest", id })}
          onClose={() => closeCompanionTab(tab.key)}
        />
      </TabTitleContext.Provider>
    );
  };

  const homeRecent = (): HomeRecent[] => {
    const list: HomeRecent[] = [];
    if (tabbed) {
      for (const split of savedSplits) {
        list.push({
          key: `split:${split.id}`,
          label: splitLabel(split),
          detail: "Split",
          icon: <SquareSplitHorizontal size={15} weight="duotone" />,
          run: () => {
            writeSplits((all) => all.filter((x) => x.id !== split.id));
            setCenterHosted(true);
            changeCompanion((c) => rehomeHiddenMain(restoreSplit(c, split)));
          },
        });
      }
      const seen = new Set<string>();
      for (const tab of [...companionStore.closedTabs.current].reverse()) {
        if (seen.has(tab.key) || tab.key === "view:home" || paneOf(companion, tab.key) >= 0) continue;
        seen.add(tab.key);
        const TabIcon = tabIconOf(tab);
        const tabAgent = tab.kind === "agent" && tab.id ? allAgents.find((a) => a.id === tab.id) : undefined;
        list.push({
          key: `tab:${tab.key}`,
          label: tabAgent?.name ?? tabLabel(tab),
          detail: "Closed tab",
          ...(tabAgent ? { agent: tabAgent } : { icon: <TabIcon size={15} weight="duotone" /> }),
          run: () => openTabHere(tab),
        });
      }
    }
    for (const id of nav.recentAgents.current) {
      const agent = chatAgents.find((a) => a.id === id);
      if (!agent || list.some((item) => item.key === `tab:agent:${id}` || item.key === `agent:${id}`)) continue;
      list.push({ key: `agent:${id}`, label: agent.name, detail: "Chat", agent, run: () => nav.openAgent(id) });
    }
    return list.slice(0, 10);
  };

  const openHomeNote = useCallback((e: WorldEvent) => {
    if (!openNotification(e, agentRenderRef.current.nav.openAgent)) agentRenderRef.current.nav.openNotes();
  }, []);
  const onHomeSend = useCallback(async (agentId: string, text: string) => {
    await worldApi.send(agentId, text);
    agentRenderRef.current.nav.openAgent(agentId);
  }, []);
  const onSeeAway = useCallback(() => agentRenderRef.current.nav.setAwayRequest((n) => n + 1), []);
  const onDismissAway = useCallback(() => agentRenderRef.current.nav.setAwayDigest(null), []);
  const onRefreshProgress = useCallback(() => void reloadMe(), [reloadMe]);
  const onVisitTown = useCallback(() => {
    agentRenderRef.current.nav.shellHome(false);
    agentRenderRef.current.engine.begin();
  }, []);
  const homeAgents = useMemo(() => chatAgents.filter((a) => a.owner_user_id === me?.id || a.id === mainId), [chatAgents, me?.id, mainId]);

  const renderHome = (active: boolean, key = "home") => (
    <HomeView
      key={key}
      meName={me?.name ?? null}
      agents={homeAgents}
      mainId={mainId}
      notes={notes}
      away={nav.awayDigest}
      recent={homeRecent()}
      progress={me?.progress ?? null}
      canWrite={canWrite}
      active={active}
      onSend={onHomeSend}
      onOpenAgent={nav.openAgent}
      onOpenNote={openHomeNote}
      onSeeAllNotes={nav.openInboxSurface}
      onSeeAway={onSeeAway}
      onDismissAway={onDismissAway}
      onDismissTeachMe={dismissTeachMe}
      onRefreshProgress={onRefreshProgress}
      onVisitTown={onVisitTown}
    />
  );

  const renderCompanionTabBody = (tab: CompanionTab, paneIndex = 0) => {
    const isFocusedPane = companion.focus === paneIndex && tabShown(companion, tab.key);
    const closeThis = isFocusedPane ? closeTabFor(tab.key) : NOOP;
    if (tab.kind === "view" && isViewId(tab.id)) {
      const v = tab.id;
      if (v === "chat")
        return (
          <ChatPanel
            key="view:chat"
            meId={me?.id ?? null}
            agents={agents}
            teams={worldTeams}
            canPost={canWrite}
            initialChannel={nav.chatChannel ?? (nav.chatAgent ? null : nav.chatLast.channelId)}
            initialAgent={
              nav.chatChannel
                ? null
                : nav.chatAgent ?? (nav.chatLast.agentId && chatAgents.some((a) => a.id === nav.chatLast.agentId) ? nav.chatLast.agentId : nav.chatLast.channelId ? null : mainId)
            }
            onSelect={nav.rememberChat}
            onNavigate={(target, request) => void nav.navigate({ ...target, quiet: true }, request)}
            onBeginNavigation={nav.cancelPendingNavigation}
            talkable={chatAgents}
            mainId={mainId}
            renderAgent={(agent, navArg) =>
              renderAgentDialog(agent, { key: `chat:${agent.id}`, embedded: true, foreground: navArg.foreground, surface: "chat", onClose: navArg.back, onOpenAgent: navArg.open, headerSearch: navArg.headerSearch })
            }
            foreground={{ ...conversationForeground, top: isFocusedPane ? "chat" : "covered" }}
            onClose={closeThis}
            onClearMessageFocus={nav.dismissMessageFocus}
            onOpenAgent={nav.openAgent}
            onCreateAgent={canWrite ? nav.openCreateAgent : undefined}
            onUnreadChange={() => {
              loadChatUnread();
              loadNotes();
            }}
            agentUnread={notes.by_agent}
            focusAgent={nav.chatFocus}
            focusChannel={nav.chatChannelFocus}
          />
        );
      if (v === "lists")
        return (
          <ListsPanel
            key="view:lists"
            active={isFocusedPane}
            items={items}
            agents={agents}
            meId={me?.id ?? null}
            canWrite={canWrite}
            focusId={nav.worldLink?.kind === "list" ? nav.worldLink.id : null}
            initialFocus={nav.focusedList}
            onFocusChange={(id) => nav.updateWorldLink("list", id)}
            todoFocus={nav.todoFocus}
            onNavigateList={(item, request) => (item ? void nav.navigate({ kind: "list", id: item.id, item }, request) : nav.openListsFromPalette())}
            onNavigateTodo={(todo) => void nav.navigate({ kind: "todo", id: todo.id, todo })}
            onBeginNavigation={nav.cancelPendingNavigation}
            onClose={closeThis}
            onChanged={() => void refreshItems()}
          />
        );
      if (v === "pages")
        return (
          <ReportsPanel
            key="view:pages"
            agents={agents}
            meId={me?.id ?? null}
            canWrite={canWrite}
            selection={nav.reports && nav.reports.collection !== "workspaces" && !nav.reports.workspace ? nav.reports : nav.pagesReport}
            leaveRequest={isFocusedPane ? nav.reportLeaveRequest : undefined}
            onNavigate={(selection, request) => {
              if (selection.collection === "workspaces" || selection.workspace) {
                void nav.navigate({ kind: "report", ...selection }, request);
                return;
              }
              nav.selectPagesReport({ ...selection, collection: "reports" as const }, request);
            }}
            onBeginNavigation={nav.cancelPendingNavigation}
            onNotice={(text) => pushToast({ id: Date.now(), kind: "report.access", text })}
            onClose={closeThis}
            onOpenAgent={nav.openAgent}
          />
        );
      if (v === "workspaces")
        return (
          <ReportsPanel
            key="view:workspaces"
            agents={agents}
            meId={me?.id ?? null}
            canWrite={canWrite}
            selection={nav.reports && (nav.reports.collection === "workspaces" || nav.reports.workspace) ? nav.reports : nav.workspacesReport}
            workspace={{
              channel: nav.railDetail && !nav.railDetail.report.task_id ? (nav.railDetail.report.channel_id ?? null) : null,
              onShowChannel: () => showWorkspaceRoom(paneIndex),
              onCall: callAboutWorkspace,
              onDetail: nav.setWorkspaceDetail,
              summary: nav.inWorkspace ? (
                <WorkspaceSummary
                  detail={nav.railDetail}
                  agents={agents}
                  meId={me?.id ?? null}
                  viewerRole={me?.role ?? null}
                  onOpenAgent={nav.openAgent}
                  onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
                  onOpenQuest={(id) => void nav.navigate({ kind: "quest", id })}
                  onShowRoom={() => showWorkspaceRoom(paneIndex)}
                />
              ) : null,
            }}
            leaveRequest={isFocusedPane ? nav.reportLeaveRequest : undefined}
            onNavigate={(selection, request) => {
              if (selection.collection === "reports" && !selection.workspace) {
                void nav.navigate({ kind: "report", ...selection }, request);
                return;
              }
              nav.selectWorkspacesReport({ ...selection, collection: "workspaces" as const }, request);
            }}
            onBeginNavigation={nav.cancelPendingNavigation}
            onNotice={(text) => pushToast({ id: Date.now(), kind: "report.access", text })}
            onClose={closeThis}
            onOpenAgent={nav.openAgent}
          />
        );
      if (v === "quests")
        return nav.questsTask ? (
          <QuestRoom
            key={`quests-room:${nav.questsTask.id}`}
            pane
            taskId={nav.questsTask.id}
            agents={agents}
            meId={me?.id ?? null}
            viewerRole={me?.role ?? null}
            backLabel="Back to all tasks"
            onClose={() => nav.selectQuestsTask(null)}
            onOpenAgent={nav.openAgent}
            onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
          />
        ) : (
          <Board
            key="view:quests"
            active={isFocusedPane}
            view="quests"
            onViewChange={(view) => nav.selectBoardView(view)}
            teamFocus={null}
            focusedTeam={null}
            teams={worldTeams}
            agents={agents}
            archived={archivedAgents}
            viewer={me ? { id: me.id, role: me.role } : null}
            places={[]}
            onVisitPlace={() => {}}
            onClose={closeThis}
            canCreate={canWrite}
            onCreate={nav.openCreateAgent}
            onNewQuest={assistant ? () => nav.openAgent(assistant.id, undefined, "work") : undefined}
            onOpen={nav.openAgent}
            onOpenQuest={(task) => nav.selectQuestsTask({ id: task.id, agentId: task.assigned_agent_id ?? null })}
            onVisit={(id) => {
              nav.navigateSurface(() => {
                engine.engineRef.current?.walkTo({ kind: "resident", id });
                engine.canvasRef.current?.focus();
              });
            }}
          />
        );
      if (v === "agents")
        return (
          <Board
            key="view:agents"
            active={isFocusedPane}
            view={nav.board === "residents" || nav.board === "teams" ? nav.board : nav.lastAgentsView}
            onViewChange={(view) => nav.selectBoardView(view)}
            teamFocus={nav.worldLink?.kind === "team" ? nav.worldLink.id : null}
            focusedTeam={nav.focusedTeamRecord}
            teams={worldTeams}
            onTeamFocus={(id) => (id ? void nav.navigate({ kind: "team", id }) : nav.selectBoardTeams())}
            agents={agents}
            archived={archivedAgents}
            viewer={me ? { id: me.id, role: me.role } : null}
            places={items.filter((i) => i.kind === "building" || i.kind === "decoration" || i.kind === "critter")}
            onVisitPlace={(id) => {
              nav.navigateSurface(() => {
                const ok = engine.engineRef.current?.walkToPlacement(id) ?? false;
                engine.canvasRef.current?.focus();
                if (!ok) pushToast({ id: Date.now(), text: "No space on the map" });
              });
            }}
            onClose={closeThis}
            canCreate={canWrite}
            onCreate={nav.openCreateAgent}
            onNewQuest={assistant ? () => nav.openAgent(assistant.id, undefined, "work") : undefined}
            onOpen={nav.openAgent}
            onOpenQuest={(task) => void nav.navigate({ kind: "quest", id: task.id, agentId: task.assigned_agent_id, loaded: canWrite })}
            onVisit={(id) => {
              nav.navigateSurface(() => {
                engine.engineRef.current?.walkTo({ kind: "resident", id });
                engine.canvasRef.current?.focus();
              });
            }}
          />
        );
      if (v === "settings")
        return (
          <YouPanel
            key={`view:settings:${nav.focusSection?.at ?? 0}`}
            me={me}
            assistant={assistant}
            voiceReplies={voiceReplies}
            onToggleVoice={toggleVoiceReplies}
            musicOpen={nav.musicOpen}
            onToggleMusic={() => nav.setMusicOpen((val) => !val)}
            onOpenPro={() => nav.openProAuxiliary()}
            onRename={rename}
            onStatus={setStatus}
            onNewArt={setNewArt}
            onBeforeBigWork={setBeforeBigWork}
            onOpenAssistant={() => void nav.summonAssistant()}
            controlPlane={controlPlane}
            focusSection={nav.focusSection}
            wide
            onNavigate={(select) => nav.commitForeground(() => select())}
            onClose={closeThis}
          />
        );
      if (v === "home") return renderHome(isFocusedPane, "view:home");
      if (v === "quick")
        return (
          <QuickChatWindow
            key="view:quick"
            pane
            attach={activeTerminalAttach}
            agents={engine.myAgents}
            mentionAgents={agents}
            mainAgentId={assistant?.id ?? null}
            meId={me?.id ?? null}
            initialAgentId={nav.quick ? nav.quick.agentId : undefined}
            initialSessionId={nav.quick ? nav.quick.sessionId : undefined}
            onOpenAgent={nav.openAgent}
            onClose={closeThis}
            onBeginNavigation={nav.cancelPendingNavigation}
            onNavigate={(show, request) => void nav.navigate({ kind: "surface", show, preservePanels: true }, request)}
            call={{ quickId: voice.call.quickId, minimised: voice.call.minimised }}
            onCall={voice.openQuickCall}
            onHangUp={voice.hangUpCall}
            onCallSlot={voice.onCallSlot}
          />
        );
      if (v === "workshop")
        return nav.workbench && tabbed ? (
          benchView(true, isFocusedPane)
        ) : (
          <FolderWorkshop
            key="view:workshop"
            agents={agents}
            meId={me?.id ?? null}
            onClose={closeThis}
            onHistory={nav.closeFolderShopToHistory}
          />
        );
      if (v === "academy") {
        const academyTarget = nav.loka?.kind === "academy" ? nav.loka : nav.lastAcademy;
        return (
          <AcademySheet
            key="view:academy"
            meId={me?.id ?? null}
            target={academyTarget}
            initialTab={academyTarget.tab}
            waitingOn={nav.waitingOn}
            agents={agents}
            onOpenAgent={nav.openAgent}
            onFix={nav.fixRefusal}
            onNavigate={() => nav.cancelPendingNavigation().request}
            navigationCurrent={nav.navigationRequest.current}
            onClose={closeThis}
          />
        );
      }
      if (v === "schedules" || v === "usage" || v === "feeds")
        return (
          <PlaceSheetView
            key={`view:${v}`}
            pane
            sheet={nav.sheet?.kind === "agents" && nav.sheet.surface === v ? nav.sheet : { kind: "agents", surface: v }}
            agents={agents}
            meId={me?.id ?? null}
            isAdmin={isAdmin}
            canInstall={isAdmin}
            onSheet={(next) => nav.setSheetForeground(next)}
            onClose={closeThis}
            onOpenAgent={nav.openAgent}
            onAgentUpdated={storeAgent}
          />
        );
      if (v === "history")
        return (
          <HistoryPanel
            key={`view:history:${nav.history === false ? "" : nav.history}:${nav.historyFocus?.sessionId ?? nav.historyFocus?.taskId ?? ""}`}
            pane
            agents={agents}
            initialAgentId={nav.history === false ? null : nav.history}
            focus={nav.historyFocus}
            onNavigate={(select) => nav.commitForeground(() => select())}
            onClose={closeThis}
          />
        );
      if (v === "changelog") return <ChangelogPanel key="view:changelog" pane onClose={closeThis} />;
      if (v === "inbox")
        return (
          <InboxPanel
            key="view:inbox"
            pane
            notes={notes}
            agents={agents}
            canWrite={canWrite}
            onOpenAgent={nav.openAgent}
            onChanged={() => void loadNotes()}
            onClose={closeThis}
          />
        );
      if (v === "marketplace")
        return (
          <MarketplacePanel
            key="view:marketplace"
            pane
            canWrite={canWrite}
            onClose={closeThis}
          />
        );
      return null;
    }
    if (tab.kind === "session" && tab.id)
      return (
        <SessionTab
          key={`companion:${tab.key}`}
          sessionId={tab.id}
          agents={agents}
          onOpenAgent={nav.openAgent}
          onTitle={(title) => changeCompanion((current) => titleTab(current, tab.key, title))}
        />
      );
    if (tab.kind === "thread" && tab.id && tab.target) {
      if (tab.target.startsWith("channel:")) {
        const channelId = tab.target.slice("channel:".length);
        const root = Number(tab.id);
        const ch = channelList.find((c) => c.id === channelId);
        return (
          <ChannelThreadTab
            key={`companion:${tab.key}`}
            channelId={channelId}
            root={root}
            subtitleHint={ch ? channelLabel(ch) : undefined}
            agents={agents}
            meId={me?.id ?? null}
            canPost={canWrite}
            visible={tabShown(companion, tab.key)}
            onOpenAgent={nav.openAgent}
            onTitle={(title) => changeCompanion((current) => titleTab(current, tab.key, title))}
            onClose={() => closeCompanionTab(tab.key)}
          />
        );
      }
      if (tab.target.startsWith("agent:")) {
        const agentId = tab.target.slice("agent:".length);
        const agent = allAgents.find((a) => a.id === agentId);
        if (!agent) return <p className="m-4 text-w-sm text-w-text2">This agent is not here anymore.</p>;
        return (
          <DockedAgentThread
            key={`companion:${tab.key}`}
            agent={agent}
            agents={agents}
            meId={me?.id ?? null}
            thread={tab.id}
            canPost={agentAccess(agent).use}
            ownsAgent={!agent.owner_user_id || agent.owner_user_id === me?.id}
            visible={tabShown(companion, tab.key)}
            onOpenAgent={nav.openAgent}
            onVoiceSent={(id) => expectSpokenReply(`agent:${id}`)}
            onClose={() => closeCompanionTab(tab.key)}
          />
        );
      }
    }
    if (tab.kind === "report" && tab.id)
      return (
        <ReportsPanel
          key={`companion:${tab.key}`}
          pane
          agents={agents}
          meId={me?.id ?? null}
          canWrite={canWrite}
          selection={paneSelection(tab.id)}
          onTitle={(title) => changeCompanion((current) => titleTab(current, tab.key, title))}
          onClose={() => closeCompanionTab(tab.key)}
          onOpenAgent={nav.openAgent}
          onNotice={(text) => pushToast({ id: Date.now(), kind: "report.access", text })}
        />
      );
    if (tab.kind === "quest" && tab.id)
      return (
        <QuestRoom
          key={`companion:${tab.key}`}
          pane
          taskId={tab.id}
          onTitle={(title) => changeCompanion((current) => titleTab(current, tab.key, title))}
          agents={agents}
          meId={me?.id ?? null}
          viewerRole={me?.role ?? null}
          onOpenAgent={nav.openAgent}
          onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
          onClose={() => closeCompanionTab(tab.key)}
        />
      );
    if (tab.kind === "terminal") {
      if (nav.terminalPresence === "closed") return <TerminalAutoStart key={`companion:${tab.key}`} start={nav.startTerminalInTab} />;
      return <TerminalSlot node={nav.terminalNode} holder={nav.terminalHolder} />;
    }
    if (tab.kind === "browser")
      return (
        <InAppBrowser
          inTab
          agents={agents.filter((a) => a.owner_user_id === me?.id)}
          visible={tabShown(companion, "browser") && !nav.paletteOpen && !nav.benchOver && !companionStore.dockMenu && !companionStore.newTabAt && !companionStore.draggingTab && !companionStore.sourceMenu && !companionStore.tabList}
          startUrl={nav.browserUrl}
          onSplit={openWebBeside}
          onWatch={watchAgentBrowser}
          onClose={() => closeCompanionTab(tab.key)}
        />
      );
    if (tab.kind === "agent" && tab.id) {
      const agent = allAgents.find((a) => a.id === tab.id);
      if (!agent) return <p className="m-4 text-w-sm text-w-text2">This agent is not here anymore.</p>;
      return renderAgentDialog(agent, {
        key: `agent-tab:${agent.id}`,
        companionTabKey: tab.key,
        onClose: closeThis,
        onOpenAgent: nav.openAgent,
        foreground: foregroundFor(isFocusedPane ? `agent:${agent.id}` : "covered"),
        surface: "agent",
      });
    }
    if (tab.kind === "channel" && tab.id) return renderDockChannel(tab.id, tab.key, isFocusedPane);
    if (tab.kind === "room" && tab.id) return renderRoomTab(tab, isFocusedPane);
    if (tab.kind === "web" && webSlot(tab) !== null)
      return (
        <WebTab
          key={`dock:${tab.key}`}
          slot={webSlot(tab)!}
          visible={!nav.paletteOpen && !nav.benchOver && !companionStore.dockMenu && !companionStore.newTabAt && !companionStore.draggingTab && !companionStore.sourceMenu && !companionStore.tabList}
          startUrl={webStarts[tab.key] ?? null}
          onStartConsumed={() =>
            setWebStarts((current) => {
              if (!(tab.key in current)) return current;
              const next = { ...current };
              delete next[tab.key];
              return next;
            })
          }
          onTitle={(title) => changeCompanion((current) => titleTab(current, tab.key, title))}
          onUrl={(url) => {
            webUrlsRef.current[tab.key] = url;
          }}
        />
      );
    if (tab.kind === "agentbrowser" && tab.id) {
      const agent = allAgents.find((a) => a.id === tab.id) ?? null;
      const shown = nav.browserShow?.panes.some((p) => p.agent === tab.id) ? nav.browserShow : null;
      const crew = shown ? shown.panes.flatMap((p) => allAgents.filter((a) => a.id === p.agent)) : undefined;
      return (
        <AgentBrowserTab
          key={`dock:${tab.key}`}
          agent={agent}
          agents={allAgents}
          visible={!nav.paletteOpen && !nav.benchOver}
          consent={shown && shown.logins && shown.panes[0]?.agent === tab.id ? shown : null}
          crew={crew}
          onConsentDone={() => nav.setBrowserShow((current) => (current ? { ...current, logins: null } : current))}
          onTalk={async (id) => {
            await loadChatUnread();
            nav.cancelPendingNavigation();
            openChatBeside(channelSide(id));
          }}
        />
      );
    }
    if (tab.kind === "patch" && tab.id) {
      const patch = patchPresentations[tab.id];
      return patch?.scope === data.activeScope ? <PatchViewer key={`companion:${tab.key}`} {...patch.presentation} /> : <p className="m-4 text-w-sm text-w-text2">This patch is no longer open.</p>;
    }
    return null;
  };

  const renderCompanionTab = (tab: CompanionTab, paneIndex = 0) => (
    <TabTitleContext.Provider key={`title:${tab.key}`} value={titleReporter(tab.key)}>
      {renderCompanionTabBody(tab, paneIndex)}
    </TabTitleContext.Provider>
  );

  const newTabChoices = (pane: number): NewTabChoice[] => {
    const target = pane >= 0 ? pane : centerIndex(companion);
    const into = (tab: CompanionTab | null) => () => openTabHere(tab, target);
    const mine = chatAgents;
    const web = newWebTab(companion);
    const named = new Map<string, number>();
    for (const agent of mine) named.set(agent.name, (named.get(agent.name) ?? 0) + 1);
    const agentDetail = (agent: WorldAgent) => (agent.id === mainId ? "Main" : (named.get(agent.name) ?? 0) > 1 ? `@${agent.slug}` : null);
    const rooms = sideChannels;
    const views: NewTabChoice[] = [
      ...(canWrite ? [{ key: "view:home", group: "Views", label: "Home", icon: <House size={14} weight="bold" />, run: into(makeViewTab("home")) }] : []),
      ...(canWrite ? [{ key: "view:inbox", group: "Views", label: "Inbox", icon: <SLOT_ICONS.Inbox size={14} weight="bold" />, run: into(makeViewTab("inbox")) }] : []),
      ...(canRead ? [{ key: "view:quests", group: "Views", label: "Tasks", icon: <SLOT_ICONS.Quests size={14} weight="bold" />, run: into(makeViewTab("quests")) }] : []),
      ...(canRead ? [{ key: "view:agents", group: "Views", label: "Agents", icon: <SLOT_ICONS.Agents size={14} weight="bold" />, run: into(makeViewTab("agents")) }] : []),
      ...(canRead ? [{ key: "view:chat", group: "Views", label: "Chat", icon: <SLOT_ICONS.Chat size={14} weight="bold" />, run: into(makeViewTab("chat", chatInitialTitle)) }] : []),
      ...(canRead ? [{ key: "view:pages", group: "Views", label: "Pages", icon: <SLOT_ICONS.Reports size={14} weight="bold" />, run: into(makeViewTab("pages", nav.pagesReport.id ? (nav.pagesReport.detail?.report.title ?? nav.pagesReport.title ?? tabLibrary.find((r) => r.id === nav.pagesReport.id)?.title ?? null) : null)) }] : []),
      ...(canRead ? [{ key: "view:workspaces", group: "Views", label: "Workspaces", icon: <SLOT_ICONS.Workspace size={14} weight="bold" />, run: into(makeViewTab("workspaces", nav.workspacesReport.id ? (nav.workspacesReport.detail?.report.title ?? nav.workspacesReport.title ?? tabLibrary.find((r) => r.id === nav.workspacesReport.id)?.title ?? null) : null)) }] : []),
      ...(canWrite ? [{ key: "view:quick", group: "Views", label: "Quick chat", icon: <SLOT_ICONS.Quick size={14} weight="bold" />, run: into(makeViewTab("quick")) }] : []),
      ...(canWrite ? [{ key: "view:workshop", group: "Views", label: "Folders", icon: <SLOT_ICONS.Workshop size={14} weight="bold" />, run: into(makeViewTab("workshop")) }] : []),
      ...(canWrite ? [{ key: "view:schedules", group: "Views", label: "Schedules", icon: <CalendarDots size={14} weight="bold" />, run: into(makeViewTab("schedules")) }] : []),
      ...(canWrite ? [{ key: "view:usage", group: "Views", label: "Usage", icon: <Coins size={14} weight="bold" />, run: into(makeViewTab("usage")) }] : []),
      ...(canWrite ? [{ key: "view:feeds", group: "Views", label: "Feeds", icon: <Rss size={14} weight="bold" />, run: into(makeViewTab("feeds")) }] : []),
      ...(canWrite ? [{ key: "view:history", group: "Views", label: "Session history", icon: <ClockCounterClockwise size={14} weight="bold" />, run: into(makeViewTab("history")) }] : []),
      ...(canRead ? [{ key: "view:academy", group: "Views", label: "Learn", icon: <GraduationCap size={14} weight="bold" />, run: into(makeViewTab("academy")) }] : []),
      ...(me ? [{ key: "view:settings", group: "Views", label: "Settings", icon: <GearSix size={14} weight="bold" />, run: into(makeViewTab("settings")) }] : []),
      ...(canRead ? [{ key: "view:marketplace", group: "Views", label: "Marketplace", icon: <Storefront size={14} weight="bold" />, run: into(makeViewTab("marketplace")) }] : []),
      { key: "view:changelog", group: "Views", label: "What's new", icon: <MeaningIcon.whatsNew size={14} weight="bold" />, run: into(makeViewTab("changelog")) },
    ];
    const recent = nav.recentAgents.current.filter((id) => id !== mainId).map((id) => chatAgents.find((agent) => agent.id === id)).filter((agent): agent is WorldAgent => !!agent);
    const quick = [...chatAgents.filter((agent) => agent.id === mainId), ...recent, ...chatAgents.filter((agent) => agent.id !== mainId && !recent.includes(agent))].slice(0, 3);
    const quickIds = new Set(quick.map((agent) => agent.id));
    const firstShell = terminalDevices[0];
    const suggested: NewTabChoice[] = [
      ...quick.map((agent) => ({
        key: `top:agent:${agent.id}`,
        group: "Suggested",
        label: agent.name,
        icon: <AgentFace agent={agent} size={16} />,
        detail: agent.id === mainId ? "Main" : recent.includes(agent) ? "Recent" : agentDetail(agent),
        run: into(makeTab("agent", agent.id, agent.name)),
      })),
      ...(web ? [{ key: "top:web", group: "Suggested", label: "Browser", icon: <Globe size={14} weight="bold" />, detail: isDesktopApp() ? null : "Mac app", run: into(web) }] : []),
      ...(firstShell ? [{ key: "top:terminal", group: "Suggested", label: "Terminal", icon: <TerminalWindow size={14} weight="bold" />, detail: terminalDevices.length > 1 ? firstShell.name : null, run: () => openTerminalTab(firstShell.id, target) }] : []),
      ...views.filter((view) => SUGGESTED_TAB_VIEWS.has(view.key)).map((view) => ({ ...view, key: `top:${view.key}`, group: "Suggested" })),
    ];
    return [
      ...suggested,
      ...mine.filter((agent) => !quickIds.has(agent.id)).map((agent) => ({ key: `agent:${agent.id}`, group: "Agents", label: agent.name, icon: <AgentFace agent={agent} size={16} />, detail: agentDetail(agent), run: into(makeTab("agent", agent.id, agent.name)) })),
      ...rooms.filter((channel) => channel.kind !== "dm").map((channel) => ({ key: `channel:${channel.id}`, group: "Channels", label: channelLabel(channel), icon: <SLOT_ICONS.Chat size={14} weight="bold" />, run: into(makeTab("channel", channel.id, channelLabel(channel))) })),
      ...rooms.filter((channel) => channel.kind === "dm").map((channel) => ({ key: `channel:${channel.id}`, group: "Direct messages", label: channelLabel(channel), icon: <UserIcon size={14} weight="bold" />, run: into(makeTab("channel", channel.id, channelLabel(channel))) })),
      ...terminalDevices.slice(1).map((device) => ({ key: `terminal:${device.id}`, group: "Terminals", label: device.name, icon: <TerminalWindow size={14} weight="bold" />, detail: "New terminal", run: () => openTerminalTab(device.id, target) })),
      ...mine.filter((agent) => agent.runner_id).map((agent) => ({ key: `agentbrowser:${agent.id}`, group: "Agent browsers", label: `${agent.name}'s browser`, icon: <BrowserIcon size={14} weight="bold" />, detail: agentDetail(agent), run: into(makeTab("agentbrowser", agent.id, `${agent.name}'s browser`)) })),
      ...(canRead ? tabLibrary : []).filter((r) => r.kind === "canvas").slice(0, 12).map((r) => ({ key: `workspace:${r.id}`, group: "Workspaces", label: r.title, icon: <SLOT_ICONS.Workspace size={14} weight="bold" />, detail: paneOf(companion, makeTab("report", r.id, r.title, "canvas")?.key ?? "") >= 0 ? "Open" : null, run: into(makeTab("report", r.id, r.title, "canvas")) })),
      ...(canRead ? tabLibrary : []).filter((r) => r.kind !== "canvas").slice(0, 12).map((r) => ({ key: `page:${r.id}`, group: "Pages", label: r.title, icon: <FileText size={14} weight="bold" />, detail: paneOf(companion, makeTab("report", r.id, r.title)?.key ?? "") >= 0 ? "Open" : null, run: into(makeTab("report", r.id, r.title)) })),
      ...views.filter((view) => !SUGGESTED_TAB_VIEWS.has(view.key)),
    ];
  };

  return {
    tabIconOf,
    visiblePaneTabs,
    splitTabTo,
    openDockMenu,
    dockKeys,
    companionKeys: blurOnEscape,
    setGroupCollapsed,
    closeGroup,
    renderAgentDialog,
    benchView,
    renderHome,
    renderCompanionTab,
    newTabChoices,
  };
}
