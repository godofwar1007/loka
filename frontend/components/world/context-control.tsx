"use client";

import { useCallback, useEffect, useId, useRef, useState } from "react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { AnimatePresence, motion } from "motion/react";
import { ArrowCounterClockwise, ArrowsClockwise, ArrowsInSimple, Feather, Stack } from "@phosphor-icons/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { takeEscape } from "@/lib/escape";
import { cn } from "@/lib/utils";
import { compactNumber, QUEST_CONTEXTS, type QuestContext } from "@/lib/world";
import {
  AUTO_CONTEXT_MAX_TOKENS,
  AUTO_CONTEXT_MIN_TOKENS,
  CONTEXT_EVENT,
  CONTEXT_MISSING,
  CONTEXT_WARN_RATIO,
  compactAgentContext,
  contextRatio,
  defaultAutoTokens,
  fetchAgentContext,
  patchAgentContext,
  readContext,
  resetAgentContext,
  type AgentContext,
  type AutoContextAction,
  type AutoContextPatch,
  type ContextRequest,
} from "@/lib/agent-context";
import type { WorldEvent } from "@/lib/world";
import { Shimmer } from "./shimmer";
import { qk } from "@/lib/query-keys";
import { BTN, BTN_SM, BTN_SECONDARY_SM, PILL_DANGER, PILL_NEUTRAL, PILL_OK, PILL_WARN } from "./styles";
import { GHOST_ICON_BTN } from "./settings-shell";
import { MENU, Segmented } from "./controls";
import { POPOVER_MOTION } from "./motion";

function short(n: number): string {
  return compactNumber(n).toLowerCase();
}

function windowLabel(n: number): string {
  if (n >= 1_000_000 && n % 1_000_000 === 0) return `${n / 1_000_000}M`;
  return compactNumber(n);
}

function contextTone(ratio: number | null): { arc: string; track: string; inner: string; text: string } {
  const remaining = ratio === null ? 1 : Math.max(0, 1 - ratio);
  if (remaining < 0.2) {
    return { arc: "stroke-w-danger", track: "stroke-w-danger/22", inner: "fill-w-danger/10", text: "text-w-danger" };
  }
  if (remaining < 0.45) {
    return {
      arc: "stroke-w-gold2 in-data-[theme=dark]:stroke-w-warn",
      track: "stroke-w-gold2/25 in-data-[theme=dark]:stroke-w-warn/22",
      inner: "fill-w-gold2/10 in-data-[theme=dark]:fill-w-warn/10",
      text: "text-w-warn",
    };
  }
  return { arc: "stroke-w-ok", track: "stroke-w-ok/22", inner: "fill-w-ok/10", text: "text-w-ok" };
}

function PieGraphic({
  value,
  size = 18,
  arcClass,
  trackClass,
  innerClass,
  title,
  spin = false,
  className,
}: {
  value: number;
  size?: number;
  arcClass: string;
  trackClass: string;
  innerClass: string;
  title?: string;
  spin?: boolean;
  className?: string;
}) {
  const clamped = Math.min(1, Math.max(0, value));
  const r = 7.25;
  const c = 2 * Math.PI * r;
  const fill = clamped > 0 ? Math.max(c * clamped, 1.8) : 0;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 20 20"
      aria-label={title}
      aria-hidden={title ? undefined : true}
      className={cn("shrink-0", spin && "animate-spin [animation-duration:1.05s] motion-reduce:animate-none", className)}
    >
      {title && <title>{title}</title>}
      <circle cx={10} cy={10} r={5.75} className={innerClass} />
      <circle cx={10} cy={10} r={r} fill="none" strokeWidth={2.75} className={trackClass} />
      {fill > 0 && (
        <circle
          cx={10}
          cy={10}
          r={r}
          fill="none"
          strokeWidth={2.75}
          strokeLinecap="round"
          strokeDasharray={`${fill} ${c}`}
          transform="rotate(-90 10 10)"
          className={cn(arcClass, "transition-[stroke-dasharray,stroke] duration-300 ease-w-out motion-reduce:transition-none")}
        />
      )}
    </svg>
  );
}

