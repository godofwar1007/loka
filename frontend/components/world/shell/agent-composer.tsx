"use client";

import { Fragment, memo, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type Ref } from "react";
import { TerminalWindow } from "@phosphor-icons/react";
import { SEND_RETRY_DELAYS, notSent, sendFailure } from "@/lib/send-failure";
import { attachesByDefault } from "@/lib/terminal-context";
import { OFFLINE_WAIT_MS, SLOW_SEND_MS, browserOnline, waitForOnline } from "@/lib/use-online";
import { useFailedReply, useLiveChatDraft } from "@/lib/live-stream";
import { FINISHED, failureOutcome } from "@/lib/reply-outcome";
import type { AgentProgressStore } from "@/lib/agent-chat";
import { INPUTS_CLEARED_EVENT, type InputsClearedDetail } from "@/lib/chat-input-anchors";
import { cn } from "@/lib/utils";
import { matchRetryConfirmedMessage, nextClientMutationId } from "@/lib/world-cache-guard";
import { worldApi, type AgentMessage, type Attachment, type TurnOptions, type WorldAgent } from "@/lib/world";
import { AgentFace, portraitOf, useArtVersion } from "../channel-ui";
import { AuthorProfilePopover } from "../profile-card";
import {
  AsideControls,
  AttachButton,
  DayDivider,
  DropHint,
  PendingStrip,
  RichText,
  SendButton,
  TurnControls,
  useAsideChoice,
  useAttachments,
  useComposerFocus,
} from "../chat-kit";
import { CollapsibleContent } from "../controls";
import { saveDraft, useDraft } from "../drafts";
import { InlineError, parseStatusError } from "../error-ui";
import { LiveThinkingBlock, OutcomeRow } from "../live-thinking";
import { LocalPathContext } from "../local-path";
import { buildMentionCandidates, useMentionPicker } from "../mention-picker";
import { MessageAuthor, MessageRow } from "../message-row";
import { QuotePreview, useQuote, type MessageQuote } from "../quote";
import { FOCUS, PILL_INFO, PILL_NEUTRAL } from "../styles";
import { MidReplyHint, OutcomeNote } from "../stop-reply";
import { VoiceField } from "../voice-ui";
import { LiveProgressLine, LiveTurnStatus, useTurnStart } from "./agent-dialog-parts";

export interface LiveDraftRowProps {
  agent: WorldAgent;
  surface: "main" | "aside";
  enabled: boolean;
  persistedRunIds: ReadonlySet<string>;
  previousCreatedAt?: string;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  localPathAgent: WorldAgent | null;
  liveText: string | null;
  progress: AgentProgressStore;
}

