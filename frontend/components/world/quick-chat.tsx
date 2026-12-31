"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { BookmarkSimple, CaretDown, Lightning, Phone, Plus, TerminalWindow, User, X } from "@phosphor-icons/react";
import { createRetainedCache } from "@/lib/agent-chat";
import type { NavigationRequest } from "@/lib/exact-world-navigation";
import { cn } from "@/lib/utils";
import { QUICK_KEEP, QUICK_SKIP, tradeFor, WorldApiError, worldApi, type AgentMessage, type QuickBrief, type QuickChat, type WorldAgent, type WorldEvent } from "@/lib/world";
import { runtimeName } from "@/lib/model-names";
import { latestOnly, startRechecks } from "@/lib/latest";
import { chatWaiting } from "@/lib/thread-wait";
import { AgentFace, PersonAvatar, portraitOf, useArtVersion } from "./channel-ui";
import { AsideControls, useAsideChoice, useComposerFocus, useConversationReveal, AskChoices, AttachButton, AttachmentGrid, DropHint, NewMessagesPill, PendingStrip, RichText, SendButton, useAgentHandles, useAttachments, useFollowBottom, useRefetchOnResume } from "./chat-kit";
import { useDraft } from "./drafts";
import { CollapsibleContent, WSelect } from "./controls";
import { SearchPicker } from "./search-picker";
import { MESSAGE_ROW_BODY_PAD, MessageAuthor, MessageRow, useFreshMessages } from "./message-row";
import { AuthorProfilePopover, ChatPresenceContext, type ProfileSubject } from "./profile-card";
import { PaneResizer, usePaneWidth } from "./pane-resizer";
import { useEscape } from "./panels";
import { QuotedBlock, QuotePreview, quoteProps, useQuote, type MessageQuote } from "./quote";
import { RelativeTime } from "./relative-time";
import { InlineError } from "./error-ui";
import { EmptyStage, EmptyState, GHOST_ICON_BTN, SidebarEdgeToggle, WindowHeader, ListEmpty } from "./settings-shell";
import { BTN_SECONDARY_SM, CHAT_CARD, CHAT_CARD_ICON, CHAT_CARD_TEXT, CHAT_CARD_TITLE, CHUNKY, FOCUS, NAV_GLIDE, NAV_OFF, NAV_ON, NAV_PILL, PILL_INFO, PILL_NEUTRAL, SIDEBAR, SIDEBAR_BAR, VIEW_BAR, WINDOW } from "./styles";
import { ChatSkeleton } from "./skeleton";
import { attachesByDefault } from "@/lib/terminal-context";
import { ChatStart } from "./chat-start";
import Glide from "./glide";
import { buildMentionCandidates, useMentionPicker } from "./mention-picker";
import { OutcomeNote, MidReplyHint, StoppedNote } from "./stop-reply";
import { SpokenMark, VoiceField } from "./voice-ui";
import { AgentStatus, JobList, Shimmer } from "./work-ui";
import { LocalPathContext } from "./local-path";
import { RunCommandContext, useRunCommand, type RunCommand } from "./run-command";
import { settleCompletedRunsByIds, stableMessageKey, useLiveChatDraft, wasRunStreamed, type LiveChatDraft } from "@/lib/live-stream";
import { LiveThinkingBlock, SettledThinkingDisclosure, useChatThinkingPref } from "./live-thinking";
import { failureOutcome, STOPPED } from "@/lib/reply-outcome";
import { ThoughtMatrix } from "./thought-matrix";

const CHATS = createRetainedCache<QuickChat>(8, 6 * 1024 * 1024);
let LIST: QuickBrief[] | null = null;

export const QUICK_CHAT_EVENT = "world:open-quick";

const NEW_CHAT = "new";

const NO_ESCAPE = () => {};

export function openQuickChat(detail: { agentId?: string; sessionId?: string } = {}) {
  window.dispatchEvent(new CustomEvent(QUICK_CHAT_EVENT, { detail }));
}

