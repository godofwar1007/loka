"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AnimatePresence, motion } from "motion/react";
import { ArrowClockwise, Check, CheckCircle, Copy, LinkSimple, Plug } from "@phosphor-icons/react";
import { escapeTaken, takeEscape } from "@/lib/escape";
import { qk } from "@/lib/query-keys";
import {
  DEVICES_STALE_EVENT,
  OPEN_T3_PAIR_EVENT,
  buildT3PairPayload,
  buildT3RepairPayload,
  formatT3Confirmation,
  notifyDevicesStale,
  parseT3PairingInput,
  pickDefaultBridgeRunner,
  requestT3Pair,
  resolveT3PairMode,
  t3DeviceHost,
  type T3PairRequestEventDetail,
} from "@/lib/t3-devices";
import { cn } from "@/lib/utils";
import { worldApi, type RunnerView } from "@/lib/world";
import { ConnectionMark, deviceConnection } from "./connection-mark";
import { TextArea, WSelect } from "./controls";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { ModalHeader } from "./settings-shell";
import { refreshReadiness } from "./setup-hint";
import { useWorldDataSlice } from "./shell/world-shell-provider";
import { BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, INPUT, MODAL, SCRIM } from "./styles";
import { Shimmer } from "./work-ui";

export { DEVICES_STALE_EVENT, OPEN_T3_PAIR_EVENT, notifyDevicesStale, requestT3Pair };

const PAIR_COMMAND = "t3 pair --tailscale";
const EMPTY_RUNNERS: RunnerView[] = [];