export const LiveDraftRow = memo(function LiveDraftRow({
  agent,
  surface,
  enabled,
  persistedRunIds,
  previousCreatedAt,
  handles,
  onOpenAgent,
  localPathAgent,
  liveText,
  progress,
}: LiveDraftRowProps) {
  const running = useLiveChatDraft(enabled ? agent.id : "", {
    surface,
    persistedRunIds,
  });
  const failed = useFailedReply(enabled && surface === "main" ? agent.id : "");
  const liveDraft = running ?? failed;
  const outcome = liveDraft?.failure ? failureOutcome(liveDraft.failure) : FINISHED;
  const hint = outcome.hint ?? (agent.status === "error" && agent.status_detail ? parseStatusError(agent.status_detail).detail : null);
  const draftStart = liveDraft ? Date.parse(liveDraft.startedAt) : NaN;
  const since = useTurnStart(agent.id, progress, Number.isFinite(draftStart) ? draftStart : null);
  if (!enabled || !liveDraft) return null;
  return (
    <Fragment key={`run:${liveDraft.runId}`}>
      <DayDivider at={liveDraft.startedAt} previous={previousCreatedAt} />
      <MessageRow
        first
        createdAt={liveDraft.startedAt}
        hover={false}
        className="-mx-4 @lg:-mx-5 @lg:px-5"
        avatar={
          <AuthorProfilePopover subject={{ kind: "agent", agent, onOpen: () => onOpenAgent(agent.id) }}>
            <button
              type="button"
              aria-label={`About ${agent.name}`}
              className="block rounded-md outline-hidden transition-opacity hover:opacity-90 focus-visible:ring-2 focus-visible:ring-w-teal"
            >
              <AgentFace agent={agent} size={36} />
            </button>
          </AuthorProfilePopover>
        }
        header={<MessageAuthor name={agent.name} createdAt={liveDraft.startedAt} />}
      >
        {liveDraft.thinking && <LiveThinkingBlock block={liveDraft.thinking} answerStarted={Boolean(liveDraft.text)} since={since} outcome={outcome} hint={hint} />}
        {liveDraft.failure && !liveDraft.thinking && !liveDraft.text && <OutcomeRow outcome={outcome} hint={hint} seed={liveDraft.runId} />}
        {surface === "main" && liveDraft.thinking?.done && !liveDraft.text && !liveDraft.failure && <LiveProgressLine agentId={agent.id} progress={progress} />}
        {liveDraft.text ? (
          <LocalPathContext.Provider value={localPathAgent}>
            <RichText text={liveDraft.text} handles={handles} onOpenAgent={onOpenAgent} className="text-w-text" />
          </LocalPathContext.Provider>
        ) : !liveDraft.thinking && !liveDraft.failure ? (
          <LiveTurnStatus agentId={agent.id} progress={progress} fallback={liveText ?? "Thinking"} since={since} />
        ) : null}
        {liveDraft.failure && liveDraft.text && <OutcomeNote outcome={outcome} hint={hint} className="mt-1" />}
      </MessageRow>
    </Fragment>
  );
});

export interface OutgoingMessageState {
  clientId?: string;
  text: string;
  files: number;
  attachments?: Attachment[];
  at: string;
  status?: string;
}

export interface AgentComposerHandle {
  setInput: (next: string | ((cur: string) => string)) => void;
  setQuoteAndFocus: (quote: MessageQuote) => void;
  sendPreset: (preset: string) => Promise<void>;
}

export interface AgentComposerProps {
  composerApiRef: Ref<AgentComposerHandle>;
  answerTo?: string | null;
  agent: WorldAgent;
  agents: WorldAgent[];
  meId: string | null;
  ownsAgent: boolean;
  accessUse: boolean;
  accessManage: boolean;
  compact: boolean;
  tab: "talk" | "aside" | "quick" | "work" | "history" | "settings";
  attach?: { on: string; off: string; read: () => MessageQuote | null };
  injected: { text: string; nonce: number; agentId: string } | null;
  busy: boolean;
  replying: boolean;
  hasQueued: boolean;
  stopping: boolean;
  onStop: () => Promise<void>;
  error: string | null;
  retryable: boolean;
  turnOptions: TurnOptions;
  turnEffective: TurnOptions | undefined;
  onTurnChange: (next: TurnOptions) => void;
  onAgentUpdated: (agent: WorldAgent) => void;
  onAside: (sessionId: string) => void;
  onVoiceSent: (agentId: string) => void;
  onEnsureTalkOrAside: () => void;
  onBusyChange: (busy: boolean) => void;
  onErrorChange: (error: string | null) => void;
  onRetryableChange: (retryable: boolean) => void;
  onAskingChange: (asking: boolean) => void;
  onOutgoingChange: React.Dispatch<React.SetStateAction<OutgoingMessageState | null>>;
  onPrepareSend: (talking: boolean, text: string) => Set<string>;
  onCancelWaiting: () => void;
  onMessageSent: (stored: AgentMessage | null) => void;
}

