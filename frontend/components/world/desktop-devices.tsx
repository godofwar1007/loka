"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { qk } from "@/lib/query-keys";
import { AppWindow, ArrowClockwise, Power, ComputerTower, Desktop, DeviceTablet, FolderOpen, LinkSimple, Monitor, Pause, Play, Plug, SignOut, TerminalWindow, Cloud, Warning } from "@phosphor-icons/react";
import { SlackMark } from "../brand-marks";
import { desktopApi, isDesktopApp, type DesktopSlack, type DesktopStatus } from "@/lib/desktop";
import { cn } from "@/lib/utils";
import { OPENCODE_OFF_NOTE, WorldApiError, cliOptions, runnerHasOpencode, worldApi, type RunnerView, type WorldAgent } from "@/lib/world";
import { WSelect } from "./controls";
import { CliPicker, DevicePicker, ModelPicker, cliModelsFor, useBackendCatalog } from "./runtime-controls";
import { BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, CHUNKY, INPUT, BAR_CHIP } from "./styles";
import { refreshReadiness } from "./setup-hint";
import { VoiceField } from "./voice-ui";
import { pollWhileVisible } from "@/lib/visible-poll";
import { EmptyState, Loaded, SEARCH_ROW_FOCUS, SEARCH_ROW_RING, Switch } from "./settings-shell";
import { ConnectionMark, deviceConnection, planeConnection } from "./connection-mark";
import { Shimmer } from "./shimmer";
import { quoteProps } from "./quote";
import { notifyDevicesStale, requestT3Pair } from "./t3-device-modal";
import { t3DeviceSummary } from "@/lib/t3-devices";