export function QuickChatWindow({
  agents,
  mentionAgents,
  mainAgentId,
  meId,
  initialAgentId,
  initialSessionId,
  onOpenAgent,
  onBeginNavigation,
  onNavigate,
  onClose,
  call,
  onCall,
  onHangUp,
  onCallSlot,
  embedded = false,
  pane = false,
  attach,
}: {
  embedded?: boolean;
  pane?: boolean;
  attach?: { on: string; off: string; read: () => MessageQuote | null };
  agents: WorldAgent[];
  mentionAgents?: WorldAgent[];
  mainAgentId: string | null;
  meId: string | null;
  initialAgentId?: string | null;
  initialSessionId?: string | null;
  onOpenAgent: (id: string) => void;
  onBeginNavigation: () => NavigationRequest;
  onNavigate: (select: () => void, request?: NavigationRequest) => void;
  onClose: () => void;
  call: { quickId: string | null; minimised: boolean };
  onCall: (agentId: string, sessionId: string) => void;
  onHangUp: () => void;
  onCallSlot: (el: HTMLElement, on: boolean) => void;
}) {
  useEscape(embedded || pane ? NO_ESCAPE : onClose);
  const [agentId, setAgentId] = useState(() => initialAgentId ?? mainAgentId ?? agents[0]?.id ?? "");
  const [sessionId, setSessionId] = useState<string | null>(initialSessionId ?? null);
  useEffect(() => {
    if (initialAgentId) setAgentId(initialAgentId);
  }, [initialAgentId]);
  useEffect(() => {
    if (initialSessionId) setSessionId(initialSessionId);
  }, [initialSessionId]);
  const [list, setList] = useState<QuickBrief[] | null>(LIST);
  const [chat, setChat] = useState<QuickChat | null>(() => (initialSessionId ? CHATS.get(initialSessionId) ?? null : null));
  const [loadFailed, setLoadFailed] = useState(false);
  const sessionRef = useRef(sessionId);
  sessionRef.current = sessionId;
  const reads = useRef(latestOnly());
  const listPane = usePaneWidth("quick.list", 16, 13, 28);
  const [listHidden, setListHidden] = useState(() => {
    if (typeof window === "undefined") return true;
    try {
      return window.localStorage.getItem("world.quick.list") !== "shown";
    } catch {
      return true;
    }
  });
  const [listMoving, setListMoving] = useState(false);
  const listMoveTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (listMoveTimer.current) window.clearTimeout(listMoveTimer.current);
  }, []);
  const toggleList = () => {
    setListMoving(true);
    if (listMoveTimer.current) window.clearTimeout(listMoveTimer.current);
    listMoveTimer.current = window.setTimeout(() => setListMoving(false), 360);
    if (listHidden) listPane.set(null);
    setListHidden((hidden) => {
      try {
        window.localStorage.setItem("world.quick.list", hidden ? "shown" : "hidden");
      } catch {}
      return !hidden;
    });
  };
  const handles = useAgentHandles(agents);

  const loadList = useCallback(() => {
    void worldApi
      .quickList()
      .then((next) => {
        LIST = next;
        setList(next);
      })
      .catch(() => setList((cur) => cur ?? []));
  }, []);

  const loadChat = useCallback((id: string) => {
    const latest = reads.current.begin();
    void worldApi
      .quickRead(id)
      .then((next) => {
        if (!latest()) return;
        CHATS.set(id, next);
        if (sessionRef.current === id) {
          setChat(next);
          setLoadFailed(false);
        }
        const settledRunIds = next.messages.map((m) => m.run_id).filter((runId): runId is string => Boolean(runId));
        if (settledRunIds.length > 0) settleCompletedRunsByIds(settledRunIds, { agentId: next.agent_id, quickSessionId: id, surface: "quick" });
      })
      .catch(() => {
        if (latest() && sessionRef.current === id) setLoadFailed(true);
      });
  }, []);

  useEffect(() => loadList(), [loadList]);

  useEffect(() => {
    setLoadFailed(false);
    if (!sessionId) {
      setChat(null);
      return;
    }
    setChat(CHATS.get(sessionId) ?? null);
    loadChat(sessionId);
  }, [sessionId, loadChat]);

  useEffect(() => {
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      const quick = typeof ev.payload?.quick_session_id === "string" ? ev.payload.quick_session_id : null;
      const current = sessionRef.current;
      if (quick) loadList();
      if (current && (quick === current || (ev.session_id === current && ev.type.startsWith("run.")))) loadChat(current);
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [loadList, loadChat]);

  useRefetchOnResume(() => {
    loadList();
    if (sessionRef.current) loadChat(sessionRef.current);
  });

  const waiting = chatWaiting(chat?.busy);
  useEffect(() => {
    if (!sessionId || !waiting) return;
    return startRechecks(() => loadChat(sessionId));
  }, [sessionId, waiting, loadChat]);

  const chatAgent = agents.find((a) => a.id === (chat?.agent_id ?? agentId)) ?? null;
  const names = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);

  const leaveCallFor = (next: string | null) => {
    if (call.quickId && call.quickId !== next && !call.minimised) onHangUp();
  };

  const pickChat = (id: string) => {
    leaveCallFor(id);
    setSessionId(id);
  };

  const startNew = (id?: string) => {
    leaveCallFor(null);
    setSessionId(null);
    if (id) setAgentId(id);
  };

  const close = async (id: string) => {
    if (call.quickId === id) onHangUp();
    try {
      await worldApi.quickClose(id);
    } catch {
      return;
    }
    CHATS.delete(id);
    if (sessionRef.current === id) setSessionId(null);
    loadList();
  };

  useEffect(() => {
    if (chat?.status === "archived" && call.quickId === chat.id) onHangUp();
  }, [chat?.status, chat?.id, call.quickId, onHangUp]);

  const conversation = (
    <Conversation
      embedded={embedded}
      attach={attach}
      agents={agents}
      mainAgentId={mainAgentId}
      mentionAgents={mentionAgents ?? agents}
      agent={chatAgent}
      agentId={agentId}
      onPickAgent={(id) => onNavigate(() => setAgentId(id))}
      chat={sessionId ? chat : null}
      sessionId={sessionId}
      loadFailed={loadFailed}
      meId={meId}
      handles={handles}
      onOpenAgent={onOpenAgent}
      calling={call.quickId !== null && call.quickId === sessionId ? (call.minimised ? "away" : "here") : null}
      onCall={() => sessionId && chatAgent && onCall(chatAgent.id, sessionId)}
      onCallSlot={onCallSlot}
      onBeginNavigation={onBeginNavigation}
      onStarted={(id, first, request) => {
        if (first) {
          CHATS.set(id, { id, agent_id: agentId, title: null, backend: "", model: "", status: "active", thread_root: null, busy: true, messages: [first] });
        } else {
          CHATS.delete(id);
        }
        loadList();
        onNavigate(() => {
          setSessionId(id);
          if (first) setChat(CHATS.get(id) ?? null);
        }, request);
      }}
      onRefresh={() => sessionId && loadChat(sessionId)}
      onNew={() => onNavigate(() => startNew())}
      onCloseChat={sessionId ? () => void close(sessionId) : undefined}
    />
  );

  if (embedded) {
    const mine = (list ?? []).filter((q) => q.agent_id === agentId);
    const activeCanCall = !!sessionId && !!chat && chat.status !== "archived" && !chat.thread_root && !!chatAgent && call.quickId !== sessionId;
    const switcher = mine.length > 0 || !!sessionId;
    return (
      <section aria-label="Quick chat" className="flex min-h-0 flex-1 flex-col @container/quick">
        {switcher && <div className={cn(VIEW_BAR, "justify-between bg-w-paper/60 @lg/quick:px-5")}>
          <div className="flex min-w-0 flex-1 items-center gap-1.5">
            <WSelect
              size="sm"
              ariaLabel="Quick chat"
              value={sessionId ?? NEW_CHAT}
              onChange={(value) => onNavigate(() => (value === NEW_CHAT ? startNew() : pickChat(value)))}
              className="w-auto min-w-42 max-w-[min(22rem,100%)]"
              options={[{ value: NEW_CHAT, label: "New quick chat" }, ...mine.map((q) => ({ value: q.id, label: q.title || "Quick chat", hint: q.busy ? "thinking" : undefined }))]}
            />
            {sessionId && (
              <button
                type="button"
                onClick={() => onNavigate(() => startNew())}
                aria-label="New quick chat"
                className={cn(BTN_SECONDARY_SM, "w-7 shrink-0 px-0 @md/quick:w-auto @md/quick:px-2.5")}
                title="Start a fresh quick chat"
              >
                <Plus size={12} weight="bold" />
                <span className="sr-only @md/quick:not-sr-only">New</span>
              </button>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {activeCanCall && chatAgent && (
              <button
                type="button"
                onClick={() => onCall(chatAgent.id, sessionId)}
                aria-label={`Call ${chatAgent.name} from this chat`}
                title="Call from this chat"
                className={cn(CHUNKY, "inline-flex h-8 w-8 items-center justify-center gap-1.5 rounded-md bg-w-teal px-0 text-w-xs font-semibold text-w-strong hover:bg-w-teal2 @sm/quick:w-auto @sm/quick:px-2.5 touch:h-10")}
              >
                <Phone size={13} weight="bold" />
                <span className="sr-only @sm/quick:not-sr-only">Call</span>
              </button>
            )}
            {sessionId && (
              <button
                type="button"
                onClick={() => void close(sessionId)}
                aria-label="Close this quick chat"
                title="Close this quick chat"
                className="grid h-8 w-8 shrink-0 place-items-center rounded-md text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong"
              >
                <X size={13} weight="bold" />
              </button>
            )}
          </div>
        </div>}
        {conversation}
      </section>
    );
  }

  return (
    <div role={pane ? "region" : "dialog"} aria-modal={pane ? undefined : true} aria-label="Quick chat" className={cn(WINDOW, pane && "rounded-none border-0 shadow-none ring-0", "@container pointer-events-auto flex h-full w-full flex-col overflow-hidden")}>
      <WindowHeader
        title="Quick chat"
        icon={Lightning}
        className="group-data-tabs/app:hidden"
        subtitle="Talk with an agent's memory on the side. Their work carries on, and nothing is kept unless you say so."
        onClose={onClose}
      />
      <div className="relative flex min-h-0 flex-1 flex-row">
        {!listHidden && (
          <div
            aria-hidden
            onClick={toggleList}
            className="absolute inset-0 z-10 animate-w-fade bg-w-scrim/30 @2xl:hidden"
          />
        )}
        <div
          style={listPane.style}
          className={cn(
            "absolute inset-y-0 left-0 z-20 flex min-h-0 shrink-0 @2xl:relative @2xl:inset-auto @2xl:z-auto",
            listMoving && "transition-[transform,translate,scale,rotate,width,min-width,opacity,visibility] duration-300 ease-w-drawer motion-reduce:transition-none",
            listHidden
              ? "w-[min(16rem,82cqw)] -translate-x-full @2xl:invisible @2xl:w-0! @2xl:min-w-0! @2xl:translate-x-0 @2xl:opacity-0"
              : cn(
                  "w-[min(16rem,82cqw)] translate-x-0 @2xl:translate-x-0",
                  listPane.custom ? "@2xl:w-(--pane-w)" : "@2xl:w-64",
                ),
          )}
        >
        <div
          aria-hidden={listHidden || undefined}
          className={cn(
            "flex h-full w-full min-w-0 flex-1 flex-col overflow-hidden border-r border-w-line shadow-[8px_0_24px_-12px_rgb(0_0_0/0.3)] @2xl:shadow-none *:min-w-56",
            listMoving && "transition-[opacity,visibility,border-color] duration-300 ease-w-drawer motion-reduce:transition-none",
            listHidden && "invisible border-r-transparent opacity-0",
            SIDEBAR,
          )}
        >
          <div className={cn(SIDEBAR_BAR, "px-2")}>
            <button type="button" onClick={() => onNavigate(() => startNew())} className={cn("relative flex h-8 w-full items-center gap-2 rounded-lg px-2.5 text-left text-w-sm font-semibold transition-colors", sessionId === null ? NAV_ON : NAV_OFF)}>
              <Plus size={14} weight="bold" />
              New chat
            </button>
          </div>
          <ul className={cn("relative flex-1 space-y-0.5 overflow-y-auto px-2 pb-2 pt-1", NAV_GLIDE)}>
            <Glide hover=".nav-off" className={NAV_PILL} />
            {list === null && (
              <li className="px-3 py-3 text-w-sm">
                <Shimmer>Loading chats</Shimmer>
              </li>
            )}
            {list?.length === 0 && <ListEmpty as="li">Your quick chats show up here. Each one is a side conversation that borrows an agent&apos;s memory.</ListEmpty>}
            {list?.map((q) => {
              const a = names.get(q.agent_id);
              return (
                <li key={q.id} className="group relative">
                  <button
                    type="button"
                    onClick={() => onNavigate(() => pickChat(q.id))}
                    className={cn("relative z-1 w-full rounded-lg px-2.5 py-2 pr-8 text-left text-w-sm transition-colors", sessionId === q.id ? NAV_ON : NAV_OFF)}
                  >
                    <span className="block truncate font-semibold text-w-strong">{q.title || "Quick chat"}</span>
                    <span className="mt-0.5 flex min-w-0 items-center gap-1.5 text-w-xs font-normal text-w-muted">
                      {a && <AgentFace agent={a} size={14} />}
                      <span className="truncate">{a?.name ?? "Agent"}</span>
                      <span aria-hidden>·</span>
                      {q.busy ? <Shimmer className="shrink-0">thinking</Shimmer> : <RelativeTime at={q.updated_at} className="shrink-0" />}
                    </span>
                  </button>
                  <button
                    type="button"
                    onClick={() => void close(q.id)}
                    aria-label={`Close ${q.title || "this chat"}`}
                    className="absolute right-1.5 top-2 grid h-6 w-6 place-items-center rounded-md text-w-muted opacity-0 transition-opacity hover:bg-w-paper hover:text-w-text focus-visible:opacity-100 group-hover:opacity-100 touch:h-9 touch:w-9"
                  >
                    <X size={12} weight="bold" />
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
        {!listHidden && <PaneResizer pane={listPane} edge="right" label="Resize the chat list" className="hidden @2xl:block" onCollapse={toggleList} />}
        <SidebarEdgeToggle
          open={!listHidden}
          onToggle={toggleList}
          showLabel="Show your quick chats"
          hideLabel="Hide your quick chats"
        />
        </div>
        {conversation}
      </div>
    </div>
  );
}

function Conversation({
  embedded = false,
  agents,
  mainAgentId,
  mentionAgents,
  agent,
  agentId,
  onPickAgent,
  chat,
  sessionId,
  loadFailed,
  meId,
  handles,
  onOpenAgent,
  calling,
  onCall,
  onCallSlot,
  onBeginNavigation,
  onStarted,
  onRefresh,
  onNew,
  onCloseChat,
  attach,
}: {
  embedded?: boolean;
  agents: WorldAgent[];
  mainAgentId?: string | null;
  mentionAgents: WorldAgent[];
  agent: WorldAgent | null;
  agentId: string;
  onPickAgent: (id: string) => void;
  chat: QuickChat | null;
  sessionId: string | null;
  loadFailed: boolean;
  meId: string | null;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  calling: "here" | "away" | null;
  onCall: () => void;
  onCallSlot: (el: HTMLElement, on: boolean) => void;
  onBeginNavigation: () => NavigationRequest;
  onStarted: (id: string, first: AgentMessage | null, request: NavigationRequest) => void;
  onRefresh: () => void;
  onNew: () => void;
  onCloseChat?: () => void;
  attach?: { on: string; off: string; read: () => MessageQuote | null };
}) {
  const [draft, setDraft] = useDraft(`quick:${sessionId ?? `new:${agentId}`}`);
  const [sending, setSending] = useState(false);
  const [dictated, setDictated] = useState(false);
  const [quote, setQuote] = useQuote(sessionId ? `quick:${sessionId}` : null);
  const [attachChoice, setAttachChoice] = useState<boolean | null>(null);
  const attachOn = attachChoice ?? attachesByDefault(agent?.owner_user_id, meId);
  const asideChoice = useAsideChoice(agent);
  const [optimistic, setOptimistic] = useState<AgentMessage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [answering, setAnswering] = useState<Set<string>>(new Set());
  const rootRef = useRef<HTMLDivElement>(null);
  const composerBoxRef = useRef<HTMLDivElement>(null);
  const composerFocus = useComposerFocus(composerBoxRef);
  const inputRef = useRef<HTMLElement | null>(null);
  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(mentionAgents.map((a) => [a.id, portraitOf(a)])), [mentionAgents, artVersion]);
  const candidates = useMemo(
    () => buildMentionCandidates({ agents: mentionAgents, meId, portraits }),
    [mentionAgents, meId, portraits],
  );
  const picker = useMentionPicker({ value: draft, onChange: setDraft, inputRef, candidates });
  const endRef = useRef<HTMLDivElement>(null);
  const files = useAttachments();
  const clearFilesRef = useRef(files.clear);
  clearFilesRef.current = files.clear;
  const prevSessionRef = useRef<string | null>(sessionId);
  useEffect(() => {
    if (prevSessionRef.current !== null && prevSessionRef.current !== sessionId) {
      clearFilesRef.current();
    }
    prevSessionRef.current = sessionId;
    setError(null);
    setDictated(false);
    setOptimistic(null);
    setAnswering(new Set());
  }, [sessionId, agentId]);
  const persistedMessages = useMemo(() => (chat?.messages ?? []).filter((m) => !(m.author_kind === "user" && (m.meta?.answers || m.meta?.voice_request))), [chat]);
  const messages = useMemo(() => {
    if (!optimistic) return persistedMessages;
    const optIds = (optimistic.meta?.attachments ?? []).map((a) => a.id).join(",");
    const matched = persistedMessages.some(
      (m) =>
        m.id === optimistic.id ||
        (m.author_kind === "user" &&
          m.body === optimistic.body &&
          (m.meta?.attachments ?? []).map((a) => a.id).join(",") === optIds &&
          m.created_at >= optimistic.created_at),
    );
    return matched ? persistedMessages : [...persistedMessages, optimistic];
  }, [persistedMessages, optimistic]);
  const persistedRunIds = useMemo(
    () => new Set(messages.filter((m) => m.author_kind === "agent" && m.run_id).map((m) => m.run_id as string)),
    [messages],
  );
  const ownsAgent = !!agent && !!meId && agent.owner_user_id === meId;
  const [showAllThinking] = useChatThinkingPref();
  const lastAgentMessageId = useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      if (messages[i].author_kind === "agent" && messages[i].run_id) return messages[i].id;
    }
    return null;
  }, [messages]);
  const liveDraft = useLiveChatDraft(ownsAgent && sessionId ? agent.id : "", {
    surface: "quick",
    quickSessionId: sessionId,
    persistedRunIds,
  });
  const freshMessage = useFreshMessages(
    sessionId ?? `new:${agentId}`,
    messages.map((m) => m.id),
    (id) => {
      const m = messages.find((x) => x.id === id);
      return !!m && m.author_kind === "agent" && wasRunStreamed(m.run_id);
    },
  );
  const slotEl = useRef<HTMLElement | null>(null);
  const callSlotRef = useCallback(
    (el: HTMLDivElement | null) => {
      if (el) {
        slotEl.current = el;
        onCallSlot(el, true);
      } else if (slotEl.current) {
        onCallSlot(slotEl.current, false);
        slotEl.current = null;
      }
    },
    [onCallSlot],
  );
  const canCall = !!sessionId && !!chat && chat.status !== "archived" && !chat.thread_root && !!agent && calling !== "here";
  const last = messages[messages.length - 1];
  const followSignal = liveDraft ? `${liveDraft.runId}:${liveDraft.text.length}:${liveDraft.thinking?.text.length ?? 0}` : last?.id;
  const follow = useFollowBottom(endRef, followSignal, sessionId);
  const threadBody = useRef<HTMLDivElement>(null);
  useConversationReveal(sessionId ?? `new:${agentId}`, !sessionId || chat?.id === sessionId, threadBody);
  const runner = useRunCommand(agent, meId, { where: agent ? (agent.runner_name ? `on ${agent.runner_name}, output goes to ${agent.name}'s main chat` : `on ${agent.name}'s device, output goes to its main chat`) : undefined });
  const thinking = chatWaiting(chat?.busy);

  const send = async (raw: string, fromDraft: boolean) => {
    const text = raw.trim();
    if ((!text && files.ready.length === 0) || sending || files.uploading || !agentId) return;
    setSending(true);
    setError(null);
    const quoted = quote ?? (attach && attachOn ? attach.read() : null);
    const attached = files.pending.flatMap((p) => (p.attachment ? [p.attachment] : []));
    const pending: AgentMessage = {
      id: `pending:${Date.now()}`,
      agent_id: agentId,
      session_id: sessionId,
      session_role: "quick",
      author_kind: "user",
      author_user_id: meId,
      author_agent_id: null,
      body: text,
      run_id: null,
      created_at: new Date().toISOString(),
      meta: {
        ...(quoted ? { quote: quoted } : {}),
        ...(dictated ? { spoken: true } : {}),
        ...(attached.length ? { attachments: attached } : {}),
      },
    };
    setOptimistic(pending);
    if (fromDraft) setDraft("");
    follow.stick();
    try {
      if (sessionId) {
        const sent = await worldApi.quickSend(sessionId, { text, attachments: files.ready, spoken: dictated || undefined, quote: quoted });
        setOptimistic(sent.message);
        onRefresh();
      } else {
        const request = onBeginNavigation();
        const started = await worldApi.quickStart(agentId, {
          text,
          attachments: files.ready,
          spoken: dictated || undefined,
          cli: asideChoice.effective?.cli,
          model: asideChoice.effective?.model,
          effort: asideChoice.effective?.effort,
          quote: quoted,
        });
        setOptimistic((cur) => (cur?.id === pending.id ? null : cur));
        onStarted(started.session_id, started.message, request);
      }
      files.clear();
      setDictated(false);
      setQuote(null);
    } catch (err) {
      setOptimistic((cur) => (cur?.id === pending.id ? null : cur));
      setDraft(fromDraft ? text : draft);
      setError(err instanceof WorldApiError ? err.message : "Not sent. Your message is back in the box, try again.");
    } finally {
      setSending(false);
    }
  };

  const replying = !!sessionId && ownsAgent && thinking;
  const [stopping, setStopping] = useState(false);
  const stopReply = async () => {
    if (!sessionId || !agent || stopping) return;
    setStopping(true);
    setError(null);
    try {
      await worldApi.stopReply(agent.id, { session_id: sessionId });
      onRefresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not stop the reply. Try again.");
    } finally {
      setStopping(false);
    }
  };
  const sendRef = useRef(send);
  sendRef.current = send;
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const stopAndSend = async () => {
    await stopReply();
    await sendRef.current(draftRef.current, true);
  };
  const empty = !draft.trim() && files.pending.length === 0;
  const retryText = (() => {
    if (!ownsAgent || replying || stopping || sending || !(last?.meta?.stopped || last?.meta?.failed)) return null;
    const asked = messages.findLast((m) => m.author_kind === "user" && m.author_user_id === meId);
    return asked?.body && !asked.meta?.attachments?.length ? asked.body : null;
  })();

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    void send(draft, true);
  };

  const answer = async (card: AgentMessage, choice: string) => {
    if (!sessionId || answering.has(card.id)) return;
    setAnswering((cur) => new Set(cur).add(card.id));
    setError(null);
    try {
      await worldApi.quickSend(sessionId, { text: choice, answers: card.id });
      onRefresh();
    } catch (err) {
      setError(err instanceof WorldApiError ? err.message : "Could not save that. Try again.");
      setAnswering((cur) => {
        const next = new Set(cur);
        next.delete(card.id);
        return next;
      });
    }
  };

  const name = agent?.name ?? "your agent";

  const agentPickerGroups = useMemo(
    () => [
      {
        value: "agents",
        items: agents.map((a) => ({
          value: a.id,
          title: a.name,
          detail: runtimeName(a.cli, a.model),
          hint: a.id === mainAgentId ? "Main" : undefined,
          search: `${a.name} ${a.slug ?? ""}`,
          icon: <AgentFace agent={a} size={22} soft rounded="rounded-md" />,
        })),
      },
    ],
    [agents, mainAgentId],
  );
  const presence = useMemo(() => ({ sideAgentId: agent?.id ?? null }), [agent?.id]);

  return (
    <ChatPresenceContext.Provider value={presence}>
    <div ref={rootRef} className="@container flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden [@media(max-height:500px)]:overflow-y-auto" {...(chat?.status === "archived" ? {} : files.dropProps)}>
      {!embedded && agent && (
        <div className={cn(VIEW_BAR, "bg-w-paper @lg:px-5")}>
          <div className="flex min-h-8 min-w-0 flex-1 items-center gap-2">
            {!sessionId && agents.length > 1 ? (
              <SearchPicker
                align="start"
                width="menu"
                ariaLabel="Agent for this chat"
                searchLabel="Switch agent..."
                emptyMessage="No agents available."
                noMatchesMessage="No matching agents."
                currentValue={agentId}
                onSelect={onPickAgent}
                groups={agentPickerGroups}
                trigger={
                  <button
                    type="button"
                    aria-label={`Agent: ${name}. Switch agent`}
                    className={cn(
                      "group/pick inline-flex h-8 min-w-0 max-w-[min(14rem,100%)] shrink-0 items-center gap-2 rounded-lg border border-w-line2 bg-w-card/85 pl-1.5 pr-2 text-left text-w-sm font-semibold text-w-strong shadow-[0_1px_0_rgb(var(--w-ink)/0.06)] transition-[background-color,border-color,color,box-shadow] duration-150 ease-w-out hover:border-w-ink/45 hover:bg-w-sand/75 data-[state=open]:border-w-teal data-[state=open]:bg-w-paper data-[state=open]:ring-1 data-[state=open]:ring-w-teal/25 touch:h-10",
                      FOCUS,
                      "focus-visible:ring-offset-0",
                    )}
                  >
                    <AgentFace agent={agent} size={20} soft rounded="rounded-md" />
                    <span className="min-w-0 truncate leading-none">{name}</span>
                    <CaretDown size={12} weight="bold" aria-hidden className="shrink-0 text-w-muted transition-[transform,rotate,color] duration-200 ease-w-out group-hover/pick:text-w-strong group-data-[state=open]:rotate-180 motion-reduce:transition-none" />
                  </button>
                }
              />
            ) : (
              <button
                type="button"
                onClick={() => onOpenAgent(agent.id)}
                className={cn("inline-flex h-8 min-w-0 shrink-0 items-center gap-2 rounded-lg px-1.5 text-left transition-colors hover:bg-w-sand/75", FOCUS, "focus-visible:ring-offset-0")}
              >
                <AgentFace agent={agent} size={22} soft rounded="rounded-md" />
                <span className="max-w-36 truncate text-w-sm font-semibold leading-none text-w-strong">{name}</span>
              </button>
            )}
            <div key={agent.id} className="flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden whitespace-nowrap text-w-xs text-w-muted motion-safe:animate-w-fade">
              {chat?.title ? (
                <span className="hidden min-w-0 truncate text-w-sm text-w-text2 @md:inline">{chat.title}</span>
              ) : (
                <>
                  <span className="hidden shrink-0 @md:inline"><AgentStatus agent={agent} detail={false} /></span>
                  <span aria-hidden className="hidden shrink-0 @lg:inline">·</span>
                  <span className="hidden min-w-0 truncate @lg:inline">{runtimeName(chat?.backend ?? agent.cli, chat?.model ?? agent.model)}</span>
                </>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-1">
              {canCall && (
                <button
                  type="button"
                  onClick={onCall}
                  aria-label={calling === "away" ? `Back to the call with ${name}` : `Call ${name} from this chat`}
                  title={calling === "away" ? "Back to the call" : "Call from this chat"}
                  className={cn(CHUNKY, "grid h-8 w-8 shrink-0 place-items-center bg-w-teal text-w-strong hover:bg-w-teal2")}
                >
                  <Phone size={15} weight="bold" />
                </button>
              )}
              {sessionId && (
                <button type="button" onClick={onNew} aria-label="New quick chat" title="New quick chat" className={cn(GHOST_ICON_BTN, "h-8! w-8!")}>
                  <Plus size={16} weight="bold" />
                </button>
              )}
              {onCloseChat && (
                <button type="button" onClick={onCloseChat} aria-label="Close this quick chat" title="Close this quick chat" className={cn(GHOST_ICON_BTN, "h-8! w-8!")}>
                  <X size={16} weight="bold" />
                </button>
              )}
            </div>
          </div>
          <JobList
            agent={agent}
            trade={tradeFor(agent)}
            className="mt-1.5"
            onOpen={(job) => {
              if (job.task_id) window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: job.task_id, agentId: agent.id } }));
            }}
          />
        </div>
      )}
      {calling === "here" && <div ref={callSlotRef} className="shrink-0" />}
      <div className="relative flex min-h-0 flex-1 flex-col [@media(max-height:500px)]:min-h-24">
        <div
          key={sessionId ?? `new:${agentId}`}
          ref={threadBody}
          className="flex min-h-0 flex-1 flex-col overflow-y-auto pb-4 pt-3 mask-[linear-gradient(to_bottom,#000_calc(100%-1rem),transparent)] motion-safe:animate-w-fade"
        >
        {!sessionId && agent && messages.length === 0 && (
          <ChatStart
            icon={Lightning}
            title={`Quick chat with ${name}`}
            description={`Starts from ${name}'s memory while their work carries on. Nothing here is kept unless you tap Remember.`}
            starters={["What are you working on?", "Catch me up"]}
            disabled={sending || files.uploading}
            onSend={(text) => void send(text, false)}
          />
        )}
        {!sessionId && agents.length === 0 && (
          <EmptyStage>
            <EmptyState size="lg" icon={Lightning} title="No agents to chat with yet" description="Create an agent in Agents first, then come back here for a quick side conversation." docs={{ slug: "agents", label: "How agents work" }} />
          </EmptyStage>
        )}
        {sessionId && !chat && (
          loadFailed ? <p className="px-4 text-w-sm text-w-muted">Could not load this chat.</p> : <ChatSkeleton rows={3} label="Loading the chat" />
        )}
        {(() => {
          const seenRuns = new Set<string>();
          const rows = messages.map((m) => (
            <QuickRow
              key={stableMessageKey(m, seenRuns)}
              fresh={freshMessage(m.id)}
              message={m}
              sessionId={sessionId}
              agent={agent}
              meId={meId}
              showSettledThought={ownsAgent && m.author_kind === "agent" && Boolean(m.run_id) && (showAllThinking || m.id === lastAgentMessageId)}
              runner={m.author_kind === "agent" ? runner : null}
              handles={handles}
              onOpenAgent={onOpenAgent}
              busy={answering.has(m.id)}
              onAnswer={(choice) => void answer(m, choice)}
              onRetry={retryText !== null && m.id === last?.id ? () => void send(retryText, false) : undefined}
            />
          ));
          if (liveDraft && agent) {
            rows.push(
              <QuickRow
                key={`run:${liveDraft.runId}`}
                liveDraft={liveDraft}
                sessionId={sessionId}
                agent={agent}
                meId={meId}
                showSettledThought={false}
                runner={null}
                handles={handles}
                onOpenAgent={onOpenAgent}
                busy={false}
                onAnswer={() => {}}
              />,
            );
          }
          return rows;
        })()}
        {!liveDraft && thinking && (
          <div className={cn("flex items-center gap-2 px-4 py-2 text-w-sm", MESSAGE_ROW_BODY_PAD)}>
            <ThoughtMatrix mode="badge" badgeVariant="wave" className="size-3.5" />
            <Shimmer>{`${name} is thinking`}</Shimmer>
          </div>
        )}
        <div ref={endRef} />
        </div>
        <NewMessagesPill show={follow.unseen} away={follow.away} onClick={follow.jump} />
      </div>
      {error && (
        <InlineError className="mx-4 mb-2" onDismiss={() => setError(null)}>
          {error}
        </InlineError>
      )}
      {chat?.status === "archived" ? (
        <p className="shrink-0 px-4 pb-4 text-w-sm text-w-muted">This chat is closed. Start a new one to keep talking.</p>
      ) : (
        <div className="shrink-0 px-3 pb-2.5 pt-1 @lg:px-4 @lg:pb-3 [@media(max-height:500px)]:pb-1.5 [@media(max-height:500px)]:pt-0.5">
          <div
            ref={composerBoxRef}
            onFocusCapture={composerFocus.onFocusCapture}
            onPointerDownCapture={composerFocus.onPointerDownCapture}
            className={cn(
              "@container/composer relative rounded-xl border border-w-line2 bg-w-paper shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)] transition-[border-color,box-shadow] duration-150 ease-w-out has-[textarea:focus]:border-w-teal has-[textarea:focus]:ring-1 has-[textarea:focus]:ring-w-teal/20",
              composerFocus.focused && "border-w-teal ring-1 ring-w-teal/20",
            )}
          >
            {picker.popover}
            <div className="overflow-hidden rounded-t-[inherit]">
              {!sessionId && agent && (
                <CollapsibleContent open={composerFocus.focused}>
                  <AsideControls agent={agent} choice={asideChoice.choice} onChange={asideChoice.update} />
                </CollapsibleContent>
              )}
              <MidReplyHint open={replying && !stopping && !sending && !empty} busy={files.uploading} onStopAndSend={() => void stopAndSend()} />
            </div>
            {quote && <QuotePreview quote={quote} onClear={() => setQuote(null)} />}
            {attach && !quote && (
              <div className="mx-2 mt-2 flex">
                <button
                  type="button"
                  aria-pressed={attachOn}
                  onClick={() => setAttachChoice(!attachOn)}
                  title={attachOn ? "Stop sending it" : agent?.owner_user_id === meId ? "Send it with your messages" : "Off for agents you do not own. Click to send it"}
                  className={cn(attachOn ? PILL_INFO : PILL_NEUTRAL, "min-w-0 transition-colors hover:border-w-teal", FOCUS)}
                >
                  <TerminalWindow size={12} weight="duotone" />
                  <span className="truncate">{attachOn ? attach.on : attach.off}</span>
                </button>
              </div>
            )}
            <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />
            <DropHint show={files.dragging} />
            <form onSubmit={submit} className="flex">
              <VoiceField
                composer
                tools={{
                  start: <AttachButton onFiles={files.add} />,
                  end: (
                    <SendButton
                      busy={sending}
                      disabled={sending || files.uploading || (!draft.trim() && files.ready.length === 0) || !agentId}
                      empty={empty}
                      replying={replying}
                      stopping={stopping}
                      onStop={ownsAgent ? () => void stopReply() : undefined}
                    />
                  ),
                }}
                inputRef={inputRef}
                mention={picker}
                value={draft}
                onChange={(v) => {
                  setDraft(v);
                  if (!v) setDictated(false);
                }}
                onDictated={() => setDictated(true)}
                onEscape={replying && !stopping ? () => void stopReply() : undefined}
                placeholder={`Message ${name}`}
                ariaLabel="Message"
              />
            </form>
          </div>
        </div>
      )}
    </div>
    </ChatPresenceContext.Provider>
  );
}