export const AgentComposer = memo(function AgentComposer({
  composerApiRef,
  answerTo = null,
  agent,
  agents,
  meId,
  ownsAgent,
  accessUse,
  accessManage,
  compact,
  tab,
  attach,
  injected,
  busy,
  replying,
  hasQueued,
  stopping,
  onStop,
  error,
  retryable,
  turnOptions,
  turnEffective,
  onTurnChange,
  onAgentUpdated,
  onAside,
  onVoiceSent,
  onEnsureTalkOrAside,
  onBusyChange,
  onErrorChange,
  onRetryableChange,
  onAskingChange,
  onOutgoingChange,
  onPrepareSend,
  onCancelWaiting,
  onMessageSent,
}: AgentComposerProps) {
  const [input, setInput] = useDraft(`agent:${agent.id}:${tab === "aside" ? "aside" : "talk"}`);
  const [dictated, setDictated] = useState(false);
  const composerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!injected || injected.agentId !== agent.id || !accessUse) return;
    setInput((cur) => (cur ? `${cur} ${injected.text}` : injected.text));
    setDictated(true);
    onEnsureTalkOrAside();
  }, [injected, accessUse, agent.id, setInput, onEnsureTalkOrAside]);

  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(agents.map((a) => [a.id, portraitOf(a)])), [agents, artVersion]);
  const mentionCandidates = useMemo(() => buildMentionCandidates({ agents, meId, portraits }), [agents, meId, portraits]);
  const picker = useMentionPicker({ value: input, onChange: setInput, inputRef: composerRef, candidates: mentionCandidates });
  const files = useAttachments();
  const asideChoice = useAsideChoice(agent);
  const [quote, setQuote] = useQuote(accessUse ? `agent:${agent.id}` : null);
  const [attachChoice, setAttachChoice] = useState<boolean | null>(null);
  const attachOn = attachChoice ?? attachesByDefault(agent.owner_user_id, meId);

  useEffect(() => {
    if (quote) onEnsureTalkOrAside();
  }, [quote, onEnsureTalkOrAside]);

  const sendStateRef = useRef({
    answerTo,
    input,
    tab,
    files,
    quote,
    attach,
    attachOn,
    dictated,
    agent,
    accessUse,
    turnEffective,
    asideChoice,
    onAside,
    onVoiceSent,
    onBusyChange,
    onErrorChange,
    onRetryableChange,
    onAskingChange,
    onOutgoingChange,
    onPrepareSend,
    onCancelWaiting,
    onMessageSent,
    setInput,
    setQuote,
  });
  sendStateRef.current = {
    answerTo,
    input,
    tab,
    files,
    quote,
    attach,
    attachOn,
    dictated,
    agent,
    accessUse,
    turnEffective,
    asideChoice,
    onAside,
    onVoiceSent,
    onBusyChange,
    onErrorChange,
    onRetryableChange,
    onAskingChange,
    onOutgoingChange,
    onPrepareSend,
    onCancelWaiting,
    onMessageSent,
    setInput,
    setQuote,
  };

  const send = useCallback(async (e?: React.FormEvent, preset?: string) => {
    e?.preventDefault();
    const s = sendStateRef.current;
    const text = (preset ?? s.input).trim();
    if (!text && !(s.tab === "talk" && s.files.ready.length)) return;
    s.onBusyChange(true);
    s.onErrorChange(null);
    s.onRetryableChange(false);
    const talking = s.tab === "talk";
    const answers = talking && !preset ? s.answerTo ?? undefined : undefined;
    const pinned = preset ? null : s.quote;
    const quoted = pinned ?? (!preset && talking && s.attach && s.attachOn ? s.attach.read() : null);
    if (pinned) s.setQuote(null);
    const known = s.onPrepareSend(talking, text);
    const clientId = nextClientMutationId("amsg");
    const sentAt = new Date().toISOString();
    let slowTimer = 0;
    if (talking) {
      s.onOutgoingChange({
        clientId,
        text,
        files: s.files.ready.length,
        attachments: s.files.pending.flatMap((p) => (p.attachment ? [p.attachment] : [])),
        at: sentAt,
      });
      slowTimer = window.setTimeout(
        () => s.onOutgoingChange((cur) => (cur && cur.clientId === clientId && !cur.status ? { ...cur, status: "Still sending" } : cur)),
        SLOW_SEND_MS,
      );
      s.setInput("");
    }
    const deliver = async (): Promise<AgentMessage | null> => {
      if (s.tab === "aside") {
        const asked = quoted ? `> ${quoted.text.split("\n").join("\n> ")}\n\n${text}` : text;
        const res = await worldApi.aside(s.agent.id, asked, s.asideChoice.effective, s.dictated || undefined);
        s.onAside(res.session_id);
        s.onAskingChange(true);
        if (s.dictated) s.onVoiceSent(s.agent.id);
        return null;
      }
      const sent = await worldApi.send(
        s.agent.id,
        text,
        talking ? s.files.ready : [],
        s.turnEffective,
        answers,
        s.dictated || undefined,
        undefined,
        undefined,
        quoted,
      );
      if (s.dictated) s.onVoiceSent(s.agent.id);
      return sent;
    };
    try {
      let sent: AgentMessage | null = null;
      for (let attempt = 0; ; attempt++) {
        try {
          sent = await deliver();
          break;
        } catch (err) {
          const failure = sendFailure(err);
          if (!talking || attempt >= SEND_RETRY_DELAYS.length || !failure.retry) throw err;
          if (!browserOnline()) {
            s.onOutgoingChange((cur) => (cur && cur.clientId === clientId ? { ...cur, status: "Waiting for connection" } : cur));
            if (!(await waitForOnline(OFFLINE_WAIT_MS))) throw err;
          } else {
            s.onOutgoingChange((cur) => (cur && cur.clientId === clientId ? { ...cur, status: failure.retrying } : cur));
            const { promise, resolve } = Promise.withResolvers<void>();
            window.setTimeout(resolve, SEND_RETRY_DELAYS[attempt]);
            await promise;
          }
          const fresh = s.accessUse ? await worldApi.messages(s.agent.id).catch(() => null) : null;
          if (fresh) {
            const matched = matchRetryConfirmedMessage(
              { clientId, targetKey: s.agent.id, body: text, createdAt: sentAt, status: "sending", knownIds: known },
              fresh,
              new Set(),
            );
            if (matched) {
              sent = matched;
              break;
            }
          }
        }
      }
      if (!talking) s.setInput((cur) => (cur.trim() === text ? "" : cur));
      setDictated(false);
      if (talking) s.files.clear();
      if (answers) {
        window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail: { agentId: s.agent.id, messageIds: [answers] } }));
      }
      s.onMessageSent(sent);
    } catch (err) {
      if (talking) {
        s.setInput((cur) => (cur.trim() ? `${text}\n${cur}` : text));
        s.onCancelWaiting();
      }
      if (pinned) s.setQuote(pinned);
      s.onRetryableChange(talking);
      s.onErrorChange(
        s.tab === "aside"
          ? `${s.agent.name} could not be pulled aside. If you have never talked to them, say hi in Talk first.`
          : notSent(sendFailure(err)),
      );
    } finally {
      window.clearTimeout(slowTimer);
      s.onOutgoingChange((cur) => (cur?.clientId === clientId ? null : cur));
      s.onBusyChange(false);
    }
  }, []);

  useImperativeHandle(
    composerApiRef,
    () => ({
      setInput: (next) => sendStateRef.current.setInput(next),
      setQuoteAndFocus: (nextQuote) => {
        sendStateRef.current.setQuote(nextQuote);
        window.requestAnimationFrame(() => composerRef.current?.focus({ preventScroll: true }));
      },
      sendPreset: (preset) => send(undefined, preset),
    }),
    [send],
  );

  const empty = !input.trim() && !(tab === "talk" && files.pending.length);
  const stopAndSend = async () => {
    await onStop();
    await send();
  };
  const composerBoxRef = useRef<HTMLDivElement>(null);
  const composerFocus = useComposerFocus(composerBoxRef);

  return (
    <>
      {error && (
        <InlineError
          className="mx-3 mb-2 @lg:mx-5"
          offline={!browserOnline()}
          onRetry={retryable && input.trim() && !busy ? () => void send() : undefined}
          onDismiss={() => {
            onErrorChange(null);
            onRetryableChange(false);
          }}
        >
          {error}
        </InlineError>
      )}
      {(tab === "talk" || tab === "aside") && (
        <div className="shrink-0 px-3 pb-2.5 pt-1 @lg:px-5 @lg:pb-3 [@media(max-height:500px)]:pb-1.5 [@media(max-height:500px)]:pt-0.5" {...(tab === "talk" ? files.dropProps : {})}>
          <div
            ref={composerBoxRef}
            onFocusCapture={composerFocus.onFocusCapture}
            onPointerDownCapture={composerFocus.onPointerDownCapture}
            className={cn(
              "@container/composer relative rounded-xl border border-w-line bg-w-card transition-[border-color,box-shadow] duration-150 ease-w-out has-[textarea:focus]:border-w-teal has-[textarea:focus]:ring-1 has-[textarea:focus]:ring-w-teal/20",
              composerFocus.focused && "border-w-teal ring-1 ring-w-teal/20",
            )}
          >
            {picker.popover}
            <div className="overflow-hidden rounded-t-[inherit]">
              <CollapsibleContent open={composerFocus.focused}>
                {tab === "talk" && <TurnControls compact={compact} agent={agent} options={turnOptions} onChange={onTurnChange} onAgentUpdated={accessManage ? onAgentUpdated : undefined} />}
                {tab === "aside" && <AsideControls agent={agent} choice={asideChoice.choice} onChange={asideChoice.update} />}
              </CollapsibleContent>
              <MidReplyHint
                open={replying && !stopping && !busy && !empty}
                busy={files.uploading}
                onStopAndSend={hasQueued ? undefined : () => void stopAndSend()}
              />
            </div>
            {quote && (tab === "talk" || tab === "aside") && <QuotePreview quote={quote} onClear={() => setQuote(null)} />}
            {attach && !quote && tab === "talk" && (
              <div className="mx-2 mt-2 flex">
                <button
                  type="button"
                  aria-pressed={attachOn}
                  onClick={() => setAttachChoice(!attachOn)}
                  title={attachOn ? "Stop sending it" : agent.owner_user_id === meId ? "Send it with your messages" : "Off for agents you do not own. Click to send it"}
                  className={cn(attachOn ? PILL_INFO : PILL_NEUTRAL, "min-w-0 transition-colors hover:border-w-teal", FOCUS)}
                >
                  <TerminalWindow size={12} weight="duotone" />
                  <span className="truncate">{attachOn ? attach.on : attach.off}</span>
                </button>
              </div>
            )}
            {tab === "talk" && <PendingStrip pending={files.pending} onRemove={files.remove} onRetry={files.retry} notice={files.notice} />}
            {tab === "talk" && <DropHint show={files.dragging} />}
            <form onSubmit={(e) => void send(e)} className="flex">
              <VoiceField
                composer
                tools={{
                  start: tab === "talk" ? <AttachButton onFiles={files.add} /> : undefined,
                  end: (
                    <SendButton
                      label={tab === "aside" ? "Ask" : "Send"}
                      busy={busy}
                      disabled={busy || files.uploading || (!input.trim() && !(tab === "talk" && files.ready.length))}
                      empty={empty}
                      replying={replying}
                      stopping={stopping}
                      onStop={tab === "talk" && ownsAgent ? () => void onStop() : undefined}
                    />
                  ),
                }}
                mention={picker}
                value={input}
                onChange={(v) => {
                  setInput(v);
                  if (!v) setDictated(false);
                }}
                onDictated={() => setDictated(true)}
                onEscape={replying && !stopping ? () => void onStop() : undefined}
                placeholder={tab === "aside" ? `Ask ${agent.name} on the side` : answerTo ? "Or type your own answer" : `Message ${agent.name}`}
                ariaLabel={tab === "aside" ? "Aside question" : "Message"}
                inputRef={composerRef}
              />
            </form>
          </div>
        </div>
      )}
    </>
  );
});