export function T3DeviceModal({
  mode,
  deviceId,
  device,
  runners,
  loadingRunners = false,
  runnersError = null,
  onRetryRunners,
  orgName,
  onClose,
  onConnected,
}: {
  mode: "pair" | "repair";
  deviceId?: string | null;
  device?: RunnerView | null;
  runners: RunnerView[];
  loadingRunners?: boolean;
  runnersError?: string | null;
  onRetryRunners?: () => void;
  orgName?: string | null;
  onClose: () => void;
  onConnected?: (connected: RunnerView) => void;
}) {
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const bridges = useMemo(
    () => runners.filter((runner) => runner.platform !== "t3code"),
    [runners],
  );
  const onlineBridges = useMemo(
    () => bridges.filter((runner) => runner.status === "online"),
    [bridges],
  );
  const defaultBridge = useMemo(
    () => pickDefaultBridgeRunner(runners, device?.bridge_runner_id),
    [runners, device?.bridge_runner_id],
  );

  const [bridgeId, setBridgeId] = useState<string>(() => defaultBridge?.id ?? "");
  const [bridgeTouched, setBridgeTouched] = useState(false);
  const [pairingInput, setPairingInput] = useState("");
  const [manualCode, setManualCode] = useState("");
  const [deviceName, setDeviceName] = useState("");
  const [copied, setCopied] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [connected, setConnected] = useState<RunnerView | null>(null);

  useEffect(() => {
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, []);

  useEffect(() => {
    if (!bridgeTouched && defaultBridge?.id && bridgeId !== defaultBridge.id) {
      setBridgeId(defaultBridge.id);
    }
  }, [bridgeId, bridgeTouched, defaultBridge?.id]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || submitting) return;
      if (escapeTaken(event) || document.querySelector("[data-radix-popper-content-wrapper]")) return;
      takeEscape(event);
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose, submitting]);

  const repairTargetId = device?.id ?? deviceId ?? null;
  const missingRepairDevice = mode === "repair" && !loadingRunners && !runnersError && !device;
  const fallbackBaseUrl = mode === "repair" ? device?.remote_url ?? null : null;
  const parsed = useMemo(
    () => (pairingInput.trim() || manualCode.trim()
      ? parseT3PairingInput(pairingInput, manualCode, fallbackBaseUrl)
      : null),
    [pairingInput, manualCode, fallbackBaseUrl],
  );

  const showManualCode = Boolean(parsed?.ok && !parsed.pairingCode);
  const selectedBridge = bridges.find((runner) => runner.id === bridgeId) ?? null;
  const bridgeOnline = selectedBridge?.status === "online";

  const copyCommand = useCallback(() => {
    void navigator.clipboard.writeText(PAIR_COMMAND).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    }).catch(() => {});
  }, []);

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (submitting) return;
    setError(null);

    if (mode === "repair" && (!repairTargetId || missingRepairDevice)) {
      setError("This T3 Code server could not be found in the current organization.");
      return;
    }

    if (!selectedBridge || !bridgeOnline) {
      setError("Select an online Tailscale bridge Mac before connecting.");
      return;
    }

    const result = parseT3PairingInput(pairingInput, manualCode, fallbackBaseUrl);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    if (!result.pairingCode) {
      setError("Paste a pairing link containing a code, or enter the pairing code below.");
      return;
    }

    setSubmitting(true);
    try {
      const saved = mode === "repair" && repairTargetId
        ? await worldApi.t3Repair(
            repairTargetId,
            buildT3RepairPayload({
              bridgeRunnerId: selectedBridge.id,
              pairingUrl: result.pairingUrl,
              pairingCode: result.pairingCode,
            }),
          )
        : await worldApi.t3Pair(
            buildT3PairPayload({
              bridgeRunnerId: selectedBridge.id,
              pairingUrl: result.pairingUrl,
              pairingCode: result.pairingCode,
              name: deviceName,
            }),
          );
      setConnected(saved);
      onConnected?.(saved);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Could not connect to the T3 Code server.");
    } finally {
      setSubmitting(false);
    }
  };

  const bridgeOptions = useMemo(
    () => bridges.map((runner) => ({
      value: runner.id,
      label: runner.status === "online" ? runner.name : `${runner.name} (${runner.status})`,
      hint: runner.platform === "macos" ? "Bridge Mac" : runner.platform,
    })),
    [bridges],
  );

  const existingHost = t3DeviceHost(device?.remote_url);

  return (
    <motion.div
      {...SCRIM_MOTION}
      role="presentation"
      onPointerDown={(event) => {
        if (event.target === event.currentTarget && !submitting) onClose();
      }}
      className={cn(SCRIM, "z-95")}
    >
      <motion.div
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label={mode === "repair" ? "Re-pair T3 Code server" : "Connect T3 Code server"}
        className={cn(MODAL, "flex max-h-[min(88dvh,44rem)] max-w-lg flex-col overflow-hidden p-0 outline-hidden")}
      >
        <ModalHeader
          section={mode === "repair" ? "Re-pair" : "Devices"}
          icon={mode === "repair" ? ArrowClockwise : LinkSimple}
          title={mode === "repair" ? `Re-pair ${device?.name ?? "T3 Code server"}` : "Connect T3 Code server"}
          onClose={() => !submitting && onClose()}
        />

        {connected ? (
          <div className="space-y-4 px-5 py-5">
            <div className="flex items-start gap-3 rounded-lg border-2 border-w-line bg-w-card p-3.5">
              <CheckCircle size={20} weight="fill" className="mt-0.5 shrink-0 text-w-ok" />
              <div className="min-w-0 flex-1 space-y-1">
                <p className="text-w-sm font-semibold text-w-strong">{formatT3Confirmation(connected)}</p>
                <p className="text-w-xs text-w-muted">
                  {t3DeviceHost(connected.remote_url) ? `${t3DeviceHost(connected.remote_url)} · ` : ""}
                  Routed through {selectedBridge?.name ?? "your bridge Mac"}
                  {orgName ? ` · Scoped to ${orgName}` : ""}.
                </p>
              </div>
            </div>
            <div className="flex justify-end">
              <button type="button" onClick={onClose} className={BTN_PRIMARY}>
                Done
              </button>
            </div>
          </div>
        ) : (
          <form onSubmit={(event) => void submit(event)} className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
            <div className="space-y-2 rounded-lg border border-w-line bg-w-sand/55 p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-w-xs font-medium text-w-strong">1. Run on your remote box</span>
                {orgName && (
                  <span className="text-w-2xs text-w-muted">Org scope: {orgName}</span>
                )}
              </div>
              <div className="flex items-center gap-2 rounded-md border border-w-line2 bg-w-paper px-3 py-2">
                <code className="min-w-0 flex-1 select-all truncate font-mono text-w-xs text-w-strong">
                  {PAIR_COMMAND}
                </code>
                <button
                  type="button"
                  onClick={copyCommand}
                  className={BTN_SECONDARY_SM}
                  aria-label="Copy pairing command"
                >
                  {copied ? <><Check size={13} weight="bold" />Copied</> : <><Copy size={13} weight="bold" />Copy</>}
                </button>
              </div>
              <p className="text-w-xs text-w-muted">
                {mode === "repair"
                  ? `Re-pairing refreshes credentials for ${device?.name ?? "this server"}${existingHost ? ` (${existingHost})` : ""} while keeping its device ID and session history.`
                  : "Pairing stays private to your account in this organization. Credentials are stored locally on your bridge Mac."}
              </p>
            </div>

            <div className="space-y-3">
              <label className="block space-y-1.5">
                <span className="block text-w-xs font-medium text-w-strong">
                  {mode === "repair" ? "2. Paste the new pairing link or code" : "2. Paste the pairing link or output"}
                </span>
                <TextArea
                  ref={inputRef}
                  minRows={2}
                  maxRows={5}
                  value={pairingInput}
                  onChange={(event) => {
                    setPairingInput(event.target.value);
                    setError(null);
                  }}
                  placeholder={
                    mode === "repair"
                      ? "https://devbox.tailnet.ts.net/pair?code=... or paste the pairing code"
                      : "https://devbox.tailnet.ts.net/pair?code=..."
                  }
                  disabled={submitting}
                  className={cn(INPUT, "w-full font-mono text-w-xs")}
                />
                {parsed?.ok && (
                  <p className="text-w-xs text-w-text2">
                    Host: <span className="font-mono text-w-strong">{parsed.host}</span>
                    {parsed.pairingCode ? " · Pairing code detected" : " · Enter pairing code below"}
                  </p>
                )}
              </label>

              {showManualCode && (
                <label className="block space-y-1.5">
                  <span className="block text-w-xs font-medium text-w-strong">Pairing code</span>
                  <input
                    type="text"
                    value={manualCode}
                    onChange={(event) => {
                      setManualCode(event.target.value);
                      setError(null);
                    }}
                    placeholder="Paste pairing code"
                    disabled={submitting}
                    className={cn(INPUT, "w-full font-mono text-w-xs")}
                  />
                </label>
              )}

              <div className="space-y-1.5">
                <span className="block text-w-xs font-medium text-w-strong">Tailscale bridge Mac</span>
                {loadingRunners && bridges.length === 0 ? (
                  <div className="rounded-lg border border-w-line bg-w-card px-3 py-2 text-w-xs text-w-muted">
                    <Shimmer>Loading bridge Macs</Shimmer>
                  </div>
                ) : runnersError && bridges.length === 0 ? (
                  <div role="alert" className="flex items-center justify-between gap-2 rounded-lg border border-w-coral bg-w-rose px-3 py-2 text-w-xs text-w-danger">
                    <span>{runnersError}</span>
                    {onRetryRunners && (
                      <button type="button" onClick={onRetryRunners} className={BTN_SECONDARY_SM}>
                        Retry
                      </button>
                    )}
                  </div>
                ) : bridges.length > 0 ? (
                  <WSelect
                    ariaLabel="Tailscale bridge Mac"
                    className="w-full"
                    contentClassName="z-100!"
                    value={bridgeId}
                    onChange={(value) => {
                      setBridgeTouched(true);
                      setBridgeId(value);
                      setError(null);
                    }}
                    options={bridgeOptions}
                    disabled={submitting}
                  />
                ) : (
                  <p className="rounded-lg border border-w-line bg-w-card px-3 py-2 text-w-xs text-w-muted">
                    No bridge Mac connected yet. Open the Loka desktop app on a Mac joined to your Tailnet.
                  </p>
                )}
                {selectedBridge && (
                  <p className="inline-flex items-center gap-1.5 text-w-xs text-w-muted">
                    <ConnectionMark state={deviceConnection(selectedBridge.status)} />
                    {bridgeOnline
                      ? `${selectedBridge.name} is online and ready to bridge Tailscale traffic.`
                      : `${selectedBridge.name} is ${selectedBridge.status}. Open Loka on that Mac or pick an online bridge.`}
                  </p>
                )}
                {bridges.length > 0 && onlineBridges.length === 0 && (
                  <p role="alert" className="text-w-xs text-w-danger">
                    No bridge Mac is currently online. Open Loka on your Mac before connecting.
                  </p>
                )}
              </div>

              {mode === "pair" && (
                <label className="block space-y-1.5">
                  <span className="block text-w-xs font-medium text-w-strong">
                    Device name <span className="font-normal text-w-muted">(optional)</span>
                  </span>
                  <input
                    type="text"
                    maxLength={80}
                    value={deviceName}
                    onChange={(event) => setDeviceName(event.target.value)}
                    placeholder={parsed?.ok ? parsed.suggestedName : "e.g. devbox"}
                    disabled={submitting}
                    className={cn(INPUT, "w-full")}
                  />
                </label>
              )}
            </div>

            {missingRepairDevice && (
              <p role="alert" className="rounded-lg border border-w-coral bg-w-rose px-3 py-2 text-w-xs text-w-danger">
                This T3 Code server could not be found in the current organization.
              </p>
            )}

            {error && (
              <p role="alert" className="rounded-lg border border-w-coral bg-w-rose px-3 py-2 text-w-xs text-w-danger">
                {error}
              </p>
            )}

            <div className="flex items-center justify-end gap-2 border-t border-w-line pt-3">
              <button type="button" disabled={submitting} onClick={onClose} className={BTN_SECONDARY}>
                Cancel
              </button>
              <button
                type="submit"
                disabled={submitting || !bridgeOnline || !pairingInput.trim() || missingRepairDevice}
                className={BTN_PRIMARY}
              >
                {submitting ? (
                  <Shimmer>{mode === "repair" ? "Re-pairing" : "Connecting"}</Shimmer>
                ) : mode === "repair" ? (
                  <>
                    <ArrowClockwise size={14} weight="bold" />
                    Re-pair
                  </>
                ) : (
                  <>
                    <Plug size={14} weight="bold" />
                    Connect
                  </>
                )}
              </button>
            </div>
          </form>
        )}
      </motion.div>
    </motion.div>
  );
}

