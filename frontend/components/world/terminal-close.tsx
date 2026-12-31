"use client";

import { useCallback, useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { ArrowLineDown, TerminalWindow, XSquare } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { closeChoiceKey, loadCloseChoice, saveCloseChoice, type CloseChoice, type ClosePlan } from "@/lib/terminal-close";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { BTN_SECONDARY, FOCUS, MODAL, SCRIM } from "./styles";
import { Checkbox } from "./controls";
import { CloseButton } from "./settings-shell";

const choiceListeners = new Set<() => void>();

function watchChoice(listener: () => void): () => void {
  choiceListeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    choiceListeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}

export function useCloseChoice(userId: string | null): [CloseChoice, (next: CloseChoice) => void] {
  const key = closeChoiceKey(userId);
  const choice = useSyncExternalStore(
    watchChoice,
    () => loadCloseChoice(window.localStorage, key),
    () => "ask" as const,
  );
  const setChoice = useCallback(
    (next: CloseChoice) => {
      saveCloseChoice(window.localStorage, key, next);
      for (const listener of choiceListeners) listener();
    },
    [key],
  );
  return [choice, setChoice];
}

export type ClosePick = { choice: Exclude<CloseChoice, "ask">; remember: boolean };

const CHOICE_BTN = cn(
  "group flex w-full items-start gap-3 rounded-xl border-2 px-3.5 py-3 text-left transition-[transform,translate,border-color,background-color,box-shadow] duration-150 ease-w-press active:translate-y-0.5 motion-reduce:translate-none motion-reduce:transition-colors",
  FOCUS,
);

const FOCUSABLE = "button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex='-1'])";

function shown(el: Element | null): el is HTMLElement {
  return el instanceof HTMLElement && el.isConnected && el.getClientRects().length > 0;
}

function CloseDialog({ plan, onPick, onCancel }: { plan: ClosePlan; onPick: (pick: ClosePick) => void; onCancel: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const minimize = useRef<HTMLButtonElement>(null);
  const [remember, setRemember] = useState(false);
  const rememberRef = useRef(remember);
  rememberRef.current = remember;
  const settled = useRef(false);
  const [closing, setClosing] = useState(false);
  const settle = () => {
    if (settled.current) return false;
    settled.current = true;
    setClosing(true);
    return true;
  };
  const pick = (next: ClosePick) => {
    if (settle()) onPick(next);
  };
  const cancel = () => {
    if (settle()) onCancel();
  };
  const handlers = useRef({ pick, cancel });
  handlers.current = { pick, cancel };
  const titleId = useId();
  const textId = useId();
  const one = plan.count === 1;

  useEffect(() => {
    const previous = document.activeElement;
    const root = box.current;
    minimize.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (!root || settled.current) return;
      e.stopImmediatePropagation();
      if (e.key === "Escape") {
        e.preventDefault();
        handlers.current.cancel();
        return;
      }
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (e.key === "Enter" && !e.isComposing && !(target?.tagName === "BUTTON" && root.contains(target))) {
        e.preventDefault();
        handlers.current.pick({ choice: "minimize", remember: rememberRef.current });
        return;
      }
      if (e.key !== "Tab") return;
      const stops = Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(shown);
      if (!stops.length) return;
      const at = stops.indexOf(document.activeElement as HTMLElement);
      const next = e.shiftKey ? (at <= 0 ? stops.length - 1 : at - 1) : at === stops.length - 1 || at < 0 ? 0 : at + 1;
      e.preventDefault();
      stops[next].focus();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      const now = document.activeElement;
      const ours = !now || now === document.body || !!root?.contains(now);
      if (ours && shown(previous)) previous.focus();
    };
  }, []);

  return (
    <motion.div {...SCRIM_MOTION} className={cn(SCRIM, "z-90", closing && "pointer-events-none")} onPointerDown={(e) => e.target === e.currentTarget && cancel()}>
      <motion.div ref={box} {...MODAL_MOTION} role="dialog" aria-modal="true" aria-labelledby={titleId} aria-describedby={textId} className={cn(MODAL, "flex max-w-md flex-col overflow-hidden")}>
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
            <TerminalWindow size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 id={titleId} className="text-balance text-w-lg font-semibold leading-tight text-w-strong">
              Close terminal?
            </h2>
            <p id={textId} className="mt-0.5 text-pretty text-w-xs leading-relaxed text-w-muted">
              {plan.where} {one ? "is" : "are"} still running.
            </p>
          </div>
          <CloseButton onClose={cancel} />
        </header>
        <div className="flex flex-col gap-2.5 p-5">
          <button
            ref={minimize}
            type="button"
            aria-keyshortcuts="Enter"
            onClick={() => pick({ choice: "minimize", remember })}
            className={cn(CHOICE_BTN, "border-w-ink bg-w-action/14 text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))] hover:bg-w-action/22 active:shadow-none")}
          >
            <span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-action text-w-onaction shadow-[0_1.5px_0_rgb(var(--w-ink))]">
              <ArrowLineDown size={15} weight="bold" />
            </span>
            <span className="flex min-w-0 flex-1 flex-col gap-0.5 pt-0.5">
              <span className="text-w-sm font-semibold leading-snug text-w-strong">Minimize</span>
              <span className="text-pretty text-w-xs leading-relaxed text-w-text2">
                {one ? "Keep it running in the background. It comes back right where you left off." : "Keep them running in the background. They come back right where you left off."}
              </span>
            </span>
          </button>
          <button
            type="button"
            onClick={() => pick({ choice: "close_all", remember })}
            className={cn(CHOICE_BTN, "border-w-line2 bg-w-card/85 text-w-text shadow-[0_2px_0_rgb(var(--w-line2))] hover:border-w-danger/70 hover:bg-w-rose/65 hover:shadow-[0_2px_0_rgb(var(--w-danger)/0.35)] active:shadow-none")}
          >
            <span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-lg border border-w-danger/45 bg-w-rose text-w-danger">
              <XSquare size={15} weight="bold" />
            </span>
            <span className="flex min-w-0 flex-1 flex-col gap-0.5 pt-0.5">
              <span className="text-w-sm font-semibold leading-snug text-w-danger">Close all</span>
              <span className="text-pretty text-w-xs leading-relaxed text-w-muted">Ends {plan.where}.</span>
            </span>
          </button>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
          <label className="flex min-w-0 cursor-pointer items-start gap-2.5 text-w-xs text-w-text">
            <Checkbox checked={remember} onChange={(e) => setRemember(e.target.checked)} className="mt-0.5" />
            <span className="flex min-w-0 flex-col">
              <span className="font-medium text-w-strong">Don&apos;t ask again</span>
              <span className="text-w-2xs text-w-muted">You can change this later in Settings</span>
            </span>
          </label>
          <button type="button" onClick={cancel} className={BTN_SECONDARY}>
            Cancel
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

export type CloseAsk = { id: number; plan: ClosePlan };

export function TerminalCloseDialog({ ask, onPick, onCancel }: { ask: CloseAsk | null; onPick: (pick: ClosePick) => void; onCancel: () => void }) {
  if (typeof document === "undefined") return null;
  return createPortal(
    <MotionConfig reducedMotion="user">
      <AnimatePresence>{ask && <CloseDialog key={ask.id} plan={ask.plan} onPick={onPick} onCancel={onCancel} />}</AnimatePresence>
    </MotionConfig>,
    document.body,
  );
}