export function ProgressCircle({
  value,
  size = 18,
  title,
  className,
}: {
  value: number | null | undefined;
  size?: number;
  title?: string;
  className?: string;
}) {
  const indeterminate = value == null || !Number.isFinite(value);
  const clamped = indeterminate ? 0.28 : Math.min(1, Math.max(0.03, value));
  const done = !indeterminate && value >= 1;
  return (
    <PieGraphic
      value={clamped}
      size={size}
      title={title}
      spin={indeterminate}
      innerClass={done ? "fill-w-ok/12" : "fill-w-teal/10 in-data-[theme=dark]:fill-w-link/12"}
      trackClass={done ? "stroke-w-ok/25" : "stroke-w-teal/22 in-data-[theme=dark]:stroke-w-link/22"}
      arcClass={done ? "stroke-w-ok" : "stroke-w-teal in-data-[theme=dark]:stroke-w-link"}
      className={className}
    />
  );
}

export function ContextPie({
  ratio,
  size = 18,
  className,
}: {
  ratio: number | null;
  busy?: boolean;
  size?: number;
  className?: string;
}) {
  const remaining = ratio === null ? 1 : Math.min(1, Math.max(0, 1 - ratio));
  const tone = contextTone(ratio);
  return (
    <PieGraphic
      value={remaining}
      size={size}
      innerClass={tone.inner}
      trackClass={tone.track}
      arcClass={tone.arc}
      className={className}
    />
  );
}

export function useAgentContext(agentId: string, enabled: boolean, refreshKey: string) {
  const client = useQueryClient();
  const missing = client.getQueryData(qk.agent.context(agentId)) === CONTEXT_MISSING;
  const live = enabled && !missing;
  const query = useQuery({
    queryKey: qk.agent.context(agentId),
    queryFn: () => fetchAgentContext(agentId),
    enabled: live,
    retry: false,
    staleTime: 15_000,
    refetchOnWindowFocus: false,
  });
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (live) void client.invalidateQueries({ queryKey: qk.agent.context(agentId) });
  }, [agentId, live, refreshKey, client]);
  const refresh = useCallback(() => {
    if (live) void client.invalidateQueries({ queryKey: qk.agent.context(agentId) });
  }, [agentId, live, client]);
  useEffect(() => {
    if (!enabled) return;
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      if (ev.type !== CONTEXT_EVENT || ev.agent_id !== agentId) return;
      const next = readContext(ev.payload);
      if (next) client.setQueryData(qk.agent.context(agentId), next);
    };
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", refresh);
    return () => {
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", refresh);
    };
  }, [agentId, enabled, client, refresh]);
  const data = query.data;
  const context = enabled && data && data !== CONTEXT_MISSING ? data : null;
  return { context, loading: live && query.isPending, refresh };
}

function contextExplain(
  context: AgentContext | null,
  loading: boolean,
  busy: string | null,
): { badge: string; body: string | null; pill: string } {
  if (loading && !context) {
    return { badge: "Checking", body: "Reading session window usage.", pill: PILL_NEUTRAL };
  }
  if (!context) {
    return { badge: "Unavailable", body: "Starts measuring after a turn runs.", pill: PILL_NEUTRAL };
  }
  if (busy) {
    return {
      badge: busy,
      body: busy === "Compacting" ? "Summarizing earlier messages to free room." : "Saving notes before a fresh start.",
      pill: PILL_OK,
    };
  }
  if (context.used_tokens === 0) {
    return {
      badge: "Fresh",
      body: "Ready for a new conversation.",
      pill: PILL_OK,
    };
  }
  const ratio = contextRatio(context);
  if (ratio === null || !context.max_tokens) {
    return {
      badge: `${short(context.used_tokens)} used`,
      body: "Window size unavailable for this session.",
      pill: PILL_NEUTRAL,
    };
  }
  const pct = Math.round(ratio * 100);
  const left = Math.max(0, 100 - pct);
  if (ratio >= CONTEXT_WARN_RATIO) {
    return {
      badge: `Near full · ${pct}%`,
      body: "Compact soon so details stay sharp.",
      pill: left < 20 ? PILL_DANGER : PILL_WARN,
    };
  }
  return {
    badge: `${pct}% used`,
    body: null,
    pill: PILL_OK,
  };
}

const CONTEXT_CELLS = 60;

