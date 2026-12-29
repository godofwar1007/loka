"use client";

import { Component, useState } from "react";
import { ArrowClockwise, CloudSlash, PencilSimple, Trash, WarningCircle, WifiSlash, X, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { useOnline } from "@/lib/use-online";
import { errorKind } from "@/lib/error-kind";
import { BTN_SECONDARY, BTN_SECONDARY_SM, FOCUS } from "./styles";
import { Shimmer } from "./shimmer";

function RetryButton({ onRetry, label = "Try again", size = "md" }: { onRetry: () => unknown; label?: string; size?: "md" | "sm" | "xs" }) {
  const [busy, setBusy] = useState(false);
  const run = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await onRetry();
    } finally {
      setBusy(false);
    }
  };
  return (
    <button
      type="button"
      onClick={() => void run()}
      disabled={busy}
      aria-busy={busy}
      className={cn(size === "md" ? BTN_SECONDARY : BTN_SECONDARY_SM, size === "xs" ? "h-7 gap-1 px-2.5" : "min-w-24")}
    >
      {busy ? (
        <Shimmer>{size === "xs" ? "Retrying" : "Trying again"}</Shimmer>
      ) : (
        <>
          <ArrowClockwise size={size === "md" ? 14 : 12} weight="bold" aria-hidden />
          {label}
        </>
      )}
    </button>
  );
}

export function errorText(err: unknown, fallback = "Something went wrong.") {
  if (err instanceof TypeError) return "Loka is not reachable. Check your connection.";
  const message = err instanceof Error ? err.message.trim() : typeof err === "string" ? err.trim() : "";
  if (!message || /^\d{3}\b/.test(message) || message.length > 240) return fallback;
  return /[.!?]$/.test(message) ? message : `${message}.`;
}

export function ErrorState({
  title,
  description,
  onRetry,
  retryLabel,
  icon,
  size = "md",
  className,
}: {
  title: string;
  description?: React.ReactNode;
  onRetry?: () => unknown;
  retryLabel?: string;
  icon?: Icon;
  size?: "md" | "lg";
  className?: string;
}) {
  const online = useOnline();
  const Glyph = icon ?? (online ? WarningCircle : WifiSlash);
  const said = !online && !description ? "You are offline. This loads again once you are back." : description;
  if (size === "lg")
    return (
      <div role="alert" className={cn("flex flex-col items-center px-4 py-8 text-center motion-safe:animate-w-view-in sm:px-6 sm:py-12", className)}>
        <span aria-hidden className="relative h-15 w-22 sm:h-18 sm:w-26">
          <span className="absolute bottom-1 left-1.5 h-10 w-12 rounded-lg border-2 border-w-danger/30 bg-w-rose/70 rotate-[-9deg] sm:h-12 sm:w-14" />
          <span className="absolute bottom-1 right-1.5 h-10 w-12 rounded-lg border-2 border-dashed border-w-line2 bg-w-paper rotate-[8deg] sm:h-12 sm:w-14" />
          <span className="absolute left-1/2 top-0 grid h-12 w-12 -translate-x-1/2 place-items-center rounded-lg border-2 border-w-ink bg-w-card text-w-danger shadow-[0_3px_0_rgb(var(--w-ink))] -rotate-2 motion-safe:animate-[w-pop_260ms_cubic-bezier(0.22,1,0.36,1)_40ms_both] sm:h-14 sm:w-14">
            <Glyph size={22} weight="duotone" />
          </span>
        </span>
        <p className="mt-4 max-w-xs text-balance text-w-sm font-semibold text-w-strong sm:text-w-base">{title}</p>
        {said && <p className="mt-1 max-w-xs text-pretty text-w-xs leading-relaxed text-w-muted sm:max-w-sm sm:text-w-sm">{said}</p>}
        {onRetry && (
          <div className="mt-4">
            <RetryButton onRetry={onRetry} label={retryLabel} />
          </div>
        )}
      </div>
    );
  return (
    <div role="alert" className={cn("flex items-center gap-3 rounded-xl border-2 border-w-danger/35 bg-w-rose/40 px-3 py-2.5 motion-safe:animate-w-view-in sm:px-4 sm:py-3", className)}>
      <span aria-hidden className="grid h-8 w-8 shrink-0 -rotate-3 place-items-center rounded-lg border-2 border-w-ink bg-w-paper text-w-danger shadow-[0_2px_0_rgb(var(--w-ink))] sm:h-9 sm:w-9">
        <Glyph size={17} weight="duotone" />
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-pretty text-w-sm font-medium text-w-text">{title}</p>
        {said && <p className="mt-0.5 text-pretty wrap-break-word text-w-xs leading-relaxed text-w-muted">{said}</p>}
      </div>
      {onRetry && (
        <div className="shrink-0">
          <RetryButton onRetry={onRetry} label="Retry" size="xs" />
        </div>
      )}
    </div>
  );
}

