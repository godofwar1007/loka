"use client";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode, type Dispatch, type SetStateAction } from "react";
import { CaretRight, Check, Copy, FileText } from "@phosphor-icons/react";
import { formatDuration, formatDurationMs } from "@/lib/duration";
import { cn } from "@/lib/utils";
import { useCopy } from "@/lib/copy";
import { ByteBudgetLru } from "@/lib/portrait-cache";
import { formatThoughtDuration, getLiveRun, thoughtDurationOf, type LiveBlock } from "@/lib/live-stream";
import { FINISHED, QUIET_AFTER_SECS, quietFor, type OutcomeTone, type ReplyOutcome } from "@/lib/reply-outcome";
import { extractSourceChips, parseThoughtSteps, type ParsedThoughtStep } from "@/lib/thought-steps";
import { useOnline } from "@/lib/use-online";
import { worldApi, WorldApiError, type TranscriptBlock, type TranscriptState, type WorldAgent } from "@/lib/world";
import { ConnectionMark } from "./connection-mark";
import { CollapsibleContent } from "./controls";
import { classifyToolKind, PhaseText, ReasoningContent, RunActivitySummary, ToolKindTile, type ActivityToolKind } from "./agentic-ui";
import { AgentProfileAvatar } from "./profile-card";
import { quoteProps } from "./quote";
import { OutcomeLine } from "./stop-reply";
import { ThoughtMatrix, type RailBand, type RailSegment } from "./thought-matrix";
import { Shimmer } from "./work-ui";

const PREF_KEY = "world.transcript.thinking";
const prefListeners = new Set<() => void>();
export const CHAT_THINKING_KEY = "world.chat.thinking";
const chatPrefListeners = new Set<() => void>();

function readPref(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(PREF_KEY) === "open";
  } catch {
    return false;
  }
}

function rememberThinkingPref(open: boolean) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(PREF_KEY, open ? "open" : "closed");
  } catch {}
}

export function setThinkingPref(open: boolean) {
  rememberThinkingPref(open);
  for (const listener of prefListeners) listener();
}

function subscribePref(listener: () => void): () => void {
  prefListeners.add(listener);
  const onStorage = (e: StorageEvent) => {
    if (e.key === PREF_KEY) listener();
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    prefListeners.delete(listener);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

export function useThinkingPref(): [boolean, (open: boolean) => void] {
  const expanded = useSyncExternalStore(subscribePref, readPref, () => false);
  return [expanded, setThinkingPref];
}

function useThoughtOpen(): [boolean, Dispatch<SetStateAction<boolean>>] {
  const [open, setOpen] = useState<boolean>(readPref);
  useEffect(() => subscribePref(() => setOpen(readPref())), []);
  return [open, setOpen];
}

export function readChatThinkingPref(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(CHAT_THINKING_KEY) === "on";
  } catch {
    return false;
  }
}

export function setChatThinkingPref(show: boolean) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(CHAT_THINKING_KEY, show ? "on" : "off");
  } catch {}
  for (const listener of chatPrefListeners) listener();
}

function subscribeChatPref(listener: () => void): () => void {
  chatPrefListeners.add(listener);
  const onStorage = (e: StorageEvent) => {
    if (e.key === CHAT_THINKING_KEY) listener();
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    chatPrefListeners.delete(listener);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

export function useChatThinkingPref(): [boolean, (show: boolean) => void] {
  const show = useSyncExternalStore(subscribeChatPref, readChatThinkingPref, () => false);
  return [show, setChatThinkingPref];
}

export function formatThoughtLabel(durationMs?: number | null): string {
  return formatThoughtDuration({ durationMs: durationMs ?? null });
}

type ThinkingBlock = Extract<TranscriptBlock, { kind: "thinking" }>;
type ToolBlock = Extract<TranscriptBlock, { kind: "tool" }>;
type SettledTimelineItem =
  | { kind: "thought"; id: string; step: ParsedThoughtStep; truncated?: boolean }
  | { kind: "tool"; id: string; tool: ToolBlock };

function formatToolPreview(tool: ToolBlock): string {
  if (tool.intent && tool.intent.trim()) return tool.intent.trim();
  const input = tool.input;
  if (typeof input === "string") return input.trim().slice(0, 120);
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    for (const key of ["command", "cmd", "file_path", "path", "pattern", "query", "url", "description"]) {
      const value = obj[key];
      if (typeof value === "string" && value.trim()) return value.trim().slice(0, 120);
    }
  }
  return "";
}

function formatToolDetail(input: unknown): string {
  if (input === null || input === undefined) return "";
  if (typeof input === "string") return input.trim();
  if (typeof input === "object" && !Array.isArray(input) && Object.keys(input as Record<string, unknown>).length === 0) {
    return "";
  }
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return String(input);
  }
}

