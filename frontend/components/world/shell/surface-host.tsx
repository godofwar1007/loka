"use client";

import { memo, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ChatCircleDots, X } from "@phosphor-icons/react";
import { AnimatePresence, motion } from "motion/react";
import { closeTab, MAIN_TAB, makeTab, openTab, paneOf } from "@/lib/companion";
import { presenceMounted } from "@/lib/terminal-close";
import { cn } from "@/lib/utils";
import { ChatPanel } from "../chat";
import { targetKey } from "../engine";
import { PanelBoundary } from "../error-ui";
import { InAppBrowser } from "../in-app-browser";
import { ListsPanel } from "../items-ui";
import {
  ChangelogPanel,
  CreateAgentDialog,
  FolderWorkshop,
  QuestRoom,
  ReportsPanel,
  TerminalPanel,
  WorkspaceSummary,
  YouPanel,
} from "../lazy";
import { MarketplacePanel } from "../marketplace-panel";
import { InboxPanel } from "../inbox-view";
import { AcademySheet, NpcTalkSheet, TravelSheet } from "../loka-ui";
import { scrimMotion } from "../motion";
import { HistoryPanel } from "../panels";
import { PlaceSheetView } from "../places-ui";
import { QuickChatWindow } from "../quick-chat";
import { CLOSE_BTN } from "../settings-shell";
import { BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, PANEL, PIXEL } from "../styles";
import { TabTitleContext } from "../tab-title";
import { VoiceMode } from "../voice-mode";
import { Board, TerminalSlot } from "./board-view";
import { CompanionPanes } from "./companion-panes";
import { useEscape } from "./helpers";
import { useSurfaceRenderers } from "./surface-renderers";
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

function PlotDialog({
  hasAssistant,
  canCreate,
  onCreate,
  onAsk,
  onClose,
}: {
  hasAssistant: boolean;
  canCreate: boolean;
  onCreate: () => void;
  onAsk: () => void;
  onClose: () => void;
}) {
  useEscape(onClose);
  return (
    <div role="dialog" aria-modal="true" aria-label="Open plot" className={cn(PANEL, "pointer-events-auto w-full p-5 sm:p-6")}>
      <div className="flex items-start justify-between gap-4">
        <div>
          <h2 className={cn(PIXEL, "text-w-lg text-w-strong")}>Open plot</h2>
          <p className="mt-1 text-w-sm text-w-muted">Ready for a new bot&apos;s house.</p>
        </div>
        <button type="button" onClick={onClose} aria-label="Close" className={CLOSE_BTN}>
          <X size={16} weight="bold" />
        </button>
      </div>
      <p className="mt-3 text-w-md leading-relaxed">Create a bot directly, or ask your main agent to help shape one.</p>
      <div className="mt-5 flex flex-wrap gap-2">
        {canCreate && (
          <button type="button" onClick={onCreate} className={BTN_PRIMARY}>
            Create bot
          </button>
        )}
        {canCreate && (
          <button type="button" onClick={onAsk} className={BTN_SECONDARY}>
            {hasAssistant ? "Ask your main agent" : "Summon your main agent"}
          </button>
        )}
      </div>
    </div>
  );
}