export function T3PairHost() {
  const data = useWorldDataSlice();
  const queryClient = useQueryClient();
  const nextIdRef = useRef(0);
  const [request, setRequest] = useState<{ id: number; deviceId?: string } | null>(null);

  useEffect(() => {
    const onOpen = (event: Event) => {
      const detail = (event as CustomEvent<T3PairRequestEventDetail | undefined>).detail;
      nextIdRef.current += 1;
      setRequest({ id: nextIdRef.current, deviceId: detail?.deviceId });
      void queryClient.invalidateQueries({ queryKey: qk.devices() });
    };
    window.addEventListener(OPEN_T3_PAIR_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_T3_PAIR_EVENT, onOpen);
  }, [queryClient]);

  const runnersQuery = useQuery({
    queryKey: qk.devices(),
    queryFn: () => worldApi.runners(),
    enabled: request !== null,
  });

  const runners = runnersQuery.data ?? EMPTY_RUNNERS;
  const targetDevice = request?.deviceId
    ? runners.find((runner) => runner.id === request.deviceId) ?? null
    : null;
  const mode = resolveT3PairMode(request?.deviceId);

  const handleConnected = useCallback(
    (saved: RunnerView) => {
      queryClient.setQueryData<RunnerView[]>(qk.devices(), (current) => {
        if (!current) return [saved];
        const exists = current.some((item) => item.id === saved.id);
        return exists
          ? current.map((item) => (item.id === saved.id ? saved : item))
          : [saved, ...current];
      });
      void queryClient.invalidateQueries({ queryKey: qk.devices() });
      refreshReadiness();
      notifyDevicesStale();
    },
    [queryClient],
  );

  if (typeof document === "undefined") return null;

  return createPortal(
    <AnimatePresence>
      {request && (
        <T3DeviceModal
          key={String(request.id)}
          mode={mode}
          deviceId={request.deviceId ?? null}
          device={targetDevice}
          runners={runners}
          loadingRunners={runnersQuery.isPending}
          runnersError={runnersQuery.isError ? "Could not load your devices." : null}
          onRetryRunners={() => void runnersQuery.refetch()}
          orgName={data.me?.org?.name ?? null}
          onClose={() => setRequest(null)}
          onConnected={handleConnected}
        />
      )}
    </AnimatePresence>,
    document.body,
  );
}