function stepWeights(steps: readonly { length: number }[]): number[] | undefined {
  if (steps.length === 0) return undefined;
  const max = Math.max(1, ...steps.map((s) => s.length));
  return steps.map((s) => 0.25 + 0.7 * Math.min(1, s.length / max));
}

type StepState = OutcomeTone | "running";

const STEP_WORD: Record<StepState, { text: string; tone: string }> = {
  running: { text: "Running", tone: "sr-only" },
  ok: { text: "Done", tone: "sr-only" },
  quiet: { text: "Stopped", tone: "text-w-muted" },
  warn: { text: "Interrupted", tone: "text-w-warn" },
  danger: { text: "Failed", tone: "text-w-danger" },
};

function StepWord({ state, thought = false, className }: { state: StepState; thought?: boolean; className?: string }) {
  const word = STEP_WORD[state];
  return <span className={cn("shrink-0 font-medium motion-safe:animate-w-fade", className, word.tone)}>{thought && state === "danger" ? STEP_WORD.warn.text : word.text}</span>;
}

function endStep(outcome: ReplyOutcome): StepItem[] {
  if (outcome.tone === "ok") return [];
  return [{ kind: "thought", id: "end", state: outcome.tone, step: { id: "end", title: `${outcome.label.split(",")[0]} while answering`, detail: "", sources: [] } }];
}

function thoughtItems(steps: readonly ParsedThoughtStep[], last: StepState): StepItem[] {
  return steps.map((step, index) => ({ kind: "thought", id: step.id, step, state: index === steps.length - 1 ? last : "ok" }));
}

type StepItem =
  | { kind: "thought"; id: string; step: ParsedThoughtStep; state: StepState }
  | { kind: "tool"; id: string; tool: ToolBlock; state: StepState };

function ThoughtStep({ step, state, hot, onEnter }: { step: ParsedThoughtStep; state: StepState; hot: boolean; onEnter: () => void }) {
  return (
    <div
      onMouseEnter={onEnter}
      className={cn(
        "min-w-0 rounded-lg px-2 py-1 transition-colors duration-150",
        hot && "bg-w-sand/45",
      )}
    >
      <p className="min-w-0 wrap-break-word text-w-xs leading-4.5">
        <span className={cn("mr-2 font-semibold", step.id === "end" ? STEP_WORD[state].tone : "text-w-strong")}>{state === "running" ? <Shimmer>{step.title}</Shimmer> : step.title}</span>
        {step.id !== "end" && <StepWord state={state} thought className="inline-block" />}
      </p>
      {step.detail && <ReasoningContent text={step.detail} className="mt-0.5 text-w-xs text-w-text2" />}
    </div>
  );
}

function StepRail({
  seed,
  items,
  weights,
  note,
  quoteSource,
  quoteLabel,
}: {
  seed: string;
  items: readonly StepItem[];
  weights?: readonly number[];
  note?: string | null;
  quoteSource?: string;
  quoteLabel?: string;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const [hovered, setHovered] = useState<number | null>(null);
  const [bands, setBands] = useState<RailBand[]>([]);
  const measure = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const top = list.getBoundingClientRect().top;
    const next = [...list.querySelectorAll<HTMLElement>(":scope > [data-step]")].map((el) => {
      const rect = el.getBoundingClientRect();
      return { top: rect.top - top, bottom: rect.bottom - top };
    });
    setBands((was) => (was.length === next.length && was.every((band, i) => band.top === next[i].top && band.bottom === next[i].bottom) ? was : next));
  }, []);

  useEffect(() => {
    measure();
    const list = listRef.current;
    if (!list || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    return () => observer.disconnect();
  }, [measure, items.length]);

  const states = items.map((item) => item.state).join();
  const segments = useMemo<RailSegment[]>(
    () => states.split(",").flatMap((state, i) => (bands[i] ? [{ ...bands[i], accent: state === "running" ? "teal" : (state as OutcomeTone) }] : [])),
    [bands, states],
  );

  return (
    <div {...(quoteSource ? quoteProps(quoteSource, quoteLabel ?? "Reasoning") : {})} className="max-h-80 select-text overflow-y-auto overflow-x-hidden pr-1 pt-0.5">
      <div className="grid min-w-0 grid-cols-[1.25rem_minmax(0,1fr)] gap-3">
        <div className="relative self-stretch">
          <ThoughtMatrix mode="rail" seed={seed} weights={weights} activeBand={hovered === null ? null : (bands[hovered] ?? null)} segments={segments} className="absolute inset-0 h-full w-full" />
        </div>
        <div ref={listRef} className="relative min-w-0" onMouseLeave={() => setHovered(null)}>
          {items.map((item, index) => (
            <div key={item.id} data-step className="motion-safe:animate-w-fade">
              {item.kind === "tool" ? (
                <SettledToolStep step={item.tool} state={item.state} hot={hovered === index} onEnter={() => setHovered(index)} />
              ) : (
                <ThoughtStep step={item.step} state={item.state} hot={hovered === index} onEnter={() => setHovered(index)} />
              )}
            </div>
          ))}
          {note && <p className="px-2 pt-0.5 text-w-2xs text-w-muted">{note}</p>}
        </div>
      </div>
    </div>
  );
}

