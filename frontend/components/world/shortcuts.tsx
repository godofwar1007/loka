"use client";

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ArrowCounterClockwise, Keyboard, X } from "@phosphor-icons/react";
import { motion } from "motion/react";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { cn } from "@/lib/utils";
import { MODAL, SCRIM } from "./styles";
import { Keys, isMac } from "./keycap";
import { BTN_SECONDARY_SM, FOCUS } from "./styles";
import { SHORTCUTS_EVENT, SHORTCUTS_KEY, SHORTCUT_ACTIONS, bindingConflict, comboFromEvent, comboKeys, currentBindings, forgetBindings, saveBindings, type ShortcutBindings, type ShortcutId } from "@/lib/shortcuts";
import { CLOSE_BTN } from "./settings-shell";
import { keyProfile, terminalShortcutRows } from "@/lib/terminal-keys";
import { isDesktopApp } from "@/lib/desktop";

export const SHORTCUTS: [string | string[], string][] = [
  [["⌘/Ctrl", "K"], "Search agents, messages and commands"],
  [["⌘/Ctrl", "1-9"], "Open a recent conversation"],
  [["⌘/Ctrl", "F"], "Find in the open window (Enter for next)"],
  [["Alt", "↑", "↓"], "Previous or next chat (add Shift for the next unread)"],
  ["↑", "Edit your last channel message (empty message box)"],
  [["⌘/Ctrl", "+", "-"], "Bigger or smaller text (⌘/Ctrl 0 resets)"],
  ["?", "Show these shortcuts"],
  [["W", "A", "S", "D"], "Walk (or the arrow keys, hold Shift to run)"],
  ["E", "Talk to whoever you face"],
  [["V"], "Hold to dictate to the open or nearest agent"],
  [["Ctrl", "V"], "Hold anywhere to type what you say (Alt V on Windows and Linux)"],
  ["Q", "Tasks"],
  ["G", "Agents and teams"],
  ["C", "Chat"],
  ["K", "Quick chat with an agent"],
  ["H", "Session history"],
  ["O", "Folders: work with an agent in a folder"],
  ["L", "Lists"],
  ["R", "Pages"],
  ["B", "Workspaces"],
  ["M", "Map"],
  ["T", "Terminal"],
  ["N", "Notifications"],
  ["P", "Your main agent"],
  ["Y", "Settings"],
  ["Esc", "Close a window"],
];

function subscribe(notify: () => void) {
  const onStorage = (e: StorageEvent) => {
    if (e.key !== null && !e.key.endsWith(SHORTCUTS_KEY)) return;
    forgetBindings();
    notify();
  };
  window.addEventListener(SHORTCUTS_EVENT, notify);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(SHORTCUTS_EVENT, notify);
    window.removeEventListener("storage", onStorage);
  };
}

export function useShortcutBindings(): ShortcutBindings | null {
  return useSyncExternalStore(subscribe, currentBindings, () => null);
}

function tabRows(bindings: ShortcutBindings | null): [string[], string][] {
  const mac = isMac();
  return SHORTCUT_ACTIONS.map((action) => [comboKeys(bindings?.[action.id] ?? action.combo, mac), action.label]);
}

function ShortcutRow({ id, label, bindings }: { id: ShortcutId; label: string; bindings: ShortcutBindings }) {
  const [recording, setRecording] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const action = SHORTCUT_ACTIONS.find((item) => item.id === id)!;
  const mac = isMac();
  const custom = bindings[id] !== action.combo;
  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === "Escape") {
        setRecording(false);
        setProblem(null);
        return;
      }
      const combo = comboFromEvent(e, mac);
      if (!combo) {
        if (!["Meta", "Control", "Alt", "Shift"].includes(e.key)) setProblem(`Hold ${mac ? "⌘ or ⌥" : "Ctrl or Alt"} with the key.`);
        return;
      }
      const clash = bindingConflict(bindings, id, combo);
      if (clash) {
        setProblem(clash);
        return;
      }
      saveBindings({ ...bindings, [id]: combo });
      setProblem(null);
      setRecording(false);
    };
    const stop = (e: PointerEvent) => {
      if (buttonRef.current?.contains(e.target as Node)) return;
      setRecording(false);
      setProblem(null);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("pointerdown", stop, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("pointerdown", stop, true);
    };
  }, [recording, bindings, id, mac]);
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 px-4 py-2.5">
      <span className="min-w-0 flex-1 text-w-sm text-w-text">{label}</span>
      <span className="flex items-center gap-1.5">
        <button
          ref={buttonRef}
          type="button"
          aria-label={recording ? `Press the new keys for ${label.toLowerCase()}. Esc cancels` : `Change the keys for ${label.toLowerCase()}`}
          aria-pressed={recording}
          title={recording ? "Press the new keys. Esc cancels" : "Click to change"}
          onClick={() => {
            setProblem(null);
            setRecording((on) => !on);
          }}
          className={cn("inline-flex h-8 min-w-22 items-center justify-center rounded-lg border-2 px-1.5 transition-colors duration-150", FOCUS, recording ? "border-w-teal bg-w-aqua" : "border-transparent hover:border-w-line2 hover:bg-w-paper")}
        >
          {recording ? <span className="px-1 text-w-xs font-semibold text-w-link">Press keys</span> : <Keys keys={comboKeys(bindings[id], mac)} />}
        </button>
        {custom && !recording && (
          <button type="button" onClick={() => saveBindings({ ...bindings, [id]: action.combo })} aria-label={`Reset ${label.toLowerCase()} to ${comboKeys(action.combo, mac).join(" ")}`} title={`Reset to ${comboKeys(action.combo, mac).join(" ")}`} className={cn(BTN_SECONDARY_SM, "w-8 px-0!")}>
            <ArrowCounterClockwise size={13} weight="bold" />
          </button>
        )}
      </span>
      {problem && (
        <p role="alert" className="w-full text-right text-w-xs text-w-danger motion-safe:animate-w-fade">
          {problem}
        </p>
      )}
    </div>
  );
}

