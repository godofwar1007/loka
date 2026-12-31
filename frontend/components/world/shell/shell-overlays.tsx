"use client";

import { Fragment, memo, useEffect, useRef } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  activeKey,
  allTabs,
  centerIndex,
  cycleTab,
  dissolveGroup,
  groupTabKeys,
  MAIN_TAB,
  makeTab,
  MAX_PANES,
  moveTab,
  newGroup,
  newWebTab,
  openBeside,
  openTab,
  paneOf,
  rehomeHiddenMain,
  showTab,
  tabShown,
  ungroupTab,
  updateGroup,
} from "@/lib/companion";
import { cn } from "@/lib/utils";
import { TOAST_TOP } from "../toast-kit";
import { playArrival } from "../arrive";
import { AwayCard } from "../away-card";
import { BrowserViews } from "../browser-view";
import { ConfirmDialog, ConfirmHost } from "../confirm-dialog";
import { DesktopCommandPalette, type PaletteContext } from "../desktop-command-palette";
import { DockMenu, NewTabMenu, SourceMenu, TabGroupMenu, TabListMenu } from "../dock-menu";
import { FindBar } from "../find-bar";
import { GlobalDictation } from "../global-dictation";
import { Toasts } from "../hud";
import { OfferCard } from "../loka-ui";
import { BOTTOM_TOAST_MOTION, MODAL_MOTION, POPOVER_MOTION, SCRIM_MOTION } from "../motion";
import { ProSheet } from "../pro-sheet";
import { SCRIM } from "../styles";
import { OfflineBanner } from "../offline-banner";
import { NotificationsPanel } from "../panels";
import { QuoteSelection } from "../quote";
import { ownsAgent } from "../scope";
import { ShortcutSheet } from "../shortcuts";
import { TodoPeek } from "../todos-ui";
import { ListPeekHost } from "../items-ui";
import { KitInstallHost } from "../kits-ui";
import { T3PairHost } from "../t3-device-modal";
import { SpeechPill } from "../voice-ui";
import { WorldSplash } from "../world-splash";
import { focusCompanionTabButton } from "./helpers";
import { useSurfaceRenderers } from "./surface-renderers";
import { HUD_FADE } from "./types";
import {
  useWorldChromeSlice,
  useWorldCompanionSlice,
  useWorldDataSlice,
  useWorldEngineSlice,
  useWorldNavSlice,
  useWorldSurfaceSlice,
  useWorldVoiceSlice,
} from "./world-shell-provider";

