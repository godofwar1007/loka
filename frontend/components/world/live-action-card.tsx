"use client";

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useReducedMotion } from "motion/react";
import {
  ArrowClockwise,
  CaretRight,
  ChatCircle,
  CheckCircle,
  CircleDashed,
  Desktop,
  EnvelopeSimple,
  GitBranch,
  Globe,
  HandWaving,
  Lightning,
  Megaphone,
  MinusCircle,
  Scroll,
  Terminal,
  WarningCircle,
  XCircle,
} from "@phosphor-icons/react";
import { formatDuration } from "@/lib/duration";
import { cn } from "@/lib/utils";
import { useNow } from "@/lib/clock";
import { messageStamp, type CardState, type CardStep } from "@/lib/world";
import type { QuestStageStep } from "@/lib/agent-chat";
import { CollapsibleContent, CollapsibleSwap } from "./controls";
import { RaySpinner } from "./agentic-ui";
import { Shimmer } from "./shimmer";
import { BTN_PRIMARY_SM, FOCUS } from "./styles";

const DEFAULT_HOLD_MS = 650;

export function HoldConfirmButton({
  label,
  confirmLabel,
  busyLabel,
  busy = false,
  disabled = false,
  holdMs = DEFAULT_HOLD_MS,
  onConfirm,
  className,
}: {
  label: string;
  confirmLabel?: string;
  busyLabel?: string;
  busy?: boolean;
  disabled?: boolean;
  holdMs?: number;
  onConfirm: () => void;
  className?: string;
}) {
  const reduced = useReducedMotion();
  const [armed, setArmed] = useState(false);
  const [progress, setProgress] = useState(0);
  const rafRef = useRef<number | null>(null);
  const startRef = useRef<number | null>(null);
  const firedRef = useRef(false);

  const stopHold = useCallback(() => {
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    startRef.current = null;
    setProgress(0);
  }, []);

  useEffect(() => stopHold, [stopHold]);

  useEffect(() => {
    if (!armed) return;
    const timer = window.setTimeout(() => setArmed(false), 4000);
    return () => window.clearTimeout(timer);
  }, [armed]);

  const startHold = useCallback(() => {
    if (disabled || busy || reduced) return;
    firedRef.current = false;
    startRef.current = performance.now();
    const tick = (now: number) => {
      if (startRef.current === null) return;
      const ratio = Math.min(1, (now - startRef.current) / holdMs);
      setProgress(ratio);
      if (ratio >= 1) {
        firedRef.current = true;
        stopHold();
        onConfirm();
        return;
      }
      rafRef.current = requestAnimationFrame(tick);
    };
    rafRef.current = requestAnimationFrame(tick);
  }, [disabled, busy, reduced, holdMs, stopHold, onConfirm]);

  const handleReducedClick = () => {
    if (disabled || busy) return;
    if (!armed) {
      setArmed(true);
      return;
    }
    setArmed(false);
    onConfirm();
  };

  if (reduced) {
    return (
      <button
        type="button"
        disabled={disabled || busy}
        onClick={handleReducedClick}
        className={cn(BTN_PRIMARY_SM, className)}
      >
        {busy ? <Shimmer>{busyLabel ?? "Working"}</Shimmer> : armed ? (confirmLabel ?? `Click again: ${label}`) : label}
      </button>
    );
  }

  return (
    <button
      type="button"
      disabled={disabled || busy}
      aria-label={`${label}. Press and hold to confirm.`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture?.(e.pointerId);
        startHold();
      }}
      onPointerUp={stopHold}
      onPointerCancel={stopHold}
      onPointerLeave={stopHold}
      onKeyDown={(e) => {
        if ((e.key === " " || e.key === "Enter") && !e.repeat) {
          e.preventDefault();
          startHold();
        }
      }}
      onKeyUp={(e) => {
        if (e.key === " " || e.key === "Enter") {
          e.preventDefault();
          stopHold();
        }
      }}
      onClick={(e) => {
        if (firedRef.current) {
          firedRef.current = false;
          e.preventDefault();
        }
      }}
      className={cn(BTN_PRIMARY_SM, "relative overflow-hidden", className)}
    >
      <span
        aria-hidden
        style={{ transform: `scaleX(${progress})` }}
        className="pointer-events-none absolute inset-0 origin-left bg-w-onaction/25"
      />
      <span className="relative z-10 inline-flex items-center gap-1.5">
        {busy ? <Shimmer>{busyLabel ?? "Working"}</Shimmer> : label}
      </span>
    </button>
  );
}

