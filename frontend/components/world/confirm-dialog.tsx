"use client";

import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { Question, WarningCircle } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { CloseButton } from "./settings-shell";
import { BTN_DANGER, BTN_PRIMARY, BTN_SECONDARY, MODAL, SCRIM } from "./styles";

export type ConfirmRequest = {
  title: string;
  body?: ReactNode;
  confirm: string;
  cancel?: string;
  danger?: boolean;
  onConfirm: () => void;
};

function Dialog({ request, onDone }: { request: ConfirmRequest; onDone: () => void }) {
  const keep = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const bodyId = useId();
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    keep.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onDone();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      if (previous?.isConnected) previous.focus({ preventScroll: true });
    };
  }, [onDone]);
  const Glyph = request.danger ? WarningCircle : Question;
  return (
    <motion.div {...SCRIM_MOTION} className={cn(SCRIM, "z-160")} onPointerDown={(e) => e.target === e.currentTarget && onDone()}>
      <motion.div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={request.body ? bodyId : undefined}
        {...MODAL_MOTION}
        className={cn(MODAL, "flex max-w-md origin-bottom flex-col overflow-hidden")}
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span
            aria-hidden
            className={cn(
              "grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink shadow-[0_2px_0_rgb(var(--w-ink))]",
              request.danger ? "bg-w-rose text-w-danger" : "bg-w-aqua text-w-link",
            )}
          >
            <Glyph size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1 pt-0.5">
            <h2 id={titleId} className="text-balance text-w-lg font-semibold leading-tight text-w-strong">{request.title}</h2>
            {request.body && <div id={bodyId} className="mt-1 text-pretty text-w-sm leading-relaxed text-w-text2">{request.body}</div>}
          </div>
          <CloseButton onClose={onDone} />
        </header>
        <div className="flex flex-wrap items-center justify-end gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
          <button ref={keep} type="button" onClick={onDone} className={BTN_SECONDARY}>
            {request.cancel ?? "Cancel"}
          </button>
          <button
            type="button"
            onClick={() => {
              request.onConfirm();
              onDone();
            }}
            className={request.danger ? BTN_DANGER : BTN_PRIMARY}
          >
            {request.confirm}
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

export function ConfirmDialog({ request, onDone }: { request: ConfirmRequest | null; onDone: () => void }) {
  if (typeof document === "undefined") return null;
  return createPortal(<AnimatePresence>{request && <Dialog key={request.title} request={request} onDone={onDone} />}</AnimatePresence>, document.body);
}

type PendingConfirm = { text: string; action: string; danger: boolean; resolve: (ok: boolean) => void };
let showConfirm: ((next: PendingConfirm) => void) | null = null;

export function confirmAction(text: string, { action = "Continue", danger = false }: { action?: string; danger?: boolean } = {}): Promise<boolean> {
  return new Promise((resolve) => {
    if (!showConfirm) {
      resolve(window.confirm(text));
      return;
    }
    showConfirm({ text, action, danger, resolve });
  });
}

export function ConfirmHost() {
  const [open, setOpen] = useState<PendingConfirm | null>(null);
  const pending = useRef<PendingConfirm | null>(null);
  const settle = useCallback((ok: boolean) => {
    pending.current?.resolve(ok);
    pending.current = null;
    setOpen(null);
  }, []);
  const dismiss = useCallback(() => settle(false), [settle]);
  useEffect(() => {
    showConfirm = (next) => {
      pending.current?.resolve(false);
      pending.current = next;
      setOpen(next);
    };
    return () => {
      showConfirm = null;
      pending.current?.resolve(false);
    };
  }, []);
  const cut = open ? open.text.search(/[?.]\s/) : -1;
  const request = open && {
    title: cut > 0 ? open.text.slice(0, cut + 1) : open.text,
    body: cut > 0 ? open.text.slice(cut + 2) : undefined,
    confirm: open.action,
    danger: open.danger,
    onConfirm: () => settle(true),
  };
  return <ConfirmDialog request={request} onDone={dismiss} />;
}
