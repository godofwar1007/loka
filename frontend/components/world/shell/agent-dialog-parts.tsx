"use client";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ArrowUpRight, CaretRight, Check, Clock, Lightning, Scroll, ShieldCheck, TerminalWindow, User as UserIcon, Warning, X } from "@phosphor-icons/react";
import { formatDuration } from "@/lib/duration";
import type { AgentProgressStep, AgentProgressStore } from "@/lib/agent-chat";
import { effortOptionsFor } from "@/lib/effort";
import { declaredAccessories, unknownAccessories } from "@/lib/looks";
import { cliName, runtimeName } from "@/lib/model-names";
import { navigationDetails } from "@/lib/navigation-details";
import { mixProblem, type MixSlot } from "@/lib/quest-board";
import { askingServed, CREW_SIZES, DEFAULT_CREW } from "@/lib/quest-room-api";
import { questNeedsYou } from "@/lib/quest-status";
import { RUN_END_EVENTS } from "@/lib/thread-wait";
import { useOnline } from "@/lib/use-online";
import { cn } from "@/lib/utils";
import { OPENCODE_DISABLED_NOTE, tradeFor, TRADES, worldApi, WorldApiError, type AgentMessage, type BackendModels, type QuestContext, type TaskBrief, type TurnOptions, type WorldAgent } from "@/lib/world";
import {
  ApprovalRow,
  ArchiveAgentRow,
  AskingRow,
  FeedsSection,
  KitSection,
  MainAgentRow,
  PowersSection,
  QuestContextRow,
  RemoveAgentButton,
  ResetContextRow,
  ReviewerRow,
  SchedulesSection,
  SubscriptionsSection,
  TidyHistoryRow,
  UsageSection,
} from "../agent-manage";
import { AgentFace, portraitOf, useArtVersion } from "../channel-ui";
import { AuthorProfilePopover } from "../profile-card";
import { ActivityPhasePill, PhaseText, RaySpinner } from "../agentic-ui";
import { ThoughtMatrix } from "../thought-matrix";
import { CopyButton, MessageStamp, RichText, useAgentHandles } from "../chat-kit";
import type { CompanionSource } from "../companion-source";
import { QuestContextPicker } from "../context-control";
import { CollapsibleContent, WSelect, Checkbox } from "../controls";
import { CrewMix } from "../crew-ui";
import { AgentRunnerSelector } from "../desktop-devices";
import Glide from "../glide";
import { LocalPathContext } from "../local-path";
import { LookFields } from "../look-fields";
import { buildMentionCandidates } from "../mention-picker";
import { HIGHLIGHT, LinkButton } from "../message-links";
import { MessageAuthor, MessageRow } from "../message-row";
import { draftsFrom, MilestoneDraftEditor, MilestoneList, milestoneProgress } from "../milestones-ui";
import { OmpModelsSection } from "../omp-models";
import { AssigneeBadge, assigneeName, paceLabel, SelectionBar, StatusBadge, StatusIcon, statusLabel, statusTone, useQuestControls, type QuestViewer } from "../quest-ui";
import { runCommandFor, useRunCommand } from "../run-command";
import { CliPicker, ModelPicker, cliModelsFor, useAgentEfforts, useOmpAgentModels } from "../runtime-controls";
import { LoadingState, StateReveal } from "../skeleton";
import { Disclose, EmptyState, InfoNote, SettingsGroup } from "../settings-shell";
import { speech, voiceFor, VOICES } from "../speech";
import { BTN_PRIMARY, BTN_SECONDARY, CHUNKY, FOCUS, INPUT, NAV_GLIDE, NAV_OFF, NAV_ON, NAV_PILL, PILL_WARN, SIDEBAR } from "../styles";
import { ThreadPanel, type ThreadItem } from "../thread-panel";
import type { Accessory, Trade } from "../types";
import { VoiceField } from "../voice-ui";
import { Shimmer } from "../work-ui";
import { SelfAvatar } from "./board-view";
import { approachOptions, normalizeTag } from "./helpers";
import { ASKING_APPROACHES, NOOP, QUEST_APPROACHES, QUEST_TIME_LIMITS, type AgentMessageFocus } from "./types";

const EMPTY_PROGRESS_STEPS: readonly AgentProgressStep[] = [];

function formatStepDuration(step: AgentProgressStep): string | null {
  if (step.finishedAt === null) return null;
  const secs = Math.max(0, Math.round((step.finishedAt - step.startedAt) / 1000));
  return secs > 0 ? formatDuration(secs) : null;
}

export function TypingBubble({
  agent,
  text: fallback,
  progress,
  onOpenAgent,
}: {
  agent: WorldAgent;
  text: string;
  progress?: AgentProgressStore;
  onOpenAgent?: (id: string) => void;
}) {
  const subscribe = useCallback((listener: () => void) => progress?.subscribe(agent.id, listener) ?? NOOP, [agent.id, progress]);
  const snapshot = useCallback(() => progress?.get(agent.id) ?? null, [agent.id, progress]);
  const stepsSnapshot = useCallback(() => progress?.getSteps(agent.id) ?? EMPTY_PROGRESS_STEPS, [agent.id, progress]);
  const text = useSyncExternalStore(subscribe, snapshot, () => null) || fallback;
  const steps = useSyncExternalStore(subscribe, stepsSnapshot, () => EMPTY_PROGRESS_STEPS);
  const [shownAt] = useState(() => Date.now());
  const since = steps[0]?.startedAt ?? shownAt;
  const startedAt = new Date(since).toISOString();
  return (
    <MessageRow
      first
      createdAt={startedAt}
      hover={false}
      fresh="in"
      className="-mx-4 @lg:-mx-5 @lg:px-5"
      avatar={
        <AuthorProfilePopover subject={{ kind: "agent", agent, onOpen: onOpenAgent ? () => onOpenAgent(agent.id) : undefined }}>
          <button
            type="button"
            aria-label={`About ${agent.name}`}
            className="block rounded-md outline-hidden transition-opacity hover:opacity-90 focus-visible:ring-2 focus-visible:ring-w-teal"
          >
            <AgentFace agent={agent} size={36} />
          </button>
        </AuthorProfilePopover>
      }
      header={<MessageAuthor name={agent.name} createdAt={startedAt} />}
    >
      <ProgressSteps text={text} steps={steps} since={since} />
    </MessageRow>
  );
}

