"use client";

import { Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { CaretRight, ChatsCircle, SquareSplitHorizontal } from "@phosphor-icons/react";
import { motion } from "motion/react";
import { companionSourceProps, openCompanionSource, type CompanionSource } from "./companion-source";
import { SIDE_CONTENT_MOTION } from "./motion";
import { cn } from "@/lib/utils";
import type { Attachment, Person, ReplyAuthor, WorldAgent, WorldEvent } from "@/lib/world";
import { AgentAvatar, AgentFace, PersonAvatar, risographPortrait } from "./channel-ui";
import { RelativeTime } from "./relative-time";
import { useConversationReveal, AttachButton, AttachmentGrid, DropHint, MessageEditor, NewMessagesPill, PendingStrip, RichText, SendButton, useAttachments, useFollowBottom, useRefetchOnResume } from "./chat-kit";
import { MESSAGE_ROW_BODY_PAD, MSG_IN, MessageAuthor, MessageRow, useFreshMessages } from "./message-row";
import { AuthorProfilePopover, type ProfileSubject } from "./profile-card";
export { ReplyButton } from "./message-row";
import { useDraft } from "./drafts";
import { useMentionPicker, type MentionCandidate } from "./mention-picker";
import { CloseButton } from "./settings-shell";
import { CollapsibleSwap } from "./controls";
import { SpokenMark, VoiceField } from "./voice-ui";
import { Shimmer } from "./work-ui";
import { MemoryOffer } from "./quick-chat";
import { QuotedBlock, QuotePreview, quoteProps, useQuote, type MessageQuote } from "./quote";
import { takeEscape } from "@/lib/escape";
import { RunCommandContext, type RunCommand } from "./run-command";
import { notSent, sendFailure } from "@/lib/send-failure";
import { browserOnline } from "@/lib/use-online";
import { InlineError } from "./error-ui";
import { scrollWithin } from "@/lib/scroll";
import { startRechecks } from "@/lib/latest";
import { threadWaiting } from "@/lib/thread-wait";
import { consumeMessageFocus, guardedDetailLoader } from "@/lib/exact-world-navigation";
import type { DetailIntent } from "@/lib/navigation-details";

export interface ThreadItem {
  key: string;
  name: string;
  avatar: ReactNode;
  body: string;
  createdAt: string;
  editedAt?: string | null;
  attachments?: Attachment[];
  agent?: boolean;
  subject?: ProfileSubject;
  spoken?: boolean;
  call?: boolean;
  quote?: MessageQuote;
  quoteSource?: string;
  runner?: RunCommand | null;
  onEdit?: (body: string) => Promise<void>;
  onDelete?: () => Promise<void>;
  memory?: { line: string; answered: string | null; onAnswer: (choice: string) => Promise<void> };
}

const NO_CANDIDATES: MentionCandidate[] = [];
const THREAD_EVENT_SETTLE_MS = 50;

type ThreadRefreshScope = {
  key: string;
  timer: number | null;
  itemsRunning: boolean;
  itemsQueued: boolean;
  workingRunning: boolean;
  workingQueued: boolean;
};

export function RepliesButton({
  count,
  lastAt,
  authors,
  agents = [],
  onOpen,
}: {
  count: number;
  lastAt?: string | null;
  authors?: ReplyAuthor[] | null;
  agents?: WorldAgent[];
  onOpen: () => void;
}) {
  if (!count) return null;
  const faceKey = (a: ReplyAuthor) => `${a.kind}:${a.agent_id ?? a.user_id ?? a.name}`;
  const faces = (Array.isArray(authors) ? authors : []).filter(Boolean).filter((a, i, all) => all.findIndex((b) => faceKey(b) === faceKey(a)) === i).slice(0, 4);
  const names = faces.map((a) => a.name).filter(Boolean).join(", ");
  return (
    <button
      type="button"
      onClick={onOpen}
      title={names ? `Replies from ${names}` : undefined}
      className="group/replies -ml-1 mt-1 flex w-[calc(100%+0.25rem)] max-w-xl items-center gap-2 rounded-lg border border-transparent py-1 pl-1 pr-2 text-left text-w-xs transition-[background-color,border-color,box-shadow] duration-150 ease-w-out hover:border-w-line hover:bg-w-card hover:shadow-[0_1px_0_rgb(var(--w-line))] focus-visible:border-w-line focus-visible:bg-w-card focus-visible:outline-hidden"
    >
      {faces.length > 0 ? (
        <span className="flex shrink-0 -space-x-0.5">
          {faces.map((a) => {
            const agent =
              (a.agent_id ? agents.find((x) => x.id === a.agent_id) : undefined) ??
              (a.kind === "agent" && a.name ? agents.find((x) => x.name.trim().toLowerCase() === a.name!.trim().toLowerCase()) : undefined);
            const key = faceKey(a);
            if (agent) {
              return <AgentFace key={key} agent={agent} size={20} rounded="rounded-md" className="ring-2 ring-w-paper group-hover/replies:ring-w-card" />;
            }
            if (a.kind === "agent") {
              return <AgentAvatar key={key} portrait={risographPortrait(`agent:${a.agent_id ?? a.name ?? key}`)} emoji={a.emoji} size={20} rounded="rounded-md" soft className="ring-2 ring-w-paper group-hover/replies:ring-w-card" />;
            }
            return <PersonAvatar key={key} id={a.user_id ?? a.agent_id ?? key} name={a.name ?? "?"} size={20} soft className="ring-2 ring-w-paper group-hover/replies:ring-w-card" />;
          })}
        </span>
      ) : (
        <span className="grid size-5 shrink-0 place-items-center rounded-md bg-w-aqua text-w-link">
          <ChatsCircle size={13} weight="bold" />
        </span>
      )}
      <span className="shrink-0 font-semibold text-w-link">{count === 1 ? "1 reply" : `${count} replies`}</span>
      <span className="relative min-w-0 flex-1 truncate text-w-xs text-w-muted">
        {lastAt ? (
          <RelativeTime at={lastAt} prefix="Last reply " className="whitespace-nowrap transition-opacity duration-150 group-hover/replies:opacity-0 group-focus-visible/replies:opacity-0" />
        ) : (
          <span className="opacity-0">.</span>
        )}
        <span aria-hidden className="absolute inset-y-0 left-0 inline-flex items-center whitespace-nowrap opacity-0 transition-opacity duration-150 group-hover/replies:opacity-100 group-focus-visible/replies:opacity-100">
          View thread
        </span>
      </span>
      <CaretRight size={13} weight="bold" className="shrink-0 -translate-x-1 text-w-muted opacity-0 transition-[opacity,transform,translate,scale,rotate] duration-150 ease-w-out group-hover/replies:translate-x-0 group-hover/replies:opacity-100 group-focus-visible/replies:translate-x-0 group-focus-visible/replies:opacity-100 motion-reduce:translate-none" />
    </button>
  );
}

export function ThreadPanel({
  title,
  subtitle,
  draftKey,
  load,
  working,
  refreshOn,
  send,
  quoteTarget,
  canPost,
  handles,
  people,
  onOpenAgent,
  onOpenPerson,
  candidates = NO_CANDIDATES,
  onClose,
  className,
  style,
  waitingFor,
  note,
  typing,
  focus,
  visible,
  inTab = false,
  dock,
}: {
  waitingFor?: string;
  note?: ReactNode;
  typing?: ReactNode;
  focus?: { id: string; nonce: number } | null;
  visible: boolean;
  inTab?: boolean;
  dock?: { source: CompanionSource; onDocked?: () => void };
  title: string;
  subtitle?: string;
  draftKey: string;
  load: (intent: DetailIntent) => Promise<ThreadItem[] | undefined>;
  working?: () => Promise<boolean | null>;
  refreshOn: (ev: WorldEvent) => boolean;
  send: (text: string, spoken: boolean, attachments: string[], quote: MessageQuote | null) => Promise<void>;
  quoteTarget?: string;
  canPost: boolean;
  handles: Map<string, WorldAgent>;
  people?: Map<string, Person>;
  onOpenAgent: (id: string) => void;
  onOpenPerson?: (id: string) => void;
  candidates?: MentionCandidate[];
  onClose: () => void;
  className?: string;
  style?: React.CSSProperties;
}) {
  const [items, setItems] = useState<ThreadItem[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useDraft(draftKey);
  const [quote, setQuote] = useQuote(quoteTarget ?? null);
  const inputRef = useRef<HTMLElement | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLElement>(null);
  const [highlighted, setHighlighted] = useState<string | null>(null);
  const loadRef = useRef(load);
  loadRef.current = load;
  const workingRef = useRef(working);
  workingRef.current = working;
  const [runOpen, setRunOpen] = useState<boolean | null>(null);
  const draftKeyRef = useRef(draftKey);
  draftKeyRef.current = draftKey;
  const focusNonceRef = useRef(focus?.nonce);
  focusNonceRef.current = focus?.nonce;
  const focusIdRef = useRef(focus?.id);
  focusIdRef.current = focus?.id;
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const refreshRef = useRef(refreshOn);
  refreshRef.current = refreshOn;

  const reads = useRef(guardedDetailLoader()).current;
  const refreshScope = useRef<ThreadRefreshScope | null>(null);
  const scopeKeyRef = useRef("");
  scopeKeyRef.current = `${draftKey}\u0000${focus?.id ?? ""}\u0000${focus?.nonce ?? ""}`;
  const refresh = useCallback((delay = 0) => {
    if (!visibleRef.current) return;
    let scope = refreshScope.current;
    if (!scope || scope.key !== scopeKeyRef.current) {
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      scope = {
        key: scopeKeyRef.current,
        timer: null,
        itemsRunning: false,
        itemsQueued: false,
        workingRunning: false,
        workingQueued: false,
      };
      refreshScope.current = scope;
    }
    const active = () => refreshScope.current === scope && visibleRef.current && scope.key === scopeKeyRef.current;
    const loadItems = () => {
      if (!active()) return;
      if (scope.itemsRunning) {
        scope.itemsQueued = true;
        return;
      }
      scope.itemsRunning = true;
      const currentDraft = draftKeyRef.current;
      const currentFocus = focusNonceRef.current;
      const intent = reads.begin(() => active() && draftKeyRef.current === currentDraft && focusNonceRef.current === currentFocus);
      void loadRef.current(intent).then((next) => {
        if (!intent.current() || !next) return;
        setItems(next);
        setFailed(false);
      }).catch(() => {
        if (intent.current()) setFailed(true);
      }).finally(() => {
        if (!active()) return;
        scope.itemsRunning = false;
        if (!scope.itemsQueued) return;
        scope.itemsQueued = false;
        loadItems();
      });
    };
    const loadWorking = () => {
      if (!active()) return;
      const current = workingRef.current;
      if (!current) {
        setRunOpen(null);
        return;
      }
      if (scope.workingRunning) {
        scope.workingQueued = true;
        return;
      }
      scope.workingRunning = true;
      void current().catch(() => null).then((open) => {
        if (active()) setRunOpen(open);
      }).finally(() => {
        if (!active()) return;
        scope.workingRunning = false;
        if (!scope.workingQueued) return;
        scope.workingQueued = false;
        loadWorking();
      });
    };
    const run = () => {
      loadItems();
      loadWorking();
    };
    if (delay > 0) {
      if (scope.timer !== null) return;
      scope.timer = window.setTimeout(() => {
        if (!active()) return;
        scope.timer = null;
        run();
      }, delay);
      return;
    }
    if (scope.timer !== null) {
      window.clearTimeout(scope.timer);
      scope.timer = null;
    }
    run();
  }, [reads]);

  useEffect(() => {
    setItems(null);
  }, [draftKey, focus?.id, focus?.nonce]);
  useEffect(() => {
    if (!visible) {
      reads.invalidate();
      const scope = refreshScope.current;
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      refreshScope.current = null;
      return;
    }
    refresh();
    return () => {
      reads.invalidate();
      const scope = refreshScope.current;
      if (scope?.timer != null) window.clearTimeout(scope.timer);
      refreshScope.current = null;
    };
  }, [draftKey, focus?.id, focus?.nonce, reads, refresh, visible]);

  useEffect(() => {
    const onEvent = (e: Event) => {
      if (refreshRef.current((e as CustomEvent<WorldEvent>).detail)) refresh(THREAD_EVENT_SETTLE_MS);
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [refresh]);
  useRefetchOnResume(refresh);

  const follow = useFollowBottom(endRef, items?.[items.length - 1]?.key, draftKey);
  const threadBody = useRef<HTMLDivElement>(null);
  useConversationReveal(draftKey, items !== null, threadBody);

  const picker = useMentionPicker({ value: draft, onChange: setDraft, inputRef, candidates });
  const files = useAttachments();
  const [trash, setTrash] = useState<ThreadItem | null>(null);
  const trashRef = useRef(trash);
  trashRef.current = trash;
  const commitDelete = useCallback(
    (item: ThreadItem) => {
      void item
        .onDelete?.()
        .then(() => refresh())
        .catch(() => setError("Could not delete that reply. Try again."));
    },
    [refresh],
  );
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
  const remove = (item: ThreadItem) => {
    if (trashRef.current) commitDelete(trashRef.current);
    setTrash(item);
  };

  const [dictated, setDictated] = useState(false);
  const [retryable, setRetryable] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const text = draft.trim();
    const attachments = files.ready;
    if ((!text && !attachments.length) || sending || files.uploading) return;
    setSending(true);
    setError(null);
    setRetryable(false);
    setDraft("");
    follow.stick();
    try {
      await send(text, dictated, attachments, quote);
      files.clear();
      setDictated(false);
      setQuote(null);
      refresh();
      follow.stick();
    } catch (err) {
      setDraft(text);
      setError(notSent(sendFailure(err), "reply"));
      setRetryable(true);
    } finally {
      setSending(false);
    }
  };

  const [root, ...allReplies] = items ?? [];
  const replies = trash ? allReplies.filter((r) => r.key !== trash.key) : allReplies;
  const freshReply = useFreshMessages(items === null ? null : root?.key ?? null, replies.map((r) => r.key));
  const lastReply = replies[replies.length - 1];
  const thinking =
    !!waitingFor &&
    !!lastReply &&
    threadWaiting({ working: runOpen, lastIsPerson: !lastReply.agent, lastAt: new Date(lastReply.createdAt).getTime(), now: Date.now() });
  useEffect(() => {
    if (!thinking) return;
    return startRechecks(refresh);
  }, [thinking, refresh]);

  const focusId = focus?.id;
  const focusNonce = focus?.nonce;
  const readyToReveal = visible && !!focusId && !!items?.some((item) => item.key === focusId);
  const revealed = useRef<number | undefined>(undefined);
  const highlightTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(highlightTimer.current), []);
  useEffect(() => {
    if (!focusId || focusNonce === undefined || !readyToReveal || revealed.current === focusNonce) return;
    const reveal = window.setTimeout(() => {
      if (!visibleRef.current || focusNonceRef.current !== focusNonce || focusIdRef.current !== focusId) return;
      const row = panelRef.current?.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(focusId)}"]`);
      if (!row || !consumeMessageFocus(revealed, focusNonce)) return;
      scrollWithin(row, { block: "center", smooth: false });
      setHighlighted(focusId);
      window.clearTimeout(highlightTimer.current);
      highlightTimer.current = window.setTimeout(() => setHighlighted(null), 2600);
    }, 60);
    return () => window.clearTimeout(reveal);
  }, [focusId, focusNonce, readyToReveal]);
  useEffect(() => {
    if (focusId) return;
    setHighlighted(null);
    window.clearTimeout(highlightTimer.current);
  }, [focusId]);

  return (
    <motion.aside
      {...SIDE_CONTENT_MOTION}
      ref={panelRef}
      aria-label="Thread"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.defaultPrevented) return;
        takeEscape(e);
        onClose();
      }}
      style={style}
      className={cn("flex min-h-0 min-w-0 flex-col overflow-hidden bg-w-paper", className)}
    >
      <header
        {...(dock ? companionSourceProps(dock.source, undefined, dock.onDocked) : {})}
        className={cn("flex h-12 shrink-0 items-center gap-2 border-b border-w-line px-3", dock && "lg:cursor-grab lg:active:cursor-grabbing")}
      >
        <ChatsCircle size={16} weight="bold" className="shrink-0 text-w-link" />
        <div className="flex min-w-0 flex-1 items-baseline gap-2">
          <p className="shrink-0 truncate text-w-sm font-semibold text-w-strong">{title}</p>
          {subtitle && <p className="min-w-0 truncate text-w-xs text-w-muted">{subtitle}</p>}
        </div>
        {dock && (
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              openCompanionSource(dock.source, dock.onDocked);
            }}
            aria-label="Open thread in a tab"
            title="Open in a tab, or drag onto a dock"
            className="hidden h-8 w-8 shrink-0 place-items-center rounded-md text-w-text2 transition-colors hover:bg-w-sand hover:text-w-strong lg:grid"
          >
            <SquareSplitHorizontal size={15} weight="bold" />
          </button>
        )}
        {!inTab && <CloseButton onClose={onClose} label="Close thread" />}
      </header>
      <div className="relative flex min-h-0 flex-1 flex-col">
        <div ref={threadBody} className="min-h-0 flex-1 overflow-y-auto pb-4 pt-3 mask-[linear-gradient(to_bottom,#000_calc(100%-1rem),transparent)]">
        {items === null ? (
          <p className="px-4 text-w-sm text-w-muted">{failed ? "Could not load this thread." : <Shimmer>Loading the thread</Shimmer>}</p>
        ) : !root ? (
          <p className="px-4 text-w-sm text-w-muted">This message is gone.</p>
        ) : (
          <>
            <Row item={root} highlighted={highlighted === root.key} quoteTarget={quoteTarget} handles={handles} people={people} candidates={candidates} onOpenAgent={onOpenAgent} onOpenPerson={onOpenPerson} onSaved={refresh} />
            <div className="my-2 flex items-center gap-2 px-4 text-w-xs text-w-muted">
              <span className="font-semibold text-w-text2">{replies.length === 0 ? "No replies yet" : replies.length === 1 ? "1 reply" : `${replies.length} replies`}</span>
              <span className="h-px flex-1 bg-w-line" />
            </div>
            {replies.map((item) => (
              <Fragment key={item.key}>
                <Row item={item} fresh={freshReply(item.key)} highlighted={highlighted === item.key} quoteTarget={quoteTarget} handles={handles} people={people} candidates={candidates} onOpenAgent={onOpenAgent} onOpenPerson={onOpenPerson} onRemove={item.onDelete ? () => remove(item) : undefined} onSaved={refresh} />
              </Fragment>
            ))}
            {thinking && (
              <p className={cn("px-4 py-2 text-w-sm", MESSAGE_ROW_BODY_PAD, MSG_IN)}>
                <Shimmer>{`${waitingFor} is thinking`}</Shimmer>
              </p>
            )}
            {note && <div className="mx-4 mt-2">{note}</div>}
          </>
        )}
        <div ref={endRef} />
        </div>
        <NewMessagesPill show={follow.unseen} away={follow.away} onClick={follow.jump} />
      </div>
      {error && (
        <InlineError
          className="mx-4 mb-2"
          offline={!browserOnline()}
          onRetry={retryable && draft.trim() ? () => submit({ preventDefault() {} } as React.FormEvent) : undefined}
          onDismiss={() => {
            setError(null);
            setRetryable(false);
          }}
        >
          {error}
        </InlineError>
      )}
      {trash && (
        <div role="status" className="mx-4 mb-2 flex items-center gap-3 rounded-lg border border-w-line2 bg-w-sand px-3 py-1.5 text-w-sm text-w-text2">
          <span className="min-w-0 flex-1">Reply deleted.</span>
          <button type="button" onClick={() => setTrash(null)} className="font-semibold text-w-link underline underline-offset-4 transition-[color,text-decoration-color] duration-150 decoration-w-link/30 hover:decoration-w-link">
            Undo
          </button>
        </div>
      )}
      {canPost && (
        <div className="shrink-0 px-3 pb-3 pt-1 [@media(max-height:500px)]:pb-1.5 [@media(max-height:500px)]:pt-0.5" {...files.dropProps}>
          <div className="@container/composer relative rounded-xl border border-w-line2 bg-w-paper shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)] transition-[border-color,box-shadow] duration-150 ease-w-out has-[textarea:focus]:border-w-teal has-[textarea:focus]:ring-1 has-[textarea:focus]:ring-w-teal/20">
            {picker.popover}
            {quote && <QuotePreview quote={quote} onClear={() => setQuote(null)} />}
            <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />
            <DropHint show={files.dragging} />
            <form onSubmit={submit} className="flex">
              <VoiceField
                composer
                tools={{
                  start: <AttachButton onFiles={files.add} />,
                  end: <SendButton label="Reply" busy={sending} disabled={sending || files.uploading || (!draft.trim() && !files.ready.length)} />,
                }}
                inputRef={inputRef}
                value={draft}
                onChange={(v) => {
                  setDraft(v);
                  if (!v) setDictated(false);
                }}
                onDictated={() => setDictated(true)}
                mention={picker}
                placeholder={subtitle ? `Message ${subtitle}` : "Message thread"}
                ariaLabel="Reply"
              />
            </form>
          </div>
          {typing}
        </div>
      )}
    </motion.aside>
  );
}

