"use client";

import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowDown, ArrowLeft, CaretDown, CaretRight, ChatCircleDots, ClockCounterClockwise, Ear, GearSix, GitFork, Info, Lightning, Pause, Play, Scroll, Star, TerminalWindow, Waveform } from "@phosphor-icons/react";
import { AnimatePresence, motion } from "motion/react";
import { applyMessageEditedEvent, canonicalQuestRowIds, createAgentMessageCache, dedupeLegacyQuestMessages, groupSettledReceipts, isAgentRelayMessage, isCardSettled, latestMessageCreatedAt, mergeMessageDelta, receiptGroupKeyForFoldedMessage, renderedQuestIdsInWindow, type AgentProgressStore, type ReceiptTimelineItem } from "@/lib/agent-chat";
import { sameDay } from "@/lib/date-format";
import { conversationIsForeground, conversationIsForegroundNow, type ConversationForeground, type ConversationSurface, type NavigationRequest } from "@/lib/exact-world-navigation";
import { getLiveRun, settleCompletedRunsByIds, stableMessageKey, useFailedReply, useLiveChatDraftRunId, wasRunStreamed } from "@/lib/live-stream";
import { runtimeName } from "@/lib/model-names";
import { qk } from "@/lib/query-keys";
import { reportsApi } from "@/lib/reports";
import { sendFailure } from "@/lib/send-failure";
import { cn } from "@/lib/utils";
import { accessScopeTag, nextClientMutationId } from "@/lib/world-cache-guard";
import {
  beginOptimisticInputClear,
  dismissalTombstones,
  getWorldScopeTag,
  useWorldScopeTag,
} from "@/lib/world-queries";
import { deviceLabel, formatUsage, tradeFor, worldApi, type AgentMessage, type Attachment, type ChatInputAnchor, type WorldAgent, type WorldEvent } from "@/lib/world";
import { INPUTS_CLEARED_EVENT, applyInputEventToMessages, applyInputsClearedToMessages, cleanAnchorLabel, filterAnchorsByTag, isMessageInputOpen, mergeAnchorsWithMessages, shortMessageRef, trimRecentMessages, type InputsClearedDetail } from "@/lib/chat-input-anchors";
import { askAllowsReply, choiceAnswers, needsYouItems, uiReplyChoices, withoutReplyButtons, type NeedsYouItem } from "@/lib/needs-you";
import { matchShortcut } from "@/lib/shortcuts";
import { isOwnNotificationsSync } from "@/lib/notifications-sync";
import { notifyPresenceMessageSent } from "@/lib/presence";
import { useMarkConversationRead } from "@/lib/use-mark-conversation-read";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import { TagChips } from "../agent-manage";
import { BrowserHelpButton, WatchBrowserButton } from "../browser-view";
import { ChatAnchorMinimap, ChatAnchorUndoToast, openInputTagsSettings, useInputTags } from "../chat-input-anchors";
import { ChosenMark, NeedsYouDock, NextStepChips, useNeedsYouCursor } from "../needs-you-dock";
import { isMac } from "../keycap";
import { AgentFace, portraitOf, startsGroup, useArtVersion } from "../channel-ui";
import {
  AttachmentGrid,
  DayDivider,
  DayPill,
  DraftQueue,
  LiveAskCard,
  MessageEditor,
  MessageStamp,
  NewMessagesPill,
  QuestCard,
  RichText,
  RunCommandContext,
  useAgentHandles,
  useConversationReveal,
  useFollowBottom,
  useRefetchOnResume,
  useTurnOptions,
} from "../chat-kit";
import { ChatStart } from "../chat-start";
import { ChatSkeleton } from "../skeleton";
import { confirmAction } from "../confirm-dialog";
import { CollapsibleContent, CollapsibleSwap } from "../controls";
import { ContextButton, useAgentContext } from "../context-control";
import { StatusNotice } from "../error-ui";
import { TabUnderline } from "../glide";
import { UiCard } from "../lazy";
import { useLiveQuests, useSetLiveQuests } from "../live-quests";
import { SettledThinkingDisclosure, useChatThinkingPref } from "../live-thinking";
import { STOPPED } from "@/lib/reply-outcome";
import { QueuedNote, StoppedNote } from "../stop-reply";
import { LocalPathContext } from "../local-path";
import { buildMentionCandidates, type MentionCandidate } from "../mention-picker";
import { HIGHLIGHT, LinkButton, plainExcerpt, requestJump, useMessageJump } from "../message-links";
import { MESSAGE_BODY_INDENT, MSG_IN, MSG_OUT, MSG_SEND, MessageAuthor, MessageRow, MessageToolbar, SETTLED_ROW, useFreshMessages, type MessageActions } from "../message-row";
import { EASE_SMOOTH } from "../motion";
import { OutcomeOfferCard, RuleOfferCard } from "../offer-cards";
import { EquipCard } from "../omp-models";
import { HistoryPanel, type SessionFocus } from "../panels";
import { AuthorProfilePopover, ChatPresenceContext } from "../profile-card";
import type { QuestViewer } from "../quest-ui";
import { openQuickChat } from "../quick-chat";
import { QuotedBlock, quoteProps, type MessageQuote } from "../quote";
import { openInTerminal, useRunCommand } from "../run-command";
import { CliMark } from "../runtime-controls";
import { CloseButton, GHOST_ICON_BTN } from "../settings-shell";
import { useFeature } from "../setup-hint";
import { ShellRunCard } from "../shell-run";
import { BTN_SECONDARY, CHUNKY, FOCUS, PILL_WARN, TAB, TAB_OFF, TAB_ON, TABS, WINDOW } from "../styles";
import { useTabTitle } from "../tab-title";
import { RepliesButton } from "../thread-panel";
import { SpokenMark } from "../voice-ui";
import { AgentStatus, JobList, LiveJobLine, Shimmer, STATUS_LABEL, StatusMark } from "../work-ui";
import { AgentComposer, LiveDraftRow, type AgentComposerHandle, type OutgoingMessageState } from "./agent-composer";
import { AgentRelay, AgentRelayFold, AgentSettingsPanel, AgentThreadView, AgentWorkTab, TypingBubble } from "./agent-dialog-parts";
import { SelfAvatar } from "./board-view";
import { ThoughtMatrix } from "../thought-matrix";
import { mergeLatestMessages, reportTitleFrom, reportWorthy, useEscape } from "./helpers";
import { CHAT_REFRESH_MS, CHAT_STILL_EVENTS, HOST_SCOPED_CHOICES, NOOP, NOT_ASSIGNED_NOTE, type AgentMessageFocus } from "./types";

const MESSAGE_CACHE = createAgentMessageCache();
const ANCHOR_REFRESH_DEBOUNCE_MS = 350;
const SETTLED_TAIL_WINDOW = 24;
const EMPTY_AGENTS: WorldAgent[] = [];
const EMPTY_NEEDS_YOU: NeedsYouItem[] = [];

interface AgentRowHandlers {
  onOpenAgent: (id: string) => void;
  onOpenThread: (messageId: string) => void;
  onStartEdit: (messageId: string) => void;
  onCancelEdit: () => void;
  onSaveEdit: (message: AgentMessage, text: string) => Promise<void>;
  onRewind: (message: AgentMessage) => void;
  onSaveReport: (message: AgentMessage) => void;
  onRetryStopped: (message: AgentMessage) => void;
  onSendNext: (option: string, answersId?: string) => void;
  onAnswer: (askId: string, choice: string) => Promise<boolean>;
  onAnswerWithPending: (askId: string, choice: string) => Promise<boolean>;
  onRuleUpdated: (updated: AgentMessage) => void;
  onOutcomeUpdated: (updated: AgentMessage, reply?: AgentMessage | null) => void;
  onQuoteInput: (id: string, body: string, label?: string | null) => void;
  onDismissInput: (id: string, label?: string | null) => void;
  onFocusQuestion: (id: string) => void;
}

const AgentMessageRowItem = memo(function AgentMessageRowItem({
  m,
  previousCreatedAt,
  agent,
  sender,
  replyAgents,
  first,
  settled,
  highlighted,
  editing,
  freshIn,
  answered,
  answeringThis,
  canRetry,
  mine,
  showSettledThought,
  inDock,
  choiceAnswer,
  adjacentQuestIdsKey,
  cardAnswer,
  meId,
  ownsAgent,
  accessUse,
  accessManage,
  canInstall,
  tab,
  handles,
  mentionCandidates,
  localPathAgent,
  runCommand,
  handlers,
}: {
  m: AgentMessage;
  previousCreatedAt?: string;
  agent: WorldAgent;
  sender: WorldAgent | null;
  replyAgents: WorldAgent[];
  first: boolean;
  settled: boolean;
  highlighted: boolean;
  editing: boolean;
  freshIn: boolean;
  answered: boolean;
  answeringThis: boolean;
  canRetry: boolean;
  mine: boolean;
  showSettledThought: boolean;
  inDock: boolean;
  choiceAnswer: string | undefined;
  adjacentQuestIdsKey: string;
  cardAnswer: string | undefined;
  meId: string | null | undefined;
  ownsAgent: boolean;
  accessUse: boolean;
  accessManage: boolean;
  canInstall: boolean;
  tab: "talk" | "aside";
  handles: Map<string, WorldAgent>;
  mentionCandidates: MentionCandidate[];
  localPathAgent: WorldAgent | null;
  runCommand: ReturnType<typeof useRunCommand>;
  handlers: AgentRowHandlers;
}) {
  const speaker = m.author_kind === "agent" ? sender ?? agent : null;
  const name = speaker ? speaker.name : m.author_kind === "system" ? "Loka" : meId && m.author_user_id === meId ? "You" : "Someone";
  const opts = m.meta?.options;
  const docksCard = (inDock || answered) && m.author_kind === "agent" && m.meta?.kind === "ui" && uiReplyChoices(m.meta.ui).length > 0;
  const reviewAsk = m.meta?.kind === "ask" && !!(m.meta.drafts?.length || m.meta.browser_help || m.meta.host_access);
  const adjacentQuestIds = useMemo(
    () => (adjacentQuestIdsKey ? adjacentQuestIdsKey.split("\u0001") : undefined),
    [adjacentQuestIdsKey],
  );
  const actions = useMemo<MessageActions>(
    () => ({
      onReply: tab === "talk" && m.author_kind !== "system" ? () => handlers.onOpenThread(m.id) : undefined,
      copy: m.body,
      link: m.id,
      onEdit: mine ? () => handlers.onStartEdit(m.id) : undefined,
      onRewind: mine ? () => handlers.onRewind(m) : undefined,
      onSaveReport: accessUse && m.author_kind === "agent" && reportWorthy(m.body) ? () => handlers.onSaveReport(m) : undefined,
    }),
    [tab, m, mine, accessUse, handlers],
  );
  const renderSpeakerName = useCallback(
    (label: string) =>
      speaker ? (
        <AuthorProfilePopover subject={{ kind: "agent", agent: speaker, onOpen: () => handlers.onOpenAgent(speaker.id) }}>
          <button type="button" className="font-semibold text-w-strong transition-colors hover:text-w-link">
            {label}
          </button>
        </AuthorProfilePopover>
      ) : null,
    [speaker, handlers],
  );
  return (
    <>
      <DayDivider at={m.created_at} previous={previousCreatedAt} />
      <MessageRow
        id={m.id}
        first={first}
        createdAt={m.created_at}
        highlighted={highlighted}
        editing={editing}
        fresh={freshIn && "in"}
        settled={settled}
        className={cn("-mx-4 @lg:-mx-5 @lg:px-5", m.author_kind === "system" && "text-w-muted")}
        avatar={
          speaker ? (
            <AuthorProfilePopover subject={{ kind: "agent", agent: speaker, onOpen: () => handlers.onOpenAgent(speaker.id) }}>
              <button type="button" aria-label={`Inspect ${speaker.name}`} className="block rounded-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal">
                <AgentFace agent={speaker} size={36} />
              </button>
            </AuthorProfilePopover>
          ) : m.author_kind === "system" ? (
            <span className="grid h-9 w-9 place-items-center rounded-md bg-w-sand text-w-muted">
              <Info size={18} weight="bold" />
            </span>
          ) : (
            <SelfAvatar id={m.author_user_id ?? "you"} name={name} />
          )
        }
        header={
          <MessageAuthor
            name={name}
            renderName={speaker ? renderSpeakerName : undefined}
            createdAt={m.created_at}
            editedAt={m.meta?.kind === "voice" ? null : m.edited_at}
            badges={
              <>
                {speaker && sender && <span className="text-w-2xs text-w-muted">to {agent.name}</span>}
                {m.meta?.kind === "ask" && !answered && !inDock && !ownsAgent && (
                  <span className={cn(PILL_WARN, "self-center")}>Question for the owner</span>
                )}
              </>
            }
          >
            {opts && (opts.model || opts.effort || opts.fast) && (
              <span className="text-w-2xs text-w-faint">{[opts.model, opts.effort && `${opts.effort} effort`, opts.fast && "fast"].filter(Boolean).join(" · ")}</span>
            )}
          </MessageAuthor>
        }
        actions={actions}
      >
        {showSettledThought && m.run_id && (
          <SettledThinkingDisclosure
            runId={m.run_id}
            agentName={agent.name}
            deviceName={agent.runner_name}
            outcome={m.meta?.stopped ? STOPPED : undefined}
          />
        )}
        {editing ? (
          <MessageEditor rewind initial={m.body} candidates={mentionCandidates} onSave={(text) => handlers.onSaveEdit(m, text)} onCancel={handlers.onCancelEdit} />
        ) : m.meta?.kind === "rule_offer" && m.meta.rule_offer ? (
          <RuleOfferCard
            agentId={agent.id}
            agentName={m.meta.rule_offer.agent_name || agent.name}
            messageId={m.id}
            offer={m.meta.rule_offer}
            answered={m.meta.rule_offer_answered ?? null}
            canAct={ownsAgent && accessUse}
            isAdmin={canInstall}
            highlighted={highlighted}
            onUpdated={handlers.onRuleUpdated}
          />
        ) : m.meta?.kind === "outcome_offer" && m.meta.outcome_offer ? (
          <OutcomeOfferCard
            agentId={agent.id}
            messageId={m.id}
            offer={m.meta.outcome_offer}
            answered={m.meta.outcome_offer_answered ?? null}
            canAct={ownsAgent && accessUse}
            highlighted={highlighted}
            onUpdated={handlers.onOutcomeUpdated}
          />
        ) : m.meta?.kind === "ask" && !!m.meta.drafts?.length ? (
          <>
            {(m.meta.reply_context || (!answered && m.body.split("\n\n**Draft 1**")[0].trim())) && (
              <RichText
                text={m.meta.reply_context ?? m.body.split("\n\n**Draft 1**")[0]}
                handles={handles}
                onOpenAgent={handlers.onOpenAgent}
                suppressQuestIds={adjacentQuestIds}
                className="text-w-text"
              />
            )}
            <DraftQueue
              drafts={m.meta.drafts}
              answered={answered}
              canAct={ownsAgent}
              cardState={m.meta.card_state}
              title={m.meta.draft_title}
              timestamp={m.edited_at ?? m.created_at}
              superseded={Boolean(m.meta.superseded_at)}
              highlighted={highlighted}
              answerText={cardAnswer ?? m.meta.card_state?.approved_choice}
              onAnswer={(text) => handlers.onAnswer(m.id, text)}
            />
          </>
        ) : m.meta?.kind === "ask" && (!inDock || reviewAsk || answered) ? (
          <>
            {m.meta.reply_context && (
              <RichText
                text={m.meta.reply_context}
                handles={handles}
                onOpenAgent={handlers.onOpenAgent}
                suppressQuestIds={adjacentQuestIds}
                className="text-w-text"
              />
            )}
            <LiveAskCard
              meta={m.meta}
              body={m.meta.ask_prompt ?? m.body}
              answered={answered}
              answerText={cardAnswer ?? m.meta.card_state?.approved_choice}
              canAct={ownsAgent}
              timestamp={m.edited_at ?? m.created_at}
              superseded={Boolean(m.meta.superseded_at)}
              highlighted={highlighted}
              allowReply={askAllowsReply(m.meta)}
              scopes={m.meta.host_access?.scopes}
              scoped={m.meta.host_access ? HOST_SCOPED_CHOICES : undefined}
              recommended={m.meta.suggestion}
              browserHelp={
                m.meta.browser_help && !answered ? (
                  <BrowserHelpButton agentId={agent.id} cardId={m.id} help={m.meta.browser_help} />
                ) : undefined
              }
              promptBody={
                <RunCommandContext.Provider value={tab === "talk" && m.author_kind === "agent" ? runCommand : null}>
                  <LocalPathContext.Provider value={localPathAgent}>
                    <div {...quoteProps(`msg:${m.id}`, `${m.author_kind === "agent" ? agent.name : "Loka"}'s message`, `agent:${agent.id}`)}>
                      <RichText
                        text={m.meta.ask_prompt ?? (m.meta.partial ? `${m.body} ...` : m.body)}
                        handles={handles}
                        onOpenAgent={handlers.onOpenAgent}
                        suppressQuestIds={adjacentQuestIds}
                        className={m.author_kind === "system" ? "text-w-muted" : "text-w-text"}
                      />
                    </div>
                  </LocalPathContext.Provider>
                </RunCommandContext.Provider>
              }
              onAnswer={(c) => handlers.onAnswerWithPending(m.id, c)}
            />
          </>
        ) : (
          <RunCommandContext.Provider value={tab === "talk" && m.author_kind === "agent" ? runCommand : null}>
            <LocalPathContext.Provider value={localPathAgent}>
              <div {...quoteProps(`msg:${m.id}`, `${m.author_kind === "agent" ? agent.name : "Loka"}'s message`, `agent:${agent.id}`)}>
                <RichText
                  text={m.meta?.partial ? `${m.body} ...` : m.body}
                  handles={handles}
                  onOpenAgent={handlers.onOpenAgent}
                  suppressQuestIds={adjacentQuestIds}
                  className={m.author_kind === "system" ? "text-w-muted" : "text-w-text"}
                />
              </div>
            </LocalPathContext.Provider>
          </RunCommandContext.Provider>
        )}
        {m.meta?.stopped && (
          <StoppedNote
            by={m.meta.stopped_by}
            onRetry={canRetry ? () => handlers.onRetryStopped(m) : undefined}
            className="mt-1"
          />
        )}
        <AttachmentGrid items={m.meta?.attachments ?? []} collapsed={m.meta?.media?.collapsed} />
        {tab === "talk" && <RepliesButton count={m.reply_count ?? 0} lastAt={m.last_reply_at} authors={m.reply_authors} agents={replyAgents} onOpen={() => handlers.onOpenThread(m.id)} />}
        {m.meta?.kind === "ui" && m.author_kind === "agent" && (
          <div className="mt-2">
            <UiCard
              spec={docksCard ? withoutReplyButtons(m.meta.ui) : m.meta.ui}
              stateKey={`msg:${m.id}`}
              handles={handles}
              onOpenAgent={handlers.onOpenAgent}
              canAnswer={ownsAgent}
              answered={answered}
              answeredLabel={choiceAnswer ? "" : undefined}
              answerText={cardAnswer}
              onAnswer={(text) => handlers.onAnswer(m.id, text)}
            />
          </div>
        )}
        {m.meta?.kind === "equip" && !!m.meta.keys?.length && accessManage && <EquipCard agentId={agent.id} agentName={agent.name} keys={m.meta.keys} />}
        {choiceAnswer && m.meta?.kind !== "ask" && <ChosenMark answer={choiceAnswer} />}
      </MessageRow>
    </>
  );
});