export function useTurnStart(agentId: string, progress: AgentProgressStore, fallback: number | null): number | null {
  const subscribe = useCallback((listener: () => void) => progress.subscribe(agentId, listener), [agentId, progress]);
  const first = useCallback(() => progress.getSteps(agentId)[0]?.startedAt ?? null, [agentId, progress]);
  return useSyncExternalStore(subscribe, first, () => null) ?? fallback;
}

export function LiveTurnStatus({ agentId, progress, fallback, since }: { agentId: string; progress: AgentProgressStore; fallback: string; since: number | null }) {
  const subscribe = useCallback((listener: () => void) => progress.subscribe(agentId, listener), [agentId, progress]);
  const snapshot = useCallback(() => progress.get(agentId), [agentId, progress]);
  const stepsSnapshot = useCallback(() => progress.getSteps(agentId), [agentId, progress]);
  const text = useSyncExternalStore(subscribe, snapshot, () => null) || fallback;
  const steps = useSyncExternalStore(subscribe, stepsSnapshot, () => EMPTY_PROGRESS_STEPS);
  return <ProgressSteps text={text} steps={steps} since={since} />;
}

export function LiveProgressLine({ agentId, progress }: { agentId: string; progress: AgentProgressStore }) {
  const subscribe = useCallback((listener: () => void) => progress.subscribe(agentId, listener), [agentId, progress]);
  const snapshot = useCallback(() => progress.get(agentId), [agentId, progress]);
  const stepsSnapshot = useCallback(() => progress.getSteps(agentId), [agentId, progress]);
  const text = useSyncExternalStore(subscribe, snapshot, () => null);
  const steps = useSyncExternalStore(subscribe, stepsSnapshot, () => EMPTY_PROGRESS_STEPS);
  if (!text) return null;
  return <ProgressSteps text={text} steps={steps} since={steps[0]?.startedAt ?? null} className="mb-1.5" />;
}

function useElapsedSince(since: number | null): string | null {
  const [secs, setSecs] = useState(0);
  useEffect(() => {
    if (since === null) return;
    const sync = () => setSecs(Math.max(0, Math.floor((Date.now() - since) / 1000)));
    sync();
    const id = window.setInterval(sync, 1000);
    return () => window.clearInterval(id);
  }, [since]);
  return since !== null && secs >= 1 ? formatDuration(secs) : null;
}

function ProgressSteps({
  text: said,
  steps,
  since,
  className,
}: {
  text: string;
  steps: readonly AgentProgressStep[];
  since: number | null;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const text = useOnline() ? said : "Reconnecting";
  const time = useElapsedSince(since);
  if (steps.length === 0) {
    return (
      <span role="status" aria-live="polite" className={cn("inline-flex min-w-0 max-w-full items-center gap-2 overflow-hidden text-w-xs", className)}>
        <span aria-hidden className="grid h-5 w-3.5 shrink-0 place-items-center">
          <ThoughtMatrix mode="badge" badgeVariant="wave" className="size-3.5" />
        </span>
        <PhaseText text={text} live className="min-w-0 flex-1 font-medium text-w-strong" />
        {time && <span className="shrink-0 tabular-nums text-w-muted">{time}</span>}
      </span>
    );
  }
  if (steps.length === 1) return <ActivityPhasePill text={text} elapsed={time} className={className} />;
  return (
    <div className={cn("@container/progress min-w-0 max-w-full overflow-hidden rounded-xl border border-w-line bg-w-card/85 px-2.5 py-1.5", className)}>
      <div className="flex min-w-0 items-center gap-2">
        <ActivityPhasePill text={text} elapsed={time} className="min-w-0 flex-1" />
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen((was) => !was)}
          className="inline-flex shrink-0 items-center gap-1 rounded-[0.3125rem] border border-w-line bg-w-paper px-1.5 py-0.5 text-w-3xs font-semibold text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong"
        >
          <span className="tabular-nums">{steps.length}</span>
          <span className="hidden @xs/progress:inline">steps</span>
          <CaretRight size={10} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", open && "rotate-90")} />
        </button>
      </div>
      <CollapsibleContent open={open}>
        <ol className="mt-1.5 max-h-44 space-y-1 overflow-y-auto overflow-x-hidden border-t border-w-line/70 pt-1.5">
          {steps.map((step, index) => {
            const active = index === steps.length - 1;
            const dur = formatStepDuration(step);
            return (
              <li key={step.id} className="flex min-w-0 items-center gap-2 text-w-xs">
                <span className="grid size-5 shrink-0 place-items-center">
                  <span
                    className={cn(
                      "grid size-4 place-items-center overflow-hidden rounded-[0.3125rem] border-[1.5px]",
                      active ? "border-w-teal bg-w-aqua/75" : "border-w-ok bg-w-mint text-w-ok",
                    )}
                  >
                    {active ? <RaySpinner size={10} variant="scan" className="size-2.5" /> : <Check size={9} weight="bold" />}
                  </span>
                </span>
                <span className={cn("min-w-0 flex-1 truncate", active ? "font-medium text-w-strong" : "text-w-muted")}>
                  {active ? <Shimmer>{step.text}</Shimmer> : step.text}
                </span>
                {dur && <span className="shrink-0 text-w-3xs tabular-nums text-w-faint">{dur}</span>}
              </li>
            );
          })}
        </ol>
      </CollapsibleContent>
    </div>
  );
}