export const ShellOverlays = memo(function ShellOverlays() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const engine = useWorldEngineSlice();
  const voice = useWorldVoiceSlice();
  const { tabbed, bare, hudHide } = useWorldChromeSlice();
  const { chatTabFor, closeCompanionTab, terminalDevices, homeInFront } = useWorldSurfaceSlice();
  const { splitTabTo, setGroupCollapsed, newTabChoices } = useSurfaceRenderers();
  const { me, agents, allAgents, assistant, canRead, canWrite, isAdmin, notes, loadNotes, pushToast, voiceReplies, toggleVoiceReplies } = data;
  const exploring = engine.immersive || (engine.started && !nav.windowOpen && !nav.benchOver);
  const toggleExplore = () => {
    if (exploring) engine.stopExploring();
    else {
      nav.shellHome(false);
      engine.begin();
    }
  };
  const exploreKey = useRef({ toggle: toggleExplore, blocked: false });
  exploreKey.current = { toggle: toggleExplore, blocked: nav.paletteOpen || Boolean(nav.benchOver) || engine.onboardingActive };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.code === "Backslash" || e.key === "\\") || !(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
      const t = e.target instanceof HTMLElement ? e.target : null;
      if (exploreKey.current.blocked || (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable || t.closest(".cm-editor, .xterm")))) return;
      e.preventDefault();
      e.stopPropagation();
      exploreKey.current.toggle();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);
  const activeTabKey = tabbed ? activeKey(companionStore.companion) : null;
  const activePaneIndex = activeTabKey ? paneOf(companionStore.companion, activeTabKey) : -1;
  const activePane = activePaneIndex >= 0 ? companionStore.companion.panes[activePaneIndex] : null;
  const visibleActiveTabs = activePane ? companionStore.visiblePaneTabs(activePane) : [];
  const activeTab = activePane?.tabs.find((t) => t.key === activeTabKey) ?? null;
  const viewReport =
    activeTab?.kind === "view" && (activeTab.id === "pages" || activeTab.id === "workspaces")
      ? activeTab.id === "pages"
        ? nav.reports && nav.reports.collection !== "workspaces" && !nav.reports.workspace ? nav.reports : nav.pagesReport
        : nav.reports && (nav.reports.collection === "workspaces" || nav.reports.workspace) ? nav.reports : nav.workspacesReport
      : null;
  const chatAgentId =
    activeTab?.kind === "view" && activeTab.id === "chat" && !nav.chatLast.channelId ? nav.chatLast.agentId : activeTab?.kind === "agent" ? activeTab.id : null;
  const chatAgent = chatAgentId ? agents.find((a) => a.id === chatAgentId) ?? null : null;
  const paletteContext: PaletteContext | null =
    !activeTab?.id || nav.benchOver
      ? null
      : viewReport
        ? viewReport.id
          ? {
              kind: "report",
              id: viewReport.id,
              title: (viewReport.detail?.report.title ?? viewReport.title ?? activeTab.title ?? "").trim() || "This page",
            }
          : null
      : activeTab.kind === "report" && !activeTab.target
        ? { kind: "report", id: activeTab.id, title: activeTab.title?.trim() || "This page" }
        : activeTab.kind === "quest"
          ? { kind: "quest", id: activeTab.id, title: activeTab.title?.trim() || "This task" }
          : chatAgent
            ? { kind: "agent", id: chatAgent.id, title: chatAgent.name }
            : null;
  const activePaneStacked = activePane
    ? companionStore.companion.panes.some((p, i) => i !== activePaneIndex && p.region === "center" && p.column === activePane.column)
    : false;
  const openTabCount = tabbed
    ? companionStore.companion.panes.reduce((sum, p) => sum + companionStore.visiblePaneTabs(p).length, 0)
    : 0;
  const paletteTabActions = {
    canNewBrowserTab: Boolean(tabbed && canRead && !nav.benchOver && newWebTab(companionStore.companion)),
    canCloseTab: Boolean(tabbed && activeTabKey && companionStore.canCloseTab(companionStore.companion, activeTabKey)),
    canReopenTab: Boolean(tabbed && companionStore.closedTabs.current.length > 0),
    canSplitTab: Boolean(
      tabbed &&
        activeTabKey &&
        activePane &&
        activeTabKey !== MAIN_TAB &&
        (companionStore.companion.panes.length < MAX_PANES || visibleActiveTabs.length < 2) &&
        (visibleActiveTabs.length >= 2 || activePaneStacked),
    ),
    canCycleTabs: openTabCount > 1,
    newBrowserTab: () => companionStore.tabShortcut.current("browserTab", () => {}),
    closeTab: () => companionStore.tabShortcut.current("closeTab", () => {}),
    reopenTab: () => companionStore.tabShortcut.current("reopenTab", () => {}),
    splitTab: (side: "left" | "right" | "down") => {
      const key = activeKey(companionRef.current);
      if (key) splitTabTo(key, side);
    },
    cycleTab: (step: -1 | 1) => changeCompanion((c) => cycleTab(c, step)),
  };
  const {
    companionRef,
    changeCompanion,
    setCenterHosted,
    confirmRequest,
    setConfirmRequest,
    newTabAt,
    setNewTabAt,
    sourceMenu,
    setSourceMenu,
    placePreparedSource,
    tabList,
    setTabList,
    dockMenu,
    setDockMenu,
    tabGroupMenu,
    setTabGroupMenu,
    canCloseAllTabs,
    closeTabSet,
  } = companionStore;

  return (
    <>
      <AnimatePresence>
        {nav.notesOpen && (
          <Fragment key="notes">
            <div className="absolute inset-0 z-45" onPointerDown={nav.closeNotes} />
            <motion.div {...POPOVER_MOTION} className={cn("absolute z-50 flex max-h-[min(70vh,36rem)] w-[min(24rem,calc(100%-1.5rem))]", bare ? "left-3 top-14 origin-top-left" : "right-2 top-2 origin-top-right md:max-lg:bottom-2 md:max-lg:left-2 md:max-lg:right-auto md:max-lg:top-auto md:max-lg:origin-bottom-left")}>
              <NotificationsPanel notes={notes} agents={agents} onChanged={loadNotes} onClose={nav.closeNotes} onOpenAgent={nav.openAgent} />
            </motion.div>
          </Fragment>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {engine.offer && (
          <motion.div
            key={engine.offer.challengeId}
            {...BOTTOM_TOAST_MOTION}
            aria-hidden={nav.overlay || undefined}
            className={cn("pointer-events-none fixed inset-x-0 bottom-[calc(5rem+env(safe-area-inset-bottom))] z-30 flex justify-center px-3 sm:absolute sm:bottom-4", HUD_FADE, hudHide)}
          >
            <OfferCard
              title={engine.offer.title}
              minutes={engine.offer.minutes}
              from={assistant?.name ?? "A mentor"}
              onDismiss={engine.dismissOffer}
              onAccept={() => {
                const challengeId = engine.offer!.challengeId;
                engine.dismissOffer();
                void nav.navigate({ kind: "academy", target: { challengeId } });
              }}
            />
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {nav.todoPeek && (
          <TodoPeek
            key={nav.todoPeek}
            id={nav.todoPeek}
            agents={allAgents}
            onClose={() => nav.setTodoPeek(null)}
            onExpand={() => {
              const id = nav.todoPeek;
              nav.setTodoPeek(null);
              window.dispatchEvent(new CustomEvent("world:todo-focus", { detail: { id, full: true } }));
            }}
          />
        )}
      </AnimatePresence>

      <ListPeekHost meId={me?.id ?? null} canWrite={canWrite} />

      <SpeechPill status={voice.speechStatus} talk={voice.talk.state} onCancel={voice.talk.cancel} />
      <GlobalDictation />
      <AwayCard meId={me?.id ?? null} agents={agents} ready={(engine.inside || nav.windowOpen) && canWrite} hold={() => homeInFront.current} onAway={nav.setAwayDigest} openRequest={nav.awayRequest} />
      <QuoteSelection />
      <BrowserViews agents={allAgents} />

      <DesktopCommandPalette
        open={nav.paletteOpen}
        context={paletteContext}
        initialSearch={nav.paletteQuery}
        canWorkshop={canWrite}
        onOpenWorkshop={() => {
          const target = nav.dialog?.kind === "resident" ? nav.dialog.id : engine.focus?.kind === "resident" ? engine.focus.id : engine.scene?.placeId.startsWith("house:") ? engine.scene.placeId.slice(6) : null;
          nav.openWorkshopFromPalette(target);
        }}
        agents={agents}
        canRead={canRead}
        canWrite={canWrite}
        isAdmin={isAdmin}
        onOpenChange={(open, request) => nav.openPaletteState(open, request)}
        onBeginNavigation={nav.cancelPendingNavigation}
        onOpenAgent={nav.openAgent}
        onOpenHome={nav.openHomeFromPalette}
        onOpenQuests={nav.openQuestsFromPalette}
        onOpenChat={nav.openChatFromPalette}
        onOpenHistory={nav.openHistoryFromPalette}
        onOpenFolderWorkshop={nav.openFolderShopFromPalette}
        onOpenAssistant={nav.summonAssistant}
        onOpenYou={nav.openSettings}
        onOpenDevices={nav.openDevices}
        onOpenPro={() => nav.openProAuxiliary()}
        onOpenLists={nav.openListsFromPalette}
        onOpenTerminal={() => nav.openTerminal()}
        onTerminalChat={() => {
          const chat = chatTabFor(nav.sideId);
          if (!tabbed || nav.benchOver || !chat) {
            nav.openTerminal();
            return;
          }
          const terminal = makeTab("terminal", null, "Terminal")!;
          nav.startTerminalInTab(() => {
            setCenterHosted(true);
            changeCompanion((c) => {
              const opened = openTab(c, terminal, centerIndex(c));
              return rehomeHiddenMain(openBeside(opened, chat, "right", paneOf(opened, terminal.key)));
            });
          });
        }}
        onTerminal={(command) => nav.runTerminalCommand(command)}
        terminalDevices={terminalDevices}
        canTerminal={canWrite && nav.terminalFeature?.state !== "unavailable"}
        browserAgents={nav.browserFeature?.state === "ready" ? agents.filter((a) => ownsAgent(a, me?.id)) : []}
        onOpenShortcuts={(request) => nav.openShortcutsAuxiliary(request)}
        voiceReplies={voiceReplies}
        onToggleVoice={toggleVoiceReplies}
        exploring={exploring}
        onToggleExplore={toggleExplore}
        hasAwayDigest={Boolean(nav.awayDigest)}
        onOpenAway={() => nav.setAwayRequest((n) => n + 1)}
        tabActions={paletteTabActions}
        mainAgent={assistant}
        onJump={(to, request) => {
          const navigation = request ?? nav.cancelPendingNavigation();
          if (to.kind === "rules") return nav.openSection("world-rules", to.id, navigation);
          if (to.kind === "device") return nav.openSection("world-devices", to.id, navigation);
          if (to.kind === "you") return nav.openYouPageFromPalette(to.focus ?? `page:${to.page}`, navigation);
          if (to.kind === "map") return nav.toggleMapFromPalette(navigation);
          if (to.kind === "music") return nav.openMusicFromPalette(navigation);
          if (to.kind === "notifications") return nav.openNotesAuxiliary(navigation);
          if (to.kind === "academy") return void nav.navigate({ kind: "academy", target: { tab: to.tab, challengeId: to.challengeId ?? null, courseId: to.courseId ?? null } }, navigation);
          if (to.kind === "teams" && to.id) return void nav.navigate({ kind: "team", id: to.id }, navigation);
          if (to.kind === "list" || to.kind === "region" || to.kind === "place") return void nav.navigate({ kind: to.kind, id: to.id }, navigation);
          if ((to.kind === "schedules" || to.kind === "feeds" || to.kind === "kit" || to.kind === "catalog") && !data.agentsRef.current.some((a) => a.id === to.agentId)) {
            pushToast({ id: Date.now(), text: "Link unavailable" });
            return;
          }
          nav.openPaletteSheetJump(() => {
            if (to.kind === "schedules" || to.kind === "feeds") return { kind: "agents", surface: to.kind, agentId: to.agentId, focusId: to.id };
            if (to.kind === "kit") return { kind: "kit", agentId: to.agentId, focus: { id: to.id, kind: to.itemKind } };
            if (to.kind === "catalog") return { kind: "kit", agentId: to.agentId, focus: { catalogSlug: to.slug ?? "" } };
            if (to.kind === "agents") return "agents";
            if (to.kind === "teams") return "teams";
            if (to.kind === "surface") return { kind: "agents", surface: to.surface };
            if (to.kind === "travel") return "travel";
            return "new-agent";
          }, navigation);
        }}
      />

      <ConfirmDialog request={confirmRequest} onDone={() => setConfirmRequest(null)} />
      <ConfirmHost />
      <NewTabMenu at={newTabAt} onClose={() => setNewTabAt(null)} choices={newTabAt ? newTabChoices(newTabAt.pane) : []} />
      <SourceMenu
        at={sourceMenu?.at ?? null}
        onClose={() => setSourceMenu(null)}
        onHere={(pane) => {
          if (!sourceMenu) return false;
          return placePreparedSource(sourceMenu.prepared, (current, key) => moveTab(current, key, pane));
        }}
        onCenter={() => {
          if (!sourceMenu) return false;
          return placePreparedSource(sourceMenu.prepared, (current, key) => moveTab(current, key, centerIndex(current)));
        }}
      />
      <TabListMenu
        at={tabList}
        onClose={() => setTabList(null)}
        onFocus={(key) => {
          changeCompanion((current) => {
            const pane = paneOf(current, key);
            if (pane < 0) return current;
            return showTab(current, pane, key);
          });
          focusCompanionTabButton(key);
        }}
        onCopy={(key) => {
          void navigator.clipboard.writeText(key).then(() => pushToast({ id: Date.now(), text: "Tab key copied." })).catch(() => {});
        }}
      />
      <DockMenu
        at={dockMenu}
        onClose={() => setDockMenu(null)}
        onSplit={splitTabTo}
        onCloseTab={closeCompanionTab}
        onMain={(key, agentId) => {
          closeCompanionTab(key);
          nav.openAgent(agentId);
        }}
        onGroup={(key) => changeCompanion((c) => newGroup(c, key))}
        onUngroup={(key) => changeCompanion((c) => ungroupTab(c, key))}
      />
      <TabGroupMenu
        at={tabGroupMenu}
        onClose={() => setTabGroupMenu(null)}
        onRename={(id, name) => changeCompanion((c) => updateGroup(c, id, { name }))}
        onColor={(id, color) => {
          changeCompanion((c) => updateGroup(c, id, { color }));
          setTabGroupMenu((at) => (at && at.group.id === id ? { ...at, group: { ...at.group, color } } : at));
        }}
        onCollapse={(id, collapsed) => setGroupCollapsed(id, collapsed)}
        onUngroup={(id) => changeCompanion((c) => dissolveGroup(c, id))}
        onCloseGroup={(id) => {
          const keys = groupTabKeys(companionRef.current, id);
          if (!canCloseAllTabs(companionRef.current, keys)) return;
          closeTabSet(keys);
        }}
      />
      <AnimatePresence>
        {nav.proOpen && (
          <motion.div
            key="pro"
            {...SCRIM_MOTION}
            className={cn(SCRIM, "z-50 p-4")}
            onPointerDown={(e) => {
              if (e.target === e.currentTarget) nav.closePro();
            }}
          >
            <motion.div {...MODAL_MOTION} className="flex w-full max-w-md justify-center">
              <ProSheet onClose={nav.closePro} />
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
      <KitInstallHost
        onInstalled={() => {
          void data.refreshSnapshot();
          data.reloadTeams();
        }}
      />
      <AnimatePresence>{nav.shortcutsOpen && <ShortcutSheet key="shortcuts" onClose={nav.closeShortcuts} />}</AnimatePresence>
      <FindBar onNoScope={nav.openPalette} />
    </>
  );
});

export const ShellGlobalOverlays = memo(function ShellGlobalOverlays() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const engine = useWorldEngineSlice();
  const { desktopApp } = useWorldChromeSlice();
  const splashUp = (engine.townMounted && engine.engineGen === 0) || !companionStore.restoreSettled || !data.loaded;
  const splashShown = useRef(splashUp);
  const { splashGone, setSplashGone } = engine;
  const handoff = typeof document !== "undefined" && document.documentElement.dataset.handoff === "1";
  useEffect(() => {
    if (splashUp || splashGone) return;
    setSplashGone(true);
    if (splashShown.current && !handoff) playArrival(document, 140);
  }, [splashUp, splashGone, setSplashGone, handoff]);
  return (
    <>
      <div className={cn("pointer-events-none fixed inset-x-0 z-99 flex justify-center px-3 sm:px-4", TOAST_TOP)}>
        <OfflineBanner controlPlane={data.controlPlane} onHeightChange={data.setBannerHeight} />
      </div>
      <Toasts
        toasts={data.toasts}
        dismiss={data.dismissToast}
        bannerHeight={data.bannerHeight}
        avoidBottom={desktopApp && (nav.browserFrontRef.current || allTabs(companionStore.companion).some((t) => t.kind === "web" && tabShown(companionStore.companion, t.key)))}
      />
      <T3PairHost />
      <AnimatePresence>{splashUp && <WorldSplash key="splash" exit={!handoff} />}</AnimatePresence>
    </>
  );
});