function ContextBar({ context, className }: { context: AgentContext; className?: string }) {
  const ratio = contextRatio(context);
  if (ratio === null || !context.max_tokens) return null;
  const filled = context.used_tokens > 0 ? Math.min(CONTEXT_CELLS, Math.max(1, Math.round(ratio * CONTEXT_CELLS))) : 0;
  const remaining = Math.max(0, 1 - ratio);
  const cellColor =
    remaining < 0.2 ? "bg-w-danger" : remaining < 0.45 ? "bg-w-gold2 in-data-[theme=dark]:bg-w-warn" : "bg-w-teal";
  const freeTokens = Math.max(0, context.max_tokens - context.used_tokens);
  const autoPct = context.auto_context_tokens
    ? Math.min(96, Math.max(4, Math.round((context.auto_context_tokens / context.max_tokens) * 100)))
    : null;

  return (
    <div className={cn("space-y-1.5", className)}>
      <div className="relative rounded-lg border border-w-line bg-w-field/80 p-1.5" aria-hidden>
        <div className="grid grid-flow-col grid-rows-3 gap-[0.1875rem]">
          {Array.from({ length: CONTEXT_CELLS }, (_, idx) => {
            const on = idx < filled;
            return (
              <span
                key={idx}
                className={cn(
                  "h-1.5 rounded-[0.125rem] transition-colors duration-200 motion-reduce:transition-none",
                  on ? cellColor : "bg-w-sand/85",
                )}
              />
            );
          })}
        </div>
        {autoPct !== null && (
          <span
            title={`Auto ${context.auto_context_action} at ${short(context.auto_context_tokens!)}`}
            className="pointer-events-none absolute inset-y-1 w-0.5 rounded-full bg-w-warn/85"
            style={{ left: `calc(${autoPct}% - 0.0625rem)` }}
          />
        )}
      </div>
      <div className="flex items-center justify-between gap-2 text-w-2xs tabular-nums text-w-muted">
        <span>{short(freeTokens)} free</span>
        {context.auto_context_tokens && (
          <span>
            Auto {context.auto_context_action} at {short(context.auto_context_tokens)}
          </span>
        )}
      </div>
    </div>
  );
}

function pendingText(context: AgentContext): string | null {
  if (context.pending === "compact") return "Compacting";
  if (context.pending === "reset") return "Resetting";
  return null;
}

export function ContextMeter({
  context,
  loading = false,
  className,
  quietBelow,
}: {
  context: AgentContext | null;
  loading?: boolean;
  className?: string;
  quietBelow?: number;
}) {
  if (loading && !context) {
    return (
      <span className={cn("inline-flex shrink-0 items-center gap-1.5 text-w-muted", className)} title="Checking context window">
        <ProgressCircle value={0.2} size={16} />
        <Shimmer>Checking</Shimmer>
      </span>
    );
  }
  if (!context) return null;
  const busy = pendingText(context);
  if (!busy && quietBelow !== undefined && (contextRatio(context) ?? 0) < quietBelow) return null;
  const explain = contextExplain(context, false, busy);
  const meterTitle = explain.body ? `${explain.badge} - ${explain.body}` : explain.badge;
  if (busy) {
    return (
      <span className={cn("inline-flex shrink-0 items-center gap-1.5", className)} title={meterTitle}>
        <ContextPie ratio={contextRatio(context)} busy size={16} />
        <Shimmer>{busy}</Shimmer>
      </span>
    );
  }
  if (context.used_tokens === 0) {
    return (
      <span className={cn("inline-flex shrink-0 items-center gap-1.5 text-w-ok", className)} title={meterTitle}>
        <ContextPie ratio={0} size={16} />
        <span className="font-medium text-w-muted">Fresh</span>
      </span>
    );
  }
  const ratio = contextRatio(context);
  if (ratio === null || !context.max_tokens) {
    return (
      <span className={cn("inline-flex shrink-0 items-center gap-1.5 tabular-nums", className)} title={meterTitle}>
        <ContextPie ratio={0.18} size={16} />
        {short(context.used_tokens)} used
      </span>
    );
  }
  const tone = contextTone(ratio);
  return (
    <span
      role="meter"
      aria-label="Context used"
      aria-valuemin={0}
      aria-valuemax={context.max_tokens}
      aria-valuenow={context.used_tokens}
      className={cn("inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap tabular-nums", ratio >= CONTEXT_WARN_RATIO && tone.text, className)}
      title={meterTitle}
    >
      <ContextPie ratio={ratio} size={16} />
      <span className={cn("whitespace-nowrap", ratio >= CONTEXT_WARN_RATIO ? tone.text : "text-w-muted")}>
        {short(context.used_tokens)} / {windowLabel(context.max_tokens)}
      </span>
    </span>
  );
}

const AUTO_ACTIONS: { value: AutoContextAction; label: string }[] = [
  { value: "compact", label: "Compact" },
  { value: "reset", label: "Reset" },
];

function tokenText(n: number | null): string {
  return n == null ? "" : n.toLocaleString();
}