function age(value: string | null): string {
  if (!value) return "Never connected";
  const seconds = Math.max(0, Math.floor((Date.now() - new Date(value).getTime()) / 1000));
  if (seconds < 60) return "Seen just now";
  if (seconds < 3600) return `Seen ${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `Seen ${Math.floor(seconds / 3600)}h ago`;
  return `Seen ${Math.floor(seconds / 86400)}d ago`;
}

export function DesktopStatusButton({ controlPlane, onOpen }: { controlPlane: "connecting" | "online" | "offline"; onOpen: () => void }) {
  const [native, setNative] = useState<DesktopStatus | null>(null);
  const [fleet, setFleet] = useState<RunnerView[]>([]);
  const [fleetReady, setFleetReady] = useState(false);

  useEffect(() => {
    let stopped = false;
    const load = () => {
      if (isDesktopApp()) {
        void desktopApi.status().then((status) => !stopped && setNative(status), () => !stopped && setNative(null));
      }
      void worldApi.runners().then((runners) => {
        if (stopped) return;
        setFleet(runners);
        setFleetReady(true);
      }, () => {
        if (stopped) return;
        setFleet([]);
        setFleetReady(false);
      });
    };
    load();
    const stop = pollWhileVisible(load, 60_000);
    window.addEventListener("world-reconnected", load);
    return () => {
      stopped = true;
      stop();
      window.removeEventListener("world-reconnected", load);
    };
  }, []);

  const nativeOwned = Boolean(native?.runner_id && fleet.some((runner) => runner.id === native.runner_id));
  const localStatus = native?.runner_id ? (nativeOwned ? native.status : fleetReady ? "error" : null) : native?.status ?? null;
  const online = fleet.filter((runner) => runner.status === "online").length;
  const label = native?.runner_id
    ? nativeOwned
      ? native.name || "This Mac"
      : fleetReady
        ? "Account changed"
        : "Devices"
    : native
      ? "Connect Mac"
      : online
        ? `${online} device${online === 1 ? "" : "s"}`
        : "Devices";
  const plane = planeConnection(controlPlane);
  const device = localStatus === null && !native && fleet.length === 0 ? "disabled" : deviceConnection(localStatus ?? (online ? "online" : "offline"));
  const state = plane === "ok" ? device : plane;
  const stateLabel =
    plane === "connecting" ? "Connecting to Loka" : plane === "off" ? "Loka is not reachable" : device === "ok" ? "All connected" : device === "connecting" ? "Device connecting" : device === "paused" ? "Device paused" : device === "disabled" ? "No device yet" : "Device not connected";
  return (
    <button type="button" onClick={onOpen} title={`${label}: ${stateLabel}`} aria-label={`${label}: ${stateLabel}`} className={cn(BAR_CHIP, "hidden h-9 items-center gap-2 px-2.5 text-w-sm font-semibold text-w-text lg:flex", state === "ok" && "bg-w-mint! ring-w-ok/35! hover:bg-w-mint!")}>
      <Desktop size={18} weight="bold" className={cn("shrink-0", state === "ok" && "text-w-ok")} />
      <span className="hidden max-w-36 truncate min-[1680px]:inline">{label}</span>
      <ConnectionMark state={state} size={16} label={stateLabel} />
    </button>
  );
}

let lastNative: DesktopStatus | null = null;

export function DevicesPanel({ controlPlane, embedded = false, focusId }: { controlPlane: "connecting" | "online" | "offline"; embedded?: boolean; focusId?: string }) {
  const [runners, setRunners] = useState<RunnerView[]>([]);
  const [agents, setAgents] = useState<WorldAgent[]>([]);
  const [native, setNativeState] = useState<DesktopStatus | null>(lastNative);
  const setNative = useCallback((status: DesktopStatus) => {
    lastNative = status;
    setNativeState(status);
  }, []);
  const [desktop, setDesktop] = useState(() => isDesktopApp());
  const [name, setName] = useState("My Mac");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [loadingRunners, setLoadingRunners] = useState(true);
  const [fleetReady, setFleetReady] = useState(false);
  const [armed, setArmed] = useState(false);

  const refreshNative = useCallback(async () => {
    if (!isDesktopApp()) return;
    setDesktop(true);
    try {
      const status = await desktopApi.status();
      setNative(status);
      if (status.name) setName(status.name);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Could not read this Mac's status.");
    }
  }, [setNative]);

  useEffect(() => {
    const controller = new AbortController();
    const loadRunners = () => {
      worldApi.runners(controller.signal).then((list) => {
        setRunners(list);
        setFleetReady(true);
        setUnsupported(false);
      }).catch((reason) => {
        if (controller.signal.aborted) return;
        setUnsupported(reason instanceof Error && reason.message.startsWith("404"));
        setFleetReady(false);
        if (!(reason instanceof Error) || !reason.message.startsWith("404")) setError("Could not load your devices.");
      }).finally(() => !controller.signal.aborted && setLoadingRunners(false));
    };
    loadRunners();
    worldApi.agents().then((list) => { if (!controller.signal.aborted) setAgents(list); }).catch(() => {});
    void refreshNative();
    const stopRunners = pollWhileVisible(loadRunners, 30_000);
    const stopNative = isDesktopApp() ? pollWhileVisible(() => void refreshNative(), 10_000) : null;
    return () => {
      controller.abort();
      stopRunners();
      stopNative?.();
    };
  }, [refreshNative]);

  const run = async (key: string, action: () => Promise<DesktopStatus>) => {
    setBusy(key);
    setError(null);
    try {
      const status = await action();
      setNative(status);
      const next = await worldApi.runners().catch(() => null);
      if (next) {
        setRunners(next);
        setFleetReady(true);
      }
      refreshReadiness();
    } catch (reason) {
      const message = typeof reason === "string" ? reason : reason instanceof Error ? reason.message : "";
      setError(message && message !== "desktop_unavailable" ? message : "That action did not work.");
    } finally {
      setBusy(null);
    }
  };

  const nativeOwned = Boolean(native?.runner_id && runners.some((runner) => runner.id === native.runner_id));
  const nativeMismatch = Boolean(native?.runner_id && fleetReady && !nativeOwned);

  const settled = !loadingRunners && (!desktop || native !== null || error !== null);
  return (
    <Loaded ready={settled} label="Loading your devices">
    <section id="world-devices" tabIndex={-1} className={cn("scroll-mt-5 outline-hidden", !embedded && "rounded-xl border-2 border-w-line bg-w-field/50 p-4 focus-visible:ring-2 focus-visible:ring-w-teal")}>
      <div className="flex items-center justify-between gap-3">
        {embedded ? <span className="text-w-sm text-w-text2">This Mac</span> : (
          <div>
            <h3 className="text-w-sm font-semibold text-w-strong">Execution devices</h3>
            <p className="mt-1 text-w-xs text-w-muted">Agents use these computers for repositories and coding tools.</p>
          </div>
        )}
        <span className="inline-flex items-center gap-1.5 text-w-xs text-w-text2">
          <ConnectionMark state={planeConnection(controlPlane)} />
          Loka {controlPlane}
        </span>
      </div>

      {unsupported ? (
        <p role="alert" className="mt-3 rounded-lg border-2 border-w-coral bg-w-rose p-3 text-w-sm text-w-danger">The server needs the desktop runner update before devices can connect.</p>
      ) : (
        <ul className="mt-3 space-y-2">
          {loadingRunners && <li className="rounded-lg border-2 border-dashed border-w-line2 p-3 text-w-sm text-w-muted">Loading devices...</li>}
          {!loadingRunners && runners.length === 0 && (
            <li>
              <EmptyState icon={Desktop} title="No devices connected" description="Connect this Mac below so your agents can work here." />
            </li>
          )}
          {runners.map((runner) => (
            runner.platform === "t3code" ? (
              <T3DeviceRow
                key={runner.id}
                runner={runner}
                allRunners={runners}
                agentNames={agents.filter((agent) => agent.runner_id === runner.id).map((agent) => agent.name)}
                focused={focusId === runner.id}
                onChanged={() => {
                  void worldApi.runners().then(setRunners).catch(() => {});
                  refreshReadiness();
                  notifyDevicesStale();
                }}
              />
            ) : (
            <li key={runner.id} {...(focusId === runner.id ? SEARCH_ROW_FOCUS : {})} className={cn("flex flex-wrap items-center gap-3 rounded-lg border-2 border-w-line bg-w-card p-3", SEARCH_ROW_RING)}>
              <ComputerTower size={20} weight="bold" className="text-w-link" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-w-base font-semibold">{runner.name}</span>
                <span className="block text-w-xs text-w-muted">{runner.platform} · {age(runner.last_seen_at)}</span>
                <span className="block truncate text-w-xs text-w-text2">Agents: {agents.filter((agent) => agent.runner_id === runner.id).map((agent) => agent.name).join(", ") || "none"}</span>
              </span>
              <span className="inline-flex items-center gap-1.5 text-w-xs capitalize"><ConnectionMark state={deviceConnection(runner.status)} />{runner.status}</span>
              {runner.platform === "macos" && (runner.capabilities?.screen === true || runner.capabilities?.apps === true) && (
                <DeviceAccess
                  runner={runner}
                  onChanged={(updated) => {
                    setRunners((current) => current.map((item) => (item.id === updated.id ? { ...item, screen_access: updated.screen_access, app_control: updated.app_control } : item)));
                    refreshReadiness();
                  }}
                />
              )}
            </li>
            )
          ))}
        </ul>
      )}

      {desktop && !unsupported && nativeMismatch ? (
        <p role="alert" className="mt-4 border-t-2 border-dashed border-w-line2 pt-3 text-w-sm text-w-danger">This Mac is connected to a different Loka database. Disconnect it from the menu bar app and connect it again.</p>
      ) : desktop && !unsupported && (!native?.runner_id || nativeOwned) ? (
        <div className="mt-4 border-t-2 border-w-line pt-4">
          <p className="text-w-sm font-semibold text-w-strong">This Mac</p>
          {native?.status === "unpaired" || !native?.runner_id ? (
            <div className="mt-2 flex gap-2">
              <input className={cn(INPUT, "min-w-0 flex-1")} value={name} maxLength={60} onChange={(event) => setName(event.target.value)} aria-label="Device name" />
              <button type="button" disabled={busy !== null || !name.trim()} onClick={() => void run("pair", () => desktopApi.pair(name.trim()))} className={BTN_PRIMARY}><Plug size={15} weight="bold" />Connect this Mac</button>
            </div>
          ) : (
            <div className="mt-2 space-y-3">
              <div className="flex flex-wrap gap-2">
                {native.status === "paused" ? (
                  <button type="button" disabled={busy !== null} onClick={() => void run("resume", desktopApi.resume)} className={BTN_PRIMARY_SM}><Play size={14} weight="fill" />Resume</button>
                ) : (
                  <button type="button" disabled={busy !== null} onClick={() => void run("pause", desktopApi.pause)} className={BTN_SECONDARY_SM}><Pause size={14} weight="fill" />Pause</button>
                )}
                <button type="button" disabled={busy !== null} onClick={() => void run("repository", desktopApi.chooseRepository)} className={BTN_SECONDARY_SM}><FolderOpen size={14} weight="bold" />Choose repository</button>
                <button type="button" disabled={busy !== null} onClick={() => void desktopApi.openLogs().catch(() => setError("Could not open logs."))} className={BTN_SECONDARY_SM}><TerminalWindow size={14} weight="bold" />Open logs</button>
                <button type="button" disabled={busy !== null} onBlur={() => setArmed(false)} onClick={() => armed ? void run("disconnect", desktopApi.disconnect) : setArmed(true)} className={cn(BTN_SECONDARY_SM, armed && "bg-w-alert text-w-onalert hover:bg-w-alert")}><SignOut size={14} weight="bold" />{armed ? "Disconnect this Mac?" : "Disconnect"}</button>
              </div>
              <dl className="grid gap-3 rounded-lg bg-w-sand/50 px-3 py-2.5 text-w-xs @lg:grid-cols-2">
                <div className="min-w-0">
                  <dt className="font-medium text-w-muted">Folder</dt>
                  <dd className="mt-0.5 select-text break-all font-mono text-w-text2">{native.workspace_root || "Choose a repository"}</dd>
                </div>
                <div className="min-w-0">
                  <dt className="font-medium text-w-muted">Coding tools</dt>
                  <dd className="mt-1 flex flex-wrap gap-1.5">
                    {native.backends.length ? native.backends.map((backend) => {
                      const ok = backend.installed && backend.authenticated !== false;
                      return (
                        <span key={backend.name} title={backend.installed ? backend.authenticated === false ? "Sign in needed" : "Ready" : "Not installed"} className={cn("inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 font-medium", ok ? "border-w-line2 bg-w-card text-w-text" : "border-w-line bg-transparent text-w-faint")}>
                          <ConnectionMark state={ok ? "ok" : backend.installed ? "off" : "disabled"} />
                          {backend.name}
                        </span>
                      );
                    }) : <span className="text-w-text2">None detected</span>}
                  </dd>
                </div>
              </dl>
              <div className="divide-y-2 divide-w-line overflow-hidden rounded-lg border-2 border-w-line bg-w-card">
                {native.start_at_login !== undefined && <ToggleRow icon={Power} title="Start Loka when I sign in" body="Keeps your agents working on this Mac after a restart." checked={native.start_at_login} disabled={busy !== null} onChange={(on) => void run("start", () => desktopApi.setStartAtLogin(on))} />}
                {native.slack && <SlackCapture slack={native.slack} busy={busy !== null} onToggle={(enabled) => void run("slack", () => desktopApi.setSlackCapture(enabled))} />}
              </div>
            </div>
          )}
          {native?.last_error && <p role="alert" className="mt-2 text-w-xs text-w-danger">{native.last_error}</p>}
        </div>
      ) : !desktop ? (
        <p className="mt-4 border-t-2 border-w-line pt-3 text-w-xs text-w-muted">Open the Loka desktop app to connect this computer and manage its coding tools.</p>
      ) : null}
      {(
        <div className="mt-4 border-t-2 border-w-line pt-4">
          <div className="flex items-center gap-3">
            <div className="min-w-0 flex-1">
              <p className="text-w-sm font-semibold text-w-strong">T3 Code servers</p>
              <p className="mt-0.5 text-w-xs text-w-muted">Pair a remote T3 Code box over Tailscale through your bridge Mac.</p>
            </div>
            <button type="button" onClick={() => requestT3Pair()} className={BTN_PRIMARY_SM}>
              <LinkSimple size={14} weight="bold" />
              Connect T3 Code server
            </button>
          </div>
        </div>
      )}
      {error && <p role="alert" className="mt-3 text-w-xs text-w-danger">{error}</p>}
    </section>
    </Loaded>
  );
}

function T3DeviceRow({
  runner,
  allRunners,
  agentNames,
  focused,
  onChanged,
}: {
  runner: RunnerView;
  allRunners: RunnerView[];
  agentNames: string[];
  focused: boolean;
  onChanged: () => void;
}) {
  const summary = t3DeviceSummary(runner, allRunners);
  const [retrying, setRetrying] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [armed, setArmed] = useState(false);
  const [rowError, setRowError] = useState<string | null>(null);

  const retry = async () => {
    if (retrying || revoking) return;
    setRetrying(true);
    setRowError(null);
    try {
      await worldApi.t3Retry(runner.id);
      onChanged();
    } catch (reason) {
      setRowError(reason instanceof WorldApiError ? reason.message : "Could not retry T3 Code connection.");
    } finally {
      setRetrying(false);
    }
  };

  const disconnect = async () => {
    if (revoking || retrying) return;
    setRevoking(true);
    setArmed(false);
    setRowError(null);
    try {
      await worldApi.revokeRunner(runner.id);
      onChanged();
    } catch (reason) {
      setRowError(reason instanceof WorldApiError ? reason.message : "Could not disconnect T3 Code server.");
    } finally {
      setRevoking(false);
    }
  };

  const projectLabel = summary.projectsCount === 1 ? "1 project" : `${summary.projectsCount} projects`;
  const statusState = summary.status === "connected" ? "ok" : deviceConnection(runner.status);

  return (
    <li
      {...(focused ? SEARCH_ROW_FOCUS : {})}
      {...quoteProps(`device:${runner.id}`, runner.name)}
      className={cn("space-y-2.5 rounded-lg border-2 border-w-line bg-w-card p-3 select-text", SEARCH_ROW_RING)}
    >
      <div className="flex flex-wrap items-start gap-3">
        <LinkSimple size={20} weight="bold" className="mt-0.5 shrink-0 text-w-link" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="truncate text-w-base font-semibold text-w-strong">{runner.name}</span>
            <span className="text-w-2xs font-medium text-w-muted">T3 Code</span>
          </div>
          <p className="mt-0.5 truncate text-w-xs text-w-muted">
            {summary.host ?? runner.remote_url ?? "Remote server"}
            {summary.bridgeName ? ` · via ${summary.bridgeName}` : ""}
            {` · ${age(runner.last_seen_at)}`}
            {summary.serverVersion ? ` · v${summary.serverVersion}` : ""}
          </p>
          <p className="mt-0.5 truncate text-w-xs text-w-text2">
            {summary.providers.length > 0 ? summary.providers.join(", ") : "No providers discovered yet"}
            {` · ${projectLabel}`}
          </p>
          <p className="mt-0.5 truncate text-w-xs text-w-text2">
            Agents: {agentNames.join(", ") || "none"}
          </p>
        </div>
        <span className="inline-flex items-center gap-1.5 text-w-xs font-medium capitalize text-w-text2">
          <ConnectionMark state={statusState} />
          {summary.status === "connected" ? "online" : "offline"}
        </span>
      </div>

      {summary.status !== "connected" && (
        <div
          role="status"
          className={cn(
            "flex flex-wrap items-start justify-between gap-2.5 rounded-md border px-3 py-2 text-w-xs",
            summary.needsRepair || summary.protocolMismatch
              ? "border-w-coral bg-w-rose/60 text-w-danger"
              : "border-w-line2 bg-w-sand/60 text-w-text2",
          )}
        >
          <div className="flex min-w-0 flex-1 items-start gap-2">
            <Warning size={15} weight="bold" className="mt-0.5 shrink-0" />
            <div className="min-w-0">
              <p className="font-semibold text-w-strong">{summary.statusTitle}</p>
              {summary.statusDetail && summary.statusDetail !== summary.statusTitle && (
                <p className="mt-0.5 break-words">{summary.statusDetail}</p>
              )}
            </div>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {summary.canRetry && (
              <button
                type="button"
                disabled={retrying || revoking}
                onClick={() => void retry()}
                className={BTN_SECONDARY_SM}
              >
                <ArrowClockwise size={13} weight="bold" />
                {retrying ? <Shimmer>Retrying</Shimmer> : "Retry connection"}
              </button>
            )}
            {summary.needsRepair && (
              <button
                type="button"
                disabled={revoking}
                onClick={() => requestT3Pair(runner.id)}
                className={BTN_PRIMARY_SM}
              >
                <ArrowClockwise size={13} weight="bold" />
                Re-pair
              </button>
            )}
          </div>
        </div>
      )}

      <div className="flex flex-wrap items-center justify-end gap-2">
        {!summary.needsRepair && (
          <button
            type="button"
            disabled={revoking || retrying}
            onClick={() => requestT3Pair(runner.id)}
            className={BTN_SECONDARY_SM}
          >
            <ArrowClockwise size={13} weight="bold" />
            Re-pair
          </button>
        )}
        <button
          type="button"
          disabled={revoking || retrying}
          onBlur={() => setArmed(false)}
          onClick={() => (armed ? void disconnect() : setArmed(true))}
          className={cn(BTN_SECONDARY_SM, armed && "bg-w-alert text-w-onalert hover:bg-w-alert")}
        >
          <SignOut size={13} weight="bold" />
          {revoking ? <Shimmer>Disconnecting</Shimmer> : armed ? `Disconnect ${runner.name}?` : "Disconnect"}
        </button>
      </div>

      {rowError && (
        <p role="alert" className="text-w-xs text-w-danger">
          {rowError}
        </p>
      )}
    </li>
  );
}

const ACCESS = [
  {
    key: "screen_access",
    capability: "screen",
    icon: Monitor,
    title: "Let tasks see this screen",
    body: "Tasks can take a screenshot or short recording to show you what they did. macOS asks you to allow Loka under Screen Recording.",
  },
  {
    key: "app_control",
    capability: "apps",
    icon: AppWindow,
    title: "Let tasks use apps on this Mac",
    body: "Tasks can open and click through apps like Xcode or Simulator, after asking you first. macOS asks you to allow Loka under Accessibility.",
  },
] as const;

function ToggleRow({ icon: RowIcon, title, body, status, problem, checked, disabled, onChange }: { icon: typeof Monitor; title: string; body: string; status?: React.ReactNode; problem?: string | null; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <div className="flex items-start gap-3 px-3 py-3">
      <RowIcon size={18} weight="duotone" className="mt-0.5 shrink-0 text-w-link" />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5">
          <p className="text-w-sm font-medium text-w-text">{title}</p>
          {status && <span className="inline-flex items-center gap-1.5 text-w-xs text-w-muted">{status}</span>}
        </div>
        <p className="mt-0.5 text-w-xs leading-relaxed text-w-muted">{body}</p>
        {problem && <p role="alert" className="mt-1 text-w-xs text-w-danger">{problem}</p>}
      </div>
      <Switch label={title} checked={checked} disabled={disabled} onChange={onChange} />
    </div>
  );
}

function DeviceAccess({ runner, onChanged }: { runner: RunnerView; onChanged: (runner: RunnerView) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const toggle = async (key: (typeof ACCESS)[number]["key"], enabled: boolean) => {
    setBusy(true);
    setError(null);
    try {
      onChanged(await worldApi.setDeviceAccess(runner.id, { [key]: enabled }));
    } catch (reason) {
      setError(reason instanceof WorldApiError ? reason.message : "Could not change this setting.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="-mx-3 -mb-3 basis-full divide-y-2 divide-w-line border-t-2 border-w-line">
      {ACCESS.filter((item) => runner.capabilities?.[item.capability] === true).map((item) => (
        <ToggleRow key={item.key} icon={item.icon} title={item.title} body={item.body} checked={Boolean(runner[item.key])} disabled={busy} onChange={(on) => void toggle(item.key, on)} />
      ))}
      {error && <p role="alert" className="px-3 py-2 text-w-xs text-w-danger">{error}</p>}
    </div>
  );
}

function SlackCapture({ slack, busy, onToggle }: { slack: DesktopSlack; busy: boolean; onToggle: (enabled: boolean) => void }) {
  const watching = slack.running && slack.workspaces.length > 0 && !slack.last_error;
  const state = !slack.enabled
    ? "Off"
    : watching
      ? `Watching ${slack.workspaces.join(", ")}`
      : slack.last_error
        ? "Not working yet"
        : slack.running
          ? "Connecting to Slack..."
          : "Not running";
  return (
    <ToggleRow
      icon={SlackMark as never}
      title="Capture Slack notifications"
      status={<><ConnectionMark state={!slack.enabled ? "disabled" : watching ? "ok" : slack.last_error || !slack.running ? "off" : "connecting"} />{state}</>}
      body={`Adds your Slack DMs, mentions and thread replies to the bell. Your Slack sign-in never leaves this Mac.${slack.enabled && slack.delivered > 0 ? ` ${slack.delivered} captured since Loka started.` : ""}`}
      problem={slack.enabled ? slack.last_error : null}
      checked={slack.enabled}
      disabled={busy}
      onChange={onToggle}
    />
  );
}

export function AgentRunnerSelector({ agentId, cli: initialCli, model: initialModel, onUpdated }: { agentId: string; cli: string; model: string; onUpdated: (agent: WorldAgent) => void }) {
  const [runners, setRunners] = useState<RunnerView[]>([]);
  const [current, setCurrent] = useState<RunnerView | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [handoffRunner, setHandoffRunner] = useState<RunnerView | null>(null);
  const [cli, setCli] = useState(["codex", "cursor", "opencode", "omp"].includes(initialCli) ? initialCli : "claude");
  const [model, setModel] = useState(initialModel);
  const [summary, setSummary] = useState("");
  const { backends, loading: backendsLoading } = useBackendCatalog();
  const handoffModels = cliModelsFor(cli, backends);
  const busyRef = useRef(true);

  useEffect(() => {
    let stopped = false;
    busyRef.current = true;
    setBusy(true);
    Promise.all([worldApi.runners(), worldApi.agentRunner(agentId)]).then(([list, assignment]) => {
      if (stopped) return;
      setRunners(list);
      setCurrent(assignment.runner);
    }).catch((reason) => {
      if (stopped) return;
      setUnsupported(reason instanceof Error && reason.message.startsWith("404"));
      if (!(reason instanceof Error) || !reason.message.startsWith("404")) setError("Could not load execution devices.");
    }).finally(() => {
      if (stopped) return;
      busyRef.current = false;
      setBusy(false);
    });
    return () => { stopped = true; };
  }, [agentId]);

  const assign = async (runnerId: string) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await worldApi.setAgentRunner(agentId, runnerId || null);
      setCurrent(result.runner);
      setHandoffRunner(null);
    } catch (reason) {
      if (reason instanceof WorldApiError && reason.status === 409) {
        const target = runners.find((runner) => runner.id === runnerId);
        setHandoffRunner(target ?? null);
        setError(target ? null : reason.message);
      }
      else setError("Could not change the execution device.");
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const handoff = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busyRef.current || !handoffRunner || !model.trim() || !summary.trim()) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await worldApi.handoffAgent(agentId, handoffRunner.id, cli, model.trim(), summary.trim());
      setCurrent(result.runner);
      setHandoffRunner(null);
      setSummary("");
      try {
        const updated = (await worldApi.agents()).find((agent) => agent.id === agentId);
        if (updated) onUpdated(updated);
        else setError("Handoff succeeded, but agent details could not refresh.");
      } catch {
        setError("Handoff succeeded, but agent details could not refresh.");
      }
    } catch (reason) {
      setError(reason instanceof WorldApiError ? reason.message : "Could not hand off this agent.");
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  if (unsupported) return <p className="text-w-xs text-w-muted">Execution devices will appear after the server update.</p>;
  if (busy && runners.length === 0 && !current) return <p className="text-w-xs text-w-muted">Loading execution devices...</p>;
  const choices = runners.filter((runner) => runner.status === "online" || runner.id === current?.id);
  if (current && !choices.some((runner) => runner.id === current.id)) choices.unshift(current);
  const label = (runner: RunnerView) => runner.name;
  return (
    <div className="space-y-2 rounded-lg border-2 border-w-line2 bg-w-card p-3 text-w-sm">
      <div className="flex flex-col items-stretch gap-2.5 sm:flex-row sm:items-center sm:gap-3">
        <span className="min-w-0 flex-1"><span className="block text-w-sm font-semibold text-w-strong">Execution device</span><span className="text-w-xs text-w-muted">New tasks and follow-ups run on this device.</span></span>
        <DevicePicker
          disabled={busy}
          loading={busy && runners.length === 0}
          ariaLabel="Execution device"
          className="w-full shrink-0 sm:w-56"
          value={current?.id ?? ""}
          runners={choices}
          ownIds={choices.map((runner) => runner.id)}
          onChange={(value) => void assign(value)}
        />
      </div>
      <p className="text-w-xs text-w-text2">{current ? <>Runs on <span className="font-semibold">{label(current)}</span> ({current.status})</> : "Not on any device yet. It moves to an online device when work arrives."}</p>
      {!busy && choices.length === 0 && <p className="text-w-xs text-w-muted">Connect this Mac in Settings to assign this agent.</p>}
      {handoffRunner && (
        <form onSubmit={handoff} className="space-y-2 border-t-2 border-w-line pt-3">
          <p className="text-w-sm font-semibold text-w-strong">Hand off to {handoffRunner.name}</p>
          <p className="text-w-xs text-w-muted">The current sessions stay in history. A fresh main conversation starts on the new device with the memory you provide.</p>
          <div className="flex flex-wrap gap-2">
            <CliPicker
              disabled={busy}
              ariaLabel="Handoff CLI"
              className="w-full sm:w-44"
              value={cli}
              onChange={(next) => {
                setCli(next);
                setModel(backends[next]?.default_model ?? backends[next]?.models[0] ?? "");
              }}
              options={cliOptions(runnerHasOpencode(handoffRunner), cli)}
            />
            <div className="min-w-44 flex-1">
              <ModelPicker
                cli={cli}
                ariaLabel="Handoff model"
                value={model}
                onChange={setModel}
                placeholder="Pick or type a model"
                options={handoffModels}
                loading={backendsLoading}
                defaultModel={backends[cli]?.default_model}
                labels={backends[cli]?.labels}
              />
            </div>
          </div>
          {!runnerHasOpencode(handoffRunner) && <p className="text-w-xs text-w-muted">{OPENCODE_OFF_NOTE}</p>}
          <VoiceField multiline ariaLabel="Carry-over memory" placeholder="What should the new session remember?" value={summary} onChange={setSummary} />
          <div className="flex justify-end gap-2">
            <button type="button" disabled={busy} onClick={() => { setHandoffRunner(null); setSummary(""); }} className={BTN_SECONDARY}>Cancel</button>
            <button type="submit" disabled={busy || !model.trim() || !summary.trim()} className={BTN_PRIMARY}>Start handoff</button>
          </div>
        </form>
      )}
      {error && <p role="alert" className="text-w-xs text-w-danger">{error}</p>}
    </div>
  );
}
