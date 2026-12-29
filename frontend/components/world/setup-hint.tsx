"use client";

import { useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { ArrowClockwise, ArrowRight, Check, CheckCircle, Copy, LinkSimple, Play, Prohibit, Terminal, Wrench } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { desktopApi, isDesktopApp } from "@/lib/desktop";
import { requestT3Pair } from "@/lib/t3-devices";
import { worldApi, type FeatureKey, type FeatureReadiness, type Readiness, type SetupAction, type SetupFix } from "@/lib/world";
import { BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY_SM, CHAT_CARD, CHAT_CARD_ACTIONS, CHAT_CARD_ICON, CHAT_CARD_TEXT, CHAT_CARD_TITLE, FOCUS } from "./styles";
import { OPEN_TERMINAL_EVENT, RunCommandContext } from "./run-command";
import { Loaded, SettingsCard } from "./settings-shell";
import { Shimmer } from "./shimmer";

const FRESH_MS = 15_000;
export const SETUP_EVENT = "world-setup";

let cached: { at: number; value: Readiness } | null = null;
let inflight: Promise<Readiness> | null = null;
const listeners = new Set<(value: Readiness) => void>();

function load(force = false): Promise<Readiness> {
  if (!force && cached && Date.now() - cached.at < FRESH_MS) return Promise.resolve(cached.value);
  if (inflight) return inflight;
  inflight = worldApi
    .readiness()
    .then((value) => {
      cached = { at: Date.now(), value };
      listeners.forEach((listener) => listener(value));
      return value;
    })
    .finally(() => {
      inflight = null;
    });
  return inflight;
}

export function refreshReadiness() {
  void load(true).catch(() => {});
}

export function useReadinessLoad() {
  const [value, setValue] = useState<Readiness | null>(cached?.value ?? null);
  const [failed, setFailed] = useState(false);
  const fetchIt = useCallback((force: boolean) => {
    setFailed(false);
    return load(force)
      .then(setValue)
      .catch(() => setFailed(true));
  }, []);
  useEffect(() => {
    listeners.add(setValue);
    void fetchIt(false);
    return () => {
      listeners.delete(setValue);
    };
  }, [fetchIt]);
  return { value, failed, retry: () => fetchIt(true) };
}

export function useReadiness(): Readiness | null {
  const [value, setValue] = useState<Readiness | null>(cached?.value ?? null);
  useEffect(() => {
    listeners.add(setValue);
    load().then(setValue).catch(() => {});
    return () => {
      listeners.delete(setValue);
    };
  }, []);
  return value;
}

export function useFeature(key: FeatureKey): FeatureReadiness | null {
  return useReadiness()?.features.find((f) => f.key === key) ?? null;
}

export function requestSetup(action: SetupAction) {
  window.dispatchEvent(new CustomEvent<SetupAction>(SETUP_EVENT, { detail: action }));
}

const ACTION_LABEL: Record<SetupAction, string> = {
  devices: "Open devices",
  keys: "Open environment",
  github: "Open GitHub",
  storage: "Open storage",
  connections: "Open connections",
};

export function SetupHint({
  feature,
  tone = "paper",
  compact = false,
  onAction,
  className,
}: {
  feature: FeatureReadiness;
  tone?: "paper" | "dark";
  compact?: boolean;
  onAction?: () => void;
  className?: string;
}) {
  if (feature.state === "ready") return null;
  const dark = tone === "dark";
  const unavailable = feature.state === "unavailable";
  const action = feature.state === "needs_setup" ? feature.action : null;
  const Icon = unavailable ? Prohibit : Wrench;

  if (compact) {
    return (
      <div
        role="note"
        className={cn(
          "flex flex-wrap items-center gap-3 rounded-xl border p-3 text-left motion-safe:animate-w-view-in",
          dark ? "border-w-term-line bg-w-term-bar text-w-term-text" : "border-w-line2 bg-w-card/85 text-w-text",
          className,
        )}
      >
        <span
          aria-hidden
          className={cn(
            "grid size-8 shrink-0 place-items-center rounded-lg border-2 border-w-ink shadow-[0_2px_0_rgb(var(--w-ink))]",
            dark
              ? unavailable
                ? "bg-w-term-raise text-w-term-dim"
                : "bg-w-term-raise text-w-crown"
              : unavailable
                ? "bg-w-sand text-w-muted"
                : "bg-w-lemon text-w-warn",
          )}
        >
          <Icon size={15} weight="duotone" />
        </span>
        <div className="min-w-0 flex-1 basis-44">
          <p className={cn("text-w-sm font-semibold leading-snug", dark ? "text-w-term-text" : "text-w-strong")}>
            {unavailable ? `${feature.label} is not available here` : `${feature.label} needs setup`}
          </p>
          <p className={cn("mt-0.5 text-pretty wrap-break-word text-w-xs leading-relaxed", dark ? "text-w-term-dim" : "text-w-muted")}>
            {feature.reason}
            {feature.step ? ` ${feature.step}` : ""}
          </p>
        </div>
        {action && (
          <button
            type="button"
            onClick={() => {
              onAction?.();
              requestSetup(action);
            }}
            className={cn(BTN_PRIMARY_SM, "shrink-0")}
          >
            {ACTION_LABEL[action]}
            <ArrowRight size={12} weight="bold" />
          </button>
        )}
      </div>
    );
  }

  return (
    <div
      role="note"
      className={cn(
        "@container/setup w-full overflow-hidden rounded-xl border text-left motion-safe:animate-w-view-in",
        dark
          ? "border-w-term-line bg-w-term-bar text-w-term-text shadow-[0_18px_44px_-20px_rgb(0_0_0/0.65)]"
          : "border-w-line2 bg-w-card/85 text-w-text shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)]",
        className,
      )}
    >
      <div className="flex items-start gap-3.5 p-4 @sm/setup:p-5">
        <span
          aria-hidden
          className={cn(
            "grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink shadow-[0_2px_0_rgb(var(--w-ink))]",
            dark
              ? unavailable
                ? "bg-w-term-raise text-w-term-dim"
                : "bg-w-term-raise text-w-crown"
              : unavailable
                ? "bg-w-sand text-w-muted"
                : "bg-w-lemon text-w-warn",
          )}
        >
          <Icon size={19} weight="duotone" />
        </span>
        <div className="min-w-0 flex-1 space-y-1.5">
          <h3 className={cn("text-balance text-w-base font-semibold leading-snug", dark ? "text-w-term-text" : "text-w-strong")}>
            {unavailable ? `${feature.label} is not available here` : `${feature.label} needs setup`}
          </h3>
          <p className={cn("text-pretty wrap-break-word text-w-sm leading-relaxed", dark ? "text-w-term-dim" : "text-w-text2")}>
            {feature.reason}
          </p>
          {feature.step && (
            <p className={cn("text-pretty wrap-break-word text-w-xs leading-relaxed", dark ? "text-w-term-text/85" : "text-w-muted")}>
              {feature.step}
            </p>
          )}
        </div>
      </div>
      {action && (
        <div
          className={cn(
            "flex flex-wrap items-center justify-end gap-2 border-t px-4 py-3 @sm/setup:px-5",
            dark ? "border-w-term-line/80 bg-w-term-raise/45" : "border-w-line bg-w-sand/30",
          )}
        >
          <button
            type="button"
            onClick={() => {
              onAction?.();
              requestSetup(action);
            }}
            className={BTN_PRIMARY}
          >
            {ACTION_LABEL[action]}
            <ArrowRight size={14} weight="bold" />
          </button>
        </div>
      )}
    </div>
  );
}

const LOCAL_FEATURES = new Set<string>(["devices", "terminal", "workshop", "browser", "slack", "live_voice", "keys", "opencode"]);

export function SetupChecklist({ onAction }: { onAction?: () => void }) {
  const { value: readiness, failed, retry } = useReadinessLoad();
  if (!readiness) return <Loaded ready={false} error={failed ? "Could not check what is set up" : null} onRetry={retry} label="Checking what is set up">{null}</Loaded>;
  const local = readiness.features.filter((f) => LOCAL_FEATURES.has(f.key));
  const ready = local.filter((f) => f.state === "ready");
  const pending = local.filter((f) => f.state === "needs_setup");
  const total = ready.length + pending.length;
  return (
    <div className="space-y-6 motion-safe:animate-w-fade">
      <div className="flex items-center gap-4 rounded-xl border-2 border-w-line bg-w-card/70 px-4 py-3.5">
        <div className="min-w-0 flex-1">
          <p className="text-w-sm font-semibold text-w-strong">{pending.length === 0 ? "Everything is set up" : `${ready.length} of ${total} ready`}</p>
          <div className="mt-2 h-1.5 overflow-hidden rounded-sm bg-w-sand">
            <div className="h-full origin-left rounded-sm bg-w-teal motion-safe:animate-w-grow-x" style={{ width: `${total ? Math.round((ready.length / total) * 100) : 100}%` }} />
          </div>
        </div>
        {readiness.clis.length > 0 && <p className="hidden shrink-0 text-right text-w-xs text-w-muted @lg:block">Coding tools online<br /><span className="font-medium text-w-text2">{readiness.clis.join(", ")}</span></p>}
      </div>
      {pending.length > 0 && (
        <SettingsCard rows>
          {pending.map((f) => {
            const action = f.action;
            return (
              <div key={f.key} className="flex items-start gap-3 px-4 py-3.5">
                <span aria-hidden className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-w-sand text-w-warn">
                  <Wrench size={16} weight="duotone" />
                </span>
                <div className="min-w-0 flex-1">
                  <p className="text-w-sm font-medium text-w-text">{f.label}</p>
                  <p className="mt-0.5 text-w-xs leading-relaxed text-w-muted">{f.reason}{f.step ? ` ${f.step}` : ""}</p>
                </div>
                {action && (
                  <button
                    type="button"
                    onClick={() => {
                      onAction?.();
                      requestSetup(action);
                    }}
                    className={cn(BTN_SECONDARY_SM, "shrink-0")}
                  >
                    {ACTION_LABEL[action]}
                    <ArrowRight size={12} weight="bold" />
                  </button>
                )}
              </div>
            );
          })}
        </SettingsCard>
      )}
      {ready.length > 0 && (
        <div className="space-y-2">
          <p className="px-1 text-w-xs font-semibold text-w-muted">Ready</p>
          <ul className="flex flex-wrap gap-1.5">
            {ready.map((f) => (
              <li key={f.key} title={f.reason} className="inline-flex items-center gap-1.5 rounded-md border-2 border-w-line bg-w-card px-2 py-1 text-w-xs font-medium text-w-text2">
                <CheckCircle size={13} weight="fill" className="text-w-teal" />
                {f.label}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

async function flip(fix: Extract<SetupFix, { kind: "switch" }>): Promise<void> {
  if (fix.setting === "github_feed") await worldApi.setGithub(true);
  else if (fix.setting === "slack_capture") await desktopApi.setSlackCapture(true);
  else if (fix.runner_id) await worldApi.setDeviceAccess(fix.runner_id, fix.setting === "app_control" ? { app_control: true } : { screen_access: true });
}

function SetupFixRow({ fix, children }: { fix: SetupFix; children?: ReactNode }) {
  const runner = useContext(RunCommandContext);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const act = async (work: () => Promise<void>, after: string) => {
    if (busy) return;
    setBusy(true);
    setProblem(null);
    try {
      await work();
      setDone(after);
      refreshReadiness();
    } catch (err) {
      setProblem(err instanceof Error && err.message ? err.message : "That did not work. Try again.");
    } finally {
      setBusy(false);
    }
  };
  const failure = problem && <span role="alert" className="mt-1.5 block text-w-xs text-w-danger">{problem}</span>;
  if (fix.kind === "switch") {
    const here = fix.setting !== "slack_capture" || isDesktopApp();
    return (
      <>
        <span className={CHAT_CARD_ACTIONS}>
          {here ? (
            <button type="button" title={fix.label} disabled={busy || !!done} onClick={() => void act(() => flip(fix), "Turned on")} className={BTN_PRIMARY_SM}>
              {done ? <Check size={12} weight="bold" /> : null}
              {done ?? "Turn on"}
            </button>
          ) : (
            <span className="text-w-xs font-medium text-w-text2">Turn this on in the Loka app on your Mac.</span>
          )}
          {children}
        </span>
        {failure}
      </>
    );
  }
  const canRun = !!runner && !fix.interactive;
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(fix.command);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      setCopied(false);
    }
  };
  return (
    <>
      <span className="mt-2 flex items-center gap-2 rounded-md border border-w-line bg-w-sand/60 py-1 pl-2.5 pr-1">
        <code className="min-w-0 flex-1 overflow-x-auto whitespace-nowrap font-mono text-w-xs text-w-strong">{fix.command}</code>
        <button type="button" onClick={() => void copy()} aria-label={copied ? "Copied" : "Copy command"} title={copied ? "Copied" : "Copy command"} className={cn("grid h-6 w-6 shrink-0 place-items-center rounded-md text-w-muted transition-colors hover:bg-w-paper hover:text-w-strong touch:h-9 touch:w-9", FOCUS)}>
          {copied ? <Check size={13} weight="bold" className="text-w-ok" /> : <Copy size={13} weight="bold" />}
        </button>
      </span>
      <span className={CHAT_CARD_ACTIONS}>
        {canRun ? (
          <button type="button" title="The output shows in this chat" disabled={busy || !!done} onClick={() => void act(() => runner.run(fix.command, fix.runner_id), "Started")} className={BTN_PRIMARY_SM}>
            {done ? <Check size={12} weight="bold" /> : <Play size={11} weight="fill" />}
            {done ?? `Run on ${fix.runner}`}
          </button>
        ) : (
          <button type="button" title={fix.interactive ? `It asks you to sign in, so run it in a terminal on ${fix.runner}` : `Run it in a terminal on ${fix.runner}`} onClick={() => window.dispatchEvent(new CustomEvent(OPEN_TERMINAL_EVENT))} className={BTN_PRIMARY_SM}>
            <Terminal size={12} weight="bold" />
            Open terminal
          </button>
        )}
        {children}
      </span>
      {failure}
    </>
  );
}

export function SetupCard({ featureKey }: { featureKey: string }) {
  const readiness = useReadiness();
  const feature = readiness?.features.find((f) => f.key === featureKey) ?? null;
  if (!readiness) {
    return (
      <span className={CHAT_CARD}>
        <Shimmer className="text-w-xs text-w-muted">Checking setup</Shimmer>
      </span>
    );
  }
  if (!feature) return <span className="font-mono text-w-xs text-w-muted">setup:{featureKey}</span>;
  if (feature.state === "ready") {
    return (
      <span className={cn(CHAT_CARD, "items-center py-2.5")}>
        <span aria-hidden className={cn(CHAT_CARD_ICON, "text-w-ok")}>
          <CheckCircle size={15} weight="fill" />
        </span>
        <span className="min-w-0 flex-1">
          <span className={CHAT_CARD_TITLE}>{feature.label} is ready</span>
          <span className={cn(CHAT_CARD_TEXT, "truncate")} title={feature.reason}>{feature.reason}</span>
        </span>
        {feature.key === "t3code" && (
          <button type="button" onClick={() => requestT3Pair()} className={BTN_SECONDARY_SM}>
            <LinkSimple size={12} weight="bold" />
            Connect another
          </button>
        )}
      </span>
    );
  }
  const off = feature.state === "unavailable";
  const Icon = off ? Prohibit : Wrench;
  const isT3Code = feature.key === "t3code";
  const extra = isT3Code ? (
    <>
      <button type="button" onClick={() => requestT3Pair()} className={BTN_PRIMARY_SM}>
        <LinkSimple size={12} weight="bold" />
        Connect T3 Code server
      </button>
      <button type="button" onClick={() => requestSetup("devices")} className={BTN_SECONDARY_SM}>
        {ACTION_LABEL.devices}
        <ArrowRight size={12} weight="bold" />
      </button>
    </>
  ) : feature.action ? (
    <button type="button" onClick={() => requestSetup(feature.action as SetupAction)} className={feature.fix ? BTN_SECONDARY_SM : BTN_PRIMARY_SM}>
      {ACTION_LABEL[feature.action]}
      <ArrowRight size={12} weight="bold" />
    </button>
  ) : null;
  return (
    <span role="group" aria-label={`Set up ${feature.label}`} className={CHAT_CARD}>
      <span aria-hidden className={cn(CHAT_CARD_ICON, off ? "text-w-muted" : "text-w-warn")}>
        <Icon size={15} weight="bold" />
      </span>
      <span className="min-w-0 flex-1">
        <span className={CHAT_CARD_TITLE}>{off ? `${feature.label} is not available here` : `Set up ${feature.label}`}</span>
        <span className={CHAT_CARD_TEXT}>
          {feature.reason}
          {feature.step && !feature.fix ? ` ${feature.step}` : ""}
        </span>
        {!off && (feature.fix ? <SetupFixRow fix={feature.fix}>{extra}</SetupFixRow> : extra && <span className={CHAT_CARD_ACTIONS}>{extra}</span>)}
      </span>
      {!off && (
        <button
          type="button"
          onClick={refreshReadiness}
          aria-label="Check again"
          title="Check again"
          className={cn("-mr-1.5 -mt-1 grid size-7 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 hover:bg-w-sand hover:text-w-strong touch:size-9", FOCUS)}
        >
          <ArrowClockwise size={14} weight="bold" />
        </button>
      )}
    </span>
  );
}