export const AgentDialog = memo(function AgentDialog({
  agent,
  asides,
  onAside,
  onHistory,
  renderQuick,
  agents,
  onOpenAgent,
  onNavigate,
  onBeginNavigation,
  onForked,
  onAgentUpdated,
  canInstall,
  onVoice,
  onClose,
  access,
  injected,
  onVoiceSent,
  meId,
  viewer,
  isMain,
  onMakeMain,
  embedded = false,
  compact = false,
  companionTabKey,
  progress,
  onCallSlot,
  attach,
  messageFocus,
  foreground,
  surface,
  onClearMessageFocus,
  requestedTab,
  onRequestedTabApplied,
  headerSearch,
}: {
  foreground: ConversationForeground;
  surface: ConversationSurface;
  onClearMessageFocus?: () => void;
  messageFocus?: AgentMessageFocus;
  requestedTab?: { nonce: number; tab: "work" | "history" };
  onRequestedTabApplied?: (nonce: number) => void;
  headerSearch?: ReactNode;
  attach?: { on: string; off: string; read: () => MessageQuote | null };
  embedded?: boolean;
  compact?: boolean;
  companionTabKey?: string;
  onCallSlot?: (el: HTMLElement, on: boolean) => void;
  progress: AgentProgressStore;
  meId: string | null;
  viewer: QuestViewer | null;
  isMain: boolean;
  onMakeMain: () => Promise<void>;
  agent: WorldAgent;
  asides: Set<string>;
  onAside: (sessionId: string) => void;
  onHistory: (focus?: SessionFocus) => void;
  renderQuick?: (agentId: string) => ReactNode;
  agents: WorldAgent[];
  onOpenAgent: (id: string) => void;
  onNavigate: (select: () => void) => void;
  onBeginNavigation: () => NavigationRequest;
  onForked: (agent: WorldAgent, request: NavigationRequest) => void;
  onAgentUpdated: (agent: WorldAgent) => void;
  canInstall: boolean;
  onVoice: () => void;
  onClose: () => void;
  access: { read: boolean; use: boolean; manage: boolean };
  injected: { text: string; nonce: number; agentId: string } | null;
  onVoiceSent: (agentId: string) => void;
}) {
  const active = conversationIsForeground(foreground, surface);
  const conversationForegroundRef = useRef(foreground);
  conversationForegroundRef.current = foreground;
  const [tab, setTab] = useState<"talk" | "aside" | "quick" | "work" | "history" | "settings">(() => access.use ? "talk" : "work");
  useTabTitle(agent.name);
  const [inlineHistoryFocus, setInlineHistoryFocus] = useState<SessionFocus | null>(null);
  const callSlotEl = useRef<HTMLElement | null>(null);
  const callSlotRef = useCallback(
    (el: HTMLDivElement | null) => {
      if (el) {
        callSlotEl.current = el;
        onCallSlot?.(el, true);
      } else if (callSlotEl.current) {
        onCallSlot?.(callSlotEl.current, false);
        callSlotEl.current = null;
      }
    },
    [onCallSlot],
  );
  const appliedTabRequest = useRef<number | null>(null);
  useEffect(() => {
    if (!active || !requestedTab || appliedTabRequest.current === requestedTab.nonce) return;
    setTab(requestedTab.tab);
  }, [active, requestedTab]);
  useEffect(() => {
    if (!active || !requestedTab || tab !== requestedTab.tab || appliedTabRequest.current === requestedTab.nonce) return;
    appliedTabRequest.current = requestedTab.nonce;
    onRequestedTabApplied?.(requestedTab.nonce);
  }, [active, onRequestedTabApplied, requestedTab, tab]);
  const [forkArmed, setForkArmed] = useState(false);
  const browserFeature = useFeature("browser");
  const [about, setAbout] = useState(false);
  const [forking, setForking] = useState(false);
  const fork = async () => {
    if (!forkArmed) {
      setForkArmed(true);
      return;
    }
    const request = onBeginNavigation();
    setForking(true);
    try {
      const copy = await worldApi.fork(agent.id);
      onAgentUpdated(copy);
      onForked(copy, request);
    } catch {
      setError("Could not fork them.");
    } finally {
      setForking(false);
      setForkArmed(false);
    }
  };
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const accessScope = accessScopeTag(access);
  const [pausing, setPausing] = useState(false);
  const togglePause = async () => {
    const prevAgent = agent;
    const nextPaused = !agent.paused_reason;
    setPausing(true);
    setError(null);
    onAgentUpdated({ ...agent, paused_reason: nextPaused ? "Paused" : null });
    try {
      onAgentUpdated(await worldApi.update(agent.id, { paused: nextPaused }));
    } catch {
      onAgentUpdated(prevAgent);
      setError(prevAgent.paused_reason ? "Could not resume them." : "Could not pause them.");
    } finally {
      setPausing(false);
    }
  };
  const messageCacheKey = meId && access.use ? `${scopeTag}:${meId}:${agent.id}` : null;
  const [loadedMessages, setMessages] = useState<AgentMessage[]>(() => {
    const fromQuery = access.use
      ? queryClient.getQueryData<AgentMessage[]>(qk.scoped(scopeTag).agentMessages(agent.id, accessScope, "latest"))
      : undefined;
    return fromQuery ?? (messageCacheKey ? MESSAGE_CACHE.get(messageCacheKey) ?? [] : []);
  });
  const [detachedWindow, setDetachedWindow] = useState<{
    agentId: string;
    anchorId: string;
    messages: AgentMessage[];
    hasOlder: boolean;
    hasNewer: boolean;
  } | null>(null);
  const [fallbackExactId, setFallbackExactId] = useState<string | null>(null);
  const confirmedThrough = useRef<string | undefined>(undefined);
  const activeAgent = useRef(agent.id);
  activeAgent.current = agent.id;
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, [agent.id]);
  const exactMessage = messageFocus?.message;
  const exactMessageRef = useRef(exactMessage);
  exactMessageRef.current = exactMessage;
  const activeWindow = detachedWindow?.agentId === agent.id ? detachedWindow : null;
  const viewingHistory = Boolean(activeWindow?.hasNewer);
  const messages = useMemo(() => {
    if (activeWindow) return activeWindow.messages;
    if (!exactMessage || fallbackExactId !== exactMessage.id || loadedMessages.some((message) => message.id === exactMessage.id)) return loadedMessages;
    return [...loadedMessages, exactMessage].sort((a, b) => a.created_at.localeCompare(b.created_at));
  }, [activeWindow, exactMessage, fallbackExactId, loadedMessages]);
  const [historyFor, setHistoryFor] = useState<string | null>(() => (loadedMessages.length ? agent.id : null));
  const liveTasks = useLiveQuests(access.read);
  const tasks = useMemo(() => (liveTasks ?? []).filter((task) => task.assigned_agent_id === agent.id).slice(0, 12), [liveTasks, agent.id]);
  const setTasks = useSetLiveQuests(access.read);
  useEffect(() => {
    if (historyFor === agent.id && messageCacheKey) {
      MESSAGE_CACHE.set(messageCacheKey, loadedMessages);
      queryClient.setQueryData<AgentMessage[]>(
        qk.scoped(getWorldScopeTag()).agentMessages(agent.id, accessScope, "latest"),
        loadedMessages,
      );
    }
  }, [loadedMessages, historyFor, agent.id, messageCacheKey, accessScope, queryClient]);
  useEffect(() => {
    if (active) return;
    setDetachedWindow(null);
    setFallbackExactId(null);
    setMessages((cur) => trimRecentMessages(cur));
  }, [active]);
  const [busy, setBusy] = useState(false);
  const [answering, setAnswering] = useState<Set<string>>(() => new Set());
  const [error, setError] = useState<string | null>(null);
  const [retryable, setRetryable] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [thread, setThread] = useState<string | null>(null);
  const openLocalThread = useCallback((id: string) => {
    onClearMessageFocus?.();
    setThread(id);
  }, [onClearMessageFocus]);
  const focusNonce = useRef(0);
  useEffect(() => {
    if (!messageFocus || messageFocus.nonce === focusNonce.current) return;
    focusNonce.current = messageFocus.nonce;
    setThread(messageFocus.thread?.root ?? null);
    if (messageFocus.thread) setTab("talk");
  }, [messageFocus]);
  const [asking, setAsking] = useState(false);
  const [outgoing, setOutgoing] = useState<OutgoingMessageState | null>(null);
  const [waiting, setWaiting] = useState<{ after: string | undefined } | null>(null);
  const lastSent = useRef<{ text: string; at: number } | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const composerApiRef = useRef<AgentComposerHandle | null>(null);
  useEscape(embedded || !active ? NOOP : onClose);
  const lastMessageId = messages.length ? messages[messages.length - 1].id : null;
  const inTalk = tab === "talk" && access.use;
  const isForegroundNow = useCallback(
    () => conversationIsForegroundNow(conversationForegroundRef.current, surface),
    [surface],
  );
  const onConversationMarked = useCallback(() => {
    window.dispatchEvent(new Event("world:notes-stale"));
  }, []);
  const { markSeq: markAgentReadSeq } = useMarkConversationRead({
    scope: "agent",
    id: agent.id,
    enabled: inTalk,
    foreground: active,
    isForegroundNow,
    readyKey: lastMessageId,
    onMarked: onConversationMarked,
  });
  useEffect(() => {
    if (!inTalk) return;
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      if (ev.type === "message.created" && ev.agent_id === agent.id) markAgentReadSeq(ev.seq);
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [inTalk, agent.id, markAgentReadSeq]);

  const messagesRef = useRef(loadedMessages);
  messagesRef.current = loadedMessages;
  const displayMessagesRef = useRef(messages);
  displayMessagesRef.current = messages;
  const fetching = useRef<{ agent: string; again: "delta" | "full" | null } | null>(null);
  const refreshTimer = useRef<number | null>(null);
  const pendingRefresh = useRef<"delta" | "full" | null>(null);
  const expectedMessages = useRef(new Set<string>());
  const requestMessages = useCallback((requested: "delta" | "full") => {
    if (!access.use) return;
    const id = agent.id;
    const after = requested === "delta" ? confirmedThrough.current : undefined;
    const mode = after ? requested : "full";
    if (fetching.current?.agent === id) {
      fetching.current.again = fetching.current.again === "full" || mode === "full" ? "full" : "delta";
      return;
    }
    const run: { agent: string; again: "delta" | "full" | null } = { agent: id, again: null };
    const expected = new Set(expectedMessages.current);
    fetching.current = run;
    worldApi
      .messages(id, after)
      .then((fresh) => {
        if (!mounted.current || activeAgent.current !== id) return;
        setMessages((cur) => {
          const merged = mode === "delta" ? mergeMessageDelta(cur, fresh) : mergeLatestMessages(cur, fresh, id);
          queryClient.setQueryData<AgentMessage[]>(
            qk.scoped(getWorldScopeTag()).agentMessages(id, accessScope, "latest"),
            merged,
          );
          return merged;
        });
        const latest = latestMessageCreatedAt(fresh);
        if (mode === "full") confirmedThrough.current = latest;
        else if (latest && (!confirmedThrough.current || latest > confirmedThrough.current)) confirmedThrough.current = latest;
        const returned = new Set(fresh.map((message) => message.id));
        let missedExpected = false;
        for (const messageId of expected) {
          if (mode === "full" || returned.has(messageId)) expectedMessages.current.delete(messageId);
          else missedExpected = true;
        }
        if (mode === "delta" && (fresh.length >= 200 || missedExpected)) run.again = "full";
        setHistoryFor(id);
        const settledRunIds = fresh.map((message) => message.run_id).filter((runId): runId is string => Boolean(runId));
        if (settledRunIds.length > 0) settleCompletedRunsByIds(settledRunIds, { agentId: id });
      })
      .catch(() => {})
      .finally(() => {
        if (fetching.current !== run) return;
        fetching.current = null;
        if (run.again && mounted.current && activeAgent.current === id) requestMessages(run.again);
      });
  }, [agent.id, access.use, accessScope, queryClient]);
  const refreshMessages = useCallback(() => requestMessages("full"), [requestMessages]);
  const refreshNewMessages = useCallback(() => requestMessages("delta"), [requestMessages]);
  const [remoteAnchors, setRemoteAnchors] = useState<ChatInputAnchor[]>(() => {
    if (!access.use) return [];
    const cached = queryClient.getQueryData<ChatInputAnchor[]>(qk.scoped(scopeTag).agentNeedsInput(agent.id));
    return cached ? dismissalTombstones.filterAnchors(cached) : [];
  });
  const [dismissedAnchors, setDismissedAnchors] = useState<Set<string>>(() => new Set());
  const [dockOpen, setDockOpen] = useState(false);
  const [hiddenNextFor, setHiddenNextFor] = useState<string | null>(null);
  const focusQuestionRef = useRef<(id: string) => void>(() => {});
  const dialogRootRef = useRef<HTMLDivElement>(null);
  const [activeAnchorId, setActiveAnchorId] = useState<string | null>(null);
  const [undoDismiss, setUndoDismiss] = useState<{ id: string; label: string } | null>(null);
  const undoTimer = useRef<number | null>(null);
  const anchorRefreshTimer = useRef<number | null>(null);

  const refreshAnchors = useCallback(() => {
    if (anchorRefreshTimer.current !== null) {
      window.clearTimeout(anchorRefreshTimer.current);
      anchorRefreshTimer.current = null;
    }
    if (!access.use) {
      setRemoteAnchors([]);
      return;
    }
    const id = agent.id;
    void worldApi
      .agentNeedsInput(id)
      .then((list) => {
        if (!mounted.current || activeAgent.current !== id) return;
        const filtered = dismissalTombstones.filterAnchors(list);
        queryClient.setQueryData<ChatInputAnchor[]>(qk.scoped(getWorldScopeTag()).agentNeedsInput(id), filtered);
        setRemoteAnchors(filtered);
      })
      .catch(() => {});
  }, [agent.id, access.use, queryClient]);
  const scheduleRefreshAnchors = useCallback(() => {
    if (!access.use) return;
    if (anchorRefreshTimer.current !== null) window.clearTimeout(anchorRefreshTimer.current);
    anchorRefreshTimer.current = window.setTimeout(() => {
      anchorRefreshTimer.current = null;
      refreshAnchors();
    }, ANCHOR_REFRESH_DEBOUNCE_MS);
  }, [access.use, refreshAnchors]);

  useEffect(() => {
    confirmedThrough.current = undefined;
    setDetachedWindow(null);
    setFallbackExactId(null);
    const currentTag = getWorldScopeTag();
    const cachedMessages = access.use
      ? queryClient.getQueryData<AgentMessage[]>(qk.scoped(currentTag).agentMessages(agent.id, accessScope, "latest"))
      : undefined;
    const cachedAnchors = access.use
      ? queryClient.getQueryData<ChatInputAnchor[]>(qk.scoped(currentTag).agentNeedsInput(agent.id))
      : undefined;
    setMessages(cachedMessages ?? (messageCacheKey ? MESSAGE_CACHE.get(messageCacheKey) ?? [] : []));
    setRemoteAnchors(cachedAnchors ? dismissalTombstones.filterAnchors(cachedAnchors) : []);
    setDismissedAnchors(new Set());
    setActiveAnchorId(null);
    setUndoDismiss(null);
    return () => {
      setMessages((cur) => trimRecentMessages(cur));
    };
  }, [agent.id, access.use, accessScope, messageCacheKey, queryClient]);

  useEffect(() => () => {
    if (undoTimer.current !== null) window.clearTimeout(undoTimer.current);
    if (anchorRefreshTimer.current !== null) window.clearTimeout(anchorRefreshTimer.current);
  }, []);

  useEffect(() => {
    const onInputsCleared = (event: Event) => {
      const detail = (event as CustomEvent<InputsClearedDetail>).detail;
      if (!detail) return;
      if (!detail.all && detail.agentId && detail.agentId !== agent.id && !detail.messageIds?.length) return;
      const idSet = detail.messageIds?.length ? new Set(detail.messageIds) : null;
      const wantedTag = detail.tag ? detail.tag.trim().toLowerCase() : null;
      const matchesAnchor = (anchor: ChatInputAnchor) =>
        Boolean(
          detail.all ||
            (idSet ? idSet.has(anchor.id) : detail.agentId === anchor.agent_id && (!wantedTag || (anchor.input_tag ?? "").trim().toLowerCase() === wantedTag)),
        );
      setMessages((cur) => applyInputsClearedToMessages(cur, detail) ?? cur);
      setDetachedWindow((cur) => {
        if (!cur || cur.agentId !== agent.id) return cur;
        const next = applyInputsClearedToMessages(cur.messages, detail);
        return next ? { ...cur, messages: next } : cur;
      });
      setRemoteAnchors((cur) => {
        const next = cur.filter((anchor) => !matchesAnchor(anchor));
        return next.length === cur.length ? cur : next;
      });
      if (detail.all) {
        setDismissedAnchors((prev) => {
          const next = new Set(prev);
          for (const m of messagesRef.current) if (m.needs_input && !m.input_resolved_at) next.add(m.id);
          return next;
        });
      } else if (idSet) {
        setDismissedAnchors((prev) => {
          const next = new Set(prev);
          for (const id of idSet) next.add(id);
          return next;
        });
      }
    };
    window.addEventListener(INPUTS_CLEARED_EVENT, onInputsCleared);
    return () => window.removeEventListener(INPUTS_CLEARED_EVENT, onInputsCleared);
  }, [agent.id]);

  useEffect(() => {
    refreshMessages();
    refreshAnchors();
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      if (isOwnNotificationsSync(ev, meId)) {
        const scope = ev.payload.scope;
        if (scope === "all" || scope === "items" || (scope === "agent" && ev.payload.scope_id === agent.id)) {
          scheduleRefreshAnchors();
        }
        return;
      }
      if ((ev.type === "message.input_updated" || ev.type === "messages.input_cleared") && ev.agent_id === agent.id) {
        setMessages((cur) => applyInputEventToMessages(cur, ev) ?? cur);
        setDetachedWindow((cur) => {
          if (!cur || cur.agentId !== agent.id) return cur;
          const next = applyInputEventToMessages(cur.messages, ev);
          return next ? { ...cur, messages: next } : cur;
        });
        if (ev.type === "message.input_updated" && typeof ev.payload.message_id === "string") {
          const targetId = ev.payload.message_id;
          if (ev.payload.input_resolved_at === null && ev.payload.needs_input !== false) {
            setDismissedAnchors((prev) => {
              if (!prev.has(targetId)) return prev;
              const next = new Set(prev);
              next.delete(targetId);
              return next;
            });
          } else if (ev.payload.input_resolved_at != null || ev.payload.needs_input === false) {
            setRemoteAnchors((cur) => {
              const next = cur.filter((anchor) => anchor.id !== targetId);
              return next.length === cur.length ? cur : next;
            });
            setActiveAnchorId((cur) => (cur === targetId ? null : cur));
          }
        }
        if (ev.type === "messages.input_cleared" && Array.isArray(ev.payload.message_ids)) {
          const cleared = new Set(ev.payload.message_ids.filter((id): id is string => typeof id === "string"));
          if (cleared.size > 0) {
            setRemoteAnchors((cur) => cur.filter((anchor) => !cleared.has(anchor.id)));
            setActiveAnchorId((cur) => (cur && cleared.has(cur) ? null : cur));
          }
        }
        scheduleRefreshAnchors();
        return;
      }
      if (ev.type === "message.created" && (ev.payload.room != null || (ev.payload.quick_session_id != null && ev.payload.reply_to == null))) return;
      if (ev.type === "message.edited" && ev.agent_id === agent.id) {
        const patched = applyMessageEditedEvent(messagesRef.current, ev);
        if (patched) {
          messagesRef.current = patched;
          setMessages(patched);
        }
        setDetachedWindow((cur) => {
          if (!cur || cur.agentId !== agent.id) return cur;
          const next = applyMessageEditedEvent(cur.messages, ev);
          return next ? { ...cur, messages: next } : cur;
        });
        if (patched || ev.payload.quiet === true) return;
      }
      const sentByAgent = ev.type === "message.created" && ev.payload.author_agent_id === agent.id;
      const mine = (ev.agent_id === agent.id && !CHAT_STILL_EVENTS.has(ev.type)) || sentByAgent || (ev.type === "task.updated" && ev.payload.from_agent_id === agent.id);
      if (!mine) return;
      if ((ev.type === "message.created" && ev.agent_id === agent.id) || ev.type === "attention.requested") scheduleRefreshAnchors();
      const messageId = typeof ev.payload.message_id === "string" ? ev.payload.message_id : null;
      const incremental =
        ev.type === "message.created" &&
        messageId !== null &&
        ev.payload.reply_to == null &&
        ev.payload.quick_session_id == null &&
        ev.payload.room == null;
      if (incremental && !messagesRef.current.some((message) => message.id === messageId)) expectedMessages.current.add(messageId);
      const requested = incremental ? "delta" : "full";
      pendingRefresh.current = pendingRefresh.current === "full" || requested === "full" ? "full" : "delta";
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current);
      refreshTimer.current = window.setTimeout(() => {
        refreshTimer.current = null;
        const next = pendingRefresh.current;
        pendingRefresh.current = null;
        if (next === "delta") refreshNewMessages();
        else refreshMessages();
      }, pendingRefresh.current === "delta" ? 0 : CHAT_REFRESH_MS);
    };
    window.addEventListener("world-event", onEvent);
    return () => {
      window.removeEventListener("world-event", onEvent);
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current);
      refreshTimer.current = null;
      pendingRefresh.current = null;
      if (anchorRefreshTimer.current !== null) window.clearTimeout(anchorRefreshTimer.current);
      anchorRefreshTimer.current = null;
    };
  }, [agent.id, meId, refreshMessages, refreshNewMessages, refreshAnchors, scheduleRefreshAnchors]);
  useRefetchOnResume(() => {
    refreshMessages();
    refreshAnchors();
  });

  const persistedRunIds = useMemo(
    () => new Set(messages.filter((m) => m.author_kind === "agent" && m.run_id).map((m) => m.run_id as string)),
    [messages],
  );
  const ownsAgentEarly = !!meId && agent.owner_user_id === meId;
  const [showChatThinking] = useChatThinkingPref();
  const rawLiveDraftRunId = useLiveChatDraftRunId(ownsAgentEarly && (tab === "talk" || tab === "aside") ? agent.id : "", {
    surface: tab === "aside" ? "aside" : "main",
    persistedRunIds,
  });
  const failedReply = useFailedReply(ownsAgentEarly && tab === "talk" && !viewingHistory ? agent.id : "");
  const errorShown = agent.status === "error" && !!agent.status_detail && !failedReply;
  const liveDraftRunId = !viewingHistory && (tab === "talk" || tab === "aside") ? rawLiveDraftRunId : null;
  const lastId = messages[messages.length - 1]?.id;
  const followSignal = viewingHistory ? undefined : liveDraftRunId ?? lastId;
  const follow = useFollowBottom(endRef, followSignal, `${agent.id}:${tab}`);
  const chatBody = useRef<HTMLDivElement>(null);
  useConversationReveal(tab === "talk" || tab === "aside" ? `${agent.id}:${tab}` : null, historyFor === agent.id, chatBody);

  const messageIds = useMemo(() => messages.map((m) => m.id), [messages]);
  const loadAround = useCallback(
    async (targetId: string) => {
      const id = agent.id;
      follow.unpin();
      if (messagesRef.current.some((m) => m.id === targetId)) {
        setDetachedWindow(null);
        setFallbackExactId(null);
        return true;
      }
      try {
        const win = await worldApi.messagesAround(id, targetId, 60);
        if (!mounted.current || activeAgent.current !== id) return false;
        if (!win.messages.some((m) => m.id === targetId)) {
          if (exactMessageRef.current?.id === targetId) {
            setDetachedWindow(null);
            setFallbackExactId(targetId);
            return true;
          }
          return false;
        }
        setFallbackExactId(null);
        if (!win.has_newer) {
          setDetachedWindow(null);
          setMessages((cur) => mergeLatestMessages(cur, win.messages, id));
          setHistoryFor(id);
        } else {
          setDetachedWindow({
            agentId: id,
            anchorId: targetId,
            messages: win.messages,
            hasOlder: win.has_older,
            hasNewer: true,
          });
          setHistoryFor(id);
        }
        return true;
      } catch {
        if (exactMessageRef.current?.id === targetId) {
          setDetachedWindow(null);
          setFallbackExactId(targetId);
          return true;
        }
        return false;
      }
    },
    [agent.id, follow],
  );
  const [expandedReceiptGroups, setExpandedReceiptGroups] = useState<Set<string>>(() => new Set());
  const timelineItemsRef = useRef<ReceiptTimelineItem[]>([]);
  useEffect(() => {
    setExpandedReceiptGroups(new Set());
  }, [agent.id]);
  const noopLoadOlder = useCallback(async () => false, []);
  const highlighted = useMessageJump(
    { agentId: (companionTabKey || active) && (messageFocus || activeAnchorId) ? agent.id : null },
    messageIds,
    noopLoadOlder,
    (id) => {
      follow.unpin();
      setActiveAnchorId(id);
      const foldedKey = receiptGroupKeyForFoldedMessage(timelineItemsRef.current, id);
      if (foldedKey) {
        setExpandedReceiptGroups((prev) => (prev.has(foldedKey) ? prev : new Set(prev).add(foldedKey)));
      }
      const m = displayMessagesRef.current.find((x) => x.id === id) ?? (exactMessageRef.current?.id === id ? exactMessageRef.current : undefined);
      const aside = m && (m.session_role === "aside" || (m.session_id ? asides.has(m.session_id) : false));
      setTab(aside ? "aside" : "talk");
    },
    companionTabKey,
    loadAround,
  );
  const jumpToLatest = useCallback(() => {
    setDetachedWindow(null);
    setFallbackExactId(null);
    setActiveAnchorId(null);
    onClearMessageFocus?.();
    setMessages((cur) => trimRecentMessages(cur));
    refreshMessages();
    follow.stick();
  }, [follow, onClearMessageFocus, refreshMessages]);
  const replying = tab === "talk" && ownsAgentEarly && agent.status === "thinking";
  const [stopping, setStopping] = useState(false);
  const stopInFlight = useRef<Promise<void> | null>(null);
  const stopOnceStarted = useRef<(() => void) | null>(null);
  const starting = tab === "talk" && ownsAgentEarly && !!waiting && !replying;
  const stopReply = useCallback(() => {
    if (stopInFlight.current) return stopInFlight.current;
    if (starting) {
      setStopping(true);
      stopInFlight.current = new Promise<void>((resolve) => {
        stopOnceStarted.current = resolve;
      });
      return stopInFlight.current;
    }
    const id = agent.id;
    const live = getLiveRun(liveDraftRunId);
    const stop = async () => {
      setStopping(true);
      setError(null);
      try {
        const { message } = await worldApi.stopReply(id, live && live.completedAt === null ? { run_id: live.runId } : {});
        if (!mounted.current || activeAgent.current !== id) return;
        if (message) setMessages((cur) => (cur.some((m) => m.id === message.id) ? cur : [...cur, message]));
        setWaiting(null);
        refreshMessages();
      } catch (e) {
        if (mounted.current && activeAgent.current === id) setError(e instanceof Error ? e.message : "Could not stop the reply. Try again.");
      } finally {
        stopInFlight.current = null;
        setStopping(false);
      }
    };
    stopInFlight.current = stop();
    return stopInFlight.current;
  }, [agent.id, liveDraftRunId, refreshMessages, starting]);
  useEffect(() => {
    const resume = stopOnceStarted.current;
    if (!resume || starting) return;
    stopOnceStarted.current = null;
    stopInFlight.current = null;
    if (replying) {
      void stopReply().then(resume);
      return;
    }
    setStopping(false);
    resume();
  }, [starting, replying, stopReply]);
  const liveStartedAt = replying && liveDraftRunId ? Date.parse(getLiveRun(liveDraftRunId)?.startedAt ?? "") || null : null;
  const isQueued = (m: AgentMessage) => liveStartedAt !== null && Date.parse(m.created_at) > liveStartedAt;
  const lastQueuedId = liveStartedAt === null ? undefined : messages.findLast((m) => m.author_kind === "user" && isQueued(m))?.id;
  const askedBefore = (stopped: AgentMessage) => {
    const list = messagesRef.current;
    const at = list.findIndex((m) => m.id === stopped.id);
    return list.slice(0, Math.max(0, at)).findLast((m) => m.author_kind === "user" && m.author_user_id === meId && !!m.body && !asides.has(m.session_id ?? ""));
  };
  const retryStopped = async (stopped: AgentMessage) => {
    const asked = askedBefore(stopped);
    if (!asked || busy) return;
    setBusy(true);
    setError(null);
    try {
      await saveEdit(asked, asked.body);
      follow.stick();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not try again. Send the message once more.");
    } finally {
      setBusy(false);
    }
  };
  const saveEdit = async (message: AgentMessage, text: string) => {
    if (replying && !isQueued(message)) await stopReply();
    const attachments = (message.meta?.attachments ?? []).map((a) => a.id);
    await worldApi.rewind(agent.id, message.id, { body: text, attachments, options: turn.effective });
    setEditing(null);
    refreshMessages();
  };

  const removeQueued = async (message: AgentMessage) => {
    setError(null);
    try {
      await worldApi.rewind(agent.id, message.id);
      setMessages((cur) => cur.filter((m) => m.id !== message.id));
      composerApiRef.current?.setInput((cur) => (cur.trim() ? cur : message.body));
      refreshMessages();
    } catch {
      setError(`${agent.name} already picked that message up.`);
      refreshMessages();
    }
  };

  const rewindTo = async (message: AgentMessage) => {
    if (isQueued(message)) return removeQueued(message);
    if (!(await confirmAction(`Remove this message and everything after it? ${agent.name} forgets them too.`, { action: "Remove", danger: true }))) return;
    setError(null);
    try {
      if (replying) await stopReply();
      await worldApi.rewind(agent.id, message.id);
      composerApiRef.current?.setInput(message.body);
      refreshMessages();
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not rewind. Try again.");
    }
  };
  const actionsFor = (m: AgentMessage, mine: boolean): MessageActions => ({
    onReply: tab === "talk" && m.author_kind !== "system" ? () => openLocalThread(m.id) : undefined,
    copy: m.body,
    link: m.id,
    onEdit: mine && !isQueued(m) ? () => setEditing(m.id) : undefined,
    onRewind: mine && !isQueued(m) ? () => void rewindTo(m) : undefined,
    onSaveReport: access.use && m.author_kind === "agent" && reportWorthy(m.body) ? () => void saveAsReport(m) : undefined,
  });
  const saveAsReport = async (m: AgentMessage) => {
    setError(null);
    try {
      const saved = await reportsApi.create({ title: reportTitleFrom(m.body, agent.name), body: m.body, tags: [agent.slug] });
      window.dispatchEvent(new CustomEvent("world:open-report", { detail: { id: saved.id } }));
    } catch {
      setError("Could not save that as a page. Try again.");
    }
  };

  const handles = useAgentHandles(agents);
  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(agents.map((a) => [a.id, portraitOf(a)])), [agents, artVersion]);
  const mentionCandidates = useMemo(
    () => buildMentionCandidates({ agents, meId: meId ?? null, portraits }),
    [agents, meId, portraits],
  );
  const turn = useTurnOptions(agent);
  const ensureTalkOrAside = useCallback(() => {
    setTab((t) => (t === "talk" || t === "aside" ? t : "talk"));
  }, []);
  const answer = async (askId: string, choice: string) => {
    setError(null);
    try {
      await worldApi.send(agent.id, choice, [], turn.effective, askId);
      setDetachedWindow(null);
      setFallbackExactId(null);
      setMessages((cur) => trimRecentMessages(cur));
      notifyPresenceMessageSent("agent", agent.id);
      window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail: { agentId: agent.id, messageIds: [askId] } }));
      window.dispatchEvent(new Event("world:notes-stale"));
      refreshMessages();
      refreshAnchors();
      follow.stick();
      return true;
    } catch (err) {
      const target = messagesRef.current.find((m) => m.id === askId);
      const isT3Offline = !!target?.meta?.t3_runtime_request && err instanceof Error && /\b50[34]\b/.test(err.message);
      setError(
        isT3Offline
          ? "That did not go through. Your T3 Code device or bridge Mac is offline. Reconnect it and try again."
          : `That did not go through. ${sendFailure(err).reason} Try again.`,
      );
      return false;
    }
  };

  const lastAgentIdRef = useRef<string | undefined>(undefined);
  const onPrepareSend = useCallback(
    (talking: boolean, text: string) => {
      const known = new Set(messagesRef.current.map((m) => m.id));
      if (talking) {
        lastSent.current = { text, at: Date.now() };
        setWaiting({ after: lastAgentIdRef.current });
      }
      setDetachedWindow(null);
      setFallbackExactId(null);
      setMessages((cur) => trimRecentMessages(cur));
      follow.stick();
      return known;
    },
    [follow],
  );
  const onCancelWaiting = useCallback(() => setWaiting(null), []);
  const onMessageSent = useCallback(
    (stored: AgentMessage | null) => {
      if (stored?.id) {
        if (!confirmedThrough.current || stored.created_at > confirmedThrough.current) confirmedThrough.current = stored.created_at;
        setMessages((cur) => (cur.some((m) => m.id === stored.id) ? cur : [...cur, stored]));
      }
      notifyPresenceMessageSent("agent", agent.id);
      refreshMessages();
    },
    [agent.id, refreshMessages],
  );
  const sendNext = async (text: string, answersId?: string) => {
    if (busy) return;
    const clientId = nextClientMutationId("amsg");
    setBusy(true);
    setError(null);
    lastSent.current = { text, at: Date.now() };
    setOutgoing({ clientId, text, files: 0, at: new Date().toISOString() });
    setWaiting({ after: lastAgentId });
    setDetachedWindow(null);
    setFallbackExactId(null);
    setMessages((cur) => trimRecentMessages(cur));
    follow.stick();
    try {
      await worldApi.send(agent.id, text, [], turn.effective, answersId);
      notifyPresenceMessageSent("agent", agent.id);
      if (answersId) {
        window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail: { agentId: agent.id, messageIds: [answersId] } }));
        window.dispatchEvent(new Event("world:notes-stale"));
        refreshAnchors();
      }
      refreshMessages();
    } catch (err) {
      setWaiting(null);
      setError(`That did not go through. ${sendFailure(err).reason} Try again.`);
    } finally {
      setOutgoing((cur) => (cur?.clientId === clientId ? null : cur));
      setBusy(false);
    }
  };

  const visible = useMemo(() => {
    const filtered = messages.filter((m) => {
      if (m.meta?.voice_request || m.meta?.hidden) return false;
      if (m.author_kind === "system" && NOT_ASSIGNED_NOTE.test(m.body)) return false;
      const isAside = m.session_role === "aside" || (m.session_id ? asides.has(m.session_id) : false);
      return tab === "aside" ? isAside : !isAside;
    });
    return tab === "talk" ? dedupeLegacyQuestMessages(filtered, highlighted) : filtered;
  }, [messages, asides, tab, highlighted]);
  const canonicalQuestRows = useMemo(() => canonicalQuestRowIds(visible), [visible]);
  const renderedQuestIds = useMemo(() => renderedQuestIdsInWindow(visible), [visible]);
  const renderedQuestIdsKey = useMemo(() => renderedQuestIds.join("\u0001"), [renderedQuestIds]);
  const visibleIds = useMemo(() => visible.map((m) => m.id), [visible]);
  const fresh = useFreshMessages(
    `${agent.id}:${tab}`,
    visibleIds,
    (id) => {
      const m = visible.find((x) => x.id === id);
      if (m?.author_kind === "agent" && wasRunStreamed(m.run_id)) return true;
      const sentNow = lastSent.current;
      if (!sentNow || Date.now() - sentNow.at > 60_000) return false;
      return !!m && m.author_kind === "user" && m.body.trim() === sentNow.text;
    },
  );
  const cardAnswers = useMemo(() => {
    const map = new Map<string, string>();
    for (const m of messages) {
      const isAside = m.session_role === "aside" || (m.session_id ? asides.has(m.session_id) : false);
      if (tab === "aside" ? !isAside : isAside) continue;
      if (m.author_kind === "user" && m.author_user_id === agent.owner_user_id && m.meta?.answers && !map.has(m.meta.answers)) {
        map.set(m.meta.answers, m.body);
      }
    }
    return map;
  }, [messages, asides, tab, agent.owner_user_id]);
  const ownsAgent = !!meId && agent.owner_user_id === meId;
  const latestAgentRef = useRef(agent);
  latestAgentRef.current = agent;
  const localPathAgent = useMemo(
    () => (ownsAgent ? latestAgentRef.current : null),
    [ownsAgent, agent.id, agent.name, agent.runner_id],
  );
  const inputTags = useInputTags(ownsAgent);
  const openAnchors = useMemo(
    () => (ownsAgent ? mergeAnchorsWithMessages(remoteAnchors, messages, dismissedAnchors) : []),
    [ownsAgent, remoteAnchors, messages, dismissedAnchors],
  );
  const openAnchorsRef = useRef(openAnchors);
  openAnchorsRef.current = openAnchors;
  const jumpToAnchor = useCallback(
    (anchor: ChatInputAnchor) => {
      setTab("talk");
      setThread(null);
      setActiveAnchorId(anchor.id);
      follow.unpin();
      requestJump(
        {
          ref: anchor.id,
          kind: "agent",
          agent_id: agent.id,
          channel_id: null,
          channel_name: null,
          channel_kind: null,
          author: agent.name,
          author_kind: anchor.author_kind,
          author_emoji: agent.avatar_emoji,
          excerpt: anchor.excerpt,
          created_at: anchor.created_at,
        },
        () => mounted.current && activeAgent.current === agent.id,
        companionTabKey,
      );
    },
    [agent.id, agent.name, agent.avatar_emoji, companionTabKey, follow],
  );
  const quoteForInput = useCallback(
    (id: string, body: string, label?: string | null) => {
      setTab("talk");
      setThread(null);
      composerApiRef.current?.setQuoteAndFocus({
        text: plainExcerpt(body).slice(0, 320),
        label: cleanAnchorLabel(label),
        source: shortMessageRef(id),
      });
    },
    [],
  );
  const quoteAnchor = useCallback(
    (anchor: ChatInputAnchor) => quoteForInput(anchor.id, anchor.excerpt, anchor.input_label),
    [quoteForInput],
  );
  const dismissInputAnchor = useCallback(
    (id: string, label?: string | null) => {
      const shown = cleanAnchorLabel(label);
      setDismissedAnchors((prev) => new Set(prev).add(id));
      setUndoDismiss({ id, label: shown });
      if (undoTimer.current !== null) window.clearTimeout(undoTimer.current);
      undoTimer.current = window.setTimeout(() => {
        undoTimer.current = null;
        setUndoDismiss((cur) => (cur?.id === id ? null : cur));
      }, 6500);
      const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), {
        agentId: agent.id,
        messageIds: [id],
      });
      void worldApi
        .dismissMessageInput(id)
        .then((updated) => {
          op.acknowledge();
          setMessages((cur) => cur.map((m) => (m.id === updated.id ? { ...m, ...updated } : m)));
          setDetachedWindow((cur) =>
            cur && cur.agentId === agent.id
              ? { ...cur, messages: cur.messages.map((m) => (m.id === updated.id ? { ...m, ...updated } : m)) }
              : cur,
          );
          setRemoteAnchors((cur) => cur.filter((a) => a.id !== id));
          window.dispatchEvent(new Event("world:notes-stale"));
        })
        .catch(() => {
          op.rollback();
          setDismissedAnchors((prev) => {
            const next = new Set(prev);
            next.delete(id);
            return next;
          });
          setUndoDismiss((cur) => (cur?.id === id ? null : cur));
          refreshAnchors();
          refreshMessages();
        });
    },
    [agent.id, queryClient, refreshAnchors, refreshMessages],
  );
  const dismissAnchor = useCallback(
    (anchor: ChatInputAnchor) => dismissInputAnchor(anchor.id, anchor.input_label),
    [dismissInputAnchor],
  );
  const dismissAllInputAnchors = useCallback(
    (tag: string | null) => {
      const targets = filterAnchorsByTag(openAnchorsRef.current, tag);
      const targetIds = targets.map((anchor) => anchor.id);
      const resolvedAt = new Date().toISOString();
      const detail: InputsClearedDetail = {
        agentId: agent.id,
        tag,
        messageIds: targetIds.length ? targetIds : undefined,
      };
      if (undoTimer.current !== null) {
        window.clearTimeout(undoTimer.current);
        undoTimer.current = null;
      }
      setUndoDismiss(null);
      if (targetIds.length) {
        setDismissedAnchors((prev) => {
          const next = new Set(prev);
          for (const id of targetIds) next.add(id);
          return next;
        });
        const idSet = new Set(targetIds);
        setRemoteAnchors((cur) => cur.filter((a) => !idSet.has(a.id)));
      }
      setMessages((cur) => applyInputsClearedToMessages(cur, detail, resolvedAt) ?? cur);
      setDetachedWindow((cur) => {
        if (!cur || cur.agentId !== agent.id) return cur;
        const next = applyInputsClearedToMessages(cur.messages, detail, resolvedAt);
        return next ? { ...cur, messages: next } : cur;
      });
      const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), detail);
      void worldApi
        .dismissAllAgentInput(agent.id, tag)
        .then(() => {
          op.acknowledge();
          refreshAnchors();
          window.dispatchEvent(new Event("world:notes-stale"));
        })
        .catch(() => {
          op.rollback();
          if (targetIds.length) {
            setDismissedAnchors((prev) => {
              const next = new Set(prev);
              for (const id of targetIds) next.delete(id);
              return next;
            });
          }
          refreshAnchors();
          refreshMessages();
        });
    },
    [agent.id, queryClient, refreshAnchors, refreshMessages],
  );
  const dismissOlderInputAnchors = useCallback(
    (targets: readonly ChatInputAnchor[]) => {
      const targetIds = targets.map((a) => a.id);
      if (targetIds.length === 0) return;
      const resolvedAt = new Date().toISOString();
      const idSet = new Set(targetIds);
      const detail: InputsClearedDetail = { agentId: agent.id, messageIds: targetIds };
      const coversAllOpen = openAnchorsRef.current.length > 0 && openAnchorsRef.current.every((a) => idSet.has(a.id));
      if (undoTimer.current !== null) {
        window.clearTimeout(undoTimer.current);
        undoTimer.current = null;
      }
      setUndoDismiss(null);
      setDismissedAnchors((prev) => {
        const next = new Set(prev);
        for (const id of targetIds) next.add(id);
        return next;
      });
      setRemoteAnchors((cur) => cur.filter((a) => !idSet.has(a.id)));
      setActiveAnchorId((cur) => (cur && idSet.has(cur) ? null : cur));
      setMessages((cur) => applyInputsClearedToMessages(cur, detail, resolvedAt) ?? cur);
      setDetachedWindow((cur) => {
        if (!cur || cur.agentId !== agent.id) return cur;
        const next = applyInputsClearedToMessages(cur.messages, detail, resolvedAt);
        return next ? { ...cur, messages: next } : cur;
      });
      const op = beginOptimisticInputClear(queryClient, getWorldScopeTag(), detail);
      const run = async () => {
        if (coversAllOpen) {
          await worldApi.dismissAllAgentInput(agent.id, null);
          return;
        }
        const batchSize = 6;
        for (let i = 0; i < targetIds.length; i += batchSize) {
          const results = await Promise.allSettled(
            targetIds.slice(i, i + batchSize).map((id) => worldApi.dismissMessageInput(id)),
          );
          if (results.some((r) => r.status === "rejected")) {
            throw new Error("partial dismiss failure");
          }
        }
      };
      void run()
        .then(() => {
          op.acknowledge();
          refreshAnchors();
          window.dispatchEvent(new Event("world:notes-stale"));
        })
        .catch(() => {
          op.rollback();
          setDismissedAnchors((prev) => {
            const next = new Set(prev);
            for (const id of targetIds) next.delete(id);
            return next;
          });
          refreshAnchors();
          refreshMessages();
        });
    },
    [agent.id, queryClient, refreshAnchors, refreshMessages],
  );
  const undoDismissInputAnchor = useCallback(() => {
    if (!undoDismiss) return;
    const { id } = undoDismiss;
    if (undoTimer.current !== null) {
      window.clearTimeout(undoTimer.current);
      undoTimer.current = null;
    }
    setUndoDismiss(null);
    dismissalTombstones.removeIds([id]);
    setDismissedAnchors((prev) => {
      const next = new Set(prev);
      next.delete(id);
      return next;
    });
    void worldApi
      .reopenMessageInput(id)
      .then((updated) => {
        setMessages((cur) => cur.map((m) => (m.id === updated.id ? { ...m, ...updated } : m)));
        setDetachedWindow((cur) =>
          cur && cur.agentId === agent.id
            ? { ...cur, messages: cur.messages.map((m) => (m.id === updated.id ? { ...m, ...updated } : m)) }
            : cur,
        );
        refreshAnchors();
        window.dispatchEvent(new Event("world:notes-stale"));
      })
      .catch(() => refreshAnchors());
  }, [agent.id, undoDismiss, refreshAnchors]);
  const afterRun = useCallback(() => {
    follow.stick();
    refreshMessages();
  }, [follow, refreshMessages]);
  const runCommand = useRunCommand(agent, meId, { onRan: afterRun });
  const rowActionsRef = useRef({
    onOpenAgent,
    openLocalThread,
    saveEdit,
    retryStopped,
    rewindTo,
    saveAsReport,
    sendNext,
    answer,
    quoteForInput,
    dismissInputAnchor,
  });
  rowActionsRef.current = {
    onOpenAgent,
    openLocalThread,
    saveEdit,
    retryStopped,
    rewindTo,
    saveAsReport,
    sendNext,
    answer,
    quoteForInput,
    dismissInputAnchor,
  };
  const rowHandlers = useMemo<AgentRowHandlers>(
    () => ({
      onOpenAgent: (id) => rowActionsRef.current.onOpenAgent(id),
      onOpenThread: (messageId) => rowActionsRef.current.openLocalThread(messageId),
      onStartEdit: (messageId) => setEditing(messageId),
      onCancelEdit: () => setEditing(null),
      onSaveEdit: (message, text) => rowActionsRef.current.saveEdit(message, text),
      onRewind: (message) => void rowActionsRef.current.rewindTo(message),
      onSaveReport: (message) => void rowActionsRef.current.saveAsReport(message),
      onRetryStopped: (message) => void rowActionsRef.current.retryStopped(message),
      onSendNext: (option, answersId) => void rowActionsRef.current.sendNext(option, answersId),
      onAnswer: (askId, choice) => rowActionsRef.current.answer(askId, choice),
      onAnswerWithPending: async (askId, choice) => {
        setAnswering((prev) => new Set(prev).add(askId));
        const ok = await rowActionsRef.current.answer(askId, choice);
        if (!ok) {
          setAnswering((prev) => {
            const next = new Set(prev);
            next.delete(askId);
            return next;
          });
        }
        return ok;
      },
      onRuleUpdated: (updated) => {
        setMessages((cur) => cur.map((item) => (item.id === updated.id ? updated : item)));
      },
      onOutcomeUpdated: (updated, reply) => {
        setMessages((cur) => {
          const next = cur.map((item) => (item.id === updated.id ? updated : item));
          if (reply && !next.some((item) => item.id === reply.id)) next.push(reply);
          return next;
        });
      },
      onQuoteInput: (id, body, label) => rowActionsRef.current.quoteForInput(id, body, label),
      onDismissInput: (id, label) => rowActionsRef.current.dismissInputAnchor(id, label),
      onFocusQuestion: (id) => focusQuestionRef.current(id),
    }),
    [],
  );
  const usage = formatUsage(
    agent.cost_usd,
    agent.tokens,
    false,
    agent.input_tokens != null && agent.cached_input_tokens != null
      ? { inputTokens: agent.input_tokens, cachedInputTokens: agent.cached_input_tokens }
      : undefined,
  );
  const { context, loading: contextLoading, refresh: refreshContext } = useAgentContext(agent.id, access.use, agent.status);
  const lastVisible = visible[visible.length - 1];
  const docked = tab === "talk" && ownsAgent;
  const folded = useMemo(() => (docked ? choiceAnswers(visible) : null), [docked, visible]);
  const needsYou = useMemo(
    () => (docked ? needsYouItems(openAnchors, visible, answering, cardAnswers) : EMPTY_NEEDS_YOU),
    [docked, openAnchors, visible, answering, cardAnswers],
  );
  const dockIds = useMemo(() => new Set(needsYou.map((item) => item.id)), [needsYou]);
  const liveJobTaskIds = useMemo(() => {
    const ids = new Set<string>();
    for (const job of dedupeAgentJobs(agent.jobs)) {
      if (job.task_id) ids.add(job.task_id.trim().toLowerCase());
    }
    return ids;
  }, [agent.jobs]);
  const receiptOpenInputIds = useMemo(() => {
    const ids = new Set<string>(dockIds);
    for (const anchor of openAnchors) ids.add(anchor.id);
    return ids;
  }, [dockIds, openAnchors]);
  const receiptAnsweredIds = useMemo(() => {
    const ids = new Set<string>(cardAnswers.keys());
    for (const id of answering) ids.add(id);
    return ids;
  }, [cardAnswers, answering]);
  const receiptIgnoredIds = useMemo(() => {
    if (!folded?.folded.size) return undefined;
    const ids = new Set<string>();
    for (const id of folded.folded) {
      if (id !== highlighted && id !== editing) ids.add(id);
    }
    return ids;
  }, [folded, highlighted, editing]);
  const timelineItems = useMemo(
    () =>
      tab === "talk"
        ? groupSettledReceipts(visible, {
            agentId: agent.id,
            liveQuests: liveTasks,
            liveJobTaskIds,
            answeredIds: receiptAnsweredIds,
            answerTextFor: (id) => cardAnswers.get(id),
            openInputIds: receiptOpenInputIds,
            editingId: editing,
            ownsAgent,
            ignoredIds: receiptIgnoredIds,
            sameDayFn: sameDay,
          })
        : visible.map((message, index) => ({ kind: "message" as const, index, message })),
    [tab, visible, agent.id, liveTasks, liveJobTaskIds, receiptAnsweredIds, cardAnswers, receiptOpenInputIds, editing, ownsAgent, receiptIgnoredIds],
  );
  timelineItemsRef.current = timelineItems;
  useEffect(() => {
    for (const targetId of [highlighted, activeAnchorId, messageFocus?.message?.id]) {
      const foldedKey = receiptGroupKeyForFoldedMessage(timelineItems, targetId);
      if (foldedKey) {
        setExpandedReceiptGroups((prev) => (prev.has(foldedKey) ? prev : new Set(prev).add(foldedKey)));
      }
    }
  }, [timelineItems, highlighted, activeAnchorId, messageFocus?.message?.id]);
  const cursor = useNeedsYouCursor(needsYou);
  const jumpToQuestion = useCallback(
    (id: string) => {
      const anchor = openAnchorsRef.current.find((item) => item.id === id);
      if (anchor) return jumpToAnchor(anchor);
      const message = messagesRef.current.find((item) => item.id === id);
      if (!message) return;
      jumpToAnchor({
        id: message.id,
        agent_id: message.agent_id,
        author_kind: message.author_kind,
        input_label: cleanAnchorLabel(message.input_label),
        excerpt: message.body.slice(0, 320),
        created_at: message.created_at,
        has_choices: !!message.meta?.choices?.length,
        has_drafts: !!message.meta?.drafts?.length,
      });
    },
    [jumpToAnchor],
  );
  focusQuestionRef.current = (id: string) => {
    cursor.go(id);
    setDockOpen(true);
  };
  const shortcutRef = useRef({ needsYou, cursor, jumpToQuestion, docked });
  shortcutRef.current = { needsYou, cursor, jumpToQuestion, docked };
  const lastShortcutJump = useRef<string | null>(null);
  useEffect(() => {
    const root = dialogRootRef.current;
    if (!root || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const height = root.clientHeight;
      root.style.setProperty("--chat-h", `${height}px`);
      root.toggleAttribute("data-chat-short", height > 0 && height < 560);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat) return;
      const action = matchShortcut(event, isMac());
      if (action !== "prevNeedsYou" && action !== "nextNeedsYou") return;
      const state = shortcutRef.current;
      const root = dialogRootRef.current;
      if (!state.docked || !state.needsYou.length || !root || root.getClientRects().length === 0) return;
      const focused = document.activeElement instanceof Element ? document.activeElement.closest("[data-agent-chat]") : null;
      if (focused ? focused !== root : document.querySelector("[data-agent-chat][data-needs-you]") !== root) return;
      event.preventDefault();
      const current = state.cursor.active;
      const target = current && lastShortcutJump.current !== current.id ? current : state.cursor.step(action === "nextNeedsYou" ? 1 : -1);
      if (!target) return;
      lastShortcutJump.current = target.id;
      setDockOpen(true);
      state.jumpToQuestion(target.id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const nextFor =
    docked && !viewingHistory && !waiting && !replying && !needsYou.length && lastVisible?.author_kind === "agent" && lastVisible.meta?.next?.length && hiddenNextFor !== lastVisible.id
      ? lastVisible
      : null;
  const answerTo = docked && dockOpen && cursor.active?.ask && !cursor.active.review ? cursor.active.id : null;
  const lastAgentId = useMemo(
    () => [...messages].reverse().find((m) => m.agent_id === agent.id && m.author_kind === "agent")?.id,
    [messages, agent.id],
  );
  lastAgentIdRef.current = lastAgentId;
  const asidePending = tab === "aside" && (asking || lastVisible?.author_kind === "user") && lastVisible?.author_kind !== "agent";
  const liveText =
    tab === "talk"
      ? agent.status === "thinking"
        ? agent.status_detail || "Thinking"
        : waiting && !outgoing
          ? "Got your message"
          : null
      : asidePending
        ? "Thinking it over on the side"
        : null;

  useEffect(() => {
    if (lastVisible?.author_kind === "agent") setAsking(false);
  }, [lastVisible?.id, lastVisible?.author_kind]);

  useEffect(() => {
    if (agent.status === "thinking") setWaiting(null);
  }, [agent.status]);

  useEffect(() => {
    if (waiting && lastAgentId !== waiting.after) setWaiting(null);
  }, [lastAgentId, waiting]);

  useEffect(() => {
    if (!waiting) return;
    const id = window.setTimeout(() => setWaiting(null), 45000);
    return () => window.clearTimeout(id);
  }, [waiting]);

  const headerActions = (
    <div className="flex shrink-0 items-center gap-0.5 @md:gap-1">
      {access.use && (
        <button type="button" onClick={onVoice} aria-label="Voice chat" title="Voice chat, hands free" className={cn(GHOST_ICON_BTN, "h-8! w-8! touch:h-10! touch:w-10!")}>
          <Waveform size={16} />
        </button>
      )}
      {ownsAgent && !agent.archived_at && (
        <ContextButton
          agentId={agent.id}
          agentName={agent.name}
          context={context}
          loading={contextLoading}
          usage={usage}
          onChanged={refreshContext}
        />
      )}
      {ownsAgent && !agent.archived_at && browserFeature?.state === "ready" && <WatchBrowserButton agentId={agent.id} iconOnly className={cn(GHOST_ICON_BTN, "hidden! h-8! w-8! touch:h-10! touch:w-10! @2xl:grid!")} />}
      {access.use && !agent.archived_at && (ownsAgent || agent.runner_id) && (
        <button
          type="button"
          onClick={() => openInTerminal({ runnerId: agent.runner_id, agentId: agent.id })}
          aria-label="Open in terminal"
          title="Open in terminal"
          className={cn(GHOST_ICON_BTN, "hidden! h-8! w-8! touch:h-10! touch:w-10! @2xl:grid!")}
        >
          <TerminalWindow size={16} />
        </button>
      )}
      {!embedded && <CloseButton onClose={onClose} className="ml-0.5 group-data-app-rail/app:hidden" />}
    </div>
  );
  const secondaryActions = (
    <div className="flex shrink-0 items-center gap-1">
      {ownsAgent && !agent.archived_at && browserFeature?.state === "ready" && <WatchBrowserButton agentId={agent.id} iconOnly className={cn(GHOST_ICON_BTN, "h-8! w-8! @2xl:hidden!")} />}
      {access.use && !agent.archived_at && (ownsAgent || agent.runner_id) && (
        <button
          type="button"
          onClick={() => openInTerminal({ runnerId: agent.runner_id, agentId: agent.id })}
          aria-label="Open in terminal"
          title="Open in terminal"
          className={cn(GHOST_ICON_BTN, "h-8! w-8! @2xl:hidden!")}
        >
          <TerminalWindow size={16} />
        </button>
      )}
      {access.manage && !agent.archived_at && (
        <button
          type="button"
          disabled={pausing}
          onClick={() => void togglePause()}
          aria-label={agent.paused_reason ? `Resume ${agent.name}` : `Pause ${agent.name}`}
          title={agent.paused_reason ? `Resume ${agent.name}: work through what arrived while paused` : `Pause ${agent.name}: messages and tasks wait, no tokens are spent. Work already running finishes its current step.`}
          className={cn(GHOST_ICON_BTN, "h-8! w-8!", agent.paused_reason && "bg-w-lemon text-w-warn")}
        >
          {agent.paused_reason ? <Play size={16} weight="fill" /> : <Pause size={16} />}
        </button>
      )}
      {access.use && (
        <button
          type="button"
          disabled={forking}
          onClick={() => void fork()}
          onBlur={() => setForkArmed(false)}
          aria-label={`Fork ${agent.name}`}
          title={`Make a private copy of ${agent.name}, without keys`}
          className={cn(forkArmed ? cn(BTN_SECONDARY, "h-8! bg-w-lemon text-w-xs!") : cn(GHOST_ICON_BTN, "h-8! w-8!"), "inline-flex items-center justify-center")}
        >
          <GitFork size={16} />
          {forking ? "Forking" : forkArmed ? "Fork a private copy?" : null}
        </button>
      )}
    </div>
  );
  const busyElsewhere = agent.status === "thinking" && tab !== "talk";
  const statusIcon = agent.status !== "idle" && !(agent.status === "error" && agent.status_detail) && agent.status !== "thinking" ? (
    <span title={agent.status_detail ? `${STATUS_LABEL[agent.status]}: ${agent.status_detail}` : STATUS_LABEL[agent.status]} className="flex h-7 shrink-0 items-center px-1 text-w-2xs font-semibold text-w-muted">
      <StatusMark status={agent.status} working={!!agent.jobs?.length} size={13} />
      <span className="sr-only">{STATUS_LABEL[agent.status]}</span>
    </span>
  ) : null;
  const presence = useMemo(() => ({ agentIds: [agent.id] }), [agent.id]);
  return (
    <ChatPresenceContext.Provider value={presence}>
    <div
      ref={dialogRootRef}
      data-agent-chat=""
      data-needs-you={needsYou.length ? "" : undefined}
      data-message-jump-tab={companionTabKey}
      role={embedded ? "region" : "dialog"}
      aria-modal={embedded ? undefined : true}
      aria-label={`Talk to ${agent.name}`}
      className={cn(!embedded && WINDOW, "pointer-events-auto relative flex h-full w-full min-w-0 flex-col overflow-hidden @container [@media(max-height:500px)]:overflow-y-auto")}
    >
      <div className={cn(TABS, "gap-0.5 overflow-hidden! bg-w-paper px-2 touch:h-14 sm:px-3 @lg:px-4")}>
        {!compact && (
          <div className="mr-1 flex shrink-0 items-center gap-1">
            {embedded && (
              <button type="button" onClick={onClose} aria-label="Back to chats" className={cn(GHOST_ICON_BTN, "h-8! w-8! touch:h-10! touch:w-10! sm:hidden")}>
                <ArrowLeft size={16} weight="bold" />
              </button>
            )}
            <button
              type="button"
              onClick={() => setAbout((v) => !v)}
              aria-expanded={about}
              aria-label="About this agent"
              title={about ? `Hide ${agent.name}'s details` : `Show ${agent.name}'s details`}
              className={cn(
                "group/agent inline-flex h-8 min-w-0 items-center gap-1.5 rounded-lg px-1.5 text-left touch:h-10 touch:px-2 transition-[background-color,color] duration-150 ease-w-out hover:bg-w-sand/75",
                about && "bg-w-sand/85",
                FOCUS,
                "focus-visible:ring-offset-0",
              )}
            >
              <span data-land-agent={agent.id} className="grid shrink-0 place-items-center">
                <AgentFace agent={agent} size={22} soft rounded="rounded-md" />
              </span>
              <span className="hidden max-w-28 truncate text-w-sm font-semibold leading-none text-w-strong @xl:inline">{agent.name}</span>
              {isMain && <Star size={10} weight="fill" aria-label="Main agent" className="hidden shrink-0 text-w-warn @xl:inline" />}
              {agent.paused_reason && (
                <span title={`${agent.paused_reason}. Messages wait until resumed.`} className={cn(PILL_WARN, "hidden shrink-0 @xl:inline-flex")}>
                  <Pause size={9} weight="fill" /> Paused
                </span>
              )}
              <CaretDown size={11} weight="bold" aria-hidden className={cn("shrink-0 text-w-muted transition-[transform,rotate,color] duration-200 ease-w-out group-hover/agent:text-w-strong motion-reduce:transition-none", about && "rotate-180")} />
            </button>
            <span aria-hidden className="ml-0.5 h-4 w-px shrink-0 bg-w-line" />
          </div>
        )}
        <div role="tablist" aria-label={`${agent.name} views`} className="relative flex min-w-0 flex-1 items-center gap-0.5 self-stretch overflow-x-auto pr-4 scrollbar-none [mask-image:linear-gradient(to_right,black_calc(100%-1.5rem),transparent)] [&::-webkit-scrollbar]:hidden [&:has(>[data-glide=tabs])>[aria-selected=true]]:after:bg-transparent">
        <TabUnderline />
        {(
          [
            ["talk", "Talk", ChatCircleDots],
            ["aside", "Pull aside", Ear],
            ["quick", "Quick chat", Lightning],
            ["work", "Tasks", Scroll],
            ["history", "Session history", ClockCounterClockwise],
            ["settings", "Settings", GearSix],
          ] as const
        )
          .filter(([id]) =>
            id === "aside"
              ? access.use && tab === "aside"
              : id === "talk"
                ? access.use
                : id === "quick"
                  ? ownsAgent
                  : id === "work"
                    ? access.read
                    : id === "history"
                      ? access.use
                      : access.manage,
          )
          .map(([id, label, Icon]) =>
            id === "quick" && !renderQuick ? (
              <button
                key={id}
                type="button"
                onClick={() => openQuickChat({ agentId: agent.id })}
                title={`A side chat with ${agent.name}'s memory`}
                aria-label={label}
                className={cn(TAB, TAB_OFF, "px-2 touch:px-3")}
              >
                <Icon size={14} weight="bold" />
                {!compact && <span className="hidden @3xl:inline">{label}</span>}
              </button>
            ) : (
              <button key={id} type="button" role="tab" aria-selected={tab === id} aria-label={id === "talk" && busyElsewhere ? `${label}, ${agent.name} is thinking` : label} title={tab !== id ? (id === "talk" && busyElsewhere ? `${agent.name} is thinking` : label) : undefined} onClick={() => onNavigate(() => setTab(id))} className={cn(TAB, tab === id ? TAB_ON : TAB_OFF, "px-2 touch:px-3")}>
                {id === "talk" && busyElsewhere ? <ThoughtMatrix mode="badge" badgeVariant="scan" className="size-3.5" /> : <Icon size={14} weight="bold" />}
                <span className={cn(tab === id ? "hidden @sm:inline" : "hidden @3xl:inline")}>{label}</span>
              </button>
            ),
          )}
        </div>
        <div className="ml-auto flex shrink-0 items-center gap-1.5 pl-1">
          {headerSearch}
          {statusIcon}
          {headerActions}
        </div>
      </div>

      <CollapsibleContent open={about && !compact}>
        <div className="shrink-0 border-b border-w-line bg-w-sand/20 px-3.5 py-2.5 @lg:px-5">
          <div className="flex items-center gap-3">
            <AgentFace agent={agent} size="2.25rem" soft rounded="rounded-lg" />
            <div className="min-w-0 flex-1">
              <div className="flex min-w-0 items-center gap-2">
                <h2 className="truncate text-w-md font-semibold leading-tight text-w-strong">{agent.name}</h2>
                {isMain && (
                  <span className={cn(PILL_WARN, "shrink-0")}>
                    <Star size={10} weight="fill" aria-hidden />
                    <span>Main agent</span>
                  </span>
                )}
                {agent.paused_reason && (
                  <span title={`${agent.paused_reason}. Messages wait until resumed.`} className={cn(PILL_WARN, "shrink-0")}>
                    <Pause size={10} weight="fill" /> Paused
                  </span>
                )}
              </div>
              <p className="mt-0.5 flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5 text-w-xs text-w-muted">
                {!(agent.status === "error" && agent.status_detail) && <AgentStatus agent={agent} />}
                {!(agent.status === "error" && agent.status_detail) && <span aria-hidden>·</span>}
                <span className="inline-flex min-w-0 items-center gap-1">
                  <CliMark cli={agent.cli} size={12} />
                  <span className="truncate">{runtimeName(agent.cli, agent.model)}</span>
                </span>
                <span aria-hidden>·</span>
                <span title={agent.runner_name ? undefined : "Runs in the cloud"}>{deviceLabel(agent.runner_name)}</span>
                {usage && (
                  <>
                    <span aria-hidden>·</span>
                    <span className="tabular-nums">{usage}</span>
                  </>
                )}
              </p>
            </div>
            {secondaryActions}
          </div>
          {(agent.persona || agent.expertise || (agent.tags && agent.tags.length > 0) || access.manage) && (
            <div className="space-y-2 pt-2 @lg:pl-12">
              {agent.persona && <p className="max-w-3xl text-w-sm leading-relaxed text-w-text2">{agent.persona}</p>}
              <div className="flex flex-wrap items-center gap-1.5">
                {agent.expertise && <span className="mr-1 text-w-xs text-w-muted">{agent.expertise}</span>}
                <TagChips
                  tags={agent.tags ?? []}
                  editable={access.manage}
                  onChange={(tags) => void worldApi.update(agent.id, { tags }).then(onAgentUpdated, () => setError("Could not change tags."))}
                />
              </div>
            </div>
          )}
        </div>
      </CollapsibleContent>

      {(errorShown || (!compact && (agent.jobs?.length ?? 0) > 0)) && (
        <div className="shrink-0 space-y-1.5 border-b border-w-line bg-w-paper px-3 py-2 @lg:px-5">
          {errorShown && agent.status_detail && (
            <StatusNotice message={agent.status_detail} compact className={cn(!compact && "max-w-2xl")} />
          )}
          {!compact && (
            <JobList
              agent={agent}
              trade={tradeFor(agent)}
              onOpen={access.read ? (job) => {
                if (job.task_id) {
                  window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: job.task_id, agentId: agent.id, loaded: access.use } }));
                } else if (job.session_id && access.use) {
                  setInlineHistoryFocus({ sessionId: job.session_id });
                  onNavigate(() => setTab("history"));
                } else {
                  onHistory({ sessionId: job.session_id ?? null });
                }
              } : undefined}
            />
          )}
        </div>
      )}
      {onCallSlot && <div ref={callSlotRef} className="shrink-0" />}

      {tab === "quick" && renderQuick && <div className="flex min-h-0 flex-1 flex-col [@media(max-height:500px)]:min-h-28">{renderQuick(agent.id)}</div>}
      {tab === "history" && (access.read || access.use) && (
        <div className="flex min-h-0 flex-1 animate-[fade-in_160ms_ease-out] flex-col motion-reduce:animate-none [@media(max-height:500px)]:min-h-28">
          <HistoryPanel
            embedded
            fixedAgentId={agent.id}
            agents={agents}
            initialAgentId={agent.id}
            focus={inlineHistoryFocus}
            onNavigate={onNavigate}
            onClose={NOOP}
            onOpenAgent={onOpenAgent}
          />
        </div>
      )}
      {tab === "settings" && (access.read || access.use) && (
        <AgentSettingsPanel
          agent={agent}
          meId={meId}
          isMain={isMain}
          canInstall={canInstall}
          manage={access.manage}
          onMakeMain={onMakeMain}
          onAgentUpdated={onAgentUpdated}
          onClose={onClose}
        />
      )}
      <div key={tab} className={cn("relative flex min-h-0 flex-1 flex-col [@media(max-height:500px)]:min-h-28", ((tab === "quick" && renderQuick) || ((tab === "history" || tab === "settings") && (access.read || access.use))) && "hidden")}>
        <div ref={chatBody} className={cn("min-h-0 flex-1 overflow-y-auto px-4 pt-4 @lg:px-5 @lg:pt-5 [@media(max-height:500px)]:pt-2", (tab === "talk" || tab === "aside") ? cn("flex flex-col", nextFor || (docked && !viewingHistory) ? "pb-2" : "pb-5") : "pb-2", tab === "talk" && ownsAgent && "@md:pr-8")}>
          {!access.read && !access.use ? (
            <p className="text-w-md text-w-text2">You can watch {agent.name} around Loka. Ask an admin for more access to see their tasks or talk to them.</p>
          ) : tab === "work" ? (
            <AgentWorkTab
              agent={agent}
              active={active}
              busy={busy}
              setBusy={setBusy}
              setError={setError}
              tasks={tasks}
              tasksLoading={liveTasks === undefined}
              setTasks={setTasks}
              agents={agents}
              viewer={viewer}
              canUse={access.use}
              onOpenQuest={(id) => onHistory({ taskId: id })}
              onChanged={refreshMessages}
            />
          ) : visible.length || (tab === "talk" && (outgoing || waiting)) || Boolean(liveDraftRunId) || failedReply ? (
            <div className="mt-auto flex flex-col" aria-live="polite">
              {(() => {
                const seenRuns = new Set<string>();
                const seenThoughtRuns = new Set<string>();
                const hasSettledThought = (m: (typeof visible)[number]) =>
                  tab === "talk" &&
                  ownsAgent &&
                  m.author_kind === "agent" &&
                  !!m.run_id &&
                  !m.meta?.partial &&
                  liveDraftRunId !== m.run_id &&
                  !["quest", "shell", "reset", "voice", "phone", "equip"].includes(m.meta?.kind ?? "");
                const latestThoughtRunId = liveDraftRunId ? null : visible.findLast(hasSettledThought)?.run_id;
                const renderStackedReceipt = (m: AgentMessage) => {
                  const isItemHighlighted = highlighted === m.id;
                  if (m.meta?.kind === "quest") {
                    return (
                      <div key={m.id} data-message-id={m.id} className={cn(isItemHighlighted && HIGHLIGHT)}>
                        <QuestCard
                          meta={m.meta}
                          body={m.body}
                          handles={handles}
                          onOpenAgent={onOpenAgent}
                          onOpenSession={(sessionId) => onHistory({ sessionId, taskId: m.meta?.task_id ?? null })}
                          createdAt={m.edited_at ?? m.created_at}
                          highlighted={isItemHighlighted}
                          stacked
                        />
                      </div>
                    );
                  }
                  if (m.meta?.kind === "rule_offer" && m.meta.rule_offer) {
                    return (
                      <div key={m.id} data-message-id={m.id} className={cn(isItemHighlighted && HIGHLIGHT)}>
                        <RuleOfferCard
                          agentId={agent.id}
                          agentName={m.meta.rule_offer.agent_name || agent.name}
                          messageId={m.id}
                          offer={m.meta.rule_offer}
                          answered={m.meta.rule_offer_answered ?? null}
                          canAct={ownsAgent && access.use}
                          isAdmin={canInstall}
                          highlighted={isItemHighlighted}
                          stacked
                          onUpdated={rowHandlers.onRuleUpdated}
                        />
                      </div>
                    );
                  }
                  if (m.meta?.kind === "outcome_offer" && m.meta.outcome_offer) {
                    return (
                      <div key={m.id} data-message-id={m.id} className={cn(isItemHighlighted && HIGHLIGHT)}>
                        <OutcomeOfferCard
                          agentId={agent.id}
                          messageId={m.id}
                          offer={m.meta.outcome_offer}
                          answered={m.meta.outcome_offer_answered ?? null}
                          canAct={ownsAgent && access.use}
                          highlighted={isItemHighlighted}
                          stacked
                          onUpdated={rowHandlers.onOutcomeUpdated}
                        />
                      </div>
                    );
                  }
                  if (m.meta?.kind === "ask" && m.meta.drafts?.length) {
                    return (
                      <div key={m.id} data-message-id={m.id} className={cn(isItemHighlighted && HIGHLIGHT)}>
                        <DraftQueue
                          drafts={m.meta.drafts}
                          answered
                          canAct={ownsAgent}
                          cardState={m.meta.card_state}
                          title={m.meta.draft_title}
                          timestamp={m.edited_at ?? m.created_at}
                          superseded={Boolean(m.meta.superseded_at)}
                          highlighted={isItemHighlighted}
                          stacked
                          answerText={cardAnswers.get(m.id) ?? m.meta.card_state?.approved_choice}
                          onAnswer={(text) => rowHandlers.onAnswer(m.id, text)}
                        />
                      </div>
                    );
                  }
                  return (
                    <div key={m.id} data-message-id={m.id} className={cn(isItemHighlighted && HIGHLIGHT)}>
                      <LiveAskCard
                        meta={m.meta ?? { kind: "ask" }}
                        body={m.meta?.ask_prompt ?? m.body}
                        answered
                        answerText={cardAnswers.get(m.id) ?? m.meta?.card_state?.approved_choice}
                        canAct={ownsAgent}
                        timestamp={m.edited_at ?? m.created_at}
                        superseded={Boolean(m.meta?.superseded_at)}
                        highlighted={isItemHighlighted}
                        stacked
                        allowReply={askAllowsReply(m.meta)}
                        scopes={m.meta?.host_access?.scopes}
                        scoped={m.meta?.host_access ? HOST_SCOPED_CHOICES : undefined}
                        recommended={m.meta?.suggestion}
                        promptBody={
                          <RichText
                            text={m.meta?.ask_prompt ?? m.body}
                            handles={handles}
                            onOpenAgent={onOpenAgent}
                            suppressQuestIds={renderedQuestIds}
                            className="text-w-text"
                          />
                        }
                        onAnswer={(c) => rowHandlers.onAnswerWithPending(m.id, c)}
                      />
                    </div>
                  );
                };
                const relayOther = (m: AgentMessage) => {
                  const otherId = m.agent_id !== agent.id ? m.agent_id : m.author_agent_id;
                  return agents.find((a) => a.id === otherId) ?? null;
                };
                const renderRelay = (m: AgentMessage) => (
                  <AgentRelay
                    key={m.id}
                    direction={m.agent_id !== agent.id ? "to" : "from"}
                    other={relayOther(m)}
                    message={m}
                    handles={handles}
                    onOpenAgent={onOpenAgent}
                    highlighted={highlighted === m.id}
                  />
                );
                const toggleReceiptGroup = (key: string) =>
                  setExpandedReceiptGroups((prev) => {
                    const next = new Set(prev);
                    if (next.has(key)) next.delete(key);
                    else next.add(key);
                    return next;
                  });
                const rows = timelineItems.map((timelineItem) => {
                  if (timelineItem.kind === "relay_fold") {
                    const fold = timelineItem;
                    const others = [...new Set(fold.messages.map(relayOther))].filter((other) => other !== null);
                    return (
                      <Fragment key={fold.key}>
                        <DayDivider at={fold.messages[0].created_at} previous={visible[fold.startIndex - 1]?.created_at} />
                        <div className={cn("mt-1.5", MESSAGE_BODY_INDENT)}>
                          <AgentRelayFold
                            messages={fold.messages}
                            others={others}
                            open={expandedReceiptGroups.has(fold.key)}
                            onToggle={() => {
                              if (!expandedReceiptGroups.has(fold.key)) follow.unpin();
                              toggleReceiptGroup(fold.key);
                            }}
                          >
                            {fold.messages.map(renderRelay)}
                          </AgentRelayFold>
                        </div>
                      </Fragment>
                    );
                  }
                  if (timelineItem.kind === "receipt_group") {
                    const group = timelineItem;
                    const autoExpanded = Boolean(
                      group.foldedCount > 0 &&
                        group.messages
                          .slice(0, group.visibleTailStart)
                          .some((item) => item.id === highlighted || item.id === activeAnchorId || item.id === messageFocus?.message?.id),
                    );
                    const isGroupExpanded = expandedReceiptGroups.has(group.key) || autoExpanded;
                    return (
                      <Fragment key={group.key}>
                        <DayDivider at={group.messages[0].created_at} previous={visible[group.startIndex - 1]?.created_at} />
                        <div className={cn("my-2 max-w-[min(100%,34rem)] divide-y divide-w-line/70 overflow-hidden rounded-lg border border-w-line/85 bg-w-card/55", MESSAGE_BODY_INDENT)}>
                          {group.foldedCount > 0 && (
                            <div>
                              <button
                                type="button"
                                onClick={() => toggleReceiptGroup(group.key)}
                                aria-expanded={isGroupExpanded}
                                className={cn(
                                  "group/fold flex w-full min-w-0 items-center gap-2 bg-w-sand/35 px-2.5 py-1.5 text-left text-w-xs font-medium text-w-muted transition-colors hover:bg-w-sand/65 hover:text-w-strong",
                                  FOCUS,
                                  "focus-visible:ring-offset-0",
                                )}
                              >
                                <CaretRight
                                  size={11}
                                  weight="bold"
                                  aria-hidden
                                  className={cn(
                                    "shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover/fold:text-w-strong motion-reduce:transition-none",
                                    isGroupExpanded && "rotate-90 text-w-text2",
                                  )}
                                />
                                <span className="min-w-0 flex-1 truncate">
                                  {isGroupExpanded ? "Hide earlier updates" : `${group.foldedCount} earlier updates`}
                                </span>
                                <MessageStamp createdAt={group.messages[0].created_at} className="shrink-0" />
                              </button>
                              <CollapsibleContent open={isGroupExpanded} contentClassName="divide-y divide-w-line/70 border-t border-w-line/70">
                                {group.messages.slice(0, group.visibleTailStart).map(renderStackedReceipt)}
                              </CollapsibleContent>
                            </div>
                          )}
                          {group.messages.slice(group.visibleTailStart).map(renderStackedReceipt)}
                        </div>
                      </Fragment>
                    );
                  }
                  const m = timelineItem.message;
                  const i = timelineItem.index;
                  const stableKey = stableMessageKey(m, seenRuns);
                  const showSettledThought =
                    hasSettledThought(m) &&
                    (showChatThinking || m.run_id === latestThoughtRunId) &&
                    !seenThoughtRuns.has(m.run_id!);
                  if (showSettledThought && m.run_id) seenThoughtRuns.add(m.run_id);
                  const sender = m.author_agent_id && m.author_agent_id !== agent.id ? agents.find((a) => a.id === m.author_agent_id) : null;
                  const divider = <DayDivider at={m.created_at} previous={visible[i - 1]?.created_at} />;
                  if (m.meta?.kind === "quest") {
                    const prev = visible[i - 1];
                    const attachedToPrev = Boolean(prev && prev.author_kind === "agent" && prev.meta?.kind !== "quest");
                    const taskKey = typeof m.meta.task_id === "string" ? m.meta.task_id.trim().toLowerCase() : null;
                    const isCanonical = !taskKey || canonicalQuestRows.get(taskKey) === m.id;
                    const liveJob = isCanonical && m.meta.task_id
                      ? dedupeAgentJobs(agent.jobs).find((j) => j.task_id === m.meta?.task_id)
                      : undefined;
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div data-message-id={m.id} className={cn("group max-w-240 rounded-lg", attachedToPrev ? "mt-1.5 mb-2" : "my-2", MESSAGE_BODY_INDENT, highlighted === m.id && HIGHLIGHT)}>
                          <QuestCard
                            meta={m.meta}
                            body={m.body}
                            handles={handles}
                            onOpenAgent={onOpenAgent}
                            onOpenSession={(sessionId) => onHistory({ sessionId, taskId: m.meta?.task_id ?? null })}
                            createdAt={m.edited_at ?? m.created_at}
                            highlighted={highlighted === m.id}
                            hasLiveJob={Boolean(liveJob)}
                            live={liveJob ? <LiveJobLine job={liveJob} /> : null}
                          />
                          <div className="mt-0.5 flex items-center gap-1">
                            <MessageStamp createdAt={m.created_at} />
                            <LinkButton reference={m.id} />
                          </div>
                        </div>
                      </Fragment>
                    );
                  }
                  if (m.meta?.kind === "shell" && m.meta.shell_run_id) {
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div data-message-id={m.id} className={cn("group my-2 max-w-240 rounded-lg", MESSAGE_BODY_INDENT, highlighted === m.id && HIGHLIGHT)}>
                          <div {...quoteProps(`msg:${m.id}`, m.meta.command ? `Output of ${m.meta.command.length > 60 ? `${m.meta.command.slice(0, 60)}...` : m.meta.command}` : "Command output", `agent:${agent.id}`)}>
                            <ShellRunCard meta={m.meta} body={m.body} agentName={agent.name} canRun={!!meId && agent.owner_user_id === meId} />
                          </div>
                          <div className="mt-0.5 flex items-center gap-1">
                            <MessageStamp createdAt={m.created_at} />
                            <LinkButton reference={m.id} />
                          </div>
                        </div>
                      </Fragment>
                    );
                  }
                  if (m.meta?.kind === "reset") {
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div data-message-id={m.id} className={cn("my-3 flex items-center gap-2 py-1 text-w-muted", highlighted === m.id && HIGHLIGHT)}>
                          <span className="h-px flex-1 bg-w-line" />
                          <span className="text-w-xs font-semibold">Context reset</span>
                          <MessageStamp createdAt={m.created_at} />
                          <span className="h-px flex-1 bg-w-line" />
                        </div>
                      </Fragment>
                    );
                  }
                  const sent = m.agent_id !== agent.id;
                  if (isAgentRelayMessage(m, agent.id)) {
                    const prevRow = visible[i - 1];
                    const nextRow = visible[i + 1];
                    const joinsPrev = isAgentRelayMessage(prevRow, agent.id) && sameDay(prevRow.created_at, m.created_at);
                    const joinsNext = isAgentRelayMessage(nextRow, agent.id) && sameDay(m.created_at, nextRow.created_at);
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div className={cn(joinsPrev ? "mt-0" : "mt-1.5", joinsNext ? "mb-0" : "mb-1", MESSAGE_BODY_INDENT, fresh(m.id) && MSG_IN)}>
                          {renderRelay(m)}
                        </div>
                      </Fragment>
                    );
                  }
                  const answered = Boolean(m.input_resolved_at) || isCardSettled(m.meta?.card_state) || cardAnswers.has(m.id) || answering.has(m.id) || !ownsAgent;
                  const opts = m.meta?.options;
                  const mine = m.author_kind === "user" && !!meId && m.author_user_id === meId && !!m.body;
                  const prev = visible[i - 1];
                  const plainPrev = prev && !["quest", "shell", "reset"].includes(prev.meta?.kind ?? "") && prev.agent_id === agent.id && !(prev.author_kind === "agent" && prev.author_agent_id && prev.author_agent_id !== agent.id);
                  const first = !plainPrev || startsGroup(m, prev) || m.meta?.kind === "ask";
                  const speaker = m.author_kind === "agent" ? sender ?? agent : null;
                  const name = speaker ? speaker.name : m.author_kind === "system" ? "Loka" : meId && m.author_user_id === meId ? "You" : "Someone";
                  const pendingAsk = m.meta?.kind === "ask" && !answered;
                  const isFresh = fresh(m.id);
                  const isHighlighted = highlighted === m.id;
                  const isEditing = editing === m.id;
                  const isHistorical = i < visible.length - SETTLED_TAIL_WINDOW;
                  if (m.author_kind === "user") {
                    if (folded?.folded.has(m.id) && !isHighlighted && !isEditing) return <Fragment key={m.id}>{divider}</Fragment>;
                    const settledUser = isHistorical && !isHighlighted && !isEditing && !isFresh;
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div
                          data-message-id={m.id}
                          className={cn(
                            "group relative flex select-text flex-col items-end text-w-base leading-relaxed",
                            settledUser && cn(SETTLED_ROW, "[contain-intrinsic-size:auto_4.5rem]"),
                            first ? "mt-3.5" : "mt-1",
                            isFresh && MSG_OUT,
                            isHighlighted && HIGHLIGHT,
                          )}
                        >
                          {first && (
                            <p className="mb-1 flex flex-wrap items-baseline justify-end gap-x-2 text-w-sm">
                              {opts && (opts.model || opts.effort || opts.fast) && (
                                <span className="text-w-2xs text-w-faint">{[opts.model, opts.effort && `${opts.effort} effort`, opts.fast && "fast"].filter(Boolean).join(" · ")}</span>
                              )}
                              <MessageStamp createdAt={m.created_at} editedAt={m.meta?.kind === "voice" ? null : m.edited_at} />
                              {name !== "You" && <span className="font-semibold text-w-strong">{name}</span>}
                            </p>
                          )}
                          <div className={cn("relative min-w-0 rounded-xl rounded-tr-sm border border-w-teal/25 bg-w-aqua/45 px-3.5 py-2", isEditing ? "w-full max-w-3xl" : "w-fit max-w-[min(85%,56rem)]")}>
                            <CollapsibleSwap activeKey={isEditing ? "edit" : "view"}>
                              {isEditing ? (
                                <MessageEditor rewind initial={m.body} candidates={mentionCandidates} onSave={(text) => saveEdit(m, text)} onCancel={() => setEditing(null)} />
                              ) : (
                                <>
                                  {m.meta?.quote && <QuotedBlock quote={m.meta.quote} />}
                                  <div {...quoteProps(`msg:${m.id}`, "Your message", `agent:${agent.id}`)}>
                                    <RichText text={m.body} handles={handles} onOpenAgent={onOpenAgent} suppressQuestIds={renderedQuestIds} className="text-w-text" />
                                  </div>
                                </>
                              )}
                            </CollapsibleSwap>
                            <AttachmentGrid items={m.meta?.attachments ?? []} />
                          </div>
                          {tab === "talk" && ownsAgent && (
                            <CollapsibleContent open={!isEditing && isQueued(m)} className="w-full">
                              <QueuedNote
                                busy={stopping}
                                onSendNow={m.id === lastQueuedId ? () => void stopReply() : undefined}
                                onEdit={() => setEditing(m.id)}
                                onRemove={mine && !m.meta?.answers ? () => void removeQueued(m) : undefined}
                              />
                            </CollapsibleContent>
                          )}
                          {(m.meta?.spoken || m.meta?.kind === "voice") && <SpokenMark call={m.meta?.kind === "voice"} className="mt-0.5" />}
                          {tab === "talk" && <RepliesButton count={m.reply_count ?? 0} lastAt={m.last_reply_at} authors={m.reply_authors} agents={agents} onOpen={() => openLocalThread(m.id)} />}
                          {!isEditing && <MessageToolbar actions={actionsFor(m, mine)} className="right-2" />}
                        </div>
                      </Fragment>
                    );
                  }
                  const isLastVisible = m.id === lastVisible?.id;
                  const canRetry = !!m.meta?.stopped && isLastVisible && tab === "talk" && ownsAgent && access.use && !replying && !stopping && !busy && !outgoing;
                  if (m.author_kind === "system" && m.meta?.stopped) {
                    const underAsk = prev?.author_kind === "user";
                    return (
                      <Fragment key={m.id}>
                        {divider}
                        <div data-message-id={m.id} className={cn(underAsk ? "mt-0.5" : cn("mt-1", MESSAGE_BODY_INDENT), isFresh && MSG_IN, isHighlighted && HIGHLIGHT)}>
                          <StoppedNote
                            by={m.meta.stopped_by}
                            onRetry={canRetry ? () => rowHandlers.onRetryStopped(m) : undefined}
                            className={underAsk ? "justify-end" : undefined}
                          />
                        </div>
                      </Fragment>
                    );
                  }
                  const showOpenInputFooter = tab === "talk" && ownsAgent && !dismissedAnchors.has(m.id) && isMessageInputOpen(m);
                  const pendingOffer =
                    (m.meta?.kind === "rule_offer" && !m.meta.rule_offer_answered) ||
                    (m.meta?.kind === "outcome_offer" && !m.meta.outcome_offer_answered);
                  const settledRow = isHistorical && !isHighlighted && !isEditing && !isFresh && !pendingAsk && !pendingOffer && !showOpenInputFooter && !isLastVisible;
                  return (
                    <AgentMessageRowItem
                      key={stableKey}
                      m={m}
                      previousCreatedAt={visible[i - 1]?.created_at}
                      agent={agent}
                      sender={sender ?? null}
                      replyAgents={(m.reply_count ?? 0) > 0 ? agents : EMPTY_AGENTS}
                      first={first}
                      settled={settledRow}
                      highlighted={isHighlighted}
                      editing={isEditing}
                      freshIn={isFresh}
                      answered={answered}
                      answeringThis={answering.has(m.id)}
                      canRetry={canRetry}
                      mine={mine}
                      showSettledThought={showSettledThought}
                      inDock={dockIds.has(m.id)}
                      choiceAnswer={m.meta?.kind === "ask" || m.meta?.kind === "ui" ? folded?.byAsk.get(m.id) : undefined}
                      adjacentQuestIdsKey={renderedQuestIdsKey}
                      cardAnswer={m.meta?.kind === "ui" ? cardAnswers.get(m.id) : undefined}
                      meId={meId}
                      ownsAgent={ownsAgent}
                      accessUse={access.use}
                      accessManage={access.manage}
                      canInstall={canInstall}
                      tab={tab === "aside" ? "aside" : "talk"}
                      handles={handles}
                      mentionCandidates={mentionCandidates}
                      localPathAgent={localPathAgent}
                      runCommand={runCommand}
                      handlers={rowHandlers}
                    />
                  );
                });
                return rows;
              })()}
              <LiveDraftRow
                agent={agent}
                surface={tab === "aside" ? "aside" : "main"}
                enabled={ownsAgent && !viewingHistory && (tab === "talk" || tab === "aside")}
                persistedRunIds={persistedRunIds}
                previousCreatedAt={visible[visible.length - 1]?.created_at}
                handles={handles}
                onOpenAgent={onOpenAgent}
                localPathAgent={localPathAgent}
                liveText={liveText}
                progress={progress}
              />
              {tab === "talk" && !viewingHistory && outgoing && (() => {
                const last = visible[visible.length - 1];
                const grouped = !!last && last.agent_id === agent.id && !["quest", "shell", "reset"].includes(last.meta?.kind ?? "") && !startsGroup({ author_kind: "user", author_user_id: meId ?? null, author_agent_id: null, created_at: outgoing.at }, last);
                return (
                  <div className={cn("group relative flex flex-col items-end text-w-base leading-relaxed", grouped ? "mt-1" : "mt-3", MSG_SEND)}>
                    {!grouped && (
                      <p className="mb-1 flex flex-wrap items-baseline justify-end gap-x-2 text-w-sm">
                        <MessageStamp createdAt={outgoing.at} />
                      </p>
                    )}
                    <div className="relative w-fit min-w-0 max-w-[min(85%,56rem)] rounded-xl rounded-tr-sm border border-w-teal/25 bg-w-aqua/45 px-3.5 py-2">
                      <Shimmer className="pointer-events-none absolute bottom-1.5 right-full mr-2 whitespace-nowrap text-w-2xs">{outgoing.status ?? "Sending"}</Shimmer>
                      {outgoing.text && <RichText text={outgoing.text} handles={handles} onOpenAgent={onOpenAgent} className="text-w-text" />}
                      <AttachmentGrid items={outgoing.attachments ?? []} />
                    </div>
                  </div>
                );
              })()}
              {!viewingHistory && !liveDraftRunId && liveText && <TypingBubble key="live" agent={agent} text={liveText} progress={tab === "talk" && agent.status === "thinking" ? progress : undefined} onOpenAgent={onOpenAgent} />}
              <div ref={endRef} />
            </div>
          ) : tab === "aside" ? (
            <p className="text-w-md leading-relaxed text-w-text2">
              {`Ask ${agent.name} something on the side. A copy of their memory answers, and whatever they are working on keeps going.`}
            </p>
          ) : access.use && historyFor !== agent.id ? (
            <div className="mt-auto">
              <ChatSkeleton rows={4} label="Loading the conversation" />
            </div>
          ) : null}
          {!visible.length && tab === "talk" && access.use && historyFor === agent.id && !outgoing && !waiting && (
            <ChatStart
              icon={ChatCircleDots}
              title={`Start talking with ${agent.name}`}
              description={isMain ? `${agent.name} is your main agent. Ask for anything and they hand work to the right agent.` : agent.expertise || `${agent.name} remembers what you talk about here and can take on tasks for you.`}
              greeting={`Hi ${agent.name}!`}
              starters={["What can you help me with?", "What are you working on?"]}
              disabled={busy}
              onSend={(text) => void composerApiRef.current?.sendPreset(text)}
            />
          )}
        </div>
        {tab === "talk" && ownsAgent && openAnchors.length > 0 && (
          <ChatAnchorMinimap
            anchors={openAnchors}
            tags={inputTags}
            loadedMessageIds={messageIds}
            scrollContainer={chatBody}
            activeId={highlighted ?? activeAnchorId}
            onJump={jumpToAnchor}
            onQuote={quoteAnchor}
            onDismiss={dismissAnchor}
          />
        )}
        {tab === "talk" && undoDismiss && (
          <ChatAnchorUndoToast
            label={undoDismiss.label}
            onUndo={undoDismissInputAnchor}
            onClose={() => setUndoDismiss(null)}
          />
        )}
        {(visible.length > 0 || (tab === "talk" && !viewingHistory && (outgoing || waiting))) && (
          <>
            <DayPill endRef={endRef} />
            {!viewingHistory && <NewMessagesPill show={follow.unseen} away={follow.away} onClick={follow.jump} />}
          </>
        )}
      </div>

      {tab === "talk" && viewingHistory && (
        <div
          role="status"
          data-history-window-bar=""
          className="mx-3 mb-1.5 flex items-center justify-between gap-2 rounded-lg border border-w-line2 bg-w-paper/95 px-3 py-1.5 text-w-xs text-w-text2 shadow-xs @lg:mx-5"
        >
          <span className="truncate font-medium text-w-text2">Viewing older messages</span>
          <button
            type="button"
            onClick={jumpToLatest}
            className={cn(
              "inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-0.5 text-w-xs font-semibold text-w-strong transition-colors duration-150 ease-w-out hover:bg-w-sand motion-reduce:transition-none",
              FOCUS,
            )}
          >
            <ArrowDown size={12} weight="bold" />
            Jump to latest
          </button>
        </div>
      )}

      {docked && !viewingHistory && (
        <NeedsYouDock
          items={needsYou}
          cursor={cursor}
          tags={inputTags}
          open={dockOpen}
          onOpenChange={setDockOpen}
          onAnswer={(item, text) => rowHandlers.onAnswerWithPending(item.id, text)}
          onReply={(item) => quoteForInput(item.id, item.body, item.label)}
          onJump={(item) => jumpToQuestion(item.id)}
          onDismiss={(item) => dismissInputAnchor(item.id, item.label)}
          onDismissAll={() => dismissAllInputAnchors(null)}
          onDismissOlder={(ids) => dismissOlderInputAnchors(openAnchors.filter((anchor) => ids.includes(anchor.id)))}
          onManageTags={openInputTagsSettings}
        />
      )}
      <AnimatePresence initial={false}>
        {nextFor && (
          <NextStepChips
            key={nextFor.id}
            options={(nextFor.meta?.next ?? []).slice(0, 3)}
            disabled={busy}
            onPick={(option) => void sendNext(option, nextFor.needs_input && !nextFor.input_resolved_at ? nextFor.id : undefined)}
            onHide={() => setHiddenNextFor(nextFor.id)}
          />
        )}
      </AnimatePresence>
      <AgentComposer
        composerApiRef={composerApiRef}
        answerTo={answerTo}
        agent={agent}
        agents={agents}
        meId={meId}
        ownsAgent={ownsAgent}
        accessUse={access.use}
        accessManage={access.manage}
        compact={compact}
        tab={tab}
        attach={attach}
        injected={injected}
        busy={busy}
        replying={replying || starting}
        hasQueued={lastQueuedId !== undefined}
        stopping={stopping}
        onStop={stopReply}
        error={error}
        retryable={retryable}
        turnOptions={turn.options}
        turnEffective={turn.effective}
        onTurnChange={turn.update}
        onAgentUpdated={onAgentUpdated}
        onAside={onAside}
        onVoiceSent={onVoiceSent}
        onEnsureTalkOrAside={ensureTalkOrAside}
        onBusyChange={setBusy}
        onErrorChange={setError}
        onRetryableChange={setRetryable}
        onAskingChange={setAsking}
        onOutgoingChange={setOutgoing}
        onPrepareSend={onPrepareSend}
        onCancelWaiting={onCancelWaiting}
        onMessageSent={onMessageSent}
      />
      <AnimatePresence initial={false}>
        {thread && tab === "talk" && access.use && (
          <AgentThreadView
            key="thread"
            agent={agent}
            agents={agents}
            meId={meId}
            thread={thread}
            canPost={access.use}
            ownsAgent={ownsAgent}
            turnEffective={turn.effective}
            handles={handles}
            runCommand={runCommand}
            messageFocus={messageFocus}
            visible={active && tab === "talk"}
            dock={{
              source: { kind: "thread", scope: "agent", scopeId: agent.id, rootId: thread, title: `Thread · ${agent.name}` },
              onDocked: () => {
                setThread(null);
                onClearMessageFocus?.();
              },
            }}
            onOpenAgent={onOpenAgent}
            onVoiceSent={onVoiceSent}
            onRefreshMessages={refreshMessages}
            onClose={() => {
              setThread(null);
              onClearMessageFocus?.();
            }}
            className="absolute inset-0 z-20 @3xl:left-auto @3xl:w-104 @3xl:border-l-2 @3xl:border-w-line @3xl:shadow-[-8px_0_24px_rgb(var(--w-ink)/0.12)]"
          />
        )}
      </AnimatePresence>
    </div>
    </ChatPresenceContext.Provider>
  );
});