export function AgentRelay({
  direction,
  other,
  message,
  handles,
  onOpenAgent,
  highlighted = false,
}: {
  direction: "from" | "to";
  other: WorldAgent | null;
  message: AgentMessage;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  highlighted?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const isOpen = open || highlighted;
  const who = other ? other.name : "another agent";
  const preview = message.body.replace(/\s+/g, " ").trim();
  return (
    <div
      data-message-id={message.id}
      className={cn("@container/relay max-w-[min(92%,46rem)] rounded-lg", highlighted && HIGHLIGHT)}
    >
      <div
        className={cn(
          "group/relay -ml-2.5 min-w-0 max-w-full overflow-hidden rounded-lg border transition-[border-color,background-color] duration-200 ease-w-out motion-reduce:transition-none",
          isOpen ? "border-w-line2 bg-w-card/90" : "border-transparent hover:border-w-line/80 hover:bg-w-sand/55",
        )}
      >
        <div className="flex min-w-0 items-center gap-1.5 px-2.5 py-1">
          {other && <AgentFace agent={other} size={18} rounded="rounded-[0.3125rem]" />}
          <button
            type="button"
            onClick={() => setOpen((v) => !v)}
            aria-expanded={isOpen}
            className="group flex min-w-0 flex-1 items-center gap-2 text-left text-w-xs text-w-muted transition-colors hover:text-w-strong"
          >
            <span className="shrink-0 font-medium text-w-text2 group-hover:text-w-strong">{direction === "from" ? `From ${who}` : `To ${who}`}</span>
            {!isOpen && preview && (
              <>
                <span aria-hidden className="hidden shrink-0 text-w-faint @sm/relay:inline">·</span>
                <span className="hidden min-w-0 flex-1 truncate text-w-muted @sm/relay:inline">{preview}</span>
              </>
            )}
            <CaretRight
              aria-hidden
              size={12}
              weight="bold"
              className={cn("ml-auto shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none", isOpen && "rotate-90 text-w-text2")}
            />
          </button>
          <MessageStamp
            createdAt={message.created_at}
            className={cn("shrink-0 transition-opacity duration-150", isOpen ? "opacity-100" : "opacity-0 group-hover/relay:opacity-100 [@media(hover:none)]:opacity-100")}
          />
        </div>
        <CollapsibleContent open={isOpen} contentClassName="px-3 pb-2.5">
          <RichText text={message.body} handles={handles} onOpenAgent={onOpenAgent} className="text-w-sm text-w-text" />
          <div className="mt-2 flex items-center gap-1">
            <CopyButton text={message.body} className="shrink-0" />
            <LinkButton reference={message.id} className="shrink-0" />
            <span className="min-w-0 flex-1" />
            {other && (
              <button
                type="button"
                onClick={() => onOpenAgent(other.id)}
                className={cn(
                  "inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-w-xs font-medium text-w-text2 transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none",
                  FOCUS,
                )}
              >
                Open {other.name}
                <ArrowUpRight size={12} weight="bold" aria-hidden className="shrink-0" />
              </button>
            )}
          </div>
        </CollapsibleContent>
      </div>
    </div>
  );
}

export function AgentRelayFold({
  messages,
  others,
  open,
  onToggle,
  children,
}: {
  messages: AgentMessage[];
  others: WorldAgent[];
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const names = others.length > 2 ? `${others.length} agents` : others.map((other) => other.name).join(" and ");
  return (
    <>
      <div className="@container/relay max-w-[min(92%,46rem)]">
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={open}
          className={cn(
            "group/relay -ml-2.5 flex w-full min-w-0 items-center gap-1.5 rounded-lg border border-transparent px-2.5 py-1 text-left text-w-xs text-w-muted transition-colors duration-200 ease-w-out hover:border-w-line/80 hover:bg-w-sand/55 hover:text-w-strong motion-reduce:transition-none",
            FOCUS,
            "focus-visible:ring-offset-0",
          )}
        >
          {others.length > 0 && (
            <span aria-hidden className="flex shrink-0 -space-x-1.5">
              {others.slice(0, 3).map((other) => (
                <AgentFace key={other.id} agent={other} size={18} rounded="rounded-[0.3125rem]" className={cn(others.length > 1 && "ring-2 ring-w-paper")} />
              ))}
            </span>
          )}
          <span className="min-w-0 truncate font-medium">
            {open ? "Hide earlier messages" : `${messages.length} earlier messages`}
            {!open && names && <span className="hidden font-normal @sm/relay:inline"> with {names}</span>}
          </span>
          <CaretRight
            aria-hidden
            size={12}
            weight="bold"
            className={cn("ml-auto shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover/relay:text-w-strong motion-reduce:transition-none", open && "rotate-90 text-w-text2")}
          />
          <MessageStamp
            createdAt={messages[0].created_at}
            className="shrink-0 opacity-0 transition-opacity duration-150 group-hover/relay:opacity-100 group-focus-visible/relay:opacity-100 [@media(hover:none)]:opacity-100"
          />
        </button>
      </div>
      <CollapsibleContent open={open} className="-ml-2.5" contentClassName="pl-2.5">
        {children}
      </CollapsibleContent>
    </>
  );
}

export function DockedAgentThread({
  agent,
  agents,
  meId,
  thread,
  canPost,
  ownsAgent,
  visible,
  onOpenAgent,
  onVoiceSent,
  onClose,
}: {
  agent: WorldAgent;
  agents: WorldAgent[];
  meId: string | null;
  thread: string;
  canPost: boolean;
  ownsAgent: boolean;
  visible: boolean;
  onOpenAgent: (id: string) => void;
  onVoiceSent: (agentId: string) => void;
  onClose: () => void;
}) {
  const handles = useAgentHandles(agents);
  const runCommand = useRunCommand(agent, meId);
  return (
    <AgentThreadView
      inTab
      agent={agent}
      agents={agents}
      meId={meId}
      thread={thread}
      canPost={canPost}
      ownsAgent={ownsAgent}
      turnEffective={undefined}
      handles={handles}
      runCommand={runCommand}
      visible={visible}
      onOpenAgent={onOpenAgent}
      onVoiceSent={onVoiceSent}
      onRefreshMessages={NOOP}
      onClose={onClose}
      className="min-h-0 flex-1"
    />
  );
}

export function AgentThreadView({
  agent,
  agents,
  meId,
  thread,
  canPost,
  ownsAgent,
  turnEffective,
  handles,
  runCommand,
  messageFocus,
  visible,
  inTab = false,
  dock,
  onOpenAgent,
  onVoiceSent,
  onRefreshMessages,
  onClose,
  className,
}: {
  agent: WorldAgent;
  agents: WorldAgent[];
  meId: string | null;
  thread: string;
  canPost: boolean;
  ownsAgent: boolean;
  turnEffective: TurnOptions | undefined;
  handles: Map<string, WorldAgent>;
  runCommand: ReturnType<typeof useRunCommand>;
  messageFocus?: AgentMessageFocus;
  visible: boolean;
  inTab?: boolean;
  dock?: { source: CompanionSource; onDocked?: () => void };
  onOpenAgent: (id: string) => void;
  onVoiceSent: (agentId: string) => void;
  onRefreshMessages: () => void;
  onClose: () => void;
  className?: string;
}) {
  const artVersion = useArtVersion();
  const portraits = useMemo(() => Object.fromEntries(agents.map((a) => [a.id, portraitOf(a)])), [agents, artVersion]);
  const candidates = useMemo(() => buildMentionCandidates({ agents, meId, portraits }), [agents, meId, portraits]);
  return (
    <LocalPathContext.Provider value={ownsAgent ? agent : null}>
      <ThreadPanel
        key={thread}
        inTab={inTab}
        dock={dock}
        visible={visible}
        candidates={candidates}
        focus={messageFocus?.thread?.root === thread ? { id: messageFocus.thread.reply, nonce: messageFocus.nonce } : null}
        title="Thread"
        subtitle={`With ${agent.name}`}
        draftKey={`agent:${agent.id}:thread:${thread}`}
        waitingFor={ownsAgent ? agent.name : undefined}
        note={ownsAgent ? <InfoNote>{`Replies here come from a copy of ${agent.name}'s memory, so their main chat carries on. Nothing is kept unless you tap Remember.`}</InfoNote> : undefined}
        load={(intent) =>
          navigationDetails.messageReplies(intent, agent.id, messageFocus?.thread?.root === thread ? messageFocus.thread.reply : thread).then((rows) =>
            rows?.filter((m) => !(m.author_kind === "user" && m.meta?.answers && rows.some((r) => r.id === m.meta?.answers && r.meta?.memory))).map((m): ThreadItem => {
              const speaker = m.author_kind === "agent" ? agents.find((a) => a.id === (m.author_agent_id ?? agent.id)) ?? agent : null;
              const name = speaker ? speaker.name : m.author_kind === "system" ? "Loka" : meId && m.author_user_id === meId ? "You" : "Someone";
              return {
                key: m.id,
                name,
                agent: !!speaker,
                avatar: speaker ? <AgentFace agent={speaker} size={36} /> : <SelfAvatar id={m.author_user_id ?? "you"} name={name} />,
                body: m.body,
                createdAt: m.created_at,
                editedAt: m.edited_at,
                attachments: m.meta?.attachments ?? [],
                spoken: !!m.meta?.spoken,
                call: m.meta?.kind === "voice",
                quote: m.meta?.quote,
                quoteSource: `msg:${m.id}`,
                runner: !speaker ? null : speaker.id === agent.id ? runCommand : runCommandFor(speaker, meId),
                memory: m.meta?.memory && m.meta.quick
                  ? {
                      line: m.meta.memory.line,
                      answered: m.meta.memory_answered ?? null,
                      onAnswer: async (choice) => {
                        await worldApi.quickSend(m.meta?.quick ?? "", { text: choice, answers: m.id });
                      },
                    }
                  : undefined,
              };
            }),
          )
        }
        working={ownsAgent ? () => worldApi.quickList({ agent: agent.id, threads: true }).then((list) => { const mine = list.find((q) => q.thread_root === thread); return mine ? mine.busy : null; }) : undefined}
        refreshOn={(ev) => ev.agent_id === agent.id && (((ev.type === "message.created" || ev.type === "message.edited") && (ev.payload.reply_to === thread || ev.payload.message_id === thread)) || RUN_END_EVENTS.has(ev.type))}
        quoteTarget={`thread:agent:${agent.id}:${thread}`}
        send={async (text, spoken, attachments, quote) => {
          await worldApi.send(agent.id, text, attachments, turnEffective, undefined, spoken || undefined, undefined, thread, quote);
          if (spoken) onVoiceSent(agent.id);
          onRefreshMessages();
        }}
        canPost={canPost}
        handles={handles}
        onOpenAgent={onOpenAgent}
        onClose={onClose}
        className={className}
      />
    </LocalPathContext.Provider>
  );
}

export function AgentSettings({ agent, onUpdated }: { agent: WorldAgent; onUpdated: (agent: WorldAgent) => void }) {
  const [backends, setBackends] = useState<Record<string, BackendModels>>({});
  const [name, setName] = useState(agent.name);
  const [handle, setHandle] = useState(agent.slug);
  const [persona, setPersona] = useState(agent.persona ?? "");
  const baseCli = agent.pending_switch?.cli ?? agent.cli;
  const baseModel = agent.pending_switch?.model ?? agent.model;
  const [cli, setCli] = useState(baseCli);
  const [model, setModel] = useState(baseModel);
  const [reasoningEffort, setReasoningEffort] = useState(agent.reasoning_effort ?? "");
  const [effortDirty, setEffortDirty] = useState(false);
  const [species, setSpecies] = useState(
    typeof agent.look.species === "string" && agent.look.species !== "person" && agent.look.species !== "human" ? agent.look.species : "",
  );
  const [accessories, setAccessories] = useState<Accessory[]>(() => declaredAccessories(agent.look.accessories));
  const [gear, setGear] = useState(typeof agent.gear.quest === "string" ? agent.gear.quest : "");
  const [voice, setVoice] = useState(voiceFor(agent));
  const [trade, setTrade] = useState<Trade | "">(
    TRADES.some((t) => t.id === agent.look.trade) ? (agent.look.trade as Trade) : "",
  );
  const [tags, setTags] = useState(agent.tags ?? []);
  const [tagInput, setTagInput] = useState("");
  const [expertise, setExpertise] = useState(agent.expertise ?? "");
  const [state, setState] = useState<"idle" | "saving" | "saved" | "error">("idle");
  const [saveError, setSaveError] = useState("");

  const { models: ompModels, loading: ompLoading } = useOmpAgentModels(agent.id, cli);
  const { levels: effortLevels, loading: effortLoading } = useAgentEfforts(agent.id, cli, model, backends);
  const effortOptions = useMemo(
    () => effortOptionsFor(effortLoading && reasoningEffort ? [...effortLevels, reasoningEffort] : effortLevels),
    [effortLevels, effortLoading, reasoningEffort],
  );
  const effectiveEffort = reasoningEffort && (effortLoading || effortLevels.includes(reasoningEffort)) ? reasoningEffort : "";

  useEffect(() => {
    worldApi.backends().then(setBackends).catch(() => {});
  }, []);

  const suggestions = cliModelsFor(cli, backends, ompModels);
  const switching = cli !== baseCli;

  const addTag = () => {
    const tag = normalizeTag(tagInput);
    if (!tag || tags.some((current) => current.toLowerCase() === tag.toLowerCase()) || tags.length >= 8) return;
    setTags((current) => [...current, tag]);
    setTagInput("");
    setState("idle");
  };

  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setState("saving");
    try {
      const look = { ...agent.look };
      look.species = species.trim() || "human";
      const keptAccessories = [...accessories, ...unknownAccessories(agent.look.accessories)];
      if (keptAccessories.length) look.accessories = keptAccessories;
      else delete look.accessories;
      look.voice = voice;
      if (trade) look.trade = trade;
      else delete look.trade;
      const updated = await worldApi.update(agent.id, {
        name: name.trim(),
        ...(handle.trim() !== agent.slug ? { handle: handle.trim() } : {}),
        persona: persona.trim(),
        ...(cli !== baseCli || model.trim() !== baseModel ? { cli, model: model.trim() } : {}),
        ...(effortDirty ? { reasoning_effort: effectiveEffort || null } : {}),
        look,
        gear: { ...agent.gear, quest: gear.trim() },
        tags,
        expertise: expertise.trim() || undefined,
      });
      setTags(updated.tags);
      setReasoningEffort(updated.reasoning_effort ?? "");
      setEffortDirty(false);
      onUpdated(updated);
      setState("saved");
    } catch (error) {
      setSaveError(error instanceof WorldApiError ? error.message : "");
      setState("error");
    }
  };

  return (
    <form onSubmit={save} className="grid gap-x-4 gap-y-3 text-w-base @2xl/agent-settings:grid-cols-2 *:col-span-full">
      <label className="block @2xl/agent-settings:col-span-1!">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Name</span>
        <input className={cn(INPUT, "w-full")} value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      <label className="block @2xl/agent-settings:col-span-1!">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Handle</span>
        <input className={cn(INPUT, "w-full")} value={handle} onChange={(e) => setHandle(e.target.value)} aria-label="Handle" />
        <span className="mt-1 block text-w-xs text-w-muted">Lowercase, digits and dashes. Old handles keep working.</span>
      </label>
      <label className="block">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Persona</span>
        <VoiceField multiline ariaLabel="Persona" value={persona} onChange={setPersona} />
      </label>
      <label className="block">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Expertise</span>
        <VoiceField ariaLabel="Expertise" placeholder="What they are good at, in a sentence" value={expertise} onChange={setExpertise} />
      </label>
      <div>
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Tags (agents also add their own)</span>
        {tags.length > 0 && (
          <div className="mb-2 flex flex-wrap gap-1.5">
            {tags.map((tag) => (
              <span key={tag} className="inline-flex items-center gap-1 rounded-[0.3rem] border-[1.5px] border-w-line2 bg-w-field py-0.5 pl-2 pr-1 text-w-xs">
                #{tag}
                <button
                  type="button"
                  onClick={() => {
                    setTags((current) => current.filter((value) => value !== tag));
                    setState("idle");
                  }}
                  aria-label={`Remove ${tag} tag`}
                  className="rounded p-0.5 hover:bg-w-sand"
                >
                  <X size={12} weight="bold" />
                </button>
              </span>
            ))}
          </div>
        )}
        <div className="flex gap-2">
          <input
            className={cn(INPUT, "min-w-0 flex-1")}
            value={tagInput}
            onChange={(e) => setTagInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter") return;
              e.preventDefault();
              addTag();
            }}
            aria-label="New tag"
            placeholder="research"
            disabled={tags.length >= 8}
          />
          <button type="button" onClick={addTag} disabled={!normalizeTag(tagInput) || tags.length >= 8} className={BTN_SECONDARY}>Add</button>
        </div>
        <p className="mt-1 text-w-xs text-w-muted">{tags.length}/8 tags</p>
      </div>
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-[12rem_minmax(0,1fr)]">
        <label className="block min-w-0">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">CLI</span>
          <CliPicker
            ariaLabel="CLI"
            className="w-full"
            value={cli}
            currentCli={agent.cli}
            pendingCli={agent.pending_switch?.cli}
            onChange={(next) => {
              setCli(next);
              setModel(next === agent.cli ? agent.model : backends[next]?.default_model ?? backends[next]?.models[0] ?? "");
            }}
          />
        </label>
        <label className="block min-w-0">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Model</span>
          <ModelPicker
            cli={cli}
            ariaLabel="Model"
            value={model}
            onChange={setModel}
            placeholder="Pick or type a model"
            options={suggestions}
            loading={cli === "omp" && ompLoading}
            defaultModel={backends[cli]?.default_model}
            usualModel={cli === agent.cli ? agent.model : undefined}
            labels={backends[cli]?.labels}
          />
        </label>
      </div>
      {cli === "opencode" && !("opencode" in backends) && <p role="alert" className="text-w-xs text-w-danger">{OPENCODE_DISABLED_NOTE}</p>}
      {effortOptions.length > 0 && (
        <label className="block">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Reasoning effort</span>
          <WSelect
            ariaLabel="Reasoning effort"
            className="w-full"
            value={effectiveEffort}
            onChange={(next) => {
              setReasoningEffort(next);
              setEffortDirty(true);
              setState("idle");
            }}
            options={[
              { value: "", label: "Default", hint: "Let the CLI choose" },
              ...effortOptions.map((option) => ({ value: option.value, label: option.label })),
            ]}
          />
          <span className="mt-1 block text-w-xs text-w-muted">Default thinking effort for this agent. You can still override it per message.</span>
        </label>
      )}
      <p className="text-w-xs text-w-muted">
        Any model name the CLI accepts works, so new models need no update here.
        {switching ? " Changing the CLI moves them to a new mind; their old one writes a handoff so they keep their memory." : ""}
        {agent.pending_switch ? ` Switching from ${cliName(agent.cli)} to ${runtimeName(agent.pending_switch.cli, agent.pending_switch.model)} once their current work finishes.` : ""}
      </p>
      <LookFields
        slug={agent.slug}
        look={agent.look}
        species={species}
        onSpecies={(value) => {
          setSpecies(value);
          setState("idle");
        }}
        accessories={accessories}
        onAccessories={(value) => {
          setAccessories(value);
          setState("idle");
        }}
      />
      <label className="block @2xl/agent-settings:col-span-1!">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Task gear</span>
        <VoiceField placeholder="viking helmet and sword" ariaLabel="Task gear" value={gear} onChange={setGear} />
      </label>
      <label className="block @2xl/agent-settings:col-span-1!">
        <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Trade (how they look while working)</span>
        <WSelect
          ariaLabel="Trade"
          className="w-full"
          value={trade}
          onChange={(v) => setTrade(v as Trade | "")}
          options={[
            { value: "", label: "Pick from their work", hint: TRADES.find((t) => t.id === tradeFor({ ...agent, look: { ...agent.look, trade: undefined } }))?.label },
            ...TRADES.map((t) => ({ value: t.id, label: t.label, hint: t.verb })),
          ]}
        />
      </label>
      <div className="flex items-end gap-2">
        <label className="block flex-1">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Voice</span>
          <WSelect
            ariaLabel="Voice"
            className="w-full"
            value={voice}
            onChange={setVoice}
            options={VOICES.map((v) => ({
              value: v,
              label: v.slice(3).replace(/^./, (c) => c.toUpperCase()),
              hint: `${v.startsWith("b") ? "British" : "American"} ${v[1] === "f" ? "female" : "male"}`,
            }))}
          />
        </label>
        <button
          type="button"
          onClick={() => {
            speech().unlock();
            void speech().speak(`Hi, I'm ${name || agent.name}. This is how I sound.`, voice);
          }}
          className={cn(CHUNKY, "h-8 bg-w-card px-3 text-w-sm hover:bg-w-sand touch:h-10")}
        >
          Preview
        </button>
      </div>
      <div className="flex items-center gap-3">
        <button type="submit" disabled={state === "saving" || !name.trim() || !model.trim()} className={BTN_PRIMARY}>
          Save
        </button>
        {state === "saved" && <span className="text-w-ok">Saved.</span>}
        {state === "error" && <span className="text-w-danger">{saveError || "Could not save."}</span>}
      </div>
    </form>
  );
}