function AutoContextRow({ agentId, agentName, context }: { agentId: string; agentName: string; context: AgentContext }) {
  const client = useQueryClient();
  const inputId = useId();
  const saved = context.auto_context_tokens;
  const action = context.auto_context_action;
  const max = context.max_tokens;
  const [draft, setDraft] = useState(tokenText(saved));
  const [error, setError] = useState<string | null>(null);
  const [savingTokens, setSavingTokens] = useState(0);
  const queue = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    setDraft(tokenText(saved));
  }, [saved]);

  const send = async (patch: AutoContextPatch) => {
    const tokens = "auto_context_tokens" in patch;
    if (tokens) setSavingTokens((n) => n + 1);
    setError(null);
    const result = await patchAgentContext(agentId, patch);
    if (tokens) setSavingTokens((n) => n - 1);
    if (result.ok) {
      client.setQueryData(qk.agent.context(agentId), result.context);
      setDraft(tokenText(result.context.auto_context_tokens));
    } else {
      setError(result.error);
    }
  };

  const save = (patch: AutoContextPatch) => {
    queue.current = queue.current.then(() => send(patch));
    return queue.current;
  };

  const commit = () => {
    const digits = draft.replace(/\D/g, "");
    const tokens = digits ? Number(digits) : null;
    if (tokens === saved) {
      setError(null);
      setDraft(tokenText(saved));
      return;
    }
    if (tokens !== null && tokens < AUTO_CONTEXT_MIN_TOKENS) {
      setError(`Use at least ${AUTO_CONTEXT_MIN_TOKENS.toLocaleString()} tokens, or use the default.`);
      return;
    }
    if (tokens !== null && max && tokens >= max) {
      setError(`Keep it below ${max.toLocaleString()}, the model's context window.`);
      return;
    }
    if (tokens !== null && !max && tokens > AUTO_CONTEXT_MAX_TOKENS) {
      setError(`Keep it at or below ${AUTO_CONTEXT_MAX_TOKENS.toLocaleString()} tokens.`);
      return;
    }
    void save({ auto_context_tokens: tokens });
  };

  const fallback = defaultAutoTokens(context);
  const verb = action === "compact" ? "compacts" : "resets";
  const summary =
    saved === null
      ? fallback
        ? `Default, about ${fallback.toLocaleString()} tokens. After a turn past it, ${agentName} ${verb} on their own.`
        : "Default. Enter a token count to set your own limit."
      : `After a turn past ${saved.toLocaleString()} tokens, ${agentName} ${verb} on their own.`;

  return (
    <div className="space-y-2 border-t-2 border-w-line pt-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <label htmlFor={inputId} className="text-w-xs font-semibold text-w-strong">
          Auto limit
        </label>
        <Segmented
          ariaLabel="When the limit is passed"
          value={action}
          onChange={(value) => void save({ auto_context_action: value })}
          className="shrink-0"
          itemClassName="px-2 py-0.5 motion-reduce:transition-none"
          options={AUTO_ACTIONS}
        />
      </div>
      <div className="flex items-center gap-2">
        <input
          id={inputId}
          type="text"
          inputMode="numeric"
          autoComplete="off"
          placeholder={fallback ? `Default, about ${fallback.toLocaleString()}` : "Default"}
          value={draft}
          disabled={savingTokens > 0}
          aria-invalid={!!error}
          aria-describedby={`${inputId}-note`}
          onChange={(e) => {
            setDraft(e.target.value);
            setError(null);
          }}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            }
          }}
          className="h-8 w-24 min-w-0 rounded-md border border-w-line2 bg-w-field px-2 text-w-sm tabular-nums outline-hidden transition-[border-color,box-shadow] duration-150 placeholder:text-w-faint focus:border-w-teal focus:shadow-[0_0_0_3px_rgb(var(--w-teal)/0.2)] disabled:opacity-60 motion-reduce:transition-none"
        />
        <span className="min-w-0 flex-1 whitespace-nowrap truncate text-w-xs tabular-nums text-w-muted">{max ? `of ${max.toLocaleString()}` : "window unknown"}</span>
        {saved !== null && (
          <button type="button" onClick={() => void save({ auto_context_tokens: null })} className={cn(BTN_SECONDARY_SM, "shrink-0 whitespace-nowrap")}>
            Use default
          </button>
        )}
      </div>
      <p id={`${inputId}-note`} className={cn("text-w-xs leading-relaxed", error ? "text-w-alert" : "text-w-muted")} role={error ? "alert" : undefined}>
        {error ?? summary}
      </p>
      {!error && action === "compact" && !context.can_compact && (
        <p className="text-w-xs leading-relaxed text-w-muted">This CLI cannot compact, so it resets instead.</p>
      )}
    </div>
  );
}