function ThoughtCaret({ open }: { open: boolean }) {
  return (
    <CaretRight
      aria-hidden
      size={12}
      weight="bold"
      className={cn(
        "h-[1lh] shrink-0 text-w-faint transition-transform ease-[cubic-bezier(0.215,0.61,0.355,1)] group-hover:text-w-strong motion-reduce:transition-none",
        open ? "rotate-90 text-w-text2 duration-[320ms]" : "duration-[240ms]",
      )}
    />
  );
}

function ThoughtFrame({
  open,
  shown = open,
  onToggle,
  busy,
  mark,
  live = false,
  agent,
  onOpenAgent,
  label,
  ownCaret = false,
  className,
  children,
}: {
  open: boolean;
  shown?: boolean;
  onToggle?: () => void;
  busy?: boolean;
  mark: ReactNode;
  live?: boolean;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
  label: ReactNode;
  ownCaret?: boolean;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div className={cn("@container/think mb-1 min-w-0 max-w-full", className)}>
      <div className="-ml-2.5 w-fit min-w-0 max-w-[min(42rem,calc(100%+0.625rem))] overflow-hidden rounded-lg motion-safe:animate-w-fade">
        <div className={cn("flex w-fit min-w-0 max-w-full items-start gap-1.5 rounded-lg px-2.5 py-0.5 transition-colors duration-150 ease-w-out", onToggle && !open && "hover:bg-w-sand/55")}>
          {agent && (
            <AgentProfileAvatar agent={agent} size={18} rounded="rounded-[0.3125rem]" onOpen={onOpenAgent ? () => onOpenAgent(agent.id) : undefined} />
          )}
          <button
            type="button"
            disabled={!onToggle}
            aria-busy={busy}
            aria-expanded={onToggle ? open : undefined}
            onClick={onToggle}
            className="group flex min-w-0 items-start gap-2 rounded-lg text-left text-w-xs text-w-muted transition-colors enabled:hover:text-w-strong"
          >
            <span className={cn("grid h-[1lh] shrink-0 items-center overflow-hidden transition-[width] duration-200 ease-w-out motion-reduce:transition-none", live && !open ? "w-3.5" : "w-8")}>{mark}</span>
            {label}
            {onToggle && !ownCaret && <ThoughtCaret open={open} />}
          </button>
        </div>
        {children && (
          <CollapsibleContent open={shown} contentClassName="px-2.5 pb-1">
            {children}
          </CollapsibleContent>
        )}
      </div>
    </div>
  );
}

function ThoughtLabel({ children }: { children: ReactNode }) {
  return <span className="min-w-0 truncate font-medium text-w-text2 group-hover:text-w-strong motion-safe:animate-w-fade">{children}</span>;
}

function ThoughtGlance({ files, steps }: { files: readonly string[]; steps: number }) {
  const text = files.length > 0 ? `${files.length} ${files.length === 1 ? "file" : "files"}` : steps > 1 ? `${steps} steps` : null;
  if (!text) return null;
  return (
    <span title={files.length > 0 ? `Mentioned: ${files.join(", ")}` : undefined} className="hidden h-[1lh] shrink-0 items-center gap-1 tabular-nums text-w-muted motion-safe:animate-w-fade @min-[14rem]/think:inline-flex">
      {files.length > 0 && <FileText size={12} weight="bold" aria-hidden className="shrink-0" />}
      <PhaseText text={text} live={false} />
    </span>
  );
}

