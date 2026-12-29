"use client";

import { Fragment, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { createPortal } from "react-dom";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { AnimatePresence, motion } from "motion/react";
import { qk } from "@/lib/query-keys";
import {
  failOptimisticSend,
  matchRetryConfirmedMessage,
  nextClientMutationId,
  reconcileOptimisticSends,
  removeOptimisticSend,
  type OptimisticSend,
} from "@/lib/world-cache-guard";
import { getWorldScopeTag, usePeopleQuery, useWorldPrefetchers, useWorldScopeTag } from "@/lib/world-queries";
import { ArrowLeft, CaretRight, ChatsCircle, Hash, PencilSimple, Plus, Star, UserCircle, UsersThree, X } from "@phosphor-icons/react";
import { latestOnly } from "@/lib/latest";
import { LruCache } from "@/lib/lru-cache";
import { conversationIsForeground, conversationIsForegroundNow, guardedDetailLoader, type ConversationForeground, type NavigationRequest } from "@/lib/exact-world-navigation";
import { navigationDetails } from "@/lib/navigation-details";
import { applyNotificationsSyncToChannels } from "@/lib/notifications-sync";
import { notifyPresenceMessageSent } from "@/lib/presence";
import { dmPeerId, formatDmTitle, sideTarget } from "@/lib/side-target";
import type { Team } from "@/lib/teams";
import { useMarkConversationRead } from "@/lib/use-mark-conversation-read";
import { cn } from "@/lib/utils";
import { useTabTitle } from "./tab-title";
import { Shimmer, StatusMark } from "./work-ui";
import { ChatSkeleton, ListSkeleton, LoadingState, StateReveal } from "./skeleton";
import {
  matchesQuery,
  worldApi,
  type ChannelDetail,
  type ChannelMember,
  type ChannelMessage,
  type ChannelSummary,
  type Person,
  type WorldAgent,
  type WorldEvent,
  type Attachment,
} from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import { BTN_PRIMARY, BTN_SECONDARY, CHUNKY, FOCUS, INPUT, MENU, MODAL, NAV_GLIDE, NAV_HEADING, NAV_ITEM, NAV_OFF, NAV_ON, NAV_PILL, SCRIM, SIDEBAR, SIDEBAR_BAR, UNREAD, VIEW_BAR, WINDOW, FIELD, FIELD_FOCUS_WITHIN } from "./styles";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import Glide from "./glide";
import { EntityPicker } from "./entity-picker";
import { FilterField } from "./filter-field";
import { ChatSearchDrawer, ChatSearchTrigger, useChatSearch } from "./chat-search";
import { SpokenMark, VoiceField } from "./voice-ui";
import { expectSpokenReply } from "./speech";
import { useDraft, useDraftKeys } from "./drafts";
import { channelRef, useMessageJump } from "./message-links";
import { QuotedBlock, QuotePreview, quoteProps, useQuote, type MessageQuote } from "./quote";
import { useConversationReveal, AttachButton, AttachmentGrid, DayDivider, DropHint, DayPill, UnreadLine, UnreadPill, MessageEditor, NewMessagesPill, PendingStrip, RichText, SendButton, useAgentHandles, useAttachments, useFollowBottom, usePersonHandles, useRefetchOnResume } from "./chat-kit";
import { AgentAvatar, AgentFace, PersonAvatar, portraitOf, risographPortrait, startsGroup, useArtVersion, type Portrait } from "./channel-ui";
import { AvatarGroup } from "./avatar-group";
import { buildMentionCandidates, useMentionPicker, type MentionCandidate } from "./mention-picker";
import { CloseButton, EmptyStage, EmptyState, GHOST_ICON_BTN, SidebarEdgeToggle, WindowHeader, ListEmpty } from "./settings-shell";
import { ChatStart } from "./chat-start";
import { escapeTaken } from "@/lib/escape";
import { TypingLine } from "./typing";
import { ChannelSeen } from "./seen";
import { RepliesButton, ThreadPanel, type ThreadItem } from "./thread-panel";
import { MessageAuthor, MessageRow, useFreshMessages } from "./message-row";
import { AuthorProfilePopover, ChatPresenceContext, type ProfileSubject } from "./profile-card";
import { CollapsibleContent, CollapsibleSwap } from "./controls";
import { PaneResizer, usePaneWidth } from "./pane-resizer";
import { RunCommandContext, runCommandFor, type RunCommand } from "./run-command";
import { SEND_RETRY_DELAYS, sendFailure } from "@/lib/send-failure";
import { OFFLINE_WAIT_MS, SLOW_SEND_MS, browserOnline, waitForOnline } from "@/lib/use-online";
import { FailedSend, InlineError } from "./error-ui";

type OutgoingPost = OptimisticSend<number> & {
  quote: MessageQuote | null;
  attachments: Attachment[];
  ids: string[];
  spoken: boolean;
};

const SECTIONS_KEY = "world.chat.sections";
const CHANNEL_EVENT_SETTLE_MS = 50;
const CHANNEL_PAGE_SIZE = 200;
const CHANNEL_CACHE_SIZE = 6;
const CHANNEL_CACHE_MESSAGES = 300;

type ChannelReadMode = "append" | "full";

type ChannelReadScope = {
  channel: string;
  cursor: number | null;
  targets: Set<number>;
  running: boolean;
  queued: ChannelReadMode | null;
  timer: number | null;
};

type CachedChannel = {
  detail?: ChannelDetail;
  messages?: ChannelMessage[];
  cursor?: number | null;
};

function ChatSection({ id, title, count, unread = 0, collapsed, onToggle, action, children }: { id: string; title: string; count: number; unread?: number; collapsed: boolean; onToggle: (id: string) => void; action?: ReactNode; children: ReactNode }) {
  return (
    <div className="mb-3">
      <div className={cn(NAV_HEADING, "justify-between pr-1")}>
        <button type="button" onClick={() => onToggle(id)} aria-expanded={!collapsed} className="-ml-1 flex min-w-0 flex-1 items-center gap-1.5 rounded-md px-1 py-0.5 text-left transition-colors hover:text-w-text">
          <CaretRight size={10} weight="bold" className={cn("shrink-0 transition-transform duration-200 ease-w-out motion-reduce:transition-none", !collapsed && "rotate-90")} />
          <span className="truncate">{title}</span>
          {collapsed && count > 0 && unread === 0 && <span className="tabular-nums text-w-faint">{count}</span>}
        </button>
        {collapsed && unread > 0 && <span className={UNREAD}>{unread}</span>}
        {action}
      </div>
      <CollapsibleContent open={!collapsed}>{children}</CollapsibleContent>
    </div>
  );
}

function ChatGroup({ title, count, icon, initialOpen = false, forceOpen = false, children }: { title: string; count: number; icon?: ReactNode; initialOpen?: boolean; forceOpen?: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(initialOpen);
  const shown = open || forceOpen;
  return (
    <div className="mb-3">
      <button type="button" onClick={() => setOpen((v) => !v)} aria-expanded={shown} className="flex w-full items-center gap-1.5 rounded-lg px-2.5 py-1 text-left text-w-xs font-semibold tracking-[0.015em] text-w-text2 transition-colors hover:text-w-strong">
        <CaretRight size={10} weight="bold" className={cn("shrink-0 transition-transform duration-200 ease-w-out motion-reduce:transition-none", shown && "rotate-90")} />
        {icon}
        <span className="min-w-0 flex-1 truncate">{title}</span>
        <span className="tabular-nums">{count}</span>
      </button>
      <CollapsibleContent open={shown}>
        <ul className="mt-0.5 space-y-0.5">{children}</ul>
      </CollapsibleContent>
    </div>
  );
}

const channelStore = new LruCache<string, CachedChannel>(CHANNEL_CACHE_SIZE);
function channelRunnersMap(agents: WorldAgent[], meId: string | null): Map<string, RunCommand> {
  const map = new Map<string, RunCommand>();
  for (const a of agents) {
    const runner = runCommandFor(a, meId, { where: a.runner_name ? `on ${a.runner_name}, output goes to ${a.name}'s chat` : `on ${a.name}'s device, output goes to its chat` });
    if (runner) map.set(a.id, runner);
  }
  return map;
}

function authorPortrait(m: ChannelMessage, agent: WorldAgent | undefined, portraits: Record<string, Portrait | null>): Portrait | null {
  if (agent) return portraits[agent.id] ?? null;
  return m.author_agent_id ? risographPortrait(`agent:${m.author_agent_id}`) : null;
}

function memberPortrait(m: ChannelMember, portraits: Record<string, Portrait | null>): Portrait | null {
  if (portraits[m.member_id]) return portraits[m.member_id] ?? null;
  return m.member_kind === "agent" ? risographPortrait(`agent:${m.member_id}`) : null;
}

function ChannelMembersPopover({
  members,
  topic,
  portraits,
  onMention,
  trigger,
}: {
  members: ChannelMember[];
  topic?: string | null;
  portraits: Record<string, Portrait | null>;
  onMention: (name: string) => void;
  trigger: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>{trigger}</PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content side="bottom" align="end" sideOffset={8} collisionPadding={12} className={cn(MENU, "w-64 max-w-(--radix-popover-content-available-width) p-0")}>
          {topic && (
            <div className="border-b border-w-line px-3 py-2">
              <p className="whitespace-pre-wrap wrap-break-word text-w-xs leading-relaxed text-w-text2">{topic}</p>
            </div>
          )}
          <div className="px-3 pt-2 pb-1">
            <p className="text-w-xs font-semibold text-w-muted">
              {members.length} {members.length === 1 ? "member" : "members"}
            </p>
          </div>
          <div className="max-h-72 overflow-y-auto px-1 pb-1">
            {members.map((m) => (
              <button
                key={`${m.member_kind}:${m.member_id}`}
                type="button"
                aria-label={`Mention ${m.name}`}
                onClick={() => {
                  onMention(m.name);
                  setOpen(false);
                }}
                className={cn(
                  "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-w-sm text-w-text transition-colors hover:bg-w-sand",
                  FOCUS,
                  "focus-visible:ring-offset-0",
                )}
              >
                {m.member_kind === "agent" ? (
                  <AgentAvatar portrait={memberPortrait(m, portraits)} emoji={m.emoji} size={22} soft />
                ) : (
                  <PersonAvatar id={m.member_id} name={m.name} size={22} soft />
                )}
                <span title={m.name} className="min-w-0 flex-1 truncate font-medium text-w-strong">
                  {m.name}
                </span>
                {m.member_kind === "agent" && (
                  <span className="shrink-0 rounded-[0.3rem] border border-w-line2 bg-w-field px-1.5 py-0.5 text-w-3xs font-semibold leading-none text-w-muted">
                    Agent
                  </span>
                )}
              </button>
            ))}
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

function channelThreadItem(
  m: ChannelMessage,
  agents: WorldAgent[],
  people: Person[],
  portraits: Record<string, Portrait | null>,
  runners: Map<string, RunCommand>,
  canPost: boolean,
  meId: string | null,
  onOpenAgent: (id: string) => void,
  onMessagePerson?: (person: Person) => void,
): ThreadItem {
  const agent = m.author_agent_id ? agents.find((a) => a.id === m.author_agent_id) : undefined;
  const person = m.author_user_id ? people.find((p) => p.id === m.author_user_id) : undefined;
  const mine = m.author_kind === "user" && !!meId && m.author_user_id === meId;
  const name = m.author_name ?? "Someone";
  const owner = agent?.owner_user_id && agent.owner_user_id !== meId ? people.find((p) => p.id === agent.owner_user_id) : undefined;
  const subject: ProfileSubject | undefined =
    m.author_kind === "agent" && agent
      ? { kind: "agent", agent, portrait: portraits[agent.id], ownerName: owner ? personName(owner) : null, onOpen: () => onOpenAgent(agent.id) }
      : m.author_kind === "user"
        ? { kind: "person", person, userId: m.author_user_id, name, you: mine, onMessage: !mine && person && onMessagePerson ? () => onMessagePerson(person) : undefined }
        : undefined;
  return {
    key: String(m.id),
    name,
    agent: m.author_kind === "agent",
    subject,
    avatar: m.author_kind === "agent" ? <AgentAvatar portrait={authorPortrait(m, agent, portraits)} emoji={m.author_emoji} soft /> : <PersonAvatar id={m.author_user_id ?? name} name={name} soft />,
    body: m.body,
    createdAt: m.created_at,
    editedAt: m.edited_at,
    attachments: m.meta?.attachments ?? [],
    spoken: !!m.meta?.spoken,
    quote: m.meta?.quote,
    quoteSource: `msg:${channelRef(m.id)}`,
    runner: m.author_kind === "agent" && m.author_agent_id ? runners.get(m.author_agent_id) ?? null : null,
    ...(canPost && m.author_kind === "user" && !!meId && m.author_user_id === meId
      ? {
          onEdit: async (body: string) => {
            await worldApi.editChannelMessage(m.channel_id, m.id, body);
          },
          onDelete: m.reply_to ? () => worldApi.deleteChannelMessage(m.channel_id, m.id) : undefined,
        }
      : {}),
  };
}

function handleOf(name: string): string {
  return name.replace(/[^A-Za-z0-9]/g, "").toLowerCase();
}

function personName(p: Person): string {
  return p.name || p.email?.split("@")[0] || "someone";
}

export function ChatPanel({
  agents,
  teams,
  canPost = true,
  initialChannel,
  initialAgent = null,
  talkable = [],
  mainId = null,
  renderAgent,
  onClose,
  onOpenAgent,
  onCreateAgent,
  onUnreadChange,
  meId,
  agentUnread = {},
  focusAgent = null,
  focusChannel = null,
  onSelect,
  onNavigate,
  onBeginNavigation,
  foreground: rootForeground,
  onClearMessageFocus,
  compact = false,
  docked = false,
  locked = false,
  companionTabKey,
}: {
  foreground: ConversationForeground;
  onClearMessageFocus?: () => void;
  compact?: boolean;
  docked?: boolean;
  locked?: boolean;
  companionTabKey?: string;
  meId: string | null;
  agents: WorldAgent[];
  teams: Team[];
  canPost?: boolean;
  initialChannel?: string | null;
  initialAgent?: string | null;
  talkable?: WorldAgent[];
  mainId?: string | null;
  renderAgent?: (agent: WorldAgent, nav: { back: () => void; open: (id: string) => void; foreground: ConversationForeground; headerSearch?: ReactNode }) => ReactNode;
  onClose: () => void;
  onOpenAgent: (id: string) => void;
  onCreateAgent?: () => void;
  onUnreadChange: () => void;
  agentUnread?: Record<string, number>;
  focusAgent?: { id: string; nonce: number } | null;
  focusChannel?: { id: string; nonce: number; thread?: { root: number; reply: number }; message?: ChannelMessage; detail?: ChannelDetail } | null;
  onSelect?: (selection: { agentId: string | null; channelId: string | null; channel?: ChannelSummary }) => void;
  onNavigate?: (target: { kind: "channel" | "chat-agent" | "chat-person"; id: string; loaded?: boolean; detail?: ChannelDetail }, request?: NavigationRequest) => void;
  onBeginNavigation?: () => NavigationRequest;
}) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const prefetchers = useWorldPrefetchers();
  const initialCachedChannels = queryClient.getQueryData<ChannelSummary[]>(qk.scoped(scopeTag).channels());
  const initialCachedPeople = queryClient.getQueryData<Person[]>(qk.scoped(scopeTag).people());
  const [channels, setChannelState] = useState<ChannelSummary[]>(() => initialCachedChannels ?? []);
  const [people, setPeopleState] = useState<Person[]>(() => initialCachedPeople ?? []);
  const [channelsLoaded, setChannelsLoaded] = useState(() => initialCachedChannels !== undefined);
  const [peopleLoaded, setPeopleLoaded] = useState(() => initialCachedPeople !== undefined);
  const [channelsFailed, setChannelsFailed] = useState(false);
  const setChannels = useCallback((list: ChannelSummary[]) => {
    queryClient.setQueryData<ChannelSummary[]>(qk.scoped(getWorldScopeTag()).channels(), list);
    setChannelState(list);
    setChannelsLoaded(true);
  }, [queryClient]);
  const setPeople = useCallback((list: Person[]) => {
    queryClient.setQueryData<Person[]>(qk.scoped(getWorldScopeTag()).people(), list);
    setPeopleState(list);
    setPeopleLoaded(true);
  }, [queryClient]);
  const [current, setCurrentChannel] = useState<string | null>(initialChannel ?? null);
  const [agentId, setAgentId] = useState<string | null>(initialChannel ? null : initialAgent);
  const selectionVersion = useRef(0);
  const activeChannel = useRef<string | null>(null);
  activeChannel.current = agentId ? null : current;
  const [listOpen, setListOpen] = useState(false);
  const listShown = listOpen || (!current && !agentId);
  const narrow = useSyncExternalStore(
    useCallback((notify) => {
      const query = window.matchMedia("not all and (min-width: 640px)");
      query.addEventListener("change", notify);
      return () => query.removeEventListener("change", notify);
    }, []),
    () => window.matchMedia("not all and (min-width: 640px)").matches,
    () => false,
  );
  const mobile = compact || narrow;
  const conversationForeground = { ...rootForeground, mobileList: mobile && listShown };
  const conversationVisible = conversationIsForeground(conversationForeground, "chat");
  const jumpVisible = companionTabKey ? conversationForeground.documentVisible : conversationVisible;
  const foreground = useRef(conversationForeground);
  foreground.current = conversationForeground;
  const wasForeground = useRef(conversationVisible);
  const backToChats = useCallback(() => {
    onBeginNavigation?.();
    setListOpen(true);
  }, [onBeginNavigation]);
  const listPane = usePaneWidth("chat.list", 16, 12, 30);
  const [listHidden, setListHidden] = useState(() => {
    if (typeof window === "undefined") return false;
    let saved: string | null = null;
    try {
      saved = window.localStorage.getItem("world.chat.list");
    } catch {}
    return saved ? saved === "hidden" : !window.matchMedia("(min-width: 1024px)").matches;
  });
  useEffect(() => {
    try {
      if (window.localStorage.getItem("world.chat.list")) return;
    } catch {}
    const roomy = window.matchMedia("(min-width: 1024px)");
    const follow = () => {
      try {
        if (window.localStorage.getItem("world.chat.list")) return;
      } catch {}
      setListHidden(!roomy.matches);
    };
    roomy.addEventListener("change", follow);
    return () => roomy.removeEventListener("change", follow);
  }, []);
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
    setListHidden((v) => {
      try {
        window.localStorage.setItem("world.chat.list", v ? "shown" : "hidden");
      } catch {}
      return !v;
    });
  };
  const threadPane = usePaneWidth("chat.thread", 26, 18, 44);
  const setCurrent = useCallback((id: string | null) => {
    selectionVersion.current++;
    setCurrentChannel(id);
    setAgentId(null);
    setListOpen(false);
  }, []);
  const openAgentChat = useCallback(
    (id: string) => {
      if (!talkable.some((a) => a.id === id)) return onOpenAgent(id);
      selectionVersion.current++;
      setAgentId(id);
      setListOpen(false);
    },
    [talkable, onOpenAgent],
  );
  const selectAgent = (id: string) => {
    if (onNavigate && talkable.some((agent) => agent.id === id)) onNavigate({ kind: "chat-agent", id });
    else openAgentChat(id);
  };
  const selectConversation = (value: string) => {
    const target = sideTarget(value);
    if (!target) return;
    if (target.kind === "agent") {
      if (target.id === agentId) {
        setListOpen(false);
        return;
      }
      selectAgent(target.id);
      return;
    }
    if (!agentId && target.id === current) {
      setListOpen(false);
      return;
    }
    if (onNavigate) onNavigate({ kind: "channel", id: target.id, loaded: true });
    else setCurrent(target.id);
  };
  const focusedNonce = useRef(focusAgent?.nonce);
  useEffect(() => {
    if (!focusAgent || focusAgent.nonce === focusedNonce.current) return;
    focusedNonce.current = focusAgent.nonce;
    openAgentChat(focusAgent.id);
  }, [focusAgent, openAgentChat]);
  const unreadRef = useRef(onUnreadChange);
  unreadRef.current = onUnreadChange;
  const onSelectRef = useRef(onSelect);
  onSelectRef.current = onSelect;
  const reportedChannel = compact && !agentId && current ? channels.find((channel) => channel.id === current) : undefined;
  useEffect(() => {
    onSelectRef.current?.({ agentId, channelId: agentId ? null : current, channel: reportedChannel });
  }, [agentId, current, reportedChannel]);
  const selectedAgent = agentId ? talkable.find((a) => a.id === agentId) ?? null : null;
  const channelCache = useRef(channelStore);
  const [readChannel, setReadChannel] = useState<string | null>(null);
  const [channelReadReady, setChannelReadReady] = useState<{ channel: string; messageId: number; upToSeq: number | null } | null>(null);
  const pendingChannelSeqRef = useRef<{ channel: string; seq: number } | null>(null);
  const channelTenant = useMemo(() => `${scopeTag}:${meId ?? "guest"}:${agents.map((agent) => agent.id).sort().join(",")}`, [scopeTag, agents, meId]);
  const channelScopeKey = useCallback((id: string) => `${channelTenant}:${id}`, [channelTenant]);
  const cachedChannel = current ? channelCache.current.get(channelScopeKey(current)) : undefined;
  const queryCachedDetail = current ? queryClient.getQueryData<ChannelDetail>(qk.scoped(scopeTag).channelDetail(current)) : undefined;
  const queryCachedMessages = current ? queryClient.getQueryData<ChannelMessage[]>(qk.scoped(scopeTag).channelMessages(current)) : undefined;
  const [channelDetail, setDetail] = useState<ChannelDetail | null>(focusChannel?.detail ?? queryCachedDetail ?? null);
  const focusChannelRef = useRef(focusChannel);
  focusChannelRef.current = focusChannel;
  const usedDetail = useRef<number | undefined>(undefined);
  const [channelMessages, setMessages] = useState<ChannelMessage[]>(() => queryCachedMessages ?? []);
  const channelMessagesRef = useRef(channelMessages);
  channelMessagesRef.current = channelMessages;
  const pendingSent = useRef(new Map<string, Map<number, ChannelMessage>>());
  const channelReadScope = useRef<ChannelReadScope | null>(null);
  const channelListTimer = useRef<number | null>(null);
  const [deletedMessageKeys, setDeletedMessageKeys] = useState<Set<string>>(() => new Set());
  const deletedMessageKeysRef = useRef(deletedMessageKeys);
  deletedMessageKeysRef.current = deletedMessageKeys;
  const detail = channelDetail?.id === current ? channelDetail : cachedChannel?.detail ?? queryCachedDetail ?? null;
  const loadedMessages = useMemo(
    () => {
      const selected = channelMessages.some((message) => message.channel_id === current)
        ? channelMessages
        : cachedChannel?.messages ?? queryCachedMessages ?? [];
      return selected.filter((m) => m.channel_id === current && !deletedMessageKeys.has(`${m.channel_id}:${m.id}`));
    },
    [channelMessages, current, cachedChannel, queryCachedMessages, deletedMessageKeys],
  );
  const listedChannel = current && !detail ? channels.find((channel) => channel.id === current) : undefined;
  const shown: (ChannelDetail & { peers?: string | null; peer_id?: string | null }) | null = detail
    ?? (listedChannel ? { id: listedChannel.id, name: listedChannel.name, topic: listedChannel.topic, kind: listedChannel.kind, members: [], peers: listedChannel.peers, peer_id: listedChannel.peer_id } : null);
  const channelLoaded = readChannel === current || cachedChannel?.messages !== undefined || queryCachedMessages !== undefined;
  const focusedSnapshot = focusChannel && focusChannel.id === detail?.id ? focusChannel.message : undefined;
  const channelHead = useRef<HTMLElement>(null);
  const channelBody = useRef<HTMLDivElement>(null);
  useConversationReveal(agentId ? null : current, !!shown && channelLoaded, channelBody);
  const focusedMessage = focusedSnapshot && !deletedMessageKeys.has(`${focusedSnapshot.channel_id}:${focusedSnapshot.id}`) ? focusedSnapshot : undefined;
  const messages = useMemo(() => {
    if (!focusedMessage || loadedMessages.some((message) => message.id === focusedMessage.id)) return loadedMessages;
    return [...loadedMessages, focusedMessage].sort((a, b) => a.id - b.id);
  }, [focusedMessage, loadedMessages]);
  const [draft, setDraft] = useDraft(`channel:${current ?? "none"}`);
  const [creating, setCreating] = useState(false);
  const [creatingBusy, setCreatingBusy] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);
  const [dmFilter, setDmFilter] = useState("");
  const [newName, setNewName] = useState("");
  const [newTopic, setNewTopic] = useState("");
  const [adding, setAdding] = useState("");
  const [editing, setEditing] = useState<number | null>(null);
  const [thread, setThread] = useState<{ channel: string; root: number } | null>(() =>
    focusChannel?.thread && focusChannel.id === initialChannel ? { channel: focusChannel.id, root: focusChannel.thread.root } : null,
  );
  const openLocalThread = (message: ChannelMessage) => {
    onClearMessageFocus?.();
    setThread({ channel: message.channel_id, root: message.id });
  };
  const closeThread = () => {
    setThread(null);
    onClearMessageFocus?.();
  };
  const endRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!conversationVisible) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !escapeTaken(e) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [conversationVisible, onClose]);

  const [channelLists] = useState(latestOnly);
  const [channelCreates] = useState(latestOnly);
  const channelDetailReads = useRef(guardedDetailLoader()).current;
  const rememberChannel = useCallback((id: string, update: CachedChannel) => {
    const key = channelScopeKey(id);
    const cache = channelCache.current;
    const nextMessages = update.messages?.slice(-CHANNEL_CACHE_MESSAGES) ?? cache.get(key)?.messages;
    const value = { ...cache.get(key), ...update, messages: nextMessages };
    cache.set(key, value);
    const scoped = qk.scoped(getWorldScopeTag());
    if (update.detail) queryClient.setQueryData<ChannelDetail>(scoped.channelDetail(id), update.detail);
    if (nextMessages) queryClient.setQueryData<ChannelMessage[]>(scoped.channelMessages(id), nextMessages);
  }, [channelScopeKey, queryClient]);
  useEffect(() => {
    channelCache.current.clear();
    pendingSent.current.clear();
  }, [channelTenant]);
  const loadChannels = useCallback(function loadChannels() {
    const isLatest = channelLists.begin();
    const selection = selectionVersion.current;
    worldApi
      .channels()
      .then((list) => {
        if (!isLatest()) return;
        if (selection !== selectionVersion.current) {
          loadChannels();
          return;
        }
        setChannels(list);
        setChannelsFailed(false);
        const hasChannel = (id: string) => list.some((channel) => channel.id === id);
        if (activeChannel.current && !hasChannel(activeChannel.current)) {
          activeChannel.current = null;
          const scope = channelReadScope.current;
          if (scope) {
            if (scope.timer !== null) window.clearTimeout(scope.timer);
            channelReadScope.current = null;
          }
        }
        for (const key of channelCache.current.keys()) {
          const id = key.slice(key.lastIndexOf(":") + 1);
          if (!hasChannel(id)) {
            channelCache.current.delete(key);
            pendingSent.current.delete(id);
          }
        }
        setCurrentChannel((cur) => {
          if (cur && hasChannel(cur)) return cur;
          return list.find((c) => c.name === cur?.toLowerCase())?.id ?? list.find((c) => c.kind === "channel" && c.name === "general")?.id ?? list[0]?.id ?? null;
        });
        setThread((open) => open && hasChannel(open.channel) ? open : null);
        setDetail((detail) => detail && hasChannel(detail.id) ? detail : null);
        setMessages((messages) => messages.length && !hasChannel(messages[0].channel_id) ? [] : messages);
      })
      .catch(() => {
        if (!isLatest()) return;
        setChannelsFailed(queryClient.getQueryData(qk.scoped(getWorldScopeTag()).channels()) === undefined);
        setChannelsLoaded(true);
      });
  }, [channelLists, queryClient, setChannels]);

  const scheduleChannels = useCallback(() => {
    if (channelListTimer.current !== null) return;
    channelListTimer.current = window.setTimeout(() => {
      channelListTimer.current = null;
      loadChannels();
    }, CHANNEL_EVENT_SETTLE_MS);
  }, [loadChannels]);

  const focusedChannelNonce = useRef(focusChannel?.nonce);
  useEffect(() => {
    if (!focusChannel || focusChannel.nonce === focusedChannelNonce.current) return;
    focusedChannelNonce.current = focusChannel.nonce;
    setCurrent(focusChannel.id);
    if (focusChannel.detail) setDetail(focusChannel.detail);
    if (!channels.some((channel) => channel.id === focusChannel.id)) loadChannels();
    setThread(focusChannel.thread ? { channel: focusChannel.id, root: focusChannel.thread.root } : null);
  }, [channels, focusChannel, loadChannels, setCurrent]);


  useEffect(() => {
    loadChannels();
    worldApi.people().then(setPeople).catch(() => setPeopleLoaded(true));
    return () => {
      channelLists.begin();
      if (channelListTimer.current !== null) window.clearTimeout(channelListTimer.current);
      const scope = channelReadScope.current;
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      channelReadScope.current = null;
    };
  }, [channelLists, loadChannels, setPeople]);

  const removeCommittedMessage = useCallback((channel: string, id: number) => {
    const key = `${channel}:${id}`;
    setDeletedMessageKeys((current) => current.has(key) ? current : new Set(current).add(key));
    pendingSent.current.get(channel)?.delete(id);
    const cached = channelCache.current.get(channelScopeKey(channel));
    if (cached?.messages) rememberChannel(channel, { messages: cached.messages.filter((message) => message.id !== id) });
    if (channelMessagesRef.current.some((message) => message.channel_id === channel)) {
      const next = channelMessagesRef.current.filter((message) => message.channel_id !== channel || message.id !== id);
      channelMessagesRef.current = next;
      rememberChannel(channel, { messages: next });
      setMessages((current) => current.some((message) => message.channel_id === channel) ? current.filter((message) => message.channel_id !== channel || message.id !== id) : current);
    }
  }, [channelScopeKey, rememberChannel]);

  const loadDetail = useCallback(() => {
    if (!current || agentId || activeChannel.current !== current) return;
    const stillOpen = () => activeChannel.current === current;
    const detailIntent = channelDetailReads.begin(stillOpen);
    const focused = focusChannelRef.current;
    if (focused?.detail?.id === current && usedDetail.current !== focused.nonce) {
      usedDetail.current = focused.nonce;
      setDetail(focused.detail);
      rememberChannel(current, { detail: focused.detail });
    }
    navigationDetails.channel(detailIntent, current).then((detail) => {
      if (!detail || !detailIntent.current()) return;
      setDetail(detail);
      rememberChannel(current, { detail });
    }).catch((error: Error) => {
      if (!detailIntent.current() || !/^(403|404)\b/.test(error.message)) return;
      channelCache.current.delete(channelScopeKey(current));
      pendingSent.current.delete(current);
      channelMessagesRef.current = [];
      setDetail(null);
      setMessages([]);
      scheduleChannels();
    });
  }, [current, agentId, channelDetailReads, channelScopeKey, rememberChannel, scheduleChannels]);

  const loadCurrent = useCallback((requested: ChannelReadMode = "full", delay = 0, target?: number) => {
    if (!current || agentId || activeChannel.current !== current) return;
    let scope = channelReadScope.current;
    if (!scope || scope.channel !== current) {
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      const warm = channelCache.current.get(channelScopeKey(current));
      const queryWarm = queryClient.getQueryData<ChannelMessage[]>(qk.scoped(getWorldScopeTag()).channelMessages(current));
      const warmMessages = warm?.messages ?? queryWarm ?? [];
      channelMessagesRef.current = warmMessages;
      setMessages(warmMessages);
      scope = {
        channel: current,
        cursor: warm?.cursor ?? (warmMessages.length ? warmMessages[warmMessages.length - 1].id : null),
        targets: new Set(),
        running: false,
        queued: null,
        timer: null,
      };
      channelReadScope.current = scope;
    }
    if (target !== undefined) {
      scope.targets.add(target);
      if (scope.cursor !== null && target <= scope.cursor) requested = "full";
    }
    const active = () => channelReadScope.current === scope && activeChannel.current === scope.channel;
    const stronger = (left: ChannelReadMode | null, right: ChannelReadMode) => left === "full" || right === "full" ? "full" : "append";
    const run = (mode: ChannelReadMode) => {
      if (!active()) return;
      if (scope.running) {
        scope.queued = stronger(scope.queued, mode);
        return;
      }
      const after = mode === "append" ? scope.cursor : null;
      if (mode === "append" && after === null) mode = "full";
      scope.running = true;
      void worldApi.channelMessages(scope.channel, mode === "append" ? after ?? undefined : undefined).then((rows) => {
        if (!active()) return;
        const sent = pendingSent.current.get(scope.channel);
        for (const row of rows) sent?.delete(row.id);
        if (sent?.size === 0) pendingSent.current.delete(scope.channel);
        const currentRows = channelMessagesRef.current.filter((message) => message.channel_id === scope.channel);
        const merged = new Map<number, ChannelMessage>();
        if (mode === "full") {
          const oldest = rows[0]?.id;
          if (oldest !== undefined) {
            for (const row of currentRows) if (row.id < oldest) merged.set(row.id, row);
          }
        } else {
          for (const row of currentRows) merged.set(row.id, row);
        }
        for (const row of rows) merged.set(row.id, row);
        for (const row of sent?.values() ?? []) merged.set(row.id, row);
        const next = [...merged.values()]
          .filter((message) => !deletedMessageKeysRef.current.has(`${message.channel_id}:${message.id}`))
          .sort((a, b) => a.id - b.id);
        const present = new Set(next.map((message) => message.id));
        for (const expected of scope.targets) if (present.has(expected)) scope.targets.delete(expected);
        channelMessagesRef.current = next;
        setMessages(next);
        setReadChannel(scope.channel);
        const last = rows[rows.length - 1];
        if (mode === "full") scope.cursor = last?.id ?? null;
        else if (last) scope.cursor = Math.max(scope.cursor ?? last.id, last.id);
        rememberChannel(scope.channel, { messages: next, cursor: scope.cursor });
        if (mode === "append" && rows.length >= CHANNEL_PAGE_SIZE) scope.queued = stronger(scope.queued, "full");
        const cursor = scope.cursor;
        if (cursor !== null && [...scope.targets].some((expected) => expected <= cursor)) {
          if (mode === "append") scope.queued = stronger(scope.queued, "full");
          else for (const expected of scope.targets) if (expected <= cursor) scope.targets.delete(expected);
        }
        if (last) {
          const pendingSeq = pendingChannelSeqRef.current?.channel === scope.channel ? pendingChannelSeqRef.current.seq : null;
          setChannelReadReady({ channel: scope.channel, messageId: last.id, upToSeq: pendingSeq });
        }
      }).catch((error: Error) => {
        if (!active() || !/^(403|404)\b/.test(error.message)) return;
        channelCache.current.delete(channelScopeKey(scope.channel));
        pendingSent.current.delete(scope.channel);
        channelMessagesRef.current = [];
        setMessages([]);
        setDetail(null);
        scheduleChannels();
      }).finally(() => {
        if (!active()) return;
        scope.running = false;
        const trailing = scope.queued;
        scope.queued = null;
        if (trailing) run(trailing);
      });
    };
    if (delay > 0) {
      scope.queued = stronger(scope.queued, requested);
      if (scope.running || scope.timer !== null) return;
      scope.timer = window.setTimeout(() => {
        if (!active()) return;
        scope.timer = null;
        const queued = scope.queued ?? requested;
        scope.queued = null;
        run(queued);
      }, delay);
      return;
    }
    if (scope.timer !== null) {
      window.clearTimeout(scope.timer);
      scope.timer = null;
      requested = stronger(scope.queued, requested);
      scope.queued = null;
    }
    run(requested);
  }, [current, agentId, channelScopeKey, rememberChannel, scheduleChannels]);

  const isChannelForegroundNow = useCallback(
    () => conversationIsForegroundNow(foreground.current, "chat"),
    [],
  );
  const onChannelMarked = useCallback(
    ({ id }: { id: string }) => {
      setChannelState((cur) => {
        let changed = false;
        const next = cur.map((channel) => {
          if (channel.id !== id || channel.unread === 0) return channel;
          changed = true;
          return { ...channel, unread: 0 };
        });
        if (!changed) return cur;
        queryClient.setQueryData<ChannelSummary[]>(qk.scoped(getWorldScopeTag()).channels(), next);
        return next;
      });
      scheduleChannels();
      unreadRef.current();
    },
    [queryClient, scheduleChannels],
  );
  useMarkConversationRead({
    scope: "channel",
    id: !agentId ? current : null,
    enabled: Boolean(!agentId && current && channelReadReady && channelReadReady.channel === current),
    foreground: conversationVisible,
    isForegroundNow: isChannelForegroundNow,
    readyKey: channelReadReady && channelReadReady.channel === current ? channelReadReady.messageId : null,
    upToSeq: channelReadReady && channelReadReady.channel === current ? channelReadReady.upToSeq : null,
    onMarked: onChannelMarked,
  });

  useEffect(() => {
    setChannelReadReady(null);
    if (pendingChannelSeqRef.current && pendingChannelSeqRef.current.channel !== current) {
      pendingChannelSeqRef.current = null;
    }
    loadDetail();
    loadCurrent();
    return () => {
      const scope = channelReadScope.current;
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      if (scope?.channel === current) channelReadScope.current = null;
      channelDetailReads.invalidate();
    };
  }, [channelDetailReads, current, loadCurrent, loadDetail]);
  useEffect(() => {
    const revealed = conversationVisible && !wasForeground.current;
    wasForeground.current = conversationVisible;
    if (revealed) {
      loadDetail();
      loadCurrent();
    }
  }, [conversationVisible, loadCurrent, loadDetail]);
  useRefetchOnResume(() => {
    loadChannels();
    loadDetail();
    loadCurrent();
  });

  useEffect(() => {
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      if (ev.type === "notifications.sync") {
        setChannelState((cur) => {
          const patched = applyNotificationsSyncToChannels(cur, ev, meId);
          if (!patched) return cur;
          queryClient.setQueryData<ChannelSummary[]>(qk.scoped(getWorldScopeTag()).channels(), patched);
          return patched;
        });
        return;
      }
      if (ev.type.startsWith("team.")) {
        scheduleChannels();
        loadDetail();
        loadCurrent("full", CHANNEL_EVENT_SETTLE_MS);
        unreadRef.current();
        return;
      }
      if (ev.type === "channel.deleted") {
        const gone = Number(ev.payload.message_id);
        const channel = typeof ev.payload.channel_id === "string" ? ev.payload.channel_id : "";
        if (channel && Number.isFinite(gone)) removeCommittedMessage(channel, gone);
      }
      if (ev.type !== "channel.message" && ev.type !== "channel.edited" && ev.type !== "channel.deleted") return;
      if (current && ev.payload.channel_id === current) {
        if (ev.type === "channel.message") {
          const prev = pendingChannelSeqRef.current;
          const nextSeq = prev && prev.channel === current ? Math.max(prev.seq, ev.seq) : ev.seq;
          pendingChannelSeqRef.current = { channel: current, seq: nextSeq };
        }
        const append = ev.type === "channel.message" && ev.payload.reply_to === null;
        const target = append ? Number(ev.payload.message_id) : undefined;
        loadCurrent(append ? "append" : "full", CHANNEL_EVENT_SETTLE_MS, Number.isSafeInteger(target) ? target : undefined);
      } else scheduleChannels();
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [current, loadCurrent, loadDetail, meId, queryClient, removeCommittedMessage, scheduleChannels]);

  const lastId = messages[messages.length - 1]?.id;
  const follow = useFollowBottom(endRef, lastId, current);

  const messagesRef = useRef(loadedMessages);
  messagesRef.current = loadedMessages;
  const loadOlder = useCallback(async () => {
    const oldest = messagesRef.current[0];
    if (!current || !oldest || oldest.channel_id !== current) return false;
    const scope = channelReadScope.current;
    const page = await worldApi.channelMessagesBefore(current, oldest.id);
    if (!page.length || activeChannel.current !== current || channelReadScope.current !== scope) return false;
    const seen = new Set(channelMessagesRef.current.map((message) => message.id));
    const next = [...page.filter((message) => !seen.has(message.id)), ...channelMessagesRef.current];
    channelMessagesRef.current = next;
    rememberChannel(current, { messages: next });
    setMessages((existing) => activeChannel.current === current && channelReadScope.current === scope ? next : existing);
    return true;
  }, [current, rememberChannel]);
  const messageIds = useMemo(() => (agentId ? [] : messages.filter((m) => m.channel_id === current).map((m) => channelRef(m.id))), [messages, current, agentId]);
  const highlighted = useMessageJump({ channelId: !jumpVisible || agentId ? null : current }, messageIds, loadOlder, undefined, companionTabKey);

  const [trash, setTrash] = useState<{ channel: string; id: number } | null>(null);
  const [trashError, setTrashError] = useState<string | null>(null);
  const trashRef = useRef(trash);
  trashRef.current = trash;
  const commitDelete = useCallback((item: { channel: string; id: number }) => {
    worldApi
      .deleteChannelMessage(item.channel, item.id)
      .then(() => removeCommittedMessage(item.channel, item.id))
      .catch((e: Error) => setTrashError(e.message === "409" ? "That message has replies now, so it stays." : "Could not delete that message. Try again."));
  }, [removeCommittedMessage]);
  const removeMessage = (channel: string, id: number) => {
    if (trashRef.current) commitDelete(trashRef.current);
    setTrashError(null);
    setTrash({ channel, id });
  };
  useEffect(() => {
    if (!trash) return;
    const t = window.setTimeout(() => {
      commitDelete(trash);
      setTrash(null);
    }, 5000);
    return () => window.clearTimeout(t);
  }, [trash, commitDelete]);
  useEffect(
    () => () => {
      if (trashRef.current) commitDelete(trashRef.current);
    },
    [commitDelete],
  );
  const visibleMessages = useMemo(() => (trash ? messages.filter((m) => m.id !== trash.id) : messages), [messages, trash]);
  const [unreadMark, setUnreadMark] = useState<{ channel: string; unread: number; id: number | null } | null>(null);
  useEffect(() => {
    if (!current || agentId) return;
    if (unreadMark?.channel === current) return;
    const unread = channels.find((c) => c.id === current)?.unread ?? 0;
    setUnreadMark({ channel: current, unread, id: null });
  }, [current, agentId, channels, unreadMark?.channel]);
  useEffect(() => {
    if (!unreadMark || unreadMark.id !== null || !unreadMark.unread || unreadMark.channel !== current) return;
    const mine = (m: ChannelMessage) => m.author_kind === "user" && m.author_user_id === meId;
    const list = visibleMessages.filter((m) => m.channel_id === current);
    if (!list.length) return;
    let left = unreadMark.unread;
    let at: number | null = null;
    for (let i = list.length - 1; i >= 0 && left > 0; i--) {
      if (mine(list[i])) continue;
      at = list[i].id;
      left -= 1;
    }
    setUnreadMark({ ...unreadMark, id: at ?? -1 });
  }, [unreadMark, visibleMessages, current, meId]);
  const markId = unreadMark?.channel === current && unreadMark.id && unreadMark.id > 0 ? unreadMark.id : null;
  const [sending, setSending] = useState<OutgoingPost[]>([]);
  const patchSending = (clientId: string, patch: Partial<OutgoingPost>) =>
    setSending((list) => list.map((item) => (item.clientId === clientId ? { ...item, ...patch } : item)));
  const settled = useRef(new Set<string>());
  const freshMessage = useFreshMessages(agentId ? null : current, visibleMessages.map((m) => String(m.id)), (id) => settled.current.has(id));

  const saveEdit = async (messageId: number, text: string) => {
    if (!current) return;
    const channel = current;
    const updated = await worldApi.editChannelMessage(channel, messageId, text);
    const cached = channelCache.current.get(channelScopeKey(channel));
    const source = activeChannel.current === channel ? channelMessagesRef.current : cached?.messages ?? [];
    const next = source.map((message) => message.id === updated.id ? updated : message);
    rememberChannel(channel, { messages: next });
    if (activeChannel.current === channel) {
      channelMessagesRef.current = next;
      setMessages((current) => activeChannel.current === channel ? next : current);
    }
    setEditing((current) => current === messageId ? null : current);
  };

  const files = useAttachments();
  const [dictated, setDictated] = useState(false);
  const [quote, setQuote] = useQuote(current ? `channel:${current}` : null);

  const matchedServerIds = useRef(new Set<number>());
  const deliver = async (item: OutgoingPost) => {
    const slow = window.setTimeout(
      () =>
        setSending((list) =>
          list.map((cur) => (cur.clientId === item.clientId && cur.status === "sending" && !cur.note ? { ...cur, note: "Still sending" } : cur)),
        ),
      SLOW_SEND_MS,
    );
    let sent: ChannelMessage | null = null;
    try {
      for (let attempt = 0; ; attempt++) {
        try {
          sent = await worldApi.postChannel(item.targetKey, item.body, item.ids, undefined, item.spoken || undefined, item.quote);
          break;
        } catch (err) {
          const failure = sendFailure(err);
          if (attempt >= SEND_RETRY_DELAYS.length || !failure.retry) throw err;
          if (!browserOnline()) {
            patchSending(item.clientId, { note: "Waiting for connection" });
            if (!(await waitForOnline(OFFLINE_WAIT_MS))) throw err;
          } else {
            patchSending(item.clientId, { note: failure.retrying });
            const { promise, resolve } = Promise.withResolvers<void>();
            window.setTimeout(resolve, SEND_RETRY_DELAYS[attempt]);
            await promise;
          }
          const recent = await worldApi.channelMessages(item.targetKey).catch(() => null);
          if (recent) {
            const matched = matchRetryConfirmedMessage(
              item,
              recent.filter((m) => m.channel_id === item.targetKey),
              matchedServerIds.current,
              { meId },
            );
            if (matched) {
              matchedServerIds.current.add(matched.id);
              sent = matched;
              break;
            }
          }
        }
      }
    } catch (err) {
      window.clearTimeout(slow);
      setSending((list) => failOptimisticSend(list, item.clientId, sendFailure(err).reason));
      return;
    }
    window.clearTimeout(slow);
    if (sent) settled.current.add(String(sent.id));
    setSending((list) => removeOptimisticSend(list, item.clientId));
    if (sent) {
      const pending = pendingSent.current.get(sent.channel_id) ?? new Map<number, ChannelMessage>();
      pending.set(sent.id, sent);
      pendingSent.current.set(sent.channel_id, pending);
      if (activeChannel.current === sent.channel_id) {
        const selected = channelMessagesRef.current.filter((message) => message.channel_id === sent.channel_id);
        const next = selected.some((message) => message.id === sent.id) ? selected : [...selected, sent].sort((a, b) => a.id - b.id);
        channelMessagesRef.current = next;
        rememberChannel(sent.channel_id, { messages: next });
        setMessages((current) => activeChannel.current === sent.channel_id ? next : current);
      } else {
        const cached = channelCache.current.get(channelScopeKey(sent.channel_id));
        const rows = cached?.messages ?? [];
        const next = rows.some((message) => message.id === sent.id) ? rows : [...rows, sent].sort((a, b) => a.id - b.id);
        rememberChannel(sent.channel_id, { messages: next });
      }
      notifyPresenceMessageSent("channel", sent.channel_id);
      if (item.spoken) expectSpokenReply(`channel:${item.targetKey}`);
    }
    if (activeChannel.current === item.targetKey) loadCurrent();
    follow.stick();
  };

  const retrySend = (clientId: string) => {
    const item = sending.find((cur) => cur.clientId === clientId);
    if (!item || item.status !== "failed") return;
    const fresh = { ...item, status: "sending" as const, reason: undefined, note: undefined };
    patchSending(clientId, fresh);
    follow.stick();
    void deliver(fresh);
  };

  const editFailed = (clientId: string) => {
    const item = sending.find((cur) => cur.clientId === clientId);
    if (!item) return;
    setSending((list) => removeOptimisticSend(list, clientId));
    setDraft(draft.trim() ? `${item.body}\n${draft}` : item.body);
    if (item.quote) setQuote(item.quote);
  };

  const discardFailed = (clientId: string) => setSending((list) => removeOptimisticSend(list, clientId));

  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!current || (!draft.trim() && !files.ready.length) || files.uploading) return;
    const item: OutgoingPost = {
      clientId: nextClientMutationId("cmsg"),
      targetKey: current,
      createdAt: new Date().toISOString(),
      body: draft.trim(),
      knownIds: new Set(channelMessagesRef.current.filter((m) => m.channel_id === current).map((m) => m.id)),
      quote,
      attachments: files.pending.flatMap((p) => (p.attachment ? [p.attachment as Attachment] : [])),
      ids: files.ready,
      spoken: dictated,
      status: "sending",
    };
    setSending((list) => [...list, item]);
    setDraft("");
    files.clear();
    follow.stick();
    setDictated(false);
    setQuote(null);
    await deliver(item);
  };

  const sendText = async (text: string) => {
    if (!current || !text.trim()) return;
    const item: OutgoingPost = {
      clientId: nextClientMutationId("cmsg"),
      targetKey: current,
      createdAt: new Date().toISOString(),
      body: text.trim(),
      knownIds: new Set(channelMessagesRef.current.filter((m) => m.channel_id === current).map((m) => m.id)),
      quote: null,
      attachments: [],
      ids: [],
      spoken: false,
      status: "sending",
    };
    setSending((list) => [...list, item]);
    follow.stick();
    await deliver(item);
  };

  useEffect(() => {
    if (!picking) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setPicking(false);
        setDmFilter("");
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [picking]);

  useEffect(() => {
    if (!creating) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !creatingBusy) {
        e.preventDefault();
        e.stopPropagation();
        setCreating(false);
        setCreateError(null);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [creating, creatingBusy]);

  const normalizedChannelName = newName
    .trim()
    .toLowerCase()
    .replace(/^#+/, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");

  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newName.trim();
    if (!trimmed || creatingBusy) return;
    setCreatingBusy(true);
    setCreateError(null);
    const creationCurrent = channelCreates.begin();
    const request = onBeginNavigation?.();
    const ch = await worldApi.createChannel(trimmed, newTopic.trim()).catch(() => null);
    setCreatingBusy(false);
    if (ch) {
      loadChannels();
      if (!creationCurrent() || (request && !request.current())) return;
      setCreating(false);
      setNewName("");
      setNewTopic("");
      setCreateError(null);
      if (onNavigate) onNavigate({ kind: "channel", id: ch.id, loaded: true, detail: ch }, request);
      else setCurrent(ch.id);
    } else {
      setCreateError("Could not create that channel. Try another name.");
    }
  };

  const dm = async (p: Person) => {
    if (onNavigate) {
      onNavigate({ kind: "chat-person", id: p.id });
      return;
    }
    const ch = await worldApi.openDm(p.id).catch(() => null);
    if (ch) {
      loadChannels();
      setCurrent(ch.id);
    }
  };

  const addMember = async (value: string) => {
    if (!current || !value) return;
    const [kind, id] = value.split(":") as ["user" | "agent", string];
    setAdding(value);
    await worldApi.addMember(current, kind, id).catch(() => {});
    setAdding("");
    loadDetail();
    loadCurrent();
  };

  const mention = (name: string) => {
    setDraft((d) => `${d}${d && !d.endsWith(" ") ? " " : ""}@${handleOf(name)} `);
    inputRef.current?.focus();
  };

  const drafted = useDraftKeys([...talkable.map((a) => `agent:${a.id}:talk`), ...channels.map((c) => `channel:${c.id}`)]);
  const draftMark = (key: string, selected: boolean) =>
    drafted.has(key) && !selected ? (
      <PencilSimple size={12} weight="bold" className="shrink-0 text-w-muted" aria-label="Unsent draft" />
    ) : null;
  const [filter, setFilter] = useState("");
  const asideRef = useRef<HTMLElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.altKey || e.metaKey || e.ctrlKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      const rows = [...(asideRef.current?.querySelectorAll<HTMLButtonElement>("button[data-chat-item]:not([data-picker])") ?? [])].filter((b) => b.getClientRects().length > 0);
      if (!rows.length) return;
      e.preventDefault();
      const step = e.key === "ArrowDown" ? 1 : -1;
      const at = rows.findIndex((b) => b.dataset.current !== undefined);
      for (let i = 1; i <= rows.length; i++) {
        const next = rows[(at + step * i + rows.length * 2) % rows.length];
        if (!e.shiftKey || next.dataset.unread !== undefined) {
          next.click();
          return;
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const [collapsed, setCollapsed] = useState<string[]>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(SECTIONS_KEY) ?? "[]");
      return Array.isArray(saved) ? saved.filter((k): k is string => typeof k === "string") : [];
    } catch {
      return [];
    }
  });
  const folded = (id: string) => !filter && collapsed.includes(id);
  const toggleSection = (id: string) =>
    setCollapsed((prev) => {
      const next = prev.includes(id) ? prev.filter((k) => k !== id) : [...prev, id];
      try {
        localStorage.setItem(SECTIONS_KEY, JSON.stringify(next));
      } catch {}
      return next;
    });
  const shownAgents = talkable.filter((a) => matchesQuery(filter, a.name, a.slug, a.expertise, ...(a.tags ?? [])));
  const agentRow = (a: WorldAgent) => {
    const on = agentId === a.id;
    const unread = !on ? agentUnread[a.id] ?? 0 : 0;
    const questJobs = dedupeAgentJobs(a.jobs);
    const working = questJobs.length > 0;
    const showUnread = unread > 0 && !(on && (!listShown || !compact));
    const dot = a.status === "error" || a.status === "waiting" || working;
    const state = a.status === "error" ? "Needs a fix" : a.status === "waiting" ? "Needs you" : a.status === "thinking" ? "Thinking" : working ? `${questJobs.length > 1 ? `${questJobs.length} tasks` : "On a task"}` : "Free";
    return (
      <li key={a.id}>
        <button type="button" onClick={() => selectAgent(a.id)} {...prefetchers.agentProps(a)} title={`${a.name}, ${state.toLowerCase()}`} data-chat-item data-current={on || undefined} data-unread={showUnread || undefined} className={cn(NAV_ITEM, on ? NAV_ON : NAV_OFF)}>
          <span className="relative shrink-0">
            <AgentFace agent={a} size={22} />
            {dot && (
              <span className={cn("absolute -bottom-1 -right-1 grid place-items-center rounded-full p-px", on ? "bg-w-paper" : "bg-w-sand")}>
                <StatusMark status={a.status === "thinking" ? "idle" : a.status} working={working} size={10} />
              </span>
            )}
          </span>
          <span className={cn("min-w-0 flex-1 truncate", (a.status === "waiting" || showUnread) && "font-semibold text-w-strong")}>
            {a.status === "thinking" ? <Shimmer>{a.name}</Shimmer> : a.name}
          </span>
          {draftMark(`agent:${a.id}:talk`, on)}
          {a.id === mainId && <Star size={12} weight="fill" className="shrink-0 text-w-warn" aria-label="Main agent" />}
          {showUnread ? (
            <span className={UNREAD} aria-label={`${unread} unread`}>{unread > 99 ? "99+" : unread}</span>
          ) : a.status === "waiting" ? (
            <span className="shrink-0 text-w-3xs font-semibold text-w-alert">Needs you</span>
          ) : null}
        </button>
      </li>
    );
  };
  const allOwnAgents = shownAgents.filter((a) => !a.owner_user_id || a.owner_user_id === meId);
  const teamGroups = useMemo(() => {
    const placed = new Set<string>();
    const groups: { id: string; name: string; list: WorldAgent[] }[] = [];
    for (const t of teams) {
      if (t.owner_user_id !== meId) continue;
      const ids = new Set(t.members.filter((m) => m.member_kind === "agent").map((m) => m.member_id));
      const list = allOwnAgents.filter((a) => ids.has(a.id) && !placed.has(a.id));
      if (list.length === 0) continue;
      list.forEach((a) => placed.add(a.id));
      groups.push({ id: t.id, name: t.name, list });
    }
    return { groups, placed };
  }, [teams, allOwnAgents, meId]);
  const ownAgents = allOwnAgents.filter((a) => !teamGroups.placed.has(a.id));
  const otherGroups = useMemo(() => {
    const groups = new Map<string, WorldAgent[]>();
    for (const a of shownAgents) {
      if (!a.owner_user_id || a.owner_user_id === meId) continue;
      groups.set(a.owner_user_id, [...(groups.get(a.owner_user_id) ?? []), a]);
    }
    return [...groups.entries()];
  }, [shownAgents, meId]);
  const ownerLabel = (owner: string) => {
    const person = people.find((p) => p.id === owner);
    return `${person ? personName(person) : "Someone"}'s agents`;
  };
  const typistOwner = (agentId: string) => {
    const agent = agents.find((a) => a.id === agentId);
    if (!agent?.owner_user_id || agent.owner_user_id === meId) return null;
    const person = people.find((p) => p.id === agent.owner_user_id);
    return person ? personName(person) : null;
  };
  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(agents.map((a) => [a.id, portraitOf(a)])), [agents, artVersion]);
  const candidates = useMemo<MentionCandidate[]>(
    () => buildMentionCandidates({ agents, people, detail, meId, portraits }),
    [agents, people, detail, meId, portraits],
  );
  const picker = useMentionPicker({ value: draft, onChange: setDraft, inputRef, candidates });
  const channelsOnly = channels.filter((c) => c.kind === "channel" && matchesQuery(filter, c.name, c.topic));
  const dms = channels.filter((c) => c.kind === "dm" && matchesQuery(filter, c.peers ?? "Direct message"));
  const teamChannels = channels.filter((c) => c.kind === "team" && matchesQuery(filter, c.name, c.topic));
  const memberKeys = useMemo(() => new Set((detail?.members ?? []).map((m) => `${m.member_kind}:${m.member_id}`)), [detail]);
  const agentsByHandle = useAgentHandles(agents);
  const peopleByHandle = usePersonHandles(people);
  const openPerson = (id: string) => {
    const person = people.find((p) => p.id === id);
    if (person && id !== meId) void dm(person);
  };
  const openThread = current && !agentId && thread?.channel === current ? thread.root : null;
  const runners = useMemo(() => channelRunnersMap(agents, meId), [agents, meId]);
  const runnerOf = (m: ChannelMessage) => (m.author_kind === "agent" && m.author_agent_id ? runners.get(m.author_agent_id) ?? null : null);
  const threadItem = (m: ChannelMessage): ThreadItem => channelThreadItem(m, agents, people, portraits, runners, canPost, meId, selectAgent, (p) => void dm(p));
  const dmTitle = (c: { id: string; peers?: string | null }) => formatDmTitle(c, detail, meId);
  const dmAvatarId = (c: { id: string; peers?: string | null; peer_id?: string | null }) => dmPeerId(c, detail, meId, people);
  const chatSearch = useChatSearch();
  const threadVisible = !listShown || !compact;
  const searchInHeader = !compact;
  const chatSearchBar = searchInHeader ? <ChatSearchTrigger search={chatSearch} /> : null;
  const noSidebarMatches = Boolean(filter.trim()) && channelsOnly.length === 0 && teamChannels.length === 0 && shownAgents.length === 0 && dms.length === 0;
  useTabTitle(agentId ? undefined : current && detail && detail.id === current ? (detail.kind === "dm" ? dmTitle(detail) : `#${detail.name}`) : current ? undefined : null);

  const presenceKey = agentId
    ? `a:${agentId}`
    : detail && detail.id === current && detail.kind === "dm"
      ? detail.members
          .filter((m) => m.member_kind === "user" && m.member_id !== meId)
          .map((m) => `u:${m.member_id}`)
          .sort()
          .join(",")
      : "";
  const presence = useMemo(() => {
    const keys = presenceKey ? presenceKey.split(",") : [];
    return {
      agentIds: keys.filter((k) => k.startsWith("a:")).map((k) => k.slice(2)),
      personIds: keys.filter((k) => k.startsWith("u:")).map((k) => k.slice(2)),
    };
  }, [presenceKey]);

  return (
    <ChatPresenceContext.Provider value={presence}>
    <div
      data-message-jump-tab={companionTabKey}
      role={compact ? "region" : "dialog"}
      aria-modal={compact ? undefined : true}
      aria-label={compact ? "Channels" : "Chat"}
      className={cn(compact ? "flex h-full w-full flex-col overflow-hidden" : WINDOW, !compact && "pointer-events-auto flex h-full w-full flex-col overflow-hidden")}
    >
      {!compact && (
        <WindowHeader
          title="Chat"
          className={cn("group-data-tabs/app:hidden", !listShown && (selectedAgent || detail) && "max-md:hidden [@media(max-height:500px)]:hidden")}
          subtitle="Channels, teams, agents and direct messages. @mention an agent to pull it in"
          onClose={onClose}
        />
      )}
      <div className="relative flex min-h-0 flex-1 @container/chat">
        <div className={cn("relative min-h-0 shrink-0", listShown ? "flex w-full sm:w-auto" : "hidden sm:flex")}>
        <aside
          ref={asideRef}
          onKeyDown={(e) => {
            if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
            const rows = [...(asideRef.current?.querySelectorAll<HTMLButtonElement>("button[data-chat-item]") ?? [])];
            const at = rows.indexOf(document.activeElement as HTMLButtonElement);
            if (at < 0) return;
            e.preventDefault();
            rows[at + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
          }}
          style={listPane.style}
          className={cn(
            "min-h-0 shrink-0 flex-col overflow-y-auto overflow-x-hidden scrollbar-gutter-stable border-r border-w-line px-2.5 pb-4 text-w-sm sm:[&>*:not(.absolute)]:min-w-55",
            listMoving && "transition-[width,opacity,padding,visibility] duration-300 ease-w-drawer motion-reduce:transition-none",
            !compact && "sm:flex",
            !compact && (listHidden ? "sm:invisible sm:w-0! sm:border-r-0 sm:px-0 sm:opacity-0" : listPane.custom ? "sm:w-(--pane-w)" : "sm:w-60 xl:w-64"),
            NAV_GLIDE,
            SIDEBAR,
            listShown ? "flex w-full" : "hidden",
          )}
        >
          <Glide hover=".nav-off" className={NAV_PILL} />
          <div className={cn(SIDEBAR_BAR, "-mx-2.5 mb-1 px-2.5")}>
            {searchInHeader && (
              <span className="hidden min-w-0 flex-1 items-center gap-2 text-w-sm font-semibold text-w-strong sm:inline-flex">
                <span className="truncate">Conversations</span>
              </span>
            )}
            <FilterField
              value={filter}
              onChange={setFilter}
              placeholder="Find a chat"
              shortcut={!searchInHeader}
              className={cn("w-full", searchInHeader && "sm:hidden")}
              onEnter={() => asideRef.current?.querySelector<HTMLButtonElement>("button[data-chat-item]")?.click()}
              onArrowDown={() => asideRef.current?.querySelector<HTMLButtonElement>("button[data-chat-item]")?.focus()}
            />
          </div>
          {!channelsLoaded ? (
            <ListSkeleton rows={6} compact label="Loading chats" />
          ) : noSidebarMatches ? (
            <div className="px-1 pt-2">
              <ListEmpty search>No conversations match &ldquo;{filter.trim()}&rdquo;.</ListEmpty>
            </div>
          ) : (
          <div className="flex flex-col">
          <ChatSection id="channels" unread={channelsOnly.reduce((n, c) => n + ((!agentId && current === c.id && threadVisible) ? 0 : c.unread), 0)} title="Channels" count={channelsOnly.length} collapsed={folded("channels")} onToggle={toggleSection} action={
            <button type="button" onClick={() => { onBeginNavigation?.(); setCreateError(null); setCreating(true); }} aria-label="New channel" title="New channel" className="grid h-6 w-6 place-items-center rounded-md border border-transparent text-w-muted transition-colors hover:border-w-line2 hover:bg-w-paper hover:text-w-strong touch:h-9 touch:w-9">
              <Plus size={13} weight="bold" />
            </button>
          }>
          {channelsFailed && !channelsOnly.length && (
            <InlineError onRetry={loadChannels} className="mx-1 mb-1">
              Channels could not load.
            </InlineError>
          )}
          <ul className="space-y-0.5">
            {channelsOnly.map((c) => {
              const activeRow = !agentId && current === c.id;
              const showUnread = c.unread > 0 && !(activeRow && threadVisible);
              return (
              <li key={c.id}>
                <button type="button" onClick={() => onNavigate ? onNavigate({ kind: "channel", id: c.id, loaded: true }) : setCurrent(c.id)} {...prefetchers.channelProps(c.id)} data-chat-item data-current={activeRow || undefined} data-unread={showUnread || undefined} className={cn(NAV_ITEM, activeRow ? NAV_ON : NAV_OFF)}>
                  <span className="grid h-5.5 w-5.5 shrink-0 place-items-center text-w-muted">
                    <Hash size={15} weight="bold" />
                  </span>
                  <span className={cn("min-w-0 flex-1 truncate", showUnread && "font-semibold text-w-strong")}>{c.name}</span>
                  {draftMark(`channel:${c.id}`, activeRow)}
                  {showUnread && <span className={UNREAD}>{c.unread}</span>}
                </button>
              </li>
              );
            })}
          </ul>
          {channelsOnly.length === 0 && !creating && !channelsFailed && (
            <ListEmpty search={!!filter} className="mt-1">
              {filter ? "No channels match." : "No channels yet."}
            </ListEmpty>
          )}
          </ChatSection>
          {teamChannels.length > 0 && (
            <ChatSection id="teams" unread={teamChannels.reduce((n, c) => n + ((!agentId && current === c.id && threadVisible) ? 0 : c.unread), 0)} title="Teams" count={teamChannels.length} collapsed={folded("teams")} onToggle={toggleSection}>
            <ul className="space-y-0.5">
              {teamChannels.map((c) => {
                const activeRow = !agentId && current === c.id;
                const showUnread = c.unread > 0 && !(activeRow && threadVisible);
                return (
                <li key={c.id}>
                  <button type="button" onClick={() => onNavigate ? onNavigate({ kind: "channel", id: c.id, loaded: true }) : setCurrent(c.id)} {...prefetchers.channelProps(c.id)} data-chat-item data-current={activeRow || undefined} data-unread={showUnread || undefined} className={cn(NAV_ITEM, activeRow ? NAV_ON : NAV_OFF)}>
                    <span className="grid h-5.5 w-5.5 shrink-0 place-items-center text-w-muted">
                      <UsersThree size={15} weight="bold" />
                    </span>
                    <span className={cn("min-w-0 flex-1 truncate", showUnread && "font-semibold text-w-strong")}>{c.name}</span>
                    {draftMark(`channel:${c.id}`, activeRow)}
                    {showUnread && <span className={UNREAD}>{c.unread}</span>}
                  </button>
                </li>
                );
              })}
            </ul>
            </ChatSection>
          )}
          {(shownAgents.length > 0 || onCreateAgent) && (
            <ChatSection
              id="agents"
              title="Agents"
              unread={shownAgents.reduce((n, a) => n + ((agentId === a.id && threadVisible) ? 0 : (agentUnread[a.id] ?? 0)), 0)}
              count={shownAgents.length}
              collapsed={folded("agents")}
              onToggle={toggleSection}
              action={
                onCreateAgent ? (
                  <button
                    type="button"
                    onClick={() => {
                      onBeginNavigation?.();
                      onCreateAgent();
                    }}
                    aria-label="New agent"
                    title="New agent"
                    className="grid h-6 w-6 place-items-center rounded-md border border-transparent text-w-muted transition-colors hover:border-w-line2 hover:bg-w-paper hover:text-w-strong touch:h-9 touch:w-9"
                  >
                    <Plus size={13} weight="bold" />
                  </button>
                ) : undefined
              }
            >
              {shownAgents.length === 0 ? (
                <ListEmpty search={!!filter} className="mt-1">
                  {filter ? "No agents match." : "No agents yet. Tap + to create one."}
                </ListEmpty>
              ) : (
                <>
                  <ul className="mb-2 space-y-0.5">{ownAgents.map(agentRow)}</ul>
                  {teamGroups.groups.map((g) => (
                    <ChatGroup key={g.id} title={g.name} count={g.list.length} initialOpen icon={<UsersThree size={13} weight="bold" className="shrink-0" />}>
                      {g.list.map(agentRow)}
                    </ChatGroup>
                  ))}
                  {otherGroups.map(([owner, list]) => (
                    <ChatGroup key={owner} title={ownerLabel(owner)} count={list.length} initialOpen={list.some((a) => a.id === agentId)} forceOpen={!!filter}>
                      {list.map(agentRow)}
                    </ChatGroup>
                  ))}
                </>
              )}
            </ChatSection>
          )}
          </div>
          )}
        </aside>
        {!compact && !listHidden && <PaneResizer pane={listPane} edge="right" label="Resize the chat list" className="hidden sm:block" onCollapse={toggleList} />}
        {!compact && (
          <SidebarEdgeToggle
            open={!listHidden}
            onToggle={toggleList}
            showLabel="Show the chat list"
            hideLabel="Hide the chat list"
            className="hidden sm:grid"
          />
        )}
        </div>

        <section className={cn("@container/thread relative min-w-0 flex-1 flex-row overflow-hidden", listShown ? cn("hidden", !compact && "sm:flex") : "flex")}>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {selectedAgent && renderAgent ? (
            <div key={selectedAgent.id} className="flex min-h-0 flex-1 flex-col">
              {renderAgent(selectedAgent, { back: backToChats, open: selectAgent, foreground: conversationForeground, headerSearch: chatSearchBar })}
            </div>
          ) : shown ? (
            <>
              <header ref={channelHead} className={cn(VIEW_BAR, "bg-w-paper sm:px-4")}>
                {!locked && (
                  <button type="button" onClick={backToChats} aria-label="Back to chats" className={cn(GHOST_ICON_BTN, "h-8! w-8!", !compact && "sm:hidden")}>
                    <ArrowLeft size={16} weight="bold" />
                  </button>
                )}
                {shown.kind === "dm" ? (
                  <PersonAvatar id={dmAvatarId(shown)} name={dmTitle(shown)} size={26} soft />
                ) : (
                  <span className="grid h-7 w-7 shrink-0 place-items-center rounded-md bg-w-aqua text-w-link ring-1 ring-inset ring-w-teal/30">
                    {shown.kind === "team" ? <UsersThree size={15} weight="duotone" /> : <Hash size={15} weight="duotone" />}
                  </span>
                )}
                <div className="flex min-w-0 flex-1 items-center gap-2">
                  <h2
                    title={shown.kind === "dm" ? dmTitle(shown) : shown.name}
                    className={cn(
                      "min-w-0 truncate text-w-sm font-semibold leading-none text-w-strong @sm/thread:text-w-base",
                      shown.topic && "@md/thread:max-w-[50%] @md/thread:shrink-0",
                    )}
                  >
                    {shown.kind === "dm" ? dmTitle(shown) : shown.name}
                  </h2>
                  {shown.topic && (
                    <>
                      <span aria-hidden className="hidden h-3.5 w-px shrink-0 bg-w-line @md/thread:block" />
                      <PopoverPrimitive.Root>
                        <PopoverPrimitive.Trigger asChild>
                          <button
                            type="button"
                            title={shown.topic}
                            aria-label="Channel topic"
                            className={cn(
                              "hidden min-w-0 truncate rounded-md px-1 py-0.5 text-left text-w-xs text-w-muted transition-colors hover:bg-w-sand/70 hover:text-w-text @md/thread:block",
                              FOCUS,
                              "focus-visible:ring-offset-0",
                            )}
                          >
                            {shown.topic}
                          </button>
                        </PopoverPrimitive.Trigger>
                        <PopoverPrimitive.Portal>
                          <PopoverPrimitive.Content side="bottom" align="start" sideOffset={8} collisionPadding={12} className={cn(MENU, "w-72 max-w-(--radix-popover-content-available-width) p-3")}>
                            <p className="truncate text-w-xs font-semibold text-w-muted">
                              {shown.kind === "team" ? shown.name : shown.kind === "dm" ? dmTitle(shown) : `#${shown.name}`}
                            </p>
                            <p className="mt-1 whitespace-pre-wrap wrap-break-word text-w-xs leading-relaxed text-w-text">{shown.topic}</p>
                          </PopoverPrimitive.Content>
                        </PopoverPrimitive.Portal>
                      </PopoverPrimitive.Root>
                    </>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  {shown.kind !== "dm" && shown.members.length > 0 && (
                    <span className="flex items-center gap-1.5 motion-safe:animate-w-fade">
                      <AvatarGroup
                        className="hidden @lg/thread:flex"
                        overflow={Math.max(0, shown.members.length - 6)}
                        overflowSlot={
                          shown.members.length > 6 ? (
                            <ChannelMembersPopover
                              members={shown.members}
                              topic={shown.topic}
                              portraits={portraits}
                              onMention={mention}
                              trigger={(
                                <button
                                  type="button"
                                  aria-label={`Show all ${shown.members.length} members`}
                                  className={cn(
                                    "relative z-0 flex rounded-lg border-2 border-w-paper bg-w-paper shadow-[0_1px_0_rgb(var(--w-ink)/0.16)] transition-transform duration-150 hover:-translate-y-0.5 motion-reduce:hover:translate-none",
                                    FOCUS,
                                    "focus-visible:ring-offset-0",
                                  )}
                                >
                                  <span className="flex h-7 min-w-7 items-center justify-center rounded-md border border-w-line2 bg-w-sand px-1.5 touch:h-9 touch:min-w-9 text-w-2xs font-semibold tabular-nums text-w-text2 hover:border-w-ink/50 hover:text-w-strong">
                                    +{shown.members.length - 6}
                                  </span>
                                </button>
                              )}
                            />
                          ) : undefined
                        }
                        items={shown.members.slice(0, 6).map((m) => ({
                          key: `${m.member_kind}:${m.member_id}`,
                          label: m.name,
                          actionLabel: `Mention ${m.name}`,
                          onClick: () => mention(m.name),
                          node: m.member_kind === "agent" ? (
                            <AgentAvatar portrait={memberPortrait(m, portraits)} emoji={m.emoji} size={24} soft />
                          ) : (
                            <PersonAvatar id={m.member_id} name={m.name} size={24} soft />
                          ),
                        }))}
                      />
                      <ChannelMembersPopover
                        members={shown.members}
                        topic={shown.topic}
                        portraits={portraits}
                        onMention={mention}
                        trigger={(
                          <button
                            type="button"
                            aria-label={`Show all ${shown.members.length} ${shown.members.length === 1 ? "member" : "members"}`}
                            className={cn(
                              "inline-flex h-8 shrink-0 items-center gap-1.5 rounded-md border border-w-line2 bg-w-field/85 px-2 touch:h-10 touch:px-2.5 text-w-xs font-semibold tabular-nums text-w-text2 transition-colors hover:border-w-ink/50 hover:bg-w-sand hover:text-w-strong @lg/thread:hidden",
                              FOCUS,
                              "focus-visible:ring-offset-0",
                            )}
                          >
                            <span className="hidden items-center -space-x-1.5 @sm/thread:flex">
                              {shown.members.slice(0, 2).map((m) => (
                                <span key={`${m.member_kind}:${m.member_id}`} className="flex rounded-md border border-w-paper bg-w-paper">
                                  {m.member_kind === "agent" ? (
                                    <AgentAvatar portrait={memberPortrait(m, portraits)} emoji={m.emoji} size={18} soft />
                                  ) : (
                                    <PersonAvatar id={m.member_id} name={m.name} size={18} soft />
                                  )}
                                </span>
                              ))}
                            </span>
                            <UsersThree size={13} weight="bold" aria-hidden className="@sm/thread:hidden" />
                            <span>{shown.members.length}</span>
                          </button>
                        )}
                      />
                    </span>
                  )}
                  {shown.kind === "channel" && (
                    <EntityPicker
                      size="md"
                      ariaLabel="Add to channel"
                      disabled={!!adding || !detail}
                      emptyMessage="Everyone is already in this channel."
                      onSelect={(value) => void addMember(value)}
                      agents={agents
                        .filter((a) => !memberKeys.has(`agent:${a.id}`) && (a.visibility === "public" || a.owner_user_id === meId))
                        .map((agent) => ({ value: `agent:${agent.id}`, agent }))}
                      people={people
                        .filter((p) => !memberKeys.has(`user:${p.id}`))
                        .map((person) => ({ value: `user:${person.id}`, person, label: personName(person) }))}
                    />
                  )}
                  {chatSearchBar}
                </div>
              </header>
              <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
                <div className="relative flex min-h-0 flex-1 flex-col">
                  <div ref={channelBody} className="flex min-h-0 flex-1 flex-col overflow-y-auto pb-5 pt-4 *:first:mt-auto">
                  {!channelLoaded && visibleMessages.length === 0 && <ChatSkeleton rows={4} label="Loading the conversation" />}
                  {visibleMessages.length === 0 && !sending.some((item) => item.targetKey === current) && channelLoaded && (
                  <ChatStart
                    className="mb-2"
                    icon={shown.kind === "dm" ? UserCircle : Hash}
                    title={shown.kind === "dm" ? `Your messages with ${dmTitle(shown)} will show up here` : `#${shown.name} starts here`}
                    description={shown.kind === "team" ? "The team coordinates here. Your messages reach the team lead, and @mention pulls in a teammate." : shown.kind === "dm" ? "Only the two of you see this chat." : "Type @ below to mention a person or pull an agent in."}
                    greeting={shown.kind === "dm" ? "Hi!" : "Hi everyone!"}
                    onSend={(text) => void sendText(text)}
                  />
                )}
                {visibleMessages.map((m, i) => {
                  const first = startsGroup(m, visibleMessages[i - 1]);
                  const agent = m.author_agent_id ? agents.find((a) => a.id === m.author_agent_id) : undefined;
                  const person = m.author_user_id ? people.find((p) => p.id === m.author_user_id) : undefined;
                  const mine = m.author_kind === "user" && !!meId && m.author_user_id === meId;
                  const name = m.author_name ?? "Someone";
                  const owner = agent?.owner_user_id && agent.owner_user_id !== meId ? people.find((p) => p.id === agent.owner_user_id) : undefined;
                  const subject: ProfileSubject | null =
                    m.author_kind === "agent" && agent
                      ? { kind: "agent", agent, portrait: portraits[agent.id], ownerName: owner ? personName(owner) : null, onOpen: () => selectAgent(agent.id) }
                      : m.author_kind === "user"
                        ? { kind: "person", person, userId: m.author_user_id, name, you: mine, onMessage: !mine && person ? () => void dm(person) : undefined }
                        : null;
                  const avatarNode =
                    m.author_kind === "agent" ? (
                      <AgentAvatar portrait={authorPortrait(m, agent, portraits)} emoji={m.author_emoji} soft />
                    ) : (
                      <PersonAvatar id={m.author_user_id ?? name} name={name} soft />
                    );
                  return (
                    <Fragment key={m.id}>
                      <div className="px-4">
                        <DayDivider at={m.created_at} previous={visibleMessages[i - 1]?.created_at} />
                      </div>
                      {m.id === markId && <UnreadLine count={unreadMark?.unread ?? 0} />}
                      <MessageRow
                        id={channelRef(m.id)}
                        first={first}
                        createdAt={m.created_at}
                        highlighted={highlighted === channelRef(m.id)}
                        editing={editing === m.id}
                        fresh={freshMessage(String(m.id)) && !mine && "in"}
                        className={cn("sm:px-5", mine && freshMessage(String(m.id)) && "origin-bottom-left motion-safe:animate-w-msg-send motion-reduce:animate-w-fade")}
                        avatar={
                          subject ? (
                            <AuthorProfilePopover subject={subject}>
                              <button type="button" aria-label={`Inspect ${name}`} className="block rounded-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal">
                                {avatarNode}
                              </button>
                            </AuthorProfilePopover>
                          ) : (
                            avatarNode
                          )
                        }
                        header={
                          <MessageAuthor
                            name={name}
                            agent={m.author_kind === "agent"}
                            you={mine}
                            createdAt={m.created_at}
                            editedAt={m.edited_at}
                            renderName={
                              subject
                                ? (label) => (
                                    <AuthorProfilePopover subject={subject}>
                                      <button type="button" className="font-semibold text-w-strong transition-colors hover:text-w-link">
                                        {label}
                                      </button>
                                    </AuthorProfilePopover>
                                  )
                                : undefined
                            }
                          >
                            {m.meta?.spoken && <SpokenMark />}
                          </MessageAuthor>
                        }
                        actions={{
                          onReply: () => openLocalThread(m),
                          copy: m.body,
                          link: channelRef(m.id),
                          onEdit: canPost && mine && !!m.body ? () => setEditing(m.id) : undefined,
                          onDelete: canPost && mine && !(m.reply_count ?? 0) ? () => removeMessage(m.channel_id, m.id) : undefined,
                        }}
                      >
                        <CollapsibleSwap activeKey={editing === m.id ? "edit" : "view"}>
                          {editing === m.id ? (
                            <MessageEditor initial={m.body} candidates={candidates} onSave={(text) => saveEdit(m.id, text)} onCancel={() => setEditing(null)} />
                          ) : (
                            <>
                              {m.meta?.quote && <QuotedBlock quote={m.meta.quote} />}
                              <div className={!first && (m.edited_at || m.meta?.spoken) ? "flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5" : undefined}>
                                <div className="min-w-0 max-w-full">
                                  <div {...quoteProps(`msg:${channelRef(m.id)}`, `${name}'s message${shown.kind === "dm" ? "" : ` in #${shown.name}`}`, `channel:${m.channel_id}`)}>
                                    <RunCommandContext.Provider value={runnerOf(m)}>
                                      <RichText text={m.body} handles={agentsByHandle} people={peopleByHandle} onOpenAgent={selectAgent} onOpenPerson={openPerson} className="select-text text-w-text" />
                                    </RunCommandContext.Provider>
                                  </div>
                                </div>
                                {!first && m.edited_at && <span className="shrink-0 text-w-3xs leading-none text-w-faint">(edited)</span>}
                                {!first && m.meta?.spoken && <SpokenMark className="shrink-0" />}
                              </div>
                            </>
                          )}
                        </CollapsibleSwap>
                        <AttachmentGrid items={m.meta?.attachments ?? []} />
                        <RepliesButton count={m.reply_count ?? 0} lastAt={m.last_reply_at} authors={m.reply_authors} agents={agents} onOpen={() => openLocalThread(m)} />
                      </MessageRow>
                    </Fragment>
                  );
                })}
                {reconcileOptimisticSends(
                  sending.filter((item) => item.targetKey === current),
                  visibleMessages,
                  { meId },
                ).map((item, i) => {
                    const last = visibleMessages[visibleMessages.length - 1];
                    const grouped = i > 0 || (!!last && last.author_kind === "user" && last.author_user_id === meId && Date.parse(item.createdAt) - Date.parse(last.created_at) < 5 * 60_000);
                    const me = people.find((person) => person.id === meId);
                    const myName = me ? personName(me) : "You";
                    return (
                      <MessageRow
                        key={item.clientId}
                        first={!grouped}
                        createdAt={item.createdAt}
                        hover={false}
                        className={cn("origin-bottom-left sm:px-5 motion-safe:animate-w-msg-send motion-reduce:animate-w-fade")}
                        avatar={<PersonAvatar id={meId ?? myName} name={myName} soft />}
                        header={
                          <MessageAuthor name={myName} you createdAt={item.createdAt}>
                            <span className="text-w-2xs">
                              {item.status === "failed" ? <span className="font-semibold text-w-danger">Not sent</span> : <Shimmer>{item.note ?? "Sending"}</Shimmer>}
                            </span>
                          </MessageAuthor>
                        }
                      >
                        {item.quote && <QuotedBlock quote={item.quote} />}
                        <RichText text={item.body} handles={agentsByHandle} people={peopleByHandle} onOpenAgent={selectAgent} onOpenPerson={openPerson} className={item.status === "failed" ? "text-w-text2" : "text-w-text"} />
                        <AttachmentGrid items={item.attachments} />
                        {item.status === "failed" && (
                          <FailedSend reason={item.reason} onRetry={() => retrySend(item.clientId)} onEdit={() => editFailed(item.clientId)} onDiscard={() => discardFailed(item.clientId)} />
                        )}
                      </MessageRow>
                    );
                  })}
                  <ChannelSeen messages={messages} meId={meId} agents={agents} className="px-1" />
                  <div ref={endRef} />
                </div>
                <DayPill endRef={endRef} />
                {markId && <UnreadPill endRef={endRef} count={unreadMark?.unread ?? 0} />}
                <NewMessagesPill show={follow.unseen} away={follow.away} onClick={follow.jump} />
              </div>
              {!canPost ? (
                <p className="border-t border-w-line bg-w-sand p-3 text-w-sm text-w-muted">You have read access, so you can follow along here but not post.</p>
              ) : (
                <div className="px-3 pb-2.5 pt-1 @lg/thread:px-5 @lg/thread:pb-3 [@media(max-height:500px)]:pb-1.5 [@media(max-height:500px)]:pt-0.5" {...files.dropProps}>
                  {(trash || trashError) && (
                    <div role="status" className={cn("mb-2 flex items-center gap-3 rounded-lg border px-3 py-1.5 text-w-sm", trashError ? "border-w-danger/40 bg-w-rose text-w-danger" : "border-w-line2 bg-w-sand text-w-text2")}>
                      <span className="min-w-0 flex-1">{trashError ?? "Message deleted."}</span>
                      {trash ? (
                        <button type="button" onClick={() => setTrash(null)} className="font-semibold text-w-link underline underline-offset-4 transition-[color,text-decoration-color] duration-150 decoration-w-link/30 hover:decoration-w-link">
                          Undo
                        </button>
                      ) : (
                        <button type="button" onClick={() => setTrashError(null)} aria-label="Dismiss" className="text-w-muted hover:text-w-text">
                          <X size={14} weight="bold" />
                        </button>
                      )}
                    </div>
                  )}
                  <div className="@container/composer relative rounded-xl border border-w-line2 bg-w-paper shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)] has-[textarea:focus]:border-w-teal has-[textarea:focus]:ring-1 has-[textarea:focus]:ring-w-teal/20">
                    {picker.popover}
                    {quote && <QuotePreview quote={quote} onClear={() => setQuote(null)} />}
                    <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />
                    <DropHint show={files.dragging} />
                    <form onSubmit={send} className="flex">
                      <VoiceField
                        key={shown.id}
                        composer
                        tools={{
                          start: <AttachButton onFiles={files.add} />,
                          end: <SendButton disabled={files.uploading || (!draft.trim() && !files.ready.length)} />,
                        }}
                        inputRef={inputRef}
                        mention={picker}
                        value={draft}
                        onChange={(v) => {
                          setDraft(v);
                          if (!v) setDictated(false);
                        }}
                        onDictated={() => setDictated(true)}
                        onKey={(e) => {
                          if (picker.onKey(e)) return true;
                          if (e.key !== "ArrowUp" || draft || e.shiftKey || e.metaKey || e.ctrlKey || e.altKey || !canPost) return false;
                          const last = [...messages].reverse().find((m) => m.author_kind === "user" && !!meId && m.author_user_id === meId && !!m.body);
                          if (!last) return false;
                          e.preventDefault();
                          setEditing(last.id);
                          return true;
                        }}
                        placeholder={shown.kind === "dm" ? `Message ${dmTitle(shown)}` : `Message #${shown.name}`}
                        ariaLabel="Message"
                      />
                    </form>
                  </div>
                  <TypingLine
                    channelId={shown.id}
                    replyTo={null}
                    agents={agents}
                    ownerOf={typistOwner}
                    className="mt-1"
                  />
                </div>
              )}
              </div>
            </>
          ) : !channelsLoaded || current || agentId ? (
            <div className="flex-1 overflow-hidden">
              <ChatSkeleton rows={4} label="Loading the conversation" />
            </div>
          ) : (
            <EmptyStage>
              <EmptyState
                size="lg"
                icon={ChatsCircle}
                title="Pick a chat"
                description="Talk to an agent, a channel or a teammate."
                action={
                  <button type="button" onClick={() => (listHidden && !compact && window.matchMedia("(min-width: 640px)").matches ? toggleList() : backToChats())} className={cn(BTN_SECONDARY, !compact && !listHidden && "sm:hidden")}>
                    Show chats
                  </button>
                }
              />
            </EmptyStage>
          )}
          </div>
          <ChatSearchDrawer
            search={chatSearch}
            channels={channels}
            agents={agents}
            people={people}
            onSelectChannel={(id) => (onNavigate ? onNavigate({ kind: "channel", id, loaded: true }) : setCurrent(id))}
            onSelectAgent={selectAgent}
          />
        </section>
        {openThread !== null && current && detail && !compact && <PaneResizer pane={threadPane} edge="left" label="Resize the thread" className="hidden @4xl/chat:block" onCollapse={closeThread} />}
        <AnimatePresence initial={false}>
          {openThread !== null && current && detail && (
            <Fragment key="thread">
              <ThreadPanel
                visible={conversationVisible}
                style={threadPane.style}
                key={`${current}:${openThread}`}
                title="Thread"
                subtitle={detail.kind === "dm" ? dmTitle(detail) : `#${detail.name}`}
                draftKey={`channel:${current}:thread:${openThread}`}
                load={(intent) => navigationDetails.channelReplies(intent, current, focusChannel?.thread?.root === openThread ? focusChannel.thread.reply : openThread).then((rows) => rows?.map(threadItem))}
                refreshOn={(ev) =>
                  (ev.type === "channel.message" || ev.type === "channel.edited" || ev.type === "channel.deleted") &&
                  ev.payload.channel_id === current &&
                  (ev.payload.reply_to === openThread || ev.payload.message_id === openThread || ev.type === "channel.edited")
                }
                quoteTarget={`thread:channel:${current}:${openThread}`}
                send={async (text, spoken, attachments, quote) => {
                  await worldApi.postChannel(current, text, attachments, openThread, spoken || undefined, quote);
                  if (spoken) expectSpokenReply(`channel:${current}`);
                  loadCurrent();
                }}
                canPost={canPost}
                handles={agentsByHandle}
                people={peopleByHandle}
                onOpenAgent={selectAgent}
                onOpenPerson={openPerson}
                candidates={candidates}
                typing={<TypingLine channelId={current} replyTo={openThread} agents={agents} ownerOf={typistOwner} className="mt-1" />}
                focus={focusChannel?.thread?.root === openThread ? { id: String(focusChannel.thread.reply), nonce: focusChannel.nonce } : null}
                dock={{
                  source: {
                    kind: "thread",
                    scope: "channel",
                    scopeId: current,
                    rootId: String(openThread),
                    title: detail.kind === "dm" ? dmTitle(detail) : `#${detail.name}`,
                  },
                  onDocked: closeThread,
                }}
                onClose={closeThread}
                className={cn("absolute inset-0 z-20", !compact && "@4xl/chat:static @4xl/chat:shrink-0 @4xl/chat:border-l-2 @4xl/chat:border-w-line", !compact && (threadPane.custom ? "@4xl/chat:w-(--pane-w)" : "@4xl/chat:w-104"))}
              />
            </Fragment>
          )}
        </AnimatePresence>
      </div>
      {typeof document !== "undefined" &&
        createPortal(
          <AnimatePresence>
            {creating && (
              <motion.div
                key="create-channel"
                {...SCRIM_MOTION}
                className={cn(SCRIM, "z-150")}
                onPointerDown={(e) => {
                  if (e.target === e.currentTarget && !creatingBusy) {
                    setCreating(false);
                    setCreateError(null);
                  }
                }}
              >
                <motion.div
                  role="dialog"
                  aria-modal="true"
                  aria-label="Create channel"
                  {...MODAL_MOTION}
                  className={cn(MODAL, "flex w-full max-w-md! flex-col overflow-hidden")}
                >
                  <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
                    <span className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
                      <Hash size={19} weight="bold" />
                    </span>
                    <div className="min-w-0 flex-1">
                      <h2 className="text-w-lg font-semibold leading-tight text-w-strong">Create channel</h2>
                      <p className="mt-0.5 text-w-xs text-w-muted">Give teammates and agents a shared room to coordinate.</p>
                    </div>
                    {!creatingBusy && (
                      <CloseButton
                        onClose={() => {
                          setCreating(false);
                          setCreateError(null);
                        }}
                      />
                    )}
                  </header>
                  <form onSubmit={create} className="flex min-h-0 flex-1 flex-col">
                    <div className="space-y-4 p-5">
                      <label className="block">
                        <span className="mb-1.5 flex items-center justify-between gap-2 text-w-sm font-medium text-w-strong">
                          <span>Channel name</span>
                          {normalizedChannelName && normalizedChannelName !== newName.trim() && (
                            <span className="rounded-md bg-w-sand px-1.5 py-0.5 font-mono text-w-2xs text-w-muted">
                              #{normalizedChannelName}
                            </span>
                          )}
                        </span>
                        <span className={cn("flex h-8 items-center gap-2 px-2.5", FIELD, FIELD_FOCUS_WITHIN)}>
                          <Hash size={16} weight="bold" aria-hidden className="shrink-0 text-w-muted" />
                          <input
                            autoFocus
                            value={newName}
                            onChange={(e) => {
                              setNewName(e.target.value);
                              if (createError) setCreateError(null);
                            }}
                            placeholder="new-channel"
                            className="min-w-0 flex-1 bg-transparent text-w-base text-w-strong outline-hidden placeholder:text-w-faint"
                          />
                        </span>
                      </label>
                      <label className="block">
                        <span className="mb-1.5 block text-w-sm font-medium text-w-strong">
                          Topic <span className="font-normal text-w-muted">(optional)</span>
                        </span>
                        <VoiceField
                          placeholder="What this channel is about"
                          ariaLabel="Channel topic"
                          value={newTopic}
                          onChange={setNewTopic}
                        />
                      </label>
                      <div className="flex items-start gap-2.5 rounded-xl border border-w-line bg-w-sand/40 px-3.5 py-2.5 text-w-xs leading-relaxed text-w-text2">
                        <UsersThree size={16} weight="duotone" aria-hidden className="mt-0.5 shrink-0 text-w-link" />
                        <span>Mention any agent with <span className="font-mono font-semibold text-w-strong">@name</span> to pull them into the channel.</span>
                      </div>
                      {createError && (
                        <p role="alert" className="rounded-lg border-2 border-w-danger/60 bg-w-rose px-3 py-2 text-w-xs font-medium text-w-danger">
                          {createError}
                        </p>
                      )}
                    </div>
                    <div className="flex items-center justify-end gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
                      <button
                        type="button"
                        disabled={creatingBusy}
                        onClick={() => {
                          setCreating(false);
                          setCreateError(null);
                        }}
                        className={BTN_SECONDARY}
                      >
                        Cancel
                      </button>
                      <button
                        type="submit"
                        disabled={creatingBusy || !newName.trim()}
                        className={BTN_PRIMARY}
                      >
                        {creatingBusy ? <Shimmer>Creating</Shimmer> : "Create channel"}
                      </button>
                    </div>
                  </form>
                </motion.div>
              </motion.div>
            )}
            {picking && (() => {
              const otherPeople = people.filter((p) => p.id !== meId);
              const matchingPeople = otherPeople.filter((p) => matchesQuery(dmFilter, personName(p), p.email ?? ""));
              return (
                <motion.div
                  key="new-dm"
                  {...SCRIM_MOTION}
                  className={cn(SCRIM, "z-150")}
                  onPointerDown={(e) => {
                    if (e.target === e.currentTarget) {
                      setPicking(false);
                      setDmFilter("");
                    }
                  }}
                >
                  <motion.div
                    role="dialog"
                    aria-modal="true"
                    aria-label="New direct message"
                    {...MODAL_MOTION}
                    className={cn(MODAL, "flex max-h-[min(84dvh,32rem)] w-full max-w-md! flex-col overflow-hidden")}
                  >
                    <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
                      <span className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
                        <ChatsCircle size={19} weight="duotone" />
                      </span>
                      <div className="min-w-0 flex-1">
                        <h2 className="text-w-lg font-semibold leading-tight text-w-strong">New direct message</h2>
                        <p className="mt-0.5 text-w-xs text-w-muted">Pick a teammate to start or open a private conversation.</p>
                      </div>
                      <CloseButton
                        onClose={() => {
                          setPicking(false);
                          setDmFilter("");
                        }}
                      />
                    </header>
                    {otherPeople.length > 0 && (
                      <div className="shrink-0 border-b border-w-line/70 px-5 py-3">
                        <FilterField
                          value={dmFilter}
                          onChange={setDmFilter}
                          placeholder="Search teammates"
                          className="w-full"
                        />
                      </div>
                    )}
                    <div className="min-h-0 flex-1 overflow-y-auto p-3">
                      <StateReveal stateKey={!peopleLoaded ? "loading" : otherPeople.length === 0 ? "empty" : matchingPeople.length === 0 ? "no-match" : "ready"}>
                      {!peopleLoaded ? (
                        <LoadingState label="Loading teammates" rows={3} />
                      ) : otherPeople.length === 0 ? (
                        <EmptyState
                          icon={UsersThree}
                          title="No teammates to message yet"
                          description="Invite teammates from People to start direct conversations with them here."
                        />
                      ) : matchingPeople.length === 0 ? (
                        <ListEmpty search className="m-1">No one matches &ldquo;{dmFilter.trim()}&rdquo;.</ListEmpty>
                      ) : (
                        <ul className="space-y-1">
                          {matchingPeople.map((p) => (
                            <li key={p.id}>
                              <button
                                type="button"
                                onClick={() => {
                                  setPicking(false);
                                  setDmFilter("");
                                  void dm(p);
                                }}
                                className={cn(
                                  "group flex w-full items-center gap-3 rounded-xl border border-transparent px-3 py-2.5 text-left transition-colors hover:border-w-line2 hover:bg-w-sand/60",
                                  FOCUS,
                                )}
                              >
                                <PersonAvatar id={p.id} name={personName(p)} size={32} soft />
                                <span className="min-w-0 flex-1">
                                  <span className="block truncate text-w-sm font-semibold text-w-strong">{personName(p)}</span>
                                  {p.email && <span className="block truncate text-w-xs text-w-muted">{p.email}</span>}
                                </span>
                                <CaretRight size={14} weight="bold" className="shrink-0 text-w-faint transition-[transform,translate,color] duration-200 ease-w-out group-hover:translate-x-0.5 group-hover:text-w-strong motion-reduce:transition-colors motion-reduce:translate-none" />
                              </button>
                            </li>
                          ))}
                        </ul>
                      )}
                      </StateReveal>
                    </div>
                  </motion.div>
                </motion.div>
              );
            })()}
          </AnimatePresence>,
          document.body,
        )}
    </div>
    </ChatPresenceContext.Provider>
  );
}

export function ChannelThreadTab({
  channelId,
  root,
  subtitleHint,
  agents,
  meId,
  canPost,
  visible,
  onOpenAgent,
  onTitle,
  onClose,
}: {
  channelId: string;
  root: number;
  subtitleHint?: string;
  agents: WorldAgent[];
  meId: string | null;
  canPost: boolean;
  visible: boolean;
  onOpenAgent: (id: string) => void;
  onTitle?: (title: string) => void;
  onClose: () => void;
}) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const [detail, setDetail] = useState<ChannelDetail | null>(
    () => queryClient.getQueryData<ChannelDetail>(qk.scoped(scopeTag).channelDetail(channelId)) ?? channelStore.get(channelId)?.detail ?? null,
  );
  const people = usePeopleQuery(true);
  const detailReads = useMemo(() => guardedDetailLoader(), []);
  useEffect(() => {
    let live = true;
    const intent = detailReads.begin(() => live);
    void navigationDetails.channel(intent, channelId).then((next) => {
      if (next && intent.current()) {
        queryClient.setQueryData<ChannelDetail>(qk.scoped(getWorldScopeTag()).channelDetail(channelId), next);
        setDetail(next);
      }
    }).catch(() => {});
    return () => {
      live = false;
      detailReads.invalidate();
    };
  }, [channelId, detailReads, queryClient]);
  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(agents.map((a) => [a.id, portraitOf(a)])), [agents, artVersion]);
  const runners = useMemo(() => channelRunnersMap(agents, meId), [agents, meId]);
  const agentsByHandle = useAgentHandles(agents);
  const peopleByHandle = usePersonHandles(people);
  const candidates = useMemo(() => buildMentionCandidates({ agents, people, detail, meId, portraits }), [agents, people, detail, meId, portraits]);
  const subtitle = detail ? (detail.kind === "dm" ? formatDmTitle(detail, detail, meId) : `#${detail.name}`) : subtitleHint;
  useEffect(() => {
    if (subtitle) onTitle?.(`Thread · ${subtitle}`);
  }, [subtitle, onTitle]);
  const typistOwner = (agentId: string) => {
    const agent = agents.find((a) => a.id === agentId);
    if (!agent?.owner_user_id || agent.owner_user_id === meId) return null;
    const person = people.find((p) => p.id === agent.owner_user_id);
    return person ? personName(person) : null;
  };
  return (
    <ThreadPanel
      inTab
      visible={visible}
      title="Thread"
      subtitle={subtitle}
      draftKey={`channel:${channelId}:thread:${root}`}
      load={(intent) => navigationDetails.channelReplies(intent, channelId, root).then((rows) => rows?.map((m) => channelThreadItem(m, agents, people, portraits, runners, canPost, meId, onOpenAgent)))}
      refreshOn={(ev) =>
        (ev.type === "channel.message" || ev.type === "channel.edited" || ev.type === "channel.deleted") &&
        ev.payload.channel_id === channelId &&
        (ev.payload.reply_to === root || ev.payload.message_id === root || ev.type === "channel.edited")
      }
      quoteTarget={`thread:channel:${channelId}:${root}`}
      send={async (text, spoken, attachments, quote) => {
        await worldApi.postChannel(channelId, text, attachments, root, spoken || undefined, quote);
        if (spoken) expectSpokenReply(`channel:${channelId}`);
      }}
      canPost={canPost}
      handles={agentsByHandle}
      people={peopleByHandle}
      onOpenAgent={onOpenAgent}
      candidates={candidates}
      typing={<TypingLine channelId={channelId} replyTo={root} agents={agents} ownerOf={typistOwner} className="mt-1" />}
      onClose={onClose}
      className="min-h-0 flex-1"
    />
  );
}