type Stage = "menu" | "confirm";

export function ContextButton({
  agentId,
  agentName,
  context,
  loading = false,
  usage,
  onChanged,
  className,
}: {
  agentId: string;
  agentName: string;
  context: AgentContext | null;
  loading?: boolean;
  usage?: string | null;
  onChanged: (kind: "compact" | "reset", result: ContextRequest) => void;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const [hovered, setHovered] = useState(false);
  const hoverTimer = useRef<number | null>(null);
  const [stage, setStage] = useState<Stage>("menu");
  const [busy, setBusy] = useState<"compact" | "reset" | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const canCompact = !!context?.compact_supported;
  const pending = context?.pending ?? null;
  const label = canCompact ? "Compact or reset context" : "Reset context";
  const ratio = context ? contextRatio(context) : null;
  const tone = contextTone(ratio);
  const statusBusy = context ? pendingText(context) : null;
  const explain = contextExplain(context, loading, statusBusy);

  useEffect(() => () => {
    if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
  }, []);

  const showHover = () => {
    if (open || (typeof window !== "undefined" && !window.matchMedia("(hover: hover)").matches)) return;
    if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => setHovered(true), 120);
  };

  const hideHover = () => {
    if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => setHovered(false), 110);
  };

  const close = useCallback(() => {
    setOpen(false);
    setStage("menu");
  }, []);

  const compact = async () => {
    setBusy("compact");
    setFailed(false);
    try {
      const result = await compactAgentContext(agentId);
      if ("refused" in result) {
        setNote(result.refused);
        setFailed(true);
      } else {
        setNote(result.queued ? `Compacting. ${agentName} keeps a summary of the conversation and frees up room.` : "A compaction is already queued.");
      }
      onChanged("compact", result);
    } catch {
      setNote("Could not compact right now.");
      setFailed(true);
    } finally {
      setBusy(null);
    }
  };

  const reset = async () => {
    setBusy("reset");
    setFailed(false);
    try {
      const result = await resetAgentContext(agentId);
      if ("refused" in result) {
        setNote(result.refused);
        setFailed(true);
      } else {
        setNote(result.queued ? `Reset queued. ${agentName} first rewrites their notes, then starts fresh. Old messages stay visible.` : "A reset is already queued.");
      }
      setStage("menu");
      onChanged("reset", result);
    } catch {
      setNote("Could not queue the reset.");
      setFailed(true);
      setStage("menu");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div
      ref={root}
      onMouseEnter={showHover}
      onMouseLeave={hideHover}
      className={cn("relative", className)}
    >
      <PopoverPrimitive.Root
        open={open}
        onOpenChange={(next) => {
          setHovered(false);
          if (next) {
            setNote(null);
            setFailed(false);
            setStage("menu");
          } else {
            setStage("menu");
          }
          setOpen(next);
        }}
      >
        <PopoverPrimitive.Trigger asChild>
          <button
            type="button"
            aria-label={label}
            className={cn(
              context || loading
                ? cn("inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg border border-w-line/80 bg-w-card/70 px-2 text-w-xs font-semibold tabular-nums transition-[background-color,border-color,color] duration-150 hover:border-w-line2 hover:bg-w-sand hover:text-w-strong data-[state=open]:border-w-ink data-[state=open]:bg-w-sand data-[state=open]:text-w-strong touch:h-10", ratio !== null && ratio >= CONTEXT_WARN_RATIO && tone.text)
                : cn(GHOST_ICON_BTN, "data-[state=open]:bg-w-sand data-[state=open]:text-w-strong"),
            )}
          >
            {loading && !context ? (
              <>
                <ProgressCircle value={0.22} size={16} />
                <span className="hidden whitespace-nowrap text-w-muted @md:inline"><Shimmer>Context</Shimmer></span>
              </>
            ) : context ? (
              <>
                <ContextPie ratio={ratio} busy={!!statusBusy} size={16} />
                {statusBusy ? (
                  <span className="hidden whitespace-nowrap @md:inline"><Shimmer>{statusBusy}</Shimmer></span>
                ) : context.used_tokens > 0 ? (
                  <span className="hidden whitespace-nowrap text-w-text @md:inline">{short(context.used_tokens)}</span>
                ) : (
                  <span className="hidden whitespace-nowrap text-w-muted @md:inline">Fresh</span>
                )}
              </>
            ) : (
              canCompact ? <ArrowsInSimple size={16} /> : <ArrowCounterClockwise size={16} />
            )}
          </button>
        </PopoverPrimitive.Trigger>
        <AnimatePresence>
          {hovered && !open && (context || usage || loading) && (
            <motion.div
              key="context-hover"
              role="tooltip"
              {...POPOVER_MOTION}
              className={cn(MENU, "pointer-events-none absolute right-0 top-full z-30 mt-2 w-[min(20.5rem,calc(100vw-1rem))] origin-top-right space-y-2.5 p-3.5 text-left")}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="text-w-xs font-semibold text-w-muted">Context window</span>
                <span className={explain.pill}>
                  <ContextPie ratio={ratio} busy={!!statusBusy} size={11} />
                  {statusBusy ? <Shimmer>{explain.badge}</Shimmer> : explain.badge}
                </span>
              </div>
              {context?.max_tokens ? (
                <div className="flex items-baseline gap-1.5 tabular-nums">
                  <span className="text-w-lg font-semibold leading-none text-w-strong">{short(context.used_tokens)}</span>
                  <span className="text-w-xs text-w-muted">of {windowLabel(context.max_tokens)} tokens</span>
                </div>
              ) : null}
              {context && <ContextBar context={context} />}
              {explain.body && <p className="text-w-xs leading-snug text-w-text2">{explain.body}</p>}
              {usage && (
                <div className="flex items-center justify-between gap-2 border-t border-w-line pt-2 text-w-2xs tabular-nums text-w-muted">
                  <span>Session spend</span>
                  <span className="tabular-nums font-semibold text-w-text2">{usage}</span>
                </div>
              )}
            </motion.div>
          )}
        </AnimatePresence>
        <PopoverPrimitive.Portal>
          <PopoverPrimitive.Content
            align="end"
            sideOffset={6}
            collisionPadding={8}
            onEscapeKeyDown={(event) => {
              takeEscape(event);
              close();
            }}
            aria-label={label}
            className={cn(
              MENU,
              "w-[min(22rem,calc(100vw-1rem),var(--radix-popover-content-available-width))] max-h-[min(34rem,var(--radix-popover-content-available-height))] overflow-y-auto overscroll-contain space-y-3 p-3.5",
            )}
          >
            <div className="space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <span className="text-w-xs font-semibold text-w-muted">Context window</span>
                <span className={explain.pill}>
                  <ContextPie ratio={ratio} busy={!!statusBusy} size={11} />
                  {statusBusy ? <Shimmer>{explain.badge}</Shimmer> : explain.badge}
                </span>
              </div>
              {context?.max_tokens ? (
                <div className="flex items-baseline gap-1.5 tabular-nums">
                  <span className="text-w-lg font-semibold leading-none text-w-strong">{short(context.used_tokens)}</span>
                  <span className="text-w-xs text-w-muted">of {windowLabel(context.max_tokens)} tokens</span>
                </div>
              ) : (
                <ContextMeter context={context} loading={loading} />
              )}
              {context && <ContextBar context={context} />}
              {explain.body && <p className="text-w-xs leading-snug text-w-text2">{explain.body}</p>}
            </div>
            {!note && pending && (
              <p className="rounded-lg border-2 border-w-line2 bg-w-sand/60 p-2.5 text-w-xs leading-relaxed text-w-text2">
                {pending === "compact" ? `Compaction queued for after this turn.` : `Reset queued for after this turn.`}
              </p>
            )}
            {note && <p className={cn("rounded-lg border-2 border-w-line2 bg-w-card p-2.5 text-w-xs leading-relaxed", failed ? "border-w-danger/55 bg-w-rose text-w-alert" : "text-w-text2")}>{note}</p>}
            {(note && !failed) || pending ? null : stage === "confirm" ? (
              <div className="space-y-2.5 rounded-lg border-2 border-w-danger/55 bg-w-rose p-2.5">
                <p className="text-w-xs leading-relaxed text-w-text2">
                  Rewrite {agentName}&apos;s notes and start a clean chat window? Old messages remain visible.
                </p>
                <div className="flex justify-end gap-2">
                  <button type="button" disabled={!!busy} onClick={() => setStage("menu")} className={BTN_SECONDARY_SM}>
                    Cancel
                  </button>
                  <button type="button" disabled={!!busy} onClick={() => void reset()} className={cn(BTN, BTN_SM, "bg-w-alert text-w-onalert hover:bg-w-coral")}>
                    {busy === "reset" ? "Resetting" : "Yes, reset"}
                  </button>
                </div>
              </div>
            ) : (
              <div className="space-y-2 border-t-2 border-dashed border-w-line2 pt-2.5">
                {!canCompact && context?.compact_unsupported_reason && (
                  <p className="text-w-xs leading-relaxed text-w-muted">{context.compact_unsupported_reason}</p>
                )}
                {canCompact && (
                  <div className="flex items-center gap-2.5 rounded-lg border-2 border-w-line2 bg-w-card p-2.5 transition-colors hover:border-w-ink/40 hover:bg-w-sand/35">
                    <p className="min-w-0 flex-1 text-w-xs leading-snug text-w-text2">Summarize earlier turns to free window space.</p>
                    <button type="button" disabled={!!busy} onClick={() => void compact()} className={cn(BTN_SECONDARY_SM, "shrink-0 whitespace-nowrap")}>
                      <ArrowsInSimple size={13} weight="bold" />
                      {busy === "compact" ? "Compacting" : "Compact"}
                    </button>
                  </div>
                )}
                <div className="flex items-center gap-2.5 rounded-lg border-2 border-w-line2 bg-w-card p-2.5 transition-colors hover:border-w-ink/40 hover:bg-w-sand/35">
                  <p className="min-w-0 flex-1 text-w-xs leading-snug text-w-text2">Save notes and begin a fresh conversation window.</p>
                  <button type="button" disabled={!!busy} onClick={() => setStage("confirm")} className={cn(BTN_SECONDARY_SM, "shrink-0 whitespace-nowrap")}>
                    <ArrowCounterClockwise size={13} weight="bold" />
                    Reset
                  </button>
                </div>
              </div>
            )}
            {context && stage === "menu" && <AutoContextRow agentId={agentId} agentName={agentName} context={context} />}
          </PopoverPrimitive.Content>
        </PopoverPrimitive.Portal>
      </PopoverPrimitive.Root>
    </div>
  );
}

