"use client";

import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useQueryClient } from "@tanstack/react-query";
import { Warning } from "@phosphor-icons/react";
import { isDesktopApp, desktopApi } from "@/lib/desktop";
import { SOLO } from "@/lib/edition";
import {
  FACTORY_RESET_CONNECTIONS_LABEL,
  FACTORY_RESET_KEPT,
  FACTORY_RESET_WIPED,
  FACTORY_RESET_WORD,
  canConfirmFactoryReset,
  clearClientCachesForReset,
  factoryResetWorkspace,
  initialFactoryResetState,
  markLocalFactoryResetInFlight,
} from "@/lib/factory-reset";
import { CloseButton, SettingsCard } from "./settings-shell";
import { BTN_DANGER, BTN_SECONDARY_SM, INPUT } from "./styles";
import { Shimmer } from "./work-ui";
import { Checkbox } from "./controls";

export function FactoryResetSection() {
  const queryClient = useQueryClient();
  const [state, setState] = useState(initialFactoryResetState);

  const ready = canConfirmFactoryReset(state.typed, state.busy);

  const closeModal = () => {
    if (state.busy) return;
    setState(initialFactoryResetState());
  };

  useEffect(() => {
    if (!state.open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !state.busy) {
        e.preventDefault();
        setState(initialFactoryResetState());
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [state.open, state.busy]);

  const confirm = async () => {
    if (!ready) return;
    setState((prev) => ({ ...prev, busy: true, error: null }));
    markLocalFactoryResetInFlight(true);
    try {
      await factoryResetWorkspace(state.wipeConnectionsAndKeys);
      if (isDesktopApp()) {
        try {
          await desktopApi.factoryResetLocal(state.wipeConnectionsAndKeys);
        } catch {}
      }
      await clearClientCachesForReset(queryClient);
      window.location.replace("/app");
    } catch (e) {
      markLocalFactoryResetInFlight(false);
      setState((prev) => ({
        ...prev,
        busy: false,
        error: e instanceof Error ? e.message : "Could not reset this workspace. Try again.",
      }));
    }
  };

  const modal =
    state.open && typeof document !== "undefined"
      ? createPortal(
          <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-w-backdrop p-4"
            onClick={(e) => {
              if (e.target === e.currentTarget) closeModal();
            }}
          >
            <div
              role="dialog"
              aria-modal="true"
              aria-labelledby="factory-reset-dialog-title"
              className="w-full max-w-lg rounded-2xl border-2 border-w-danger/40 bg-w-card p-5 text-w-text shadow-2xl"
            >
              <div className="flex items-start justify-between gap-3">
                <div className="flex items-center gap-2.5">
                  <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-w-danger-bg text-w-danger">
                    <Warning className="h-5 w-5" weight="bold" aria-hidden="true" />
                  </span>
                  <div>
                    <h2 id="factory-reset-dialog-title" className="text-w-base font-bold text-w-strong">
                      Factory reset this workspace
                    </h2>
                    <p className="text-w-xs text-w-text2">This cannot be undone.</p>
                  </div>
                </div>
                <CloseButton onClose={closeModal} label="Close factory reset dialog" />
              </div>

              <div className="mt-4 space-y-3 text-w-xs">
                <div className="rounded-xl border border-w-line bg-w-bg p-3">
                  <p className="font-semibold text-w-strong">Gets wiped</p>
                  <ul className="mt-1.5 list-disc space-y-1 pl-4 text-w-text2">
                    {FACTORY_RESET_WIPED.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                </div>

                <div className="rounded-xl border border-w-line bg-w-bg p-3">
                  <p className="font-semibold text-w-strong">Stays intact</p>
                  <ul className="mt-1.5 list-disc space-y-1 pl-4 text-w-text2">
                    {FACTORY_RESET_KEPT.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                </div>

                <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-w-line bg-w-bg p-3 text-w-text">
                  <Checkbox tone="danger"
                    checked={state.wipeConnectionsAndKeys}
                    disabled={state.busy}
                    onChange={(e) => setState((prev) => ({ ...prev, wipeConnectionsAndKeys: e.target.checked }))}
                    className="mt-0.5"
 />
                  <span className="leading-snug">{FACTORY_RESET_CONNECTIONS_LABEL}</span>
                </label>

                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    void confirm();
                  }}
                  className="space-y-3 pt-1"
                >
                  <div>
                    <label htmlFor="factory-reset-confirm" className="block text-w-xs font-medium text-w-text2">
                      Type <span className="font-mono font-bold text-w-strong">{FACTORY_RESET_WORD}</span> to confirm
                    </label>
                    <input
                      id="factory-reset-confirm"
                      type="text"
                      value={state.typed}
                      autoComplete="off"
                      autoCapitalize="characters"
                      spellCheck={false}
                      autoFocus
                      disabled={state.busy}
                      aria-invalid={!!state.error}
                      aria-describedby={state.error ? "factory-reset-error" : undefined}
                      onChange={(e) => setState((prev) => ({ ...prev, typed: e.target.value }))}
                      className={`${INPUT} mt-1.5 w-full`}
                      placeholder={FACTORY_RESET_WORD}
                    />
                  </div>

                  {state.error && (
                    <p id="factory-reset-error" role="alert" className="text-w-xs text-w-danger">
                      {state.error}
                    </p>
                  )}

                  <div className="flex flex-wrap justify-end gap-2 pt-1">
                    <button type="button" disabled={state.busy} onClick={closeModal} className={BTN_SECONDARY_SM}>
                      Cancel
                    </button>
                    <button type="submit" disabled={!ready} className={BTN_DANGER}>
                      {state.busy ? <Shimmer>Resetting</Shimmer> : "Factory reset"}
                    </button>
                  </div>
                </form>
              </div>
            </div>
          </div>,
          document.body,
        )
      : null;

  return (
    <div id="world-factory-reset">
      <SettingsCard className="space-y-4 border-w-danger/30">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 space-y-1">
            <p className="text-w-sm text-w-text2">
              Wipes all agents, chats, tasks, pages, rules, schedules and files in this workspace and restarts onboarding from scratch. {SOLO ? "Your profile and this Mac stay connected." : "Your login and billing stay intact."}
            </p>
          </div>
          <button
            type="button"
            onClick={() => setState({ ...initialFactoryResetState(), open: true })}
            className={BTN_DANGER}
          >
            Factory reset
          </button>
        </div>
      </SettingsCard>
      {modal}
    </div>
  );
}
