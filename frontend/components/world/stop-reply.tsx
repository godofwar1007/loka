"use client";

import { ArrowClockwise, ArrowUp, PencilSimple, Trash } from "@phosphor-icons/react";
import type { ReactNode } from "react";
import type { ReplyOutcome } from "@/lib/reply-outcome";
import { cn } from "@/lib/utils";
import { CollapsibleContent } from "./controls";
import { FOCUS } from "./styles";

const ACTION = cn("inline-flex h-6 shrink-0 items-center justify-center gap-1 whitespace-nowrap rounded-md px-1.5 text-w-xs font-medium text-w-text2 transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong disabled:pointer-events-none disabled:opacity-50 motion-reduce:transition-none touch:h-9 touch:min-w-9", FOCUS);
const MAIN_ACTION = "bg-w-sand/55 px-2 ring-1 ring-inset ring-w-line/70 hover:ring-w-line2";
const ROOMY = "hidden @2xs/note:inline";

function NoteAction({ icon, label, title, main = false, disabled, keepFocus = false, labelClassName, className, onClick }: { icon: ReactNode; label: string; title?: string; main?: boolean; disabled?: boolean; keepFocus?: boolean; labelClassName?: string; className?: string; onClick: () => void }) {
  return (
    <button
      type="button"
      disabled={disabled}
      title={title ?? label}
      aria-label={label}
      onMouseDown={keepFocus ? (e) => e.preventDefault() : undefined}
      onClick={onClick}
      className={cn(ACTION, main && MAIN_ACTION, className)}
    >
      {icon}
      <span className={labelClassName}>{label}</span>
    </button>
  );
}

function RetryAction({ disabled, onClick, className }: { disabled?: boolean; onClick: () => void; className?: string }) {
  return <NoteAction main icon={<ArrowClockwise size={12} weight="bold" aria-hidden />} label="Retry" title="Ask the same thing again" disabled={disabled} onClick={onClick} className={className} labelClassName={ROOMY} />;
}

export function StoppedNote({ by, busy, onRetry, className }: { by?: string; busy?: boolean; onRetry?: () => void; className?: string }) {
  return (
    <div className={cn("@container/note min-w-0", className)}>
      <div className="flex min-h-6 items-center gap-x-2 text-w-xs text-w-muted motion-safe:animate-w-fade">
        <span title={by ? `Stopped by ${by}` : undefined}>Stopped</span>
        {onRetry && <RetryAction disabled={busy} onClick={onRetry} />}
      </div>
    </div>
  );
}

const OUTCOME_TEXT = { ok: "text-w-text2", quiet: "text-w-text2", warn: "text-w-warn", danger: "text-w-danger" } as const;

export function OutcomeLine({ outcome, hint, caret }: { outcome: ReplyOutcome; hint?: string | null; caret?: ReactNode }) {
  const said = outcome.hint ?? hint;
  const cut = outcome.label.lastIndexOf(" ") + 1;
  return (
    <span className="block min-w-0 text-left text-w-xs motion-safe:animate-w-fade @lg/think:flex @lg/think:items-start @lg/think:gap-x-1.5">
      <span className={cn("block font-medium @lg/think:shrink-0", OUTCOME_TEXT[outcome.tone])}>
        {outcome.label.slice(0, cut)}
        <span className="whitespace-nowrap">
          {outcome.label.slice(cut)}
          {caret && <span className="ml-2 inline-flex h-[1lh] items-center align-top @lg/think:hidden">{caret}</span>}
        </span>
      </span>
      {said && (
        <span title={said} className="line-clamp-2 min-w-0 wrap-break-word font-normal text-w-muted @lg/think:max-w-[34rem]">
          <span aria-hidden className="mr-1.5 hidden @lg/think:inline">·</span>
          {said}
        </span>
      )}
      {caret && <span className="ml-0.5 hidden h-[1lh] items-center @lg/think:flex">{caret}</span>}
    </span>
  );
}

export function OutcomeNote({ outcome, hint, onRetry, className }: { outcome: ReplyOutcome; hint?: string | null; onRetry?: () => void; className?: string }) {
  const said = outcome.hint ?? hint;
  return (
    <div role="status" className={cn("@container/note min-w-0", className)}>
      <div className="flex min-h-6 flex-wrap items-center gap-x-2 text-w-xs motion-safe:animate-w-fade @lg/note:flex-nowrap">
        <span className={cn("min-w-0 font-medium @lg/note:max-w-none @lg/note:shrink-0", onRetry && "max-w-[calc(100%-2.75rem)] @2xs/note:max-w-[calc(100%-5.5rem)]", OUTCOME_TEXT[outcome.tone])}>{outcome.label}</span>
        {onRetry && <RetryAction onClick={onRetry} className="@lg/note:order-last" />}
        {said && (
          <span title={said} className="line-clamp-2 min-w-0 basis-full wrap-break-word text-w-muted @lg/note:-ml-0.5 @lg/note:basis-auto">
            <span aria-hidden className="mr-1.5 hidden @lg/note:inline">·</span>
            {said}
          </span>
        )}
      </div>
    </div>
  );
}

export function QueuedNote({ busy, onSendNow, onEdit, onRemove }: { busy?: boolean; onSendNow?: () => void; onEdit: () => void; onRemove?: () => void }) {
  return (
    <div className="@container/note w-full">
      <div className="mt-0.5 flex min-h-6 items-center justify-end gap-x-1 text-w-xs text-w-muted motion-safe:animate-w-fade">
        <span title="Sends after this reply" className="mr-1">Queued</span>
        {onSendNow && <NoteAction main icon={<ArrowUp size={12} weight="bold" aria-hidden />} label="Send now" title="Stop the reply and answer this now" disabled={busy} onClick={onSendNow} labelClassName={ROOMY} />}
        <NoteAction icon={<PencilSimple size={12} weight="bold" aria-hidden />} label="Edit" disabled={busy} onClick={onEdit} labelClassName={ROOMY} />
        {onRemove && <NoteAction icon={<Trash size={12} weight="bold" aria-hidden />} label="Remove" disabled={busy} onClick={onRemove} labelClassName={ROOMY} />}
      </div>
    </div>
  );
}

export function MidReplyHint({ open, busy, onStopAndSend }: { open: boolean; busy: boolean; onStopAndSend?: () => void }) {
  return (
    <CollapsibleContent open={open}>
      <div className="@container/note">
        <div className="flex min-h-9 items-center gap-x-1 border-b border-w-line bg-w-sand/25 py-1 pl-3 pr-1.5 text-w-xs text-w-muted">
          <span className="mr-auto min-w-0 truncate">Sends after this reply</span>
          {onStopAndSend && <NoteAction main keepFocus icon={<ArrowUp size={12} weight="bold" aria-hidden />} label="Send now" title="Stop the reply and send this now" disabled={busy} onClick={onStopAndSend} labelClassName={ROOMY} />}
        </div>
      </div>
    </CollapsibleContent>
  );
}