export function AgentSettingsPanel({
  agent,
  meId,
  isMain,
  canInstall,
  manage,
  onMakeMain,
  onAgentUpdated,
  onClose,
}: {
  agent: WorldAgent;
  meId: string | null;
  isMain: boolean;
  canInstall: boolean;
  manage: boolean;
  onMakeMain: () => Promise<void>;
  onAgentUpdated: (agent: WorldAgent) => void;
  onClose: () => void;
}) {
  const [settingsSection, setSettingsSection] = useState<"profile" | "access" | "runtime" | "automations" | "usage" | "danger">("profile");
  return (
    <div className="@container/agent-settings flex min-h-0 flex-1 animate-[fade-in_160ms_ease-out] flex-col motion-reduce:animate-none [@media(max-height:500px)]:min-h-28">
      <div className="flex min-h-0 flex-1 flex-col @2xl/agent-settings:flex-row">
        <nav
          aria-label="Agent settings sections"
          className={cn(
            SIDEBAR,
            "relative flex shrink-0 items-center gap-1 overflow-x-auto border-b border-w-line px-3 py-2 scrollbar-none [&::-webkit-scrollbar]:hidden @2xl/agent-settings:w-44 @2xl/agent-settings:flex-col @2xl/agent-settings:items-stretch @2xl/agent-settings:overflow-y-auto @2xl/agent-settings:border-b-0 @2xl/agent-settings:border-r-2 @2xl/agent-settings:p-2.5",
            NAV_GLIDE,
          )}
        >
          <Glide hover=".nav-off" className={cn(NAV_PILL, "hidden @2xl/agent-settings:block")} />
          {(
            [
              ["profile", "Profile", UserIcon],
              ["access", "Access", ShieldCheck],
              ["runtime", "Runtime", TerminalWindow],
              ["automations", "Automations", Clock],
              ["usage", "Usage", Lightning],
              ["danger", "Danger zone", Warning],
            ] as const
          ).map(([id, label, SectionIcon]) => {
            const selected = settingsSection === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setSettingsSection(id)}
                className={cn(
                  "relative z-1 inline-flex shrink-0 items-center gap-2 whitespace-nowrap rounded-lg px-2.5 py-1.5 text-left text-w-xs transition-colors @2xl/agent-settings:w-full @2xl/agent-settings:text-w-sm",
                  FOCUS,
                  selected ? NAV_ON : NAV_OFF,
                )}
              >
                <SectionIcon size={14} weight={selected ? "fill" : "duotone"} className={cn(selected && id === "danger" ? "text-w-danger" : selected ? "text-w-link" : "text-w-muted")} />
                <span>{label}</span>
              </button>
            );
          })}
        </nav>
        <div className="min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable] px-4 py-4 @lg:px-6 @lg:py-5">
          <div key={settingsSection} className="mx-auto max-w-2xl animate-[fade-in_160ms_ease-out] pb-4 motion-reduce:animate-none @4xl/agent-settings:max-w-4xl">
            {settingsSection === "profile" && (
              <SettingsGroup title="Profile" description="Name, look, voice and the model it thinks with.">
                <div className="space-y-4">
                  <MainAgentRow agent={agent} isMain={isMain} canMakeMain={!!meId && agent.owner_user_id === meId} onMakeMain={onMakeMain} />
                  <AgentSettings key={`${agent.cli}:${agent.model}:${agent.reasoning_effort ?? ""}:${agent.pending_switch ? `${agent.pending_switch.cli}:${agent.pending_switch.model}` : ""}:${(agent.tags ?? []).join(",")}`} agent={agent} onUpdated={onAgentUpdated} />
                </div>
              </SettingsGroup>
            )}
            {settingsSection === "access" && (
              <SettingsGroup title="Access" description="What it may do without asking and who reviews its work.">
                <div className="grid items-start gap-4 @4xl/agent-settings:grid-cols-2 *:min-w-0">
                  <ApprovalRow agent={agent} canChange={manage} onUpdated={onAgentUpdated} />
                  <QuestContextRow agent={agent} canChange={manage} onUpdated={onAgentUpdated} />
                  <AskingRow agent={agent} canChange={manage} onUpdated={onAgentUpdated} />
                  <ReviewerRow agent={agent} canChange={manage} onUpdated={onAgentUpdated} />
                  <div className="@4xl/agent-settings:col-span-2">
                    <PowersSection agent={agent} onUpdated={onAgentUpdated} />
                  </div>
                </div>
              </SettingsGroup>
            )}
            {settingsSection === "runtime" && (
              <SettingsGroup title="Runtime" description="Where it runs and which models it can reach.">
                <div className="grid items-start gap-4 @4xl/agent-settings:grid-cols-2 *:min-w-0">
                  <AgentRunnerSelector key={`${agent.cli}:${agent.model}`} agentId={agent.id} cli={agent.cli} model={agent.model} onUpdated={onAgentUpdated} />
                  <OmpModelsSection agent={agent} canChange={manage} />
                  <div className="@4xl/agent-settings:col-span-2">
                    <KitSection agentId={agent.id} agentName={agent.name} canInstall={canInstall} />
                  </div>
                </div>
              </SettingsGroup>
            )}
            {settingsSection === "automations" && (
              <SettingsGroup title="Automations" description="Schedules, events and feeds that wake it up.">
                <div className="space-y-4">
                  <SchedulesSection agentId={agent.id} agentName={agent.name} />
                  <SubscriptionsSection agentId={agent.id} agentName={agent.name} canChange={manage} />
                  {manage && <FeedsSection agentId={agent.id} agentName={agent.name} canChange={manage} />}
                </div>
              </SettingsGroup>
            )}
            {settingsSection === "usage" && (
              <SettingsGroup title="Usage" description="What it has spent and its daily limit.">
                <UsageSection agent={agent} canChange={manage} onUpdated={onAgentUpdated} />
              </SettingsGroup>
            )}
            {settingsSection === "danger" && (
              <SettingsGroup title="Danger zone" description="Clean up, archive or remove this agent.">
                <div className="grid items-start gap-4 @4xl/agent-settings:grid-cols-2 *:min-w-0">
                  <TidyHistoryRow agent={agent} canTidy={manage} />
                  <ResetContextRow agent={agent} canReset={manage} />
                  {manage && <ArchiveAgentRow agent={agent} onUpdated={onAgentUpdated} />}
                  <RemoveAgentButton agent={agent} onRemoved={onClose} />
                </div>
              </SettingsGroup>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

export function AgentQuestList({
  active,
  tasks,
  loading = false,
  setTasks,
  agents,
  viewer,
  canUse,
  onOpen,
  onChanged,
}: {
  active: boolean;
  tasks: TaskBrief[];
  loading?: boolean;
  setTasks: (update: (prev: TaskBrief[]) => TaskBrief[]) => void;
  agents: WorldAgent[];
  viewer: QuestViewer | null;
  canUse: boolean;
  onOpen: (taskId: string) => void;
  onChanged: () => void;
}) {
  const order = useMemo(() => tasks.map((t) => t.id), [tasks]);
  const q = useQuestControls({ active, tasks, setTasks, agents, viewer, order });
  return (
    <StateReveal stateKey={loading ? "loading" : tasks.length === 0 ? "empty" : "ready"}>
      {loading ? (
        <LoadingState label="Loading tasks" rows={3} />
      ) : (
    <div className="relative">
      <ul className="space-y-2">
        {tasks.length === 0 && (
          <li>
            <EmptyState size="lg" icon={Scroll} title="Your tasks will show up here" description="Ask any agent for something and follow it here from start to merge." />
          </li>
        )}
        {tasks.map((t) => {
          const canEdit = q.editable(t);
          const picked = q.selected.has(t.id);
          return (
            <li key={t.id}>
              <div
                data-quest={t.id}
                role="button"
                tabIndex={0}
                onClick={(e) => {
                  if ((e.shiftKey || e.metaKey || e.ctrlKey) && canEdit) q.toggle(t.id, e.shiftKey);
                  else onOpen(t.id);
                }}
                onKeyDown={(e) => e.target === e.currentTarget && (e.key === "Enter" || e.key === " ") && onOpen(t.id)}
                onMouseMove={() => q.hover(t.id)}
                onMouseLeave={() => q.hover(null)}
                onFocus={() => q.hover(t.id)}
                onBlur={() => q.hover(null)}
                title="Open the task's session"
                className={cn(
                  "cursor-pointer rounded-lg border-2 px-3 py-2 text-w-base transition-colors hover:border-w-ink",
                  picked ? "border-w-teal bg-w-aqua" : "border-w-line bg-w-field/60 hover:bg-w-card",
                )}
              >
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    data-quest-status={t.id}
                    disabled={!canEdit}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (e.shiftKey || e.metaKey || e.ctrlKey) q.toggle(t.id, e.shiftKey);
                      else q.open("status", t.id, e.currentTarget);
                    }}
                    title={canEdit ? `${statusLabel(t.status)}. Change status (S)` : statusLabel(t.status)}
                    aria-label={`Status: ${statusLabel(t.status)}`}
                    className={cn(statusTone(t.status), "shrink-0 transition-colors enabled:hover:border-w-ink disabled:cursor-default")}
                  >
                    <StatusIcon status={t.status} size={12} />
                    {statusLabel(t.status)}
                  </button>
                  <span className="min-w-0 flex-1 font-medium">{t.title}</span>
                  {questNeedsYou(t) ? (
                    <StatusBadge status="review" label="Needs you" size={12} title="This task is waiting for you" />
                  ) : t.plan_first && t.status !== "done" ? (
                    <span className="text-w-2xs text-w-muted">Plan first</span>
                  ) : null}
                  {!!t.attempts && t.attempts > 1 && <span className="text-w-2xs text-w-muted">Best of {t.attempts}</span>}
                  {t.pace && t.pace !== "normal" && <span className="text-w-2xs text-w-muted">{paceLabel(t.pace)}</span>}
                  {milestoneProgress(t.milestones) && (
                    <span className="tabular-nums text-w-2xs text-w-muted">{milestoneProgress(t.milestones)}</span>
                  )}
                  {t.pr_url && (
                    <a href={t.pr_url} target="_blank" rel="noopener noreferrer" onClick={(e) => e.stopPropagation()} className="text-w-xs text-w-ok underline">
                      PR
                    </a>
                  )}
                  {canEdit && (
                    <button
                      type="button"
                      data-quest-assignee={t.id}
                      onClick={(e) => {
                        e.stopPropagation();
                        q.open("assignee", t.id, e.currentTarget);
                      }}
                      title={`${assigneeName(t, q.byId, q.people)}. Change assignee (A)`}
                      aria-label={`Assignee: ${assigneeName(t, q.byId, q.people)}. Change assignee`}
                      className="flex items-center rounded p-0.5 hover:bg-w-sand"
                    >
                      <AssigneeBadge task={t} byId={q.byId} people={q.people} />
                    </button>
                  )}
                </div>
                {t.result_content && <p className="mt-1 line-clamp-2 text-w-xs text-w-text2">{t.result_content}</p>}
                {(t.milestones?.length || (canUse && !["done", "failed", "cancelled"].includes(t.status))) ? (
                  <div onClick={(e) => e.stopPropagation()}>
                    <MilestoneList
                      taskId={t.id}
                      milestones={t.milestones ?? []}
                      editable={canUse}
                      retryable={!!t.pr_url && !["cancelled", "done"].includes(t.status)}
                      onChanged={onChanged}
                      className="mt-2 border-t border-w-line pt-2"
                    />
                  </div>
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>
      <SelectionBar
        count={q.selected.size}
        onStatus={(el) => q.open("status", null, el)}
        onAssignee={(el) => q.open("assignee", null, el)}
        onClear={q.clear}
      />
      {q.overlay}
    </div>
      )}
    </StateReveal>
  );
}

export function AgentWorkTab({
  agent,
  active,
  busy,
  setBusy,
  setError,
  tasks,
  tasksLoading = false,
  setTasks,
  agents,
  viewer,
  canUse,
  onOpenQuest,
  onChanged,
}: {
  agent: WorldAgent;
  active: boolean;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  setError: (error: string | null) => void;
  tasks: TaskBrief[];
  tasksLoading?: boolean;
  setTasks: (update: (prev: TaskBrief[]) => TaskBrief[]) => void;
  agents: WorldAgent[];
  viewer: QuestViewer | null;
  canUse: boolean;
  onOpenQuest: (taskId: string) => void;
  onChanged: () => void;
}) {
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [repo, setRepo] = useState("");
  const [steps, setSteps] = useState<string[]>([]);
  const [waitForMerge, setWaitForMerge] = useState(true);
  const [timeLimit, setTimeLimit] = useState("");
  const [approach, setApproach] = useState("");
  const [crewSize, setCrewSize] = useState(DEFAULT_CREW);
  const [crewMix, setCrewMix] = useState<MixSlot[]>([]);
  const crewServed = askingServed(agent);
  const [questContext, setQuestContext] = useState("");
  const [fixCi, setFixCi] = useState(false);

  const assign = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim() || !description.trim() || (approach === "crew" && mixProblem(crewMix, crewSize))) return;
    setBusy(true);
    setError(null);
    try {
      await worldApi.assign(agent.id, title.trim(), description.trim(), repo.trim() || null, draftsFrom(steps), waitForMerge && !!repo.trim(), timeLimit ? Number(timeLimit) : null, { ...approachOptions(approach, { size: crewSize, variants: crewMix }), ...(questContext ? { context: questContext as QuestContext } : {}), ...(fixCi && waitForMerge && repo.trim() ? { ci_feedback: true } : {}) });
      setTitle("");
      setApproach("");
      setQuestContext("");
      setFixCi(false);
      setDescription("");
      setRepo("");
      setSteps([]);
      onChanged();
    } catch {
      setError("Could not hand over that task.");
    } finally {
      setBusy(false);
    }
  };

  const questDrafting = !!title.trim() || !!description.trim() || steps.length > 0 || !!repo.trim();

  return (
    <div className="mx-auto max-w-4xl animate-[fade-in_180ms_ease-out] space-y-4 pb-6 motion-reduce:animate-none">
      {canUse && (
        <form onSubmit={assign} className="rounded-xl border-2 border-w-line bg-w-card/70 p-3 @lg:p-4">
          <p className="mb-2 flex items-baseline gap-2 text-w-sm font-semibold text-w-strong">
            <Scroll size={14} weight="duotone" className="shrink-0 self-center text-w-link" />
            Send {agent.name} on a task
            <span className="hidden truncate text-w-xs font-normal text-w-muted @xl:inline">Add a repo to get a pull request back.</span>
          </p>
          <VoiceField placeholder="What should they do?" ariaLabel="Task title" value={title} onChange={setTitle} />
          <Disclose open={questDrafting} className="space-y-3 pt-3">
            <VoiceField multiline placeholder="What does done look like?" ariaLabel="Task description" value={description} onChange={setDescription} />
            <MilestoneDraftEditor steps={steps} onSteps={setSteps} waitForMerge={waitForMerge} onWaitForMerge={setWaitForMerge} hasRepo={!!repo.trim()} />
            {!!repo.trim() && waitForMerge && (
              <label className="flex items-center gap-2 text-w-xs text-w-text2">
                <Checkbox checked={fixCi} onChange={(e) => setFixCi(e.target.checked)} />
                Send failing checks back to fix
              </label>
            )}
            <div className="flex flex-wrap gap-2">
              <input className={cn(INPUT, "min-w-48")} placeholder="owner/repo (optional)" value={repo} onChange={(e) => setRepo(e.target.value)} />
              <WSelect
                ariaLabel="Time limit per run"
                className="w-auto shrink-0 whitespace-nowrap"
                value={timeLimit}
                onChange={setTimeLimit}
                options={QUEST_TIME_LIMITS}
              />
              <WSelect ariaLabel="How to approach it" className="w-auto shrink-0 whitespace-nowrap" value={approach} onChange={setApproach} options={crewServed ? [...QUEST_APPROACHES, ...ASKING_APPROACHES] : QUEST_APPROACHES} />
              <button type="submit" disabled={busy || !title.trim() || !description.trim() || (approach === "crew" && !!mixProblem(crewMix, crewSize))} className={cn(BTN_PRIMARY, "ml-auto")}>
                <Scroll size={14} weight="bold" />
                Hand it over
              </button>
            </div>
            <QuestContextPicker
              includeDefault
              agentContext={agent.quest_context ?? "lean"}
              value={questContext}
              onChange={setQuestContext}
              ariaLabel="Context for this task"
            />
          </Disclose>
          {approach === "crew" && crewServed && questDrafting && (
            <div className="space-y-2 rounded-lg border-2 border-w-line bg-w-paper/60 p-3">
              <div className="flex flex-wrap items-center gap-2 text-w-xs text-w-text2">
                <span className="min-w-0 flex-1">{agent.name} leads and splits the work. Helpers ask {agent.name} instead of guessing, and only taste, keys, money or anything that can&apos;t be undone comes to you.</span>
                <WSelect size="sm" ariaLabel="How many helpers" className="w-auto whitespace-nowrap" value={String(crewSize)} onChange={(v) => setCrewSize(Number(v))} options={CREW_SIZES.map((n) => ({ value: String(n), label: `${n} helpers` }))} />
              </div>
              <CrewMix size={crewSize} value={crewMix} standing={agent.crew_variants ?? []} agent={agent} onChange={setCrewMix} />
            </div>
          )}
        </form>
      )}
      <AgentQuestList
        active={active}
        tasks={tasks}
        loading={tasksLoading}
        setTasks={setTasks}
        agents={agents}
        viewer={viewer}
        canUse={canUse}
        onOpen={onOpenQuest}
        onChanged={onChanged}
      />
    </div>
  );
}