function StepServiceIcon({ service }: { service?: string | null }) {
  const cls = "shrink-0 text-w-muted";
  switch (service?.toLowerCase()) {
    case "email":
      return <EnvelopeSimple size={12} weight="duotone" className={cls} aria-hidden />;
    case "slack":
    case "message":
      return <ChatCircle size={12} weight="duotone" className={cls} aria-hidden />;
    case "github":
      return <GitBranch size={12} weight="duotone" className={cls} aria-hidden />;
    case "terminal":
      return <Terminal size={12} weight="duotone" className={cls} aria-hidden />;
    case "mac":
    case "device":
      return <Desktop size={12} weight="duotone" className={cls} aria-hidden />;
    case "browser":
      return <Globe size={12} weight="duotone" className={cls} aria-hidden />;
    case "rules":
    case "task":
      return <Scroll size={12} weight="duotone" className={cls} aria-hidden />;
    case "social":
      return <Megaphone size={12} weight="duotone" className={cls} aria-hidden />;
    default:
      return <Lightning size={12} weight="duotone" className={cls} aria-hidden />;
  }
}

export function CardStepRail({ steps, className }: { steps: readonly CardStep[]; className?: string }) {
  if (!steps.length) return null;
  return (
    <ol className={cn("mt-2 rounded-lg border border-w-line bg-w-paper/75 px-3 py-2", className)}>
      {steps.map((step, index) => {
        const last = index === steps.length - 1;
        const railTone =
          step.status === "done"
            ? "bg-w-ok/60"
            : step.status === "failed"
              ? "bg-w-danger/55"
              : "bg-w-line2";
        return (
          <li key={step.id || `${step.label}-${index}`} className="relative grid grid-cols-[1.25rem_minmax(0,1fr)] gap-x-2">
            <div className="relative flex flex-col items-center">
              <span className="mt-0.5 grid size-4 shrink-0 place-items-center">
                {step.status === "done" ? (
                  <CheckCircle size={14} weight="bold" className="text-w-ok" aria-label="Done" />
                ) : step.status === "failed" ? (
                  <XCircle size={14} weight="bold" className="text-w-danger" aria-label="Failed" />
                ) : step.status === "running" ? (
                  <RaySpinner size={12} />
                ) : (
                  <CircleDashed size={14} weight="bold" className="text-w-muted" aria-label="Pending" />
                )}
              </span>
              {!last && <span aria-hidden className={cn("my-0.5 w-0.5 flex-1 rounded-full", railTone)} />}
            </div>
            <div className={cn("min-w-0", !last && "pb-2")}>
              <div className="flex min-w-0 items-center gap-1.5 text-w-xs">
                {step.service && <StepServiceIcon service={step.service} />}
                <span
                  className={cn(
                    "min-w-0 truncate font-medium",
                    step.status === "failed" ? "text-w-danger" : "text-w-strong",
                  )}
                >
                  {step.label}
                </span>
              </div>
              {step.detail && (
                <p className="mt-0.5 truncate font-mono text-w-2xs text-w-muted">{step.detail}</p>
              )}
              {step.error && (
                <p role="alert" className="mt-0.5 text-w-2xs font-medium text-w-danger">
                  {step.error}
                </p>
              )}
            </div>
          </li>
        );
      })}
    </ol>
  );
}

export function QuestStageRail({ steps, className }: { steps: readonly QuestStageStep[]; className?: string }) {
  if (!steps.length) return null;
  const failedStep = steps.find((s) => s.status === "failed" && s.error);
  return (
    <div className={cn("mt-2 rounded-lg border border-w-line bg-w-paper/70 px-2.5 py-2", className)}>
      <ol className="flex flex-wrap items-center gap-y-1.5">
        {steps.map((step, index) => {
          const last = index === steps.length - 1;
          const connectorTone =
            step.status === "done"
              ? "bg-w-ok/60"
              : step.status === "failed"
                ? "bg-w-danger/55"
                : "bg-w-line2";
          return (
            <li key={step.id} className="inline-flex min-w-0 items-center">
              <span
                className={cn(
                  "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-semibold",
                  step.status === "done" && "text-w-strong",
                  step.status === "running" && "bg-w-aqua/55 text-w-link",
                  step.status === "failed" && "bg-w-rose/80 text-w-danger",
                  step.status === "pending" && "text-w-muted",
                )}
              >
                {step.status === "done" ? (
                  <CheckCircle size={12} weight="bold" className="shrink-0 text-w-ok" aria-hidden />
                ) : step.status === "failed" ? (
                  <XCircle size={12} weight="bold" className="shrink-0 text-w-danger" aria-hidden />
                ) : step.status === "running" ? (
                  <RaySpinner size={12} className="size-3" />
                ) : (
                  <CircleDashed size={12} weight="bold" className="shrink-0 text-w-faint" aria-hidden />
                )}
                <span>{step.label}</span>
                {step.detail && (
                  <span className="max-w-28 truncate font-normal text-w-muted">· {step.detail}</span>
                )}
              </span>
              {!last && <span aria-hidden className={cn("mx-1 h-0.5 w-3 shrink-0 rounded-full", connectorTone)} />}
            </li>
          );
        })}
      </ol>
      {failedStep?.error && (
        <p role="alert" className="mt-1.5 flex items-start gap-1.5 text-w-2xs font-medium text-w-danger">
          <WarningCircle size={12} weight="bold" className="mt-0.5 shrink-0" aria-hidden />
          <span className="min-w-0 break-words">{failedStep.error}</span>
        </p>
      )}
    </div>
  );
}