export function OutcomeRow({ outcome, hint, seed }: { outcome: ReplyOutcome; hint?: string | null; seed: string }) {
  return (
    <ThoughtFrame open={false} mark={<ThoughtMatrix mode="compact" seed={seed} accent={outcome.tone} pattern={outcome.pattern} className="h-3.5 w-full -translate-y-0.5" />} label={<OutcomeLine outcome={outcome} hint={hint} />} />
  );
}

function SettledToolStep({
  step,
  state,
  hot,
  onEnter,
}: {
  step: ToolBlock;
  state: StepState;
  hot: boolean;
  onEnter: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [copiedIn, copyIn] = useCopy();
  const [copiedOut, copyOut] = useCopy();
  const kind = useMemo(() => classifyToolKind(step.tool), [step.tool]);
  const preview = useMemo(() => formatToolPreview(step), [step]);
  const inputDetail = useMemo(() => formatToolDetail(step.input), [step.input]);
  const output = step.output?.trim() ?? "";
  const expandable = Boolean(inputDetail || output);

  const toggle = () => {
    if (!expandable) return;
    setOpen((was) => !was);
  };

  return (
    <div
      onMouseEnter={onEnter}
      className={cn(
        "rounded-lg px-2 py-1 transition-colors duration-150",
        step.is_error ? "bg-w-rose/35" : (hot || open) && "bg-w-sand/45",
      )}
    >
      <button
        type="button"
        onClick={toggle}
        aria-expanded={expandable ? open : undefined}
        className={cn(
          "group flex w-full min-w-0 items-center gap-2 text-left text-w-2xs text-w-text2",
          expandable && "hover:text-w-strong",
          step.is_error && "text-w-danger",
        )}
      >
        <ToolKindTile kind={kind} size="xs" error={Boolean(step.is_error)} />
        <span className="shrink-0 font-mono font-semibold text-w-strong">{step.tool}</span>
        {preview && <span className="min-w-0 flex-1 truncate font-mono text-w-muted">{preview}</span>}
        <span className="ml-auto flex shrink-0 items-center gap-1.5">
          <StepWord state={state} />
          {typeof step.duration_ms === "number" && (
            <span className="rounded-[0.3125rem] border border-w-line bg-w-field px-1 py-px text-w-3xs tabular-nums text-w-muted">
              {formatDurationMs(step.duration_ms)}
            </span>
          )}
          {expandable && (
            <CaretRight
              size={10}
              weight="bold"
              aria-hidden
              className={cn(
                "text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none",
                open && "rotate-90 text-w-text2",
              )}
            />
          )}
        </span>
      </button>
      {expandable && (
        <CollapsibleContent open={open}>
          <div className="mt-1.5 space-y-2 pb-1">
            {inputDetail && (
              <div>
                <div className="mb-1 flex items-center justify-between text-w-2xs font-medium text-w-muted">
                  <span>Arguments</span>
                  <button
                    type="button"
                    onClick={() => void copyIn(inputDetail)}
                    className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-medium normal-case tracking-normal text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong"
                  >
                    {copiedIn ? <Check size={10} weight="bold" className="text-w-ok" /> : <Copy size={10} weight="bold" />}
                    {copiedIn ? "Copied" : "Copy"}
                  </button>
                </div>
                <pre className="max-h-48 select-text overflow-auto whitespace-pre-wrap wrap-break-word rounded-lg border border-w-line bg-w-card p-2 font-mono text-w-2xs leading-relaxed text-w-text2">
                  {inputDetail}
                </pre>
              </div>
            )}
            {output && (
              <div>
                <div className="mb-1 flex items-center justify-between text-w-2xs font-medium text-w-muted">
                  <span>{step.is_error ? "Error" : "Result"}</span>
                  <button
                    type="button"
                    onClick={() => void copyOut(output)}
                    className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-medium normal-case tracking-normal text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong"
                  >
                    {copiedOut ? <Check size={10} weight="bold" className="text-w-ok" /> : <Copy size={10} weight="bold" />}
                    {copiedOut ? "Copied" : "Copy"}
                  </button>
                </div>
                <pre
                  className={cn(
                    "max-h-56 select-text overflow-auto whitespace-pre-wrap wrap-break-word rounded-lg border p-2 font-mono text-w-2xs leading-relaxed",
                    step.is_error ? "border-w-danger/35 bg-w-rose/35 text-w-text" : "border-w-line bg-w-card text-w-text2",
                  )}
                >
                  {output}
                </pre>
              </div>
            )}
          </div>
        </CollapsibleContent>
      )}
    </div>
  );
}

export function LiveThinkingBlock({
  block,
  answerStarted = false,
  since = null,
  outcome = FINISHED,
  hint,
  agent,
  onOpenAgent,
  className,
  quoteSource,
  quoteLabel,
}: {
  block: LiveBlock;
  answerStarted?: boolean;
  since?: number | null;
  outcome?: ReplyOutcome;
  hint?: string | null;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
  className?: string;
  quoteSource?: string;
  quoteLabel?: string;
}) {
  const [open, setOpen] = useThoughtOpen();
  const online = useOnline();
  const mountStartRef = useRef<number>(Date.now());
  const originMs = since !== null && since > 0 ? since : block.startedAtMs > 0 ? block.startedAtMs : mountStartRef.current;
  const [now, setNow] = useState<number>(() => Date.now());
  const text = block.text.trim();
  const heardRef = useRef({ text, at: Date.now() });
  if (heardRef.current.text !== text) heardRef.current = { text, at: Date.now() };
  const steps = useMemo(() => parseThoughtSteps(text), [text]);
  const files = useMemo(() => extractSourceChips(text, 99), [text]);
  const weights = useMemo(() => stepWeights(steps.map((s) => ({ length: s.title.length + s.detail.length }))), [steps]);
  const settled = block.done || answerStarted;

  useEffect(() => {
    if (settled) return;
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [settled, originMs]);

  if (!text) return null;

  const liveSecs = Math.max(0, Math.floor((now - originMs) / 1000));
  const quietSecs = Math.max(0, Math.floor((now - heardRef.current.at) / 1000));
  const quiet = quietSecs >= QUIET_AFTER_SECS;
  const latestStep = steps[steps.length - 1];
  const stepShown = !open && !!latestStep && !/^(thinking|reasoning)\b/i.test(latestStep.title);
  const phase = !online ? "Reconnecting" : quiet ? "Still working" : stepShown ? latestStep.title : "Thinking";
  const failed = settled && !answerStarted && (outcome.tone === "warn" || outcome.tone === "danger");
  const seed = `live-${block.id}`;
  const toggle = () => {
    const next = !open;
    setOpen(next);
    rememberThinkingPref(next);
  };

  return (
    <ThoughtFrame
      open={open}
      onToggle={toggle}
      live={!settled}
      agent={agent}
      onOpenAgent={onOpenAgent}
      className={className}
      mark={
        settled ? (
          <ThoughtMatrix mode="compact" seed={seed} weights={weights} accent={outcome.tone} pattern={outcome.pattern} className="h-3.5 w-full -translate-y-0.5" />
        ) : (
          <ThoughtMatrix mode="badge" badgeVariant={!online ? "idle" : quiet ? "scan" : "wave"} accent={quiet || !online ? "warn" : "teal"} className="size-3.5" />
        )
      }
      ownCaret={failed}
      label={
        <>
          {failed ? (
            <OutcomeLine outcome={outcome} hint={hint} caret={<ThoughtCaret open={open} />} />
          ) : settled ? (
            <ThoughtLabel>{formatThoughtDuration(block)}</ThoughtLabel>
          ) : (
            <PhaseText text={phase} className="min-w-0 font-medium text-w-text2" />
          )}
          {!failed && <ThoughtGlance files={files} steps={steps.length} />}
          {!settled && liveSecs > 0 && (
            <span className={cn("shrink-0 tabular-nums motion-safe:animate-w-fade", quiet && online ? "text-w-warn" : "text-w-muted")}>{(online && quietFor(quietSecs)) || formatDuration(liveSecs)}</span>
          )}
        </>
      }
    >
      <StepRail seed={seed} items={answerStarted ? [...thoughtItems(steps, "ok"), ...endStep(outcome)] : thoughtItems(steps, settled ? outcome.tone : "running")} weights={weights} quoteSource={quoteSource} quoteLabel={quoteLabel} />
    </ThoughtFrame>
  );
}

export function TranscriptThinkingBlock({
  block,
  agent,
  onOpenAgent,
  quoteSource,
  quoteLabel,
  className,
}: {
  block: ThinkingBlock;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
  quoteSource?: string;
  quoteLabel?: string;
  className?: string;
}) {
  const [open, setOpen] = useThoughtOpen();
  const text = block.text.trim();
  const steps = useMemo(() => parseThoughtSteps(text), [text]);
  const files = useMemo(() => extractSourceChips(text, 99), [text]);
  const weights = useMemo(() => stepWeights(steps.map((s) => ({ length: s.title.length + s.detail.length }))), [steps]);
  if (!text) return null;

  const seed = `tx-${block.id}`;
  return (
    <ThoughtFrame
      open={open}
      onToggle={() => setOpen((prev) => !prev)}
      agent={agent}
      onOpenAgent={onOpenAgent}
      className={cn("my-1.5", className)}
      mark={<ThoughtMatrix mode="compact" seed={seed} weights={weights} accent="ok" className="h-3.5 w-full -translate-y-0.5" />}
      label={
        <>
          <ThoughtLabel>{formatThoughtLabel(block.duration_ms)}</ThoughtLabel>
          <ThoughtGlance files={files} steps={steps.length} />
        </>
      }
    >
      <StepRail seed={seed} items={thoughtItems(steps, "ok")} weights={weights} note={block.truncated ? "Clipped to keep the page responsive." : null} quoteSource={quoteSource} quoteLabel={quoteLabel} />
    </ThoughtFrame>
  );
}

interface SettledThoughtEntry {
  state: TranscriptState | "forbidden";
  deviceName?: string;
  blocks: ThinkingBlock[];
  timeline: SettledTimelineItem[];
  toolCounts: Partial<Record<ActivityToolKind, number>>;
  toolCount: number;
  hydrated: boolean;
  incomplete?: boolean;
}

const MAX_SETTLED_CACHE = 48;
const MAX_SETTLED_BYTES = 2 * 1024 * 1024;
const MAX_SETTLED_BLOCKS = 64;
const MAX_SETTLED_CHARS = 120_000;
const MAX_SETTLED_PAGES = 20;
const SETTLED_PAGE_LIMIT = 50;
const settledCache = new ByteBudgetLru<SettledThoughtEntry>({
  maxBytes: MAX_SETTLED_BYTES,
  maxEntries: MAX_SETTLED_CACHE,
});

function settledEntryBytes(entry: SettledThoughtEntry): number {
  let chars = entry.deviceName?.length ?? 0;
  for (const b of entry.blocks) chars += b.text.length + b.id.length;
  for (const item of entry.timeline) {
    if (item.kind === "tool") {
      chars += item.tool.tool.length + (item.tool.output?.length ?? 0) + (item.tool.intent?.length ?? 0);
    }
  }
  return chars * 2 + (entry.blocks.length + entry.timeline.length) * 64 + 128;
}

function rememberSettled(runId: string, entry: SettledThoughtEntry) {
  settledCache.set(runId, entry, settledEntryBytes(entry));
}

function buildTimelineFromBlocks(blocks: readonly ThinkingBlock[]): SettledTimelineItem[] {
  const out: SettledTimelineItem[] = [];
  for (const block of blocks) {
    const parsed = parseThoughtSteps(block.text);
    for (const step of parsed) {
      out.push({ kind: "thought", id: `${block.id}:${step.id}`, step, truncated: Boolean(block.truncated) });
    }
  }
  return out;
}

export function SettledThinkingDisclosure({
  runId,
  agentName,
  deviceName,
  outcome = FINISHED,
  agent,
  onOpenAgent,
}: {
  runId: string;
  outcome?: ReplyOutcome;
  agentName: string;
  deviceName?: string | null;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [entry, setEntry] = useState<SettledThoughtEntry | null>(() => {
    const cached = settledCache.get(runId);
    if (cached) return cached;
    const live = getLiveRun(runId);
    if (!live) return null;
    const liveThinking = live.blocks
      .filter((b) => b.kind === "thinking" && b.text.trim().length > 0)
      .map(
        (b, i): ThinkingBlock => ({
          kind: "thinking",
          id: `live-${b.id}-${i}`,
          seq: i + 1,
          text: b.text,
          duration_ms: b.durationMs,
        }),
      );
    if (liveThinking.length === 0) return null;
    return {
      state: "ok",
      deviceName: deviceName ?? undefined,
      blocks: liveThinking,
      timeline: buildTimelineFromBlocks(liveThinking),
      toolCounts: {},
      toolCount: 0,
      hydrated: false,
    };
  });

  const hydrate = useCallback(async () => {
    setLoading(true);
    try {
      let cursor: string | undefined = "tail";
      let state: TranscriptState = "ok";
      let resolvedName: string | undefined = deviceName ?? undefined;
      let collected: ThinkingBlock[] = [];
      let collectedTimeline: SettledTimelineItem[] = [];
      let collectedChars = 0;
      const toolCounts: Partial<Record<ActivityToolKind, number>> = {};
      let toolCount = 0;
      const seenIds = new Set<string>();
      const seenToolIds = new Set<string>();
      const seenCursors = new Set<string>();
      let pages = 0;
      let incomplete = false;

      while (cursor && pages < MAX_SETTLED_PAGES && collected.length < MAX_SETTLED_BLOCKS && collectedChars < MAX_SETTLED_CHARS) {
        if (seenCursors.has(cursor)) break;
        seenCursors.add(cursor);
        pages += 1;
        const resp = await worldApi.runTranscript(runId, { cursor, limit: SETTLED_PAGE_LIMIT, thinking: true });
        state = resp.state;
        if (resp.device?.name) resolvedName = resp.device.name;
        if (resp.state !== "ok") break;

        const keptPageBlocks: ThinkingBlock[] = [];
        const keptPageTimeline: SettledTimelineItem[] = [];

        for (let i = resp.items.length - 1; i >= 0; i -= 1) {
          const item = resp.items[i];
          if (item.kind === "tool") {
            if (seenToolIds.has(item.id)) continue;
            seenToolIds.add(item.id);
            const kind = classifyToolKind(item.tool);
            toolCounts[kind] = (toolCounts[kind] ?? 0) + 1;
            toolCount += 1;
            keptPageTimeline.unshift({ kind: "tool", id: `tool:${item.id}:${item.seq}`, tool: item });
            continue;
          }
          if (item.kind === "thinking" && item.text.trim().length > 0 && !seenIds.has(item.id)) {
            if (collected.length + keptPageBlocks.length >= MAX_SETTLED_BLOCKS || collectedChars >= MAX_SETTLED_CHARS) {
              incomplete = true;
              continue;
            }
            seenIds.add(item.id);
            const remaining = MAX_SETTLED_CHARS - collectedChars;
            let block = item;
            if (item.text.length > remaining) {
              block = { ...item, text: item.text.slice(-remaining), truncated: true };
              collectedChars = MAX_SETTLED_CHARS;
              incomplete = true;
            } else {
              collectedChars += item.text.length;
            }
            keptPageBlocks.unshift(block);
            const parsed = parseThoughtSteps(block.text);
            for (let s = parsed.length - 1; s >= 0; s -= 1) {
              keptPageTimeline.unshift({
                kind: "thought",
                id: `${block.id}:${parsed[s].id}`,
                step: parsed[s],
                truncated: Boolean(block.truncated),
              });
            }
          }
        }

        if (keptPageBlocks.length > 0) {
          collected = [...keptPageBlocks, ...collected];
        }
        if (keptPageTimeline.length > 0) {
          collectedTimeline = [...keptPageTimeline, ...collectedTimeline];
        }
        cursor = resp.prev_cursor ?? undefined;
        if (cursor && (pages >= MAX_SETTLED_PAGES || collected.length >= MAX_SETTLED_BLOCKS || collectedChars >= MAX_SETTLED_CHARS)) {
          incomplete = true;
        }
      }

      const keepLive = state === "unsupported" && !!entry?.blocks.length;
      const next: SettledThoughtEntry = {
        state: keepLive ? "ok" : state,
        deviceName: resolvedName,
        blocks: keepLive ? entry.blocks : collected,
        timeline: keepLive ? entry.timeline : collectedTimeline,
        toolCounts: keepLive ? entry.toolCounts : toolCounts,
        toolCount: keepLive ? entry.toolCount : toolCount,
        hydrated: true,
        incomplete,
      };
      if (state !== "offline") rememberSettled(runId, next);
      setEntry(next);
    } catch (error) {
      if (error instanceof WorldApiError && (error.status === 403 || error.status === 404)) {
        const hidden: SettledThoughtEntry = {
          state: "forbidden",
          blocks: [],
          timeline: [],
          toolCounts: {},
          toolCount: 0,
          hydrated: true,
        };
        rememberSettled(runId, hidden);
        setEntry(hidden);
      } else {
        setEntry({
          state: "offline",
          deviceName: deviceName ?? undefined,
          blocks: [],
          timeline: [],
          toolCounts: {},
          toolCount: 0,
          hydrated: true,
        });
      }
    } finally {
      setLoading(false);
    }
  }, [runId, deviceName, entry]);

  const timeline = entry?.timeline ?? [];
  const weights = useMemo(
    () =>
      stepWeights(
        timeline.map((item) => ({
          length:
            item.kind === "tool"
              ? 120 + (item.tool.output?.length ?? 0) / 4
              : item.step.title.length + item.step.detail.length,
        })),
      ),
    [timeline],
  );

  if (entry && (entry.state === "forbidden" || entry.state === "unsupported")) return null;
  if (entry && entry.state === "ok" && entry.blocks.length === 0 && entry.toolCount === 0 && !open) return null;

  const thinkingBlocks = entry?.blocks ?? [];
  const toolCounts = entry?.toolCounts ?? {};
  const toolCount = entry?.toolCount ?? 0;
  const totalDurationMs = Math.max(thinkingBlocks.reduce((sum, block) => sum + (block.duration_ms ?? 0), 0), thoughtDurationOf(runId));
  const thoughtLabel = totalDurationMs >= 1000 ? formatThoughtLabel(totalDurationMs) : thinkingBlocks.length > 0 ? "Reasoning" : null;
  const failedCount = timeline.reduce((sum, item) => sum + (item.kind === "tool" && item.tool.is_error ? 1 : 0), 0);
  const label = [thoughtLabel, toolCount > 0 ? `${toolCount} ${toolCount === 1 ? "action" : "actions"}` : null].filter(Boolean).join(" · ") || "Reasoning";
  const items = [...timeline.map((item): StepItem => ({ ...item, state: item.kind === "tool" && item.tool.is_error ? "danger" : "ok" })), ...endStep(outcome)];
  const resolvedDevice = entry?.deviceName || deviceName || "your device";

  const onToggle = () => {
    const next = !open;
    setOpen(next);
    if (next && !entry?.hydrated && !loading) {
      void hydrate();
    }
  };

  return (
    <ThoughtFrame
      open={open}
      shown={open && !loading}
      onToggle={onToggle}
      busy={loading}
      agent={agent}
      onOpenAgent={onOpenAgent}
      mark={<ThoughtMatrix mode="compact" seed={runId} weights={weights} accent={outcome.tone} pattern={outcome.pattern} className="h-3.5 w-full -translate-y-0.5" />}
      label={
        <>
          <span className="min-w-0 truncate font-medium text-w-text2 group-hover:text-w-strong">{loading ? <Shimmer>{label}</Shimmer> : label}</span>
          {failedCount > 0 && <span className="shrink-0 font-medium text-w-danger motion-safe:animate-w-fade">{`${failedCount} failed`}</span>}
        </>
      }
    >
      <div className="space-y-2 text-w-xs leading-relaxed text-w-text2">
            {entry?.state === "ok" && (timeline.length > 0 || toolCount > 0) ? (
              <>
                {toolCount > 0 && <RunActivitySummary counts={toolCounts} className="rounded-none border-0 bg-transparent px-0 pb-0 pt-1.5" />}
                {timeline.length > 0 && (
                  <StepRail
                    seed={runId}
                    items={items}
                    weights={weights}
                    quoteSource={`run:${runId}`}
                    quoteLabel={`${agentName}'s reasoning`}
                    note={entry.incomplete ? "Showing reasoning from the most recent steps." : null}
                  />
                )}
              </>
            ) : entry?.state === "offline" ? (
              <div className="flex flex-wrap items-center gap-2 text-w-muted">
                <ConnectionMark state="off" size={12} />
                <span>Full reasoning stays on {resolvedDevice} (offline).</span>
                <button
                  type="button"
                  onClick={() => void hydrate()}
                  className="font-medium text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link"
                >
                  Retry
                </button>
              </div>
            ) : entry?.state === "missing" ? (
              <p className="text-w-muted">The local session file on {resolvedDevice} was cleaned up or rotated.</p>
            ) : entry?.state === "encrypted" ? (
              <p className="text-w-muted">Cursor encrypted this chat store on {resolvedDevice}.</p>
            ) : entry?.incomplete ? (
              <p className="text-w-muted">No reasoning in the most recent steps of this reply.</p>
            ) : (
              <p className="text-w-muted">No reasoning was recorded for this reply.</p>
            )}
          </div>
    </ThoughtFrame>
  );
}