const BACKEND_ERROR_PREFIX = /^([A-Za-z0-9._ -]{2,32})\s+returned\s+error:\s*([\s\S]+)$/;

export function parseStatusError(message: string): { source: string | null; detail: string; meta: string | null } {
  const trimmed = message.trim();
  const match = trimmed.match(BACKEND_ERROR_PREFIX);
  const source = match ? match[1].trim() : null;
  const raw = match ? match[2].trim() : trimmed;
  const parts = raw.split(/\s+·\s+/);
  if (parts.length === 2 && /^(resets|try again|until|after)\b/i.test(parts[1])) {
    return { source, detail: parts[0].trim(), meta: parts[1].trim() };
  }
  return { source, detail: raw, meta: null };
}

export function StatusNotice({
  message,
  label,
  icon,
  compact = false,
  action,
  className,
  children,
}: {
  message?: string;
  label?: string;
  icon?: Icon;
  compact?: boolean;
  action?: React.ReactNode;
  className?: string;
  children?: React.ReactNode;
}) {
  const online = useOnline();
  const parsed = message ? parseStatusError(message) : null;
  const heading = label ?? (parsed?.source ? `${parsed.source} error` : null);
  const body = children ?? parsed?.detail ?? "";
  const meta = !children ? parsed?.meta : null;
  const Glyph = icon ?? (online ? WarningCircle : CloudSlash);

  return (
    <div
      role="alert"
      className={cn(
        "flex w-fit max-w-full items-start rounded-lg border border-w-danger/35 bg-w-rose/55 text-left text-w-text motion-safe:animate-w-rise",
        compact ? "gap-1.5 px-2 py-1 text-w-xs" : "gap-2 px-2.5 py-1.5 text-w-xs",
        className,
      )}
    >
      <Glyph size={14} weight="bold" aria-hidden className="mt-0.5 shrink-0 text-w-danger" />
      {compact ? (
        <p className="min-w-0 flex-1 select-text wrap-break-word leading-snug">
          {heading && <span className="mr-1.5 font-semibold text-w-danger">{heading}</span>}
          <span className="text-w-text">{body}</span>
          {meta && <span className="ml-1.5 text-w-2xs text-w-muted">{meta}</span>}
        </p>
      ) : (
      <div className="min-w-0 flex-1 space-y-0.5">
        {(heading || meta) && (
          <div className="flex flex-wrap items-baseline gap-x-1.5 leading-snug">
            {heading && <span className="font-semibold text-w-danger">{heading}</span>}
            {meta && <span className="text-w-2xs text-w-muted">{meta}</span>}
          </div>
        )}
        <div className="select-text whitespace-pre-wrap wrap-break-word leading-snug text-w-text">{body}</div>
      </div>
      )}
      {action && <div className="shrink-0">{action}</div>}
    </div>
  );
}

export function InlineError({
  children,
  onRetry,
  retryLabel = "Retry",
  onDismiss,
  offline = false,
  className,
}: {
  children: React.ReactNode;
  onRetry?: () => unknown;
  retryLabel?: string;
  onDismiss?: () => void;
  offline?: boolean;
  className?: string;
}) {
  const Glyph = offline ? CloudSlash : WarningCircle;
  return (
    <div
      role="alert"
      className={cn(
        "flex w-fit max-w-full items-center gap-2 rounded-lg border border-w-danger/35 bg-w-rose/55 px-2.5 py-1.5 text-w-xs text-w-text motion-safe:animate-w-rise",
        className,
      )}
    >
      <Glyph size={14} weight="bold" aria-hidden className="shrink-0 text-w-danger" />
      <p className="min-w-0 flex-1 text-pretty wrap-break-word leading-snug text-w-text">{children}</p>
      {onRetry && (
        <span className="shrink-0">
          <RetryButton onRetry={onRetry} label={retryLabel} size="xs" />
        </span>
      )}
      {onDismiss && (
        <button type="button" onClick={onDismiss} aria-label="Dismiss" className={cn("grid h-6 w-6 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 ease-w-press hover:bg-w-card hover:text-w-text", FOCUS)}>
          <X size={12} weight="bold" />
        </button>
      )}
    </div>
  );
}