export function LiveActionCard({
  state,
  title,
  runningTitle,
  rationale,
  receiptTitle,
  receiptExtra,
  timestamp,
  superseded = false,
  highlighted = false,
  stacked = false,
  running = false,
  error,
  onRetry,
  footer,
  children,
  collapsedDetail,
  className,
}: {
  state: CardState;
  title: string;
  runningTitle?: string;
  rationale?: string | null;
  receiptTitle: string;
  receiptExtra?: ReactNode;
  timestamp?: string | null;
  superseded?: boolean;
  highlighted?: boolean;
  stacked?: boolean;
  running?: boolean;
  error?: string | null;
  onRetry?: () => void;
  footer?: ReactNode;
  children?: ReactNode;
  collapsedDetail?: ReactNode;
  className?: string;
}) {
  const effectiveStatus = running ? "running" : error ? "failed" : state.status;
  const settled = effectiveStatus === "settled" || effectiveStatus === "dismissed";
  const [expanded, setExpanded] = useState(false);
  const [startedAt, setStartedAt] = useState<number | null>(null);
  const now = useNow(1000, effectiveStatus === "running");

  useEffect(() => {
    if (effectiveStatus === "running") {
      setStartedAt((prev) => prev ?? Date.now());
    } else {
      setStartedAt(null);
    }
  }, [effectiveStatus]);

  const elapsed =
    effectiveStatus === "running" && startedAt !== null
      ? formatDuration(Math.max(0, Math.floor((now - startedAt) / 1000)))
      : null;

  const steps: CardStep[] = (state.steps ?? []).map((step, idx) => {
    if (effectiveStatus === "running" && idx === 0 && step.status === "pending") {
      return { ...step, status: "running" };
    }
    return step;
  });
  const failedIndex = steps.findIndex((s) => s.status === "failed");
  const failedStepError = failedIndex >= 0 ? steps[failedIndex]?.error : null;
  const displayError = error || failedStepError;
  const receiptOpen = highlighted || expanded;
  const stamp = timestamp ? messageStamp(timestamp) : null;

  return (
    <CollapsibleSwap
      activeKey={settled ? `settled:${effectiveStatus}` : "active"}
      className={cn(settled && stacked ? "w-full" : "mt-2 max-w-[min(100%,34rem)]", className)}
    >
      {settled ? (
        <div
          className={cn(
            "@container/action-card w-full overflow-hidden transition-[border-color,background-color] duration-200 ease-w-out motion-reduce:transition-none",
            stacked
              ? receiptOpen
                ? "bg-w-card"
                : "bg-transparent hover:bg-w-sand/45"
              : cn(
                  "rounded-lg border",
                  receiptOpen
                    ? "rounded-xl border-w-line2 bg-w-card"
                    : effectiveStatus === "settled"
                      ? "border-w-ok/35 bg-w-mint/25 hover:border-w-ok/55 hover:bg-w-mint/40"
                      : "border-w-line/80 bg-w-card/55 hover:border-w-line2 hover:bg-w-sand/45",
                ),
          )}
        >
          <div className="flex min-w-0 items-center gap-1 pr-2">
            <button
              type="button"
              onClick={() => setExpanded((open) => !open)}
              aria-expanded={receiptOpen}
              className={cn(
                "group/receipt flex min-w-0 flex-1 items-center gap-2 px-2.5 py-1.5 text-left text-w-xs transition-colors",
                FOCUS,
                "focus-visible:ring-offset-0",
              )}
            >
              {effectiveStatus === "settled" ? (
                <CheckCircle size={12} weight="bold" className="shrink-0 text-w-ok" aria-hidden />
              ) : (
                <MinusCircle size={12} weight="bold" className="shrink-0 text-w-muted" aria-hidden />
              )}
              <span className="min-w-0 flex-1 truncate font-medium text-w-strong group-hover/receipt:text-w-link">
                {receiptTitle}
              </span>
              {stamp && (
                <span className="hidden shrink-0 text-w-2xs tabular-nums text-w-faint @sm/action-card:inline">
                  {stamp}
                </span>
              )}
              <CaretRight
                size={12}
                weight="bold"
                aria-hidden
                className={cn(
                  "shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover/receipt:text-w-strong motion-reduce:transition-none",
                  receiptOpen && "rotate-90 text-w-text2",
                )}
              />
            </button>
            {receiptExtra}
          </div>
          <CollapsibleContent open={receiptOpen} contentClassName="border-t border-w-line px-3 py-2.5">
            {rationale && <p className="text-w-xs text-w-text2">{rationale}</p>}
            {steps.length > 0 && <CardStepRail steps={steps} className="mt-1.5" />}
            {collapsedDetail}
          </CollapsibleContent>
        </div>
      ) : (
        <div
          className={cn(
            "@container/action-card w-full overflow-hidden rounded-xl border bg-w-card/95 shadow-[0_1px_0_rgb(var(--w-line2)/0.75)]",
            effectiveStatus === "failed"
              ? "border-w-danger/55"
              : effectiveStatus === "running"
                ? "border-w-teal/60"
                : "border-w-line2",
          )}
        >
          <div
            className={cn(
              "flex items-center justify-between gap-2 border-b px-3 py-1.5 text-w-2xs font-semibold",
              effectiveStatus === "failed"
                ? "border-w-danger/30 bg-w-rose/55 text-w-danger"
                : effectiveStatus === "running"
                  ? "border-w-teal/30 bg-w-aqua/40 text-w-link"
                  : "border-w-line bg-w-sand/45 text-w-text2",
            )}
          >
            <span className="inline-flex min-w-0 items-center gap-1.5">
              {effectiveStatus === "running" ? (
                <>
                  <RaySpinner size={12} className="size-3" />
                  <Shimmer>{runningTitle ?? "Running"}</Shimmer>
                </>
              ) : effectiveStatus === "failed" ? (
                <>
                  <XCircle size={12} weight="bold" className="shrink-0" aria-hidden />
                  <span className="truncate">
                    {failedIndex >= 0 ? `Stopped at step ${failedIndex + 1}` : "Could not complete"}
                  </span>
                </>
              ) : (
                <>
                  <HandWaving size={12} weight="bold" className="shrink-0 text-w-warn" aria-hidden />
                  <span className="truncate">Waiting on you</span>
                </>
              )}
            </span>
            <span className="inline-flex shrink-0 items-center gap-1.5 text-w-3xs tabular-nums text-w-muted">
              {superseded && effectiveStatus === "waiting" && <span>Updated</span>}
              {elapsed && <span>{elapsed}</span>}
            </span>
          </div>

          <div className="px-3 py-2.5">
            {(title || (effectiveStatus === "running" && runningTitle)) && (
              <p className="text-w-sm font-semibold leading-snug text-w-strong">
                {effectiveStatus === "running" ? (runningTitle ?? title) : title}
              </p>
            )}
            {rationale && <p className="mt-0.5 text-w-xs leading-relaxed text-w-text2">{rationale}</p>}
            {steps.length > 0 && <CardStepRail steps={steps} />}
            {children}
            {displayError && !failedStepError && (
              <p role="alert" className="mt-2 flex items-start gap-1.5 text-w-xs font-medium text-w-danger">
                <WarningCircle size={14} weight="bold" className="mt-0.5 shrink-0" aria-hidden />
                <span className="min-w-0 break-words">{displayError}</span>
              </p>
            )}
          </div>

          {effectiveStatus !== "running" && (effectiveStatus === "failed" ? Boolean(onRetry || footer) : Boolean(footer || state.policy_note)) && (
            <div className="flex flex-wrap items-center justify-between gap-2 border-t border-w-line bg-w-paper/55 px-3 py-2">
              {state.policy_note ? (
                <span
                  className={cn(
                    "min-w-0 flex-1 text-w-2xs font-medium",
                    state.risk === "high" ? "text-w-warn" : "text-w-muted",
                  )}
                >
                  {state.policy_note}
                </span>
              ) : (
                <span className="flex-1" />
              )}
              <div className="flex flex-wrap items-center gap-1.5">
                {effectiveStatus === "failed" && onRetry && (
                  <button type="button" onClick={onRetry} className={BTN_PRIMARY_SM}>
                    <ArrowClockwise size={12} weight="bold" aria-hidden />
                    Retry
                  </button>
                )}
                {footer}
              </div>
            </div>
          )}
        </div>
      )}
    </CollapsibleSwap>
  );
}