function TabShortcuts() {
  const bindings = useShortcutBindings();
  return (
    <section className="space-y-2">
      <h3 className="px-1 text-w-xs font-semibold text-w-muted">Tabs and questions (click a shortcut to change it)</h3>
      <div className="divide-y-2 divide-w-line overflow-hidden rounded-xl border-2 border-w-line bg-w-card/70">
        {bindings
          ? SHORTCUT_ACTIONS.map((action) => <ShortcutRow key={action.id} id={action.id} label={action.label} bindings={bindings} />)
          : null}
      </div>
    </section>
  );
}

function KeyRows({ rows }: { rows: [string | string[], string][] }) {
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-w-sm">
      {rows.map(([k, v]) => (
        <div key={v} className="contents">
          <dt>
            <Keys keys={Array.isArray(k) ? k : [k]} className="shrink-0" />
          </dt>
          <dd className="text-w-text2">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function ShortcutList({ className }: { className?: string }) {
  const bindings = useShortcutBindings();
  return (
    <div className={cn("flex flex-col gap-3", className)}>
      <KeyRows rows={SHORTCUTS} />
      <div className="flex flex-col gap-1.5">
        <h3 className="text-w-xs font-semibold text-w-muted">Tabs and questions (change these in Settings)</h3>
        <KeyRows rows={tabRows(bindings)} />
      </div>
      <div className="flex flex-col gap-1.5">
        <h3 className="text-w-xs font-semibold text-w-muted">In the terminal</h3>
        <KeyRows rows={[...terminalShortcutRows(keyProfile(isDesktopApp())), ["Esc", "Close the terminal window (asks while shells run)"]]} />
      </div>
    </div>
  );
}

const GROUPS: { title: string; from: number; to: number }[] = [
  { title: "Everywhere", from: 0, to: 7 },
  { title: "In the town", from: 7, to: 10 },
  { title: "Open a view", from: 10, to: SHORTCUTS.length },
];

function GroupCard({ title, rows }: { title: string; rows: [string | string[], string][] }) {
  return (
    <section className="space-y-2">
      <h3 className="px-1 text-w-xs font-semibold text-w-muted">{title}</h3>
      <div className="divide-y-2 divide-w-line overflow-hidden rounded-xl border-2 border-w-line bg-w-card/70">
        {rows.map(([k, v]) => (
          <div key={v} className="flex items-center gap-4 px-4 py-2.5">
            <span className="min-w-0 flex-1 text-w-sm text-w-text">{v}</span>
            <Keys keys={Array.isArray(k) ? k : [k]} className="shrink-0" />
          </div>
        ))}
      </div>
    </section>
  );
}

export function ShortcutGroups() {
  const [everywhere, town, openView] = GROUPS;
  return (
    <div className="@container">
      <div className="grid items-start gap-6 @3xl:grid-cols-2">
        <div className="flex min-w-0 flex-col gap-6">
          <TabShortcuts />
          <GroupCard title={openView.title} rows={SHORTCUTS.slice(openView.from, openView.to)} />
        </div>
        <div className="flex min-w-0 flex-col gap-6">
          <GroupCard title={everywhere.title} rows={SHORTCUTS.slice(everywhere.from, everywhere.to)} />
          <GroupCard title={town.title} rows={SHORTCUTS.slice(town.from, town.to)} />
          <GroupCard title="In the terminal" rows={[...terminalShortcutRows(keyProfile(isDesktopApp())), ["Esc", "Close the terminal window (asks while shells run)"]]} />
        </div>
      </div>
    </div>
  );
}

export function ShortcutSheet({ onClose }: { onClose: () => void }) {
  const closeRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    closeRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" && e.key !== "?") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      previous?.focus();
    };
  }, [onClose]);
  return (
    <motion.div {...SCRIM_MOTION} className={cn(SCRIM, "z-80")} onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <motion.div
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label="Keyboard shortcuts"
        className={cn(MODAL, "flex max-h-[85vh] max-w-md flex-col overflow-hidden")}
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
            <Keyboard size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-w-lg font-semibold leading-tight text-w-strong">Keyboard shortcuts</h2>
            <p className="mt-0.5 text-w-xs text-w-muted">Navigate and trigger actions from anywhere.</p>
          </div>
          <button ref={closeRef} type="button" onClick={onClose} aria-label="Close" className={CLOSE_BTN}>
            <X size={16} weight="bold" />
          </button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <ShortcutList />
        </div>
        <div className="shrink-0 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3">
          <p className="text-w-xs text-w-muted">Letter keys work when you are not typing in a field.</p>
        </div>
      </motion.div>
    </motion.div>
  );
}