function Row({
  item,
  fresh,
  highlighted,
  quoteTarget,
  handles,
  people,
  candidates,
  onOpenAgent,
  onOpenPerson,
  onRemove,
  onSaved,
}: {
  item: ThreadItem;
  fresh?: boolean;
  highlighted?: boolean;
  quoteTarget?: string;
  handles: Map<string, WorldAgent>;
  people?: Map<string, Person>;
  candidates: MentionCandidate[];
  onOpenAgent: (id: string) => void;
  onOpenPerson?: (id: string) => void;
  onRemove?: () => void;
  onSaved?: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [answering, setAnswering] = useState(false);
  const memory = item.memory;
  return (
    <MessageRow
      id={item.key}
      flat
      createdAt={item.createdAt}
      avatar={
        item.subject ? (
          <AuthorProfilePopover subject={item.subject}>
            <button type="button" aria-label={`Inspect ${item.name}`} className="block rounded-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal">
              {item.avatar}
            </button>
          </AuthorProfilePopover>
        ) : (
          item.avatar
        )
      }
      editing={editing}
      fresh={fresh && "in"}
      highlighted={highlighted}
      header={
        <MessageAuthor
          name={item.name}
          agent={item.agent}
          createdAt={item.createdAt}
          editedAt={item.editedAt}
          renderName={
            item.subject
              ? (label) => (
                  <AuthorProfilePopover subject={item.subject!}>
                    <button type="button" className="font-semibold text-w-strong transition-colors hover:text-w-link">
                      {label}
                    </button>
                  </AuthorProfilePopover>
                )
              : undefined
          }
        >
          {(item.spoken || item.call) && <SpokenMark call={item.call} />}
        </MessageAuthor>
      }
      actions={{ copy: item.body, onEdit: item.onEdit && item.body ? () => setEditing(true) : undefined, onDelete: onRemove }}
    >
      <CollapsibleSwap activeKey={editing && item.onEdit ? "edit" : "view"}>
        {editing && item.onEdit ? (
          <MessageEditor
            initial={item.body}
            candidates={candidates}
            onSave={async (text) => {
              await item.onEdit?.(text);
              setEditing(false);
              onSaved?.();
            }}
            onCancel={() => setEditing(false)}
          />
        ) : memory ? (
          <MemoryOffer
            line={memory.line}
            answered={memory.answered}
            busy={answering}
            onAnswer={(choice) => {
              setAnswering(true);
              void memory
                .onAnswer(choice)
                .then(() => onSaved?.())
                .finally(() => setAnswering(false));
            }}
          />
        ) : (
          <>
            {item.quote && <QuotedBlock quote={item.quote} />}
            <div {...(quoteTarget && item.quoteSource ? quoteProps(item.quoteSource, `${item.name}'s message`, quoteTarget) : {})}>
              <RunCommandContext.Provider value={item.runner ?? null}>
                <RichText text={item.body} handles={handles} people={people} onOpenAgent={onOpenAgent} onOpenPerson={onOpenPerson} className="select-text text-w-text" />
              </RunCommandContext.Provider>
            </div>
          </>
        )}
      </CollapsibleSwap>
      <AttachmentGrid items={item.attachments ?? []} />
    </MessageRow>
  );
}