const CONTEXT_ICONS: Record<QuestContext, typeof Feather> = {
  lean: Feather,
  auto: ArrowsClockwise,
  full: Stack,
};

export function QuestContextPicker({
  value,
  onChange,
  agentContext,
  includeDefault = false,
  disabled = false,
  busy = false,
  ariaLabel = "Task carryover context",
  className,
}: {
  value: string;
  onChange: (next: string) => void;
  agentContext?: QuestContext;
  includeDefault?: boolean;
  disabled?: boolean;
  busy?: boolean;
  ariaLabel?: string;
  className?: string;
}) {
  const effective: QuestContext = ((value || agentContext || "lean") as QuestContext);
  const meta = QUEST_CONTEXTS.find((c) => c.value === effective) ?? QUEST_CONTEXTS[0];
  const Icon = CONTEXT_ICONS[effective] ?? Stack;
  const options = [
    ...(includeDefault ? [{ value: "", label: "Default" }] : []),
    ...QUEST_CONTEXTS.map((c) => ({ value: c.value, label: c.label })),
  ];

  return (
    <div className={cn("min-w-0 space-y-1.5", className)}>
      <div className="flex max-w-full items-center gap-2 overflow-x-auto pb-0.5 scrollbar-none [&::-webkit-scrollbar]:hidden">
        <Segmented
          ariaLabel={ariaLabel}
          value={value}
          onChange={(next) => !disabled && !busy && onChange(next)}
          className="shrink-0"
          itemClassName="px-2.5 py-1 text-w-xs motion-reduce:transition-none"
          options={options}
        />
        {busy && <Shimmer className="shrink-0 text-w-xs text-w-muted">Saving</Shimmer>}
      </div>
      <p className="flex items-start gap-1.5 text-w-xs leading-snug text-w-muted">
        <Icon size={13} weight="bold" className="mt-0.5 shrink-0 text-w-teal" aria-hidden />
        <span>
          {value === "" && includeDefault
            ? `Uses ${meta.label}: ${meta.hint}.`
            : `${meta.label}: ${meta.hint}.`}
        </span>
      </p>
    </div>
  );
}