function QuickRow({
  fresh,
  message: m,
  liveDraft,
  sessionId,
  agent,
  meId,
  showSettledThought,
  runner,
  handles,
  onOpenAgent,
  busy,
  onAnswer,
  onRetry,
}: {
  fresh?: boolean;
  message?: AgentMessage;
  liveDraft?: LiveChatDraft;
  sessionId: string | null;
  agent: WorldAgent | null;
  meId: string | null;
  showSettledThought?: boolean;
  runner: RunCommand | null;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  busy: boolean;
  onAnswer: (choice: string) => void;
  onRetry?: () => void;
}) {
  if (liveDraft && !m) {
    const label = agent?.name ?? "Agent";
    const agentSubject: ProfileSubject | null = agent ? { kind: "agent", agent, onOpen: () => onOpenAgent(agent.id) } : null;
    return (
      <MessageRow
        flat
        createdAt={liveDraft.startedAt}
        hover={false}
        avatar={
          agent && agentSubject ? (
            <AuthorProfilePopover subject={agentSubject}>
              <button type="button" aria-label={`Inspect ${label}`} className="block rounded-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal">
                <AgentFace agent={agent} size={36} />
              </button>
            </AuthorProfilePopover>
          ) : agent ? (
            <AgentFace agent={agent} size={36} />
          ) : null
        }
        header={
          <MessageAuthor
            name={label}
            agent
            createdAt={liveDraft.startedAt}
            renderName={
              agentSubject
                ? (nameText) => (
                    <AuthorProfilePopover subject={agentSubject}>
                      <button type="button" className="font-semibold text-w-strong transition-colors hover:text-w-link">
                        {nameText}
                      </button>
                    </AuthorProfilePopover>
                  )
                : undefined
            }
          />
        }
      >
        {liveDraft.thinking && <LiveThinkingBlock block={liveDraft.thinking} answerStarted={Boolean(liveDraft.text)} />}
        {liveDraft.text ? (
          <LocalPathContext.Provider value={agent}>
            <RichText text={liveDraft.text} handles={handles} onOpenAgent={onOpenAgent} className="select-text text-w-text" />
          </LocalPathContext.Provider>
        ) : !liveDraft.thinking ? (
          <span className="inline-flex items-center gap-2">
            <ThoughtMatrix mode="badge" badgeVariant="wave" className="size-3.5" />
            <Shimmer>Thinking</Shimmer>
          </span>
        ) : null}
      </MessageRow>
    );
  }
  if (!m) return null;
  if (m.author_kind === "system" && m.meta?.stopped) {
    return <StoppedNote by={m.meta.stopped_by} onRetry={onRetry} className={cn("-mt-1 mb-1 px-4", MESSAGE_ROW_BODY_PAD)} />;
  }
  if (m.author_kind === "system") {
    return (
      <p className="my-2 flex items-center gap-2 px-4 text-w-xs text-w-muted">
        <BookmarkSimple size={13} weight="bold" className="shrink-0 text-w-link" />
        {m.body}
      </p>
    );
  }
  const you = m.author_kind === "user";
  const label = you ? (meId && m.author_user_id === meId ? "You" : "Someone") : agent?.name ?? "Agent";
  const agentSubject: ProfileSubject | null =
    !you && agent
      ? { kind: "agent", agent, onOpen: () => onOpenAgent(agent.id) }
      : null;
  const avatar = !you && agent ? (
    <AgentFace agent={agent} size={36} />
  ) : label === "You" ? (
    <span aria-hidden className="grid h-9 w-9 shrink-0 place-items-center rounded-md bg-w-teal text-w-strong">
      <User size={18} weight="bold" />
    </span>
  ) : (
    <PersonAvatar id={m.author_user_id ?? "someone"} name={label} size={36} soft />
  );
  const memory = m.meta?.memory;
  const outcome = m.meta?.failed ? failureOutcome({ kind: m.meta.failure ?? null, timedOut: false, resetsAt: m.meta.resets_at ?? null }) : null;
  return (
    <MessageRow
      flat
      fresh={fresh && "in"}
      createdAt={m.created_at}
      avatar={
        agentSubject ? (
          <AuthorProfilePopover subject={agentSubject}>
            <button type="button" aria-label={`Inspect ${label}`} className="block rounded-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal">
              {avatar}
            </button>
          </AuthorProfilePopover>
        ) : (
          avatar
        )
      }
      header={
        <MessageAuthor
          name={label}
          agent={!you}
          createdAt={m.created_at}
          renderName={
            agentSubject
              ? (nameText) => (
                  <AuthorProfilePopover subject={agentSubject}>
                    <button type="button" className="font-semibold text-w-strong transition-colors hover:text-w-link">
                      {nameText}
                    </button>
                  </AuthorProfilePopover>
                )
              : undefined
          }
        >
          {(m.meta?.spoken || m.meta?.kind === "voice") && <SpokenMark />}
        </MessageAuthor>
      }
      actions={{ copy: m.body }}
    >
      {showSettledThought && m.run_id && (
        <SettledThinkingDisclosure
          runId={m.run_id}
          agentName={label}
          deviceName={agent?.runner_name}
          outcome={outcome ?? (m.meta?.stopped ? STOPPED : undefined)}
        />
      )}
      {memory ? (
        <MemoryOffer line={memory.line} answered={m.meta?.memory_answered ?? null} busy={busy} onAnswer={onAnswer} />
      ) : outcome ? (
        <OutcomeNote outcome={outcome} hint={m.body.replace(/^I could not answer that:\s*/, "")} onRetry={onRetry} />
      ) : (
        <>
          {m.meta?.quote && <QuotedBlock quote={m.meta.quote} />}
          <div {...(sessionId ? quoteProps(`msg:${m.id}`, you ? "Your message" : `${label}'s message`, `quick:${sessionId}`) : {})}>
            <LocalPathContext.Provider value={agent}>
              <RunCommandContext.Provider value={runner}>
                <RichText text={m.body} handles={handles} onOpenAgent={onOpenAgent} className="select-text text-w-text" />
              </RunCommandContext.Provider>
            </LocalPathContext.Provider>
          </div>
        </>
      )}
      {m.meta?.stopped && <StoppedNote by={m.meta.stopped_by} onRetry={onRetry} className="mt-1" />}
      <AttachmentGrid items={m.meta?.attachments ?? []} />
    </MessageRow>
  );
}

export function MemoryOffer({ line, answered, busy, onAnswer }: { line: string; answered: string | null; busy: boolean; onAnswer: (choice: string) => void }) {
  return (
    <div className={cn(CHAT_CARD, "mt-1")}>
      <span aria-hidden className={cn(CHAT_CARD_ICON, answered === "kept" ? "text-w-ok" : "text-w-muted")}>
        <BookmarkSimple size={14} weight={answered === "kept" ? "fill" : "bold"} />
      </span>
      <div className="min-w-0 flex-1">
        <p className={CHAT_CARD_TITLE}>{answered === "kept" ? "Remembered" : answered === "skipped" ? "Not kept" : "Remember this?"}</p>
        <p className={cn(CHAT_CARD_TEXT, "select-text")}>{line}</p>
        {!answered && !busy && <AskChoices choices={[QUICK_KEEP, QUICK_SKIP]} answered={false} divided={false} onAnswer={onAnswer} />}
        {busy && !answered && <Shimmer className="mt-2 block text-w-xs">Saving</Shimmer>}
      </div>
    </div>
  );
}