export const SurfaceHost = memo(function SurfaceHost() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const engine = useWorldEngineSlice();
  const voice = useWorldVoiceSlice();
  const { tabbed, viewMotion } = useWorldChromeSlice();
  const {
    chatAgents,
    companionHost,
    focusedCenterTab,
    windowTitleKey,
    terminalInPane,
    activeTerminalAttach,
    conversationForeground,
    callAboutWorkspace,
    openWebBeside,
    watchAgentBrowser,
    showWorkspaceRoom,
  } = useWorldSurfaceSlice();
  const {
    renderAgentDialog,
    benchView,
    renderHome,
  } = useSurfaceRenderers();

  const {
    me,
    agents,
    archivedAgents,
    mainId,
    assistant,
    canRead,
    canWrite,
    isAdmin,
    items,
    notes,
    worldTeams,
    controlPlane,
    voiceReplies,
    toggleVoiceReplies,
    storeAgent,
    refreshSnapshot,
    refreshItems,
    loadNotes,
    loadChatUnread,
    rename,
    setStatus,
    setNewArt,
    setBeforeBigWork,
    pushToast,
  } = data;

  const { titleReporter } = companionStore;
  const withSide = (panel: ReactNode) => <CompanionPanes panel={panel} />;

  const talkAgent = nav.terminalTalk ? chatAgents.find((a) => a.id === nav.terminalTalk) ?? null : null;
  const terminalTalkNote = talkAgent ? (
    <>
      <span className="min-w-0 flex-1">The command is quoted in {talkAgent.name}&apos;s chat, ready to ask about it.</span>
      <button type="button" onClick={() => nav.openAgent(talkAgent.id)} className={BTN_SECONDARY_SM}>
        <ChatCircleDots size={14} weight="bold" />
        Talk to {talkAgent.name}
      </button>
    </>
  ) : undefined;

  const dismissTerminalTab = (mode: "close" | "minimize") => {
    const state = companionStore.companionRef.current;
    const hasTerminalTab = tabbed && paneOf(state, "terminal") >= 0;
    if (hasTerminalTab) {
      if (companionStore.canCloseTab(state, "terminal")) {
        companionStore.closeCompanionTabs(["terminal"]);
      } else {
        const homeTab = makeTab("view", "home", "Home");
        if (homeTab) companionStore.changeCompanion((current) => closeTab(openTab(current, homeTab), "terminal"));
      }
    }
    if (mode === "close") nav.closeTerminalForeground();
    else nav.minimizeTerminalForeground();
  };

  return (
    <>
      <AnimatePresence>
        {nav.windowOpen && (
          <motion.div
            key="window"
            {...scrimMotion(0)}
            initial={nav.keyboardOpen.current ? false : scrimMotion(0).initial}
            data-app={nav.menu ? "" : undefined}
            data-app-rail={nav.menu && canRead ? "" : undefined}
            data-tabs={nav.menu && companionHost ? "" : undefined}
            data-onboarding-stage={engine.onboardingActive ? "" : undefined}
            className={cn(
              "absolute inset-0 z-30 flex",
              engine.onboardingActive && "transition-[opacity,visibility] duration-300 ease-w-out motion-reduce:duration-150",
              engine.onboardingStageHidden && "pointer-events-none invisible opacity-0!",
              voice.callPill && "pt-[calc(max(0.5rem,env(safe-area-inset-top))+3.25rem)] sm:pt-[calc(max(0.5rem,env(safe-area-inset-top))+3.25rem)]",
              nav.menu ? "group/app bg-w-paper" : "items-end justify-center bg-w-scrim/30 p-3 sm:p-6",
            )}
            onPointerDown={(e) => {
              if (e.target === e.currentTarget) nav.closeWindow(companionHost);
            }}
          >
            <div className={nav.menu ? "relative flex min-h-0 min-w-0 flex-1" : "contents"}>
              <PanelBoundary resetKey={companionHost ? (focusedCenterTab?.key ?? nav.windowKey) : nav.windowKey} onLeave={nav.closeAllWindows}>
                {companionHost ? (
                  <motion.div
                    key="companion-host"
                    initial={nav.keyboardOpen.current ? false : viewMotion.initial}
                    animate={viewMotion.animate}
                    className="mx-auto flex h-full w-full origin-bottom flex-col"
                  >
                    {withSide(
                      nav.questRoomInMain && nav.historyFocus?.taskId ? (
                        <TabTitleContext.Provider value={titleReporter(MAIN_TAB)}>
                          <QuestRoom
                            key={nav.historyFocus.taskId}
                            taskId={nav.historyFocus.taskId}
                            initial={nav.historyFocus.page}
                            initialRequest={nav.historyFocus.request}
                            focus={nav.historyFocus.item}
                            agents={agents}
                            meId={me?.id ?? null}
                            viewerRole={me?.role ?? null}
                            onOpenAgent={nav.openAgent}
                            onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
                            onClose={nav.closeHistory}
                          />
                        </TabTitleContext.Provider>
                      ) : null,
                    )}
                  </motion.div>
                ) : (
                  <>
                    {nav.chatOpen && (
                      <motion.div
                        key="chat-layer"
                        initial={nav.keyboardOpen.current ? false : viewMotion.initial}
                        animate={viewMotion.animate}
                        data-find-scope={nav.windowKey === "chat" ? "" : undefined}
                        inert={nav.windowKey !== "chat"}
                        className={cn("mx-auto h-full w-full origin-bottom flex-col", nav.windowKey === "chat" ? "flex" : "hidden")}
                      >
                        <TabTitleContext.Provider value={titleReporter("view:chat")}>
                          <PanelBoundary resetKey={`${nav.windowKey}:${nav.chatChannel ?? nav.chatAgent ?? ""}`} onLeave={nav.closeAllWindows}>
                            {withSide(
                              <ChatPanel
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
                                foreground={conversationForeground}
                                onClose={nav.closeChat}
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
                              />,
                            )}
                          </PanelBoundary>
                        </TabTitleContext.Provider>
                      </motion.div>
                    )}
                    {nav.dialogAgent && (
                      <motion.div
                        key="agent-layer"
                        initial={nav.keyboardOpen.current ? false : viewMotion.initial}
                        animate={viewMotion.animate}
                        data-find-scope={nav.lowerWindow === "agent" && nav.windowKey.startsWith("agent:") ? "" : undefined}
                        inert={!nav.windowKey.startsWith("agent:")}
                        className={cn("mx-auto h-full w-full origin-bottom flex-col", nav.windowKey.startsWith("agent:") ? "flex" : "hidden")}
                      >
                        <TabTitleContext.Provider value={titleReporter(windowTitleKey)}>
                          <PanelBoundary resetKey={`${nav.windowKey}:${nav.dialogAgent.id}`} onLeave={nav.closeAllWindows}>
                            {withSide(renderAgentDialog(nav.dialogAgent, { onClose: nav.closeDialog, key: targetKey(nav.dialog), onOpenAgent: nav.openAgent, foreground: conversationForeground, surface: "agent" }))}
                          </PanelBoundary>
                        </TabTitleContext.Provider>
                      </motion.div>
                    )}
                    <AnimatePresence mode="popLayout">
                      {nav.baseWindowKey !== "chat" && !nav.baseWindowKey.startsWith("agent:") && (
                        <motion.div
                          key={nav.baseWindowKey}
                          {...viewMotion}
                          initial={nav.keyboardOpen.current ? false : viewMotion.initial}
                          data-find-scope={!nav.reports ? "" : undefined}
                          inert={nav.reports ? true : undefined}
                          className={cn("w-full origin-bottom", nav.menu ? "mx-auto flex h-full flex-col" : "max-w-3xl 2xl:max-w-4xl", nav.reports && "hidden")}
                        >
                          <TabTitleContext.Provider value={titleReporter(windowTitleKey)}>
                            {nav.creatingAgent ? (
                              <CreateAgentDialog
                                onBeginNavigation={nav.cancelPendingNavigation}
                                onCreated={(agent, request) => {
                                  storeAgent(agent);
                                  void refreshSnapshot();
                                  if (request.current()) void nav.navigate({ kind: "agent", id: agent.id, agent }, request);
                                }}
                                onClose={nav.closeCreatingAgent}
                              />
                            ) : nav.youOpen ? (
                              <YouPanel
                                key={nav.focusSection?.at ?? 0}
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
                                onNavigate={(select) => nav.commitForeground(() => select())}
                                onClose={nav.closeYouFull}
                              />
                            ) : nav.folderShop ? (
                              withSide(
                                nav.workbench && tabbed ? (
                                  benchView(true)
                                ) : (
                                  <FolderWorkshop agents={agents} meId={me?.id ?? null} onClose={nav.closeFolderShop} onHistory={nav.closeFolderShopToHistory} startNew />
                                ),
                              )
                            ) : nav.browserOpen ? (
                              withSide(
                                <InAppBrowser
                                  agents={agents.filter((a) => a.owner_user_id === me?.id)}
                                  visible={nav.windowKey === "browser" && !nav.paletteOpen && !nav.benchOver && !companionStore.dockMenu && !companionStore.newTabAt && !companionStore.draggingTab && !companionStore.sourceMenu && !companionStore.tabList}
                                  startUrl={nav.browserUrl}
                                  onStartConsumed={() => nav.setBrowserUrl(null)}
                                  onSplit={tabbed ? openWebBeside : undefined}
                                  onWatch={tabbed ? watchAgentBrowser : undefined}
                                  onClose={nav.closeBrowser}
                                />,
                              )
                            ) : nav.changelogOpen ? (
                              withSide(<ChangelogPanel onClose={nav.closeChangelog} />)
                            ) : nav.marketplaceOpen ? (
                              withSide(<MarketplacePanel canWrite={canWrite} onClose={nav.closeMarketplace} />)
                            ) : nav.inboxOpen ? (
                              withSide(
                                <InboxPanel
                                  notes={notes}
                                  agents={agents}
                                  canWrite={canWrite}
                                  onOpenAgent={nav.openAgent}
                                  onChanged={() => void loadNotes()}
                                  onClose={nav.closeInbox}
                                />,
                              )
                            ) : nav.loka?.kind === "academy" ? (
                              withSide(
                                <AcademySheet
                                  key="academy"
                                  meId={me?.id ?? null}
                                  target={nav.loka}
                                  initialTab={nav.loka.tab}
                                  waitingOn={nav.waitingOn}
                                  agents={agents}
                                  onOpenAgent={nav.openAgent}
                                  onFix={nav.fixRefusal}
                                  onNavigate={() => nav.cancelPendingNavigation().request}
                                  navigationCurrent={nav.navigationRequest.current}
                                  onClose={nav.reports ? NOOP : nav.closeLokaFocus}
                                />,
                              )
                            ) : nav.listsOpen ? (
                              withSide(
                                <ListsPanel
                                  active={!nav.reports}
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
                                  onClose={nav.reports ? NOOP : nav.closeLists}
                                  onChanged={() => void refreshItems()}
                                />,
                              )
                            ) : nav.homeOpen ? (
                              withSide(renderHome(true))
                            ) : nav.quick !== false ? (
                              withSide(
                                <QuickChatWindow
                                  key={`${nav.quick.agentId ?? ""}:${nav.quick.sessionId ?? ""}`}
                                  attach={activeTerminalAttach}
                                  agents={engine.myAgents}
                                  mentionAgents={agents}
                                  mainAgentId={assistant?.id ?? null}
                                  meId={me?.id ?? null}
                                  initialAgentId={nav.quick.agentId ?? null}
                                  initialSessionId={nav.quick.sessionId ?? null}
                                  onOpenAgent={nav.openAgent}
                                  onClose={nav.reports ? NOOP : nav.closeQuick}
                                  onBeginNavigation={nav.cancelPendingNavigation}
                                  onNavigate={(show, request) => void nav.navigate({ kind: "surface", show, preservePanels: true }, request)}
                                  call={{ quickId: voice.call.quickId, minimised: voice.call.minimised }}
                                  onCall={voice.openQuickCall}
                                  onHangUp={voice.hangUpCall}
                                  onCallSlot={voice.onCallSlot}
                                />,
                              )
                            ) : nav.history !== false && nav.historyFocus?.taskId && !nav.historyFocus.sessionId ? (
                              withSide(
                                <QuestRoom
                                  key={nav.historyFocus.taskId}
                                  taskId={nav.historyFocus.taskId}
                                  initial={nav.historyFocus.page}
                                  initialRequest={nav.historyFocus.request}
                                  focus={nav.historyFocus.item}
                                  agents={agents}
                                  meId={me?.id ?? null}
                                  viewerRole={me?.role ?? null}
                                  onOpenAgent={nav.openAgent}
                                  onOpenSession={(sessionId, agentId) => nav.openHistorySession(agentId, { sessionId })}
                                  onClose={nav.reports ? NOOP : nav.closeHistory}
                                />,
                              )
                            ) : nav.history !== false ? (
                              withSide(
                                <HistoryPanel
                                  key={`${nav.history}:${nav.historyFocus?.sessionId ?? nav.historyFocus?.taskId ?? ""}`}
                                  agents={agents}
                                  initialAgentId={nav.history}
                                  focus={nav.historyFocus}
                                  onNavigate={(select) => nav.commitForeground(() => select())}
                                  onClose={nav.reports ? NOOP : nav.closeHistory}
                                />,
                              )
                            ) : nav.board ? (
                              withSide(
                                <Board
                                  active={!nav.reports}
                                  view={nav.board}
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
                                  onClose={nav.reports ? NOOP : nav.closeBoard}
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
                                />,
                              )
                            ) : nav.loka ? (
                              <div className="mx-auto flex max-h-full w-full max-w-3xl">
                                {nav.loka.kind === "npc" ? (
                                  <NpcTalkSheet
                                    key={nav.loka.id}
                                    npc={nav.loka}
                                    meId={me?.id ?? null}
                                    agents={agents}
                                    onFix={nav.fixRefusal}
                                    onSay={(text) => engine.engineRef.current?.folkSay(nav.loka!.kind === "npc" ? nav.loka!.id : "", text)}
                                    onClose={nav.reports ? NOOP : nav.closeLokaFocus}
                                  />
                                ) : (
                                  <TravelSheet
                                    regions={data.regions}
                                    current={data.regionId}
                                    visited={data.visited}
                                    onTravel={(id) => {
                                      nav.closeLoka();
                                      void engine.travel(id);
                                    }}
                                    onClose={nav.reports ? NOOP : nav.closeLoka}
                                  />
                                )}
                              </div>
                            ) : nav.sheet ? (
                              nav.sheet.kind === "agents" ? (
                                withSide(
                                  <PlaceSheetView
                                    sheet={nav.sheet}
                                    agents={agents}
                                    meId={me?.id ?? null}
                                    isAdmin={isAdmin}
                                    canInstall={isAdmin}
                                    onSheet={(next) => nav.setSheetForeground(next)}
                                    onClose={nav.reports ? NOOP : nav.closeSheetFocus}
                                    onOpenAgent={nav.openAgent}
                                    onAgentUpdated={storeAgent}
                                  />,
                                )
                              ) : (
                                <div className="mx-auto flex max-h-full w-full max-w-3xl">
                                  <PlaceSheetView
                                    sheet={nav.sheet}
                                    agents={agents}
                                    meId={me?.id ?? null}
                                    isAdmin={isAdmin}
                                    canInstall={isAdmin}
                                    onSheet={(next) => nav.setSheetForeground(next)}
                                    onClose={nav.reports ? NOOP : nav.closeSheetFocus}
                                    onOpenAgent={nav.openAgent}
                                    onAgentUpdated={storeAgent}
                                  />
                                </div>
                              )
                            ) : nav.dialog?.kind === "plot" ? (
                              <PlotDialog hasAssistant={Boolean(assistant)} canCreate={canWrite} onCreate={nav.openCreateAgent} onAsk={() => void nav.summonAssistant()} onClose={nav.reports ? NOOP : nav.closeDialog} />
                            ) : nav.terminalFront ? (
                              withSide(<TerminalSlot node={nav.terminalNode} holder={nav.terminalHolder} />)
                            ) : null}
                          </TabTitleContext.Provider>
                        </motion.div>
                      )}
                      {nav.reports && (
                        <motion.div
                          key="reports"
                          {...viewMotion}
                          initial={nav.keyboardOpen.current ? false : viewMotion.initial}
                          data-find-scope
                          className="mx-auto flex h-full w-full origin-bottom flex-col"
                        >
                          {withSide(
                            <ReportsPanel
                              agents={agents}
                              meId={me?.id ?? null}
                              canWrite={canWrite}
                              selection={nav.reports}
                              workspace={{
                                channel: nav.railDetail && !nav.railDetail.report.task_id ? (nav.railDetail.report.channel_id ?? null) : null,
                                onShowChannel: () => showWorkspaceRoom(),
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
                                    onShowRoom={() => showWorkspaceRoom()}
                                  />
                                ) : null,
                              }}
                              leaveRequest={nav.reportLeaveRequest}
                              onNavigate={(selection, request) => void nav.navigate({ kind: "report", ...selection }, request)}
                              onBeginNavigation={nav.cancelPendingNavigation}
                              onNotice={(text) => pushToast({ id: Date.now(), kind: "report.access", text })}
                              onClose={() => void nav.closeReports()}
                              onOpenAgent={nav.openAgent}
                            />,
                          )}
                        </motion.div>
                      )}
                    </AnimatePresence>
                  </>
                )}
              </PanelBoundary>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <div ref={nav.terminalHolder} hidden />
      {presenceMounted(nav.terminalPresence) &&
        nav.terminalNode &&
        createPortal(
          <TerminalPanel
            key={me?.org?.id ?? "default"}
            meId={me?.id ?? null}
            orgId={me?.org?.id ?? null}
            inPane={terminalInPane}
            front={nav.terminalFront || terminalInPane}
            command={nav.terminalCommand}
            readerRef={nav.terminalReader}
            closerRef={nav.terminalCloser}
            request={nav.terminalRequest}
            notice={terminalTalkNote}
            onTyped={nav.onTerminalTyped}
            onMinimize={() => dismissTerminalTab("minimize")}
            onClose={() => dismissTerminalTab("close")}
          />,
          nav.terminalNode,
        )}

      {voice.voiceAgent && (
        <VoiceMode
          key={`${voice.voiceAgent.id}:${voice.call.quickId ?? ""}`}
          agent={voice.voiceAgent}
          quickId={voice.call.quickId}
          about={voice.call.about}
          minimised={voice.call.minimised}
          slot={voice.callSlot}
          onMinimise={voice.minimiseCall}
          onRestore={voice.restoreCall}
          onHangUp={() => {
            voice.callDispatch({ type: "hang_up" });
            if (!nav.windowOpen) engine.canvasRef.current?.focus();
          }}
          onPill={voice.setCallPill}
        />
      )}

      {nav.benchOver && benchView(false)}
    </>
  );
});