export function QuestContextPill({
  level,
  inherited = false,
  className,
}: {
  level: QuestContext;
  inherited?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const meta = QUEST_CONTEXTS.find((c) => c.value === level) ?? QUEST_CONTEXTS[0];
  const Icon = CONTEXT_ICONS[level] ?? Stack;
  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button
          type="button"
          className={cn(
            "inline-flex items-center gap-1.5 rounded-md border-2 border-w-line2 bg-w-card px-2 py-0.5 text-w-xs font-semibold text-w-text transition-colors hover:border-w-ink hover:bg-w-sand hover:text-w-strong",
            className,
          )}
        >
          <Icon size={12} weight="bold" className="text-w-teal" aria-hidden />
          <span>{meta.label}</span>
          {inherited && <span className="text-w-2xs font-normal text-w-muted">(agent)</span>}
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          align="start"
          sideOffset={6}
          collisionPadding={8}
          onEscapeKeyDown={(event) => {
            takeEscape(event);
            setOpen(false);
          }}
          className={cn(MENU, "w-[min(16rem,calc(100vw-1rem),var(--radix-popover-content-available-width))] p-2.5 text-left")}
        >
          <p className="text-w-xs font-semibold text-w-strong">Task context: {meta.label}</p>
          <p className="mt-0.5 text-w-xs leading-snug text-w-muted">{meta.hint}.</p>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

export function TaskContextSummary({
  level,
  inherited = false,
  context,
  loading = false,
  className,
}: {
  level: QuestContext;
  inherited?: boolean;
  context: AgentContext | null;
  loading?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const closeTimer = useRef<number | null>(null);
  const meta = QUEST_CONTEXTS.find((c) => c.value === level) ?? QUEST_CONTEXTS[0];
  const Icon = CONTEXT_ICONS[level] ?? Stack;
  const ratio = context ? contextRatio(context) : null;
  const busy = context ? pendingText(context) : null;
  const explain = contextExplain(context, loading, busy);
  const tone = ratio !== null ? contextTone(ratio) : null;

  const scheduleClose = () => {
    if (closeTimer.current) window.clearTimeout(closeTimer.current);
    closeTimer.current = window.setTimeout(() => setOpen(false), 130);
  };
  const cancelClose = () => {
    if (closeTimer.current) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };
  useEffect(() => () => cancelClose(), []);

  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button
          type="button"
          onMouseEnter={() => {
            cancelClose();
            setOpen(true);
          }}
          onMouseLeave={scheduleClose}
          className={cn(
            "inline-flex max-w-full items-center gap-1.5 rounded-lg border border-w-line2 bg-w-paper/75 px-2 py-1 text-w-xs font-medium text-w-text transition-colors hover:border-w-ink/50 hover:bg-w-sand/60 hover:text-w-strong",
            className,
          )}
        >
          {context && ratio !== null && context.max_tokens ? (
            <>
              <ContextPie ratio={ratio} busy={!!busy} size={14} />
              <span className={cn("tabular-nums", ratio >= CONTEXT_WARN_RATIO && tone?.text)}>
                {short(context.used_tokens)}
              </span>
              <span aria-hidden className="text-w-faint">·</span>
              <span className="text-w-muted">{meta.label}</span>
            </>
          ) : loading ? (
            <>
              <ContextPie ratio={null} busy size={14} />
              <span className="text-w-muted">{meta.label}</span>
            </>
          ) : (
            <>
              <Icon size={12} weight="bold" className="shrink-0 text-w-teal" aria-hidden />
              <span>{meta.label}</span>
            </>
          )}
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          side="bottom"
          align="end"
          sideOffset={6}
          collisionPadding={10}
          onMouseEnter={cancelClose}
          onMouseLeave={scheduleClose}
          onOpenAutoFocus={(event) => event.preventDefault()}
          onEscapeKeyDown={(event) => {
            takeEscape(event);
            setOpen(false);
          }}
          className={cn(MENU, "w-[min(18rem,calc(100vw-1rem),var(--radix-popover-content-available-width))] space-y-2.5 p-3 text-left")}
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-w-xs font-semibold text-w-strong">Context window</span>
            <span className={explain.pill}>{explain.badge}</span>
          </div>
          {context && context.max_tokens ? (
            <div className="space-y-2">
              <div className="flex items-baseline gap-1.5 tabular-nums">
                <span className="text-w-base font-semibold leading-none text-w-strong">{short(context.used_tokens)}</span>
                <span className="text-w-xs text-w-muted">of {windowLabel(context.max_tokens)} tokens</span>
              </div>
              <ContextBar context={context} />
            </div>
          ) : (
            <p className="text-w-xs text-w-muted">{explain.body ?? "Starts measuring after a turn runs."}</p>
          )}
          <div className="border-t border-dashed border-w-line2 pt-2">
            <p className="flex items-center gap-1.5 text-w-xs font-semibold text-w-strong">
              <Icon size={12} weight="bold" className="text-w-teal" aria-hidden />
              Carryover: {meta.label}
              {inherited && <span className="font-normal text-w-muted">(from agent)</span>}
            </p>
            <p className="mt-0.5 text-w-xs leading-snug text-w-muted">{meta.hint}.</p>
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}