const QUIET_ACTION = `inline-flex h-7 select-none items-center gap-1 rounded-md border-2 border-w-line2 bg-w-card px-2.5 text-w-xs font-semibold transition-colors duration-150 ease-w-press ${FOCUS}`;

export function FailedSend({ reason, onRetry, onEdit, onDiscard, className }: { reason?: string; onRetry: () => void; onEdit?: () => void; onDiscard: () => void; className?: string }) {
  const online = useOnline();
  const said = !online ? "You are offline. Retry once you are back." : reason ?? "It did not reach Loka.";
  return (
    <div role="alert" className={cn("mt-1.5 flex flex-wrap items-start gap-x-3 gap-y-2 motion-safe:animate-w-fade", className)}>
      <span className="flex min-w-0 basis-full items-start gap-1.5 text-w-xs text-w-danger sm:basis-auto sm:py-1">
        <span aria-hidden className="flex h-5 shrink-0 items-center">
          <WarningCircle size={14} weight="bold" />
        </span>
        <span className="min-w-0 text-pretty wrap-break-word leading-5">{said}</span>
      </span>
      <span className="flex items-center gap-1.5">
        <button type="button" onClick={onRetry} className={cn(QUIET_ACTION, "text-w-strong hover:border-w-ink hover:bg-w-sand")}>
          <ArrowClockwise size={12} weight="bold" aria-hidden />
          Retry
        </button>
        {onEdit && (
          <button type="button" onClick={onEdit} className={cn(QUIET_ACTION, "text-w-text2 hover:border-w-ink hover:text-w-text")}>
            <PencilSimple size={12} weight="bold" aria-hidden />
            Edit
          </button>
        )}
        <button type="button" onClick={onDiscard} className={cn(QUIET_ACTION, "text-w-danger hover:border-w-danger/50 hover:bg-w-rose")}>
          <Trash size={12} weight="bold" aria-hidden />
          Discard
        </button>
      </span>
    </div>
  );
}

type BoundaryProps = { resetKey: string; onLeave?: () => void; children: React.ReactNode };

export class PanelBoundary extends Component<BoundaryProps, { error: Error | null; key: string }> {
  state = { error: null as Error | null, key: this.props.resetKey };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  static getDerivedStateFromProps(props: BoundaryProps, state: { error: Error | null; key: string }) {
    return props.resetKey !== state.key ? { error: null, key: props.resetKey } : null;
  }

  componentDidCatch(error: Error) {
    console.error(error);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    const update = errorKind(error) === "update";
    return (
      <div className="grid min-h-80 w-full flex-1 place-items-center rounded-xl bg-w-paper p-4">
        <div className="flex max-w-md flex-col items-center">
          <ErrorState
            size="lg"
            icon={update ? ArrowClockwise : undefined}
            title={update ? "Loka was just updated" : "This view hit a problem"}
            description={update ? "Reload to pick up the new version. Nothing you were doing is lost." : "The rest of Loka is fine. Try opening it again, or go back to Loka."}
            retryLabel={update ? "Reload Loka" : "Try again"}
            onRetry={update ? () => window.location.reload() : () => this.setState({ error: null })}
            className="py-6"
          />
          {this.props.onLeave && !update && (
            <button type="button" onClick={this.props.onLeave} className={cn("-mt-2 text-w-sm font-medium text-w-text2 underline decoration-w-text2/30 underline-offset-4 transition-colors hover:decoration-w-text2", FOCUS)}>
              Back to Loka
            </button>
          )}
        </div>
      </div>
    );
  }
}
