import type { RunnerView } from "./world";

export type T3DeviceStatus =
  | "connected"
  | "bridge_offline"
  | "needs_repair"
  | "protocol_mismatch"
  | "network_unreachable"
  | "offline";

export interface T3ProjectSummary {
  id: string;
  name: string;
  path?: string;
}

export interface T3DeviceSummary {
  host: string | null;
  providers: string[];
  projects: T3ProjectSummary[];
  projectsCount: number;
  bridgeName: string | null;
  bridgeOnline: boolean;
  serverVersion: string | null;
  status: T3DeviceStatus;
  statusTitle: string;
  statusDetail: string | null;
  canRetry: boolean;
  needsRepair: boolean;
  protocolMismatch: boolean;
}

export type ParsedT3Pairing =
  | {
      ok: true;
      pairingUrl: string;
      baseUrl: string;
      host: string;
      pairingCode: string | null;
      suggestedName: string;
    }
  | {
      ok: false;
      error: string;
    };

const PROVIDER_LABELS: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  cursor: "Cursor",
  opencode: "OpenCode",
  omp: "OMP",
  gemini: "Gemini",
};

const CODE_PARAMS = ["code", "pairing_code", "pairingCode", "token"];
const DEVICE_REF_RE = /^device:([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|[0-9a-fA-F]{6,32})$/i;

export function parseDeviceRef(text: string): string | null {
  const match = DEVICE_REF_RE.exec(text.trim());
  return match ? match[1] : null;
}

export function t3DeviceHost(remoteUrl?: string | null): string | null {
  if (!remoteUrl) return null;
  try {
    const parsed = new URL(remoteUrl);
    return parsed.hostname || null;
  } catch {
    return null;
  }
}

function defaultNameFromHost(host: string): string {
  const short = host.split(".")[0]?.trim() ?? "";
  return (short || host).slice(0, 80);
}

function trimUrlToken(token: string): string {
  return token.replace(/^[("'<\[]+/, "").replace(/[)"'>,.;\]]+$/, "");
}

function findUrlInInput(raw: string): string | null {
  for (const token of raw.split(/\s+/)) {
    const cleaned = trimUrlToken(token);
    if (cleaned.startsWith("http://") || cleaned.startsWith("https://")) return cleaned;
  }
  return null;
}

function extractCodeFromUrl(url: URL): string | null {
  for (const key of CODE_PARAMS) {
    const value = url.searchParams.get(key)?.trim();
    if (value) return value;
  }
  if (url.hash) {
    const hash = url.hash.replace(/^#/, "");
    const queryPart = hash.includes("?") ? hash.slice(hash.indexOf("?") + 1) : hash;
    const hashParams = new URLSearchParams(queryPart);
    for (const key of CODE_PARAMS) {
      const value = hashParams.get(key)?.trim();
      if (value) return value;
    }
  }
  return null;
}
function extractLabeledCode(raw: string): string | null {
  const match = raw.match(/(?:^|[\r\n])\s*(?:pairing[\s_-]*code|code|token)\s*[:=]\s*([^\s"'`<>]+)/i);
  const candidate = match?.[1]?.trim();
  if (!candidate || candidate.startsWith("http://") || candidate.startsWith("https://")) return null;
  return candidate;
}


export function parseT3PairingInput(
  rawInput: string,
  manualCode?: string,
  fallbackBaseUrl?: string | null,
): ParsedT3Pairing {
  const trimmed = rawInput.trim();
  const explicitCode = manualCode?.trim() || null;
  const extractedUrl = findUrlInInput(trimmed);

  let rawUrl = extractedUrl;
  let inferredCode: string | null = explicitCode;

  if (!rawUrl) {
    if (fallbackBaseUrl?.trim()) {
      rawUrl = fallbackBaseUrl.trim();
      if (!inferredCode && trimmed && !/\s/.test(trimmed)) {
        inferredCode = trimmed;
      }
    } else if (!trimmed) {
      return { ok: false, error: "Paste the link from `t3 pair --tailscale`." };
    } else {
      return { ok: false, error: "Pairing link must start with http:// or https://." };
    }
  }

  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { ok: false, error: "That does not look like a valid T3 Code pairing URL." };
  }

  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return { ok: false, error: "Pairing URL must use http:// or https://." };
  }
  if (!parsed.hostname) {
    return { ok: false, error: "Pairing URL is missing a host." };
  }

  const codeFromUrl = extractCodeFromUrl(parsed);
  const codeFromText = codeFromUrl ? null : extractLabeledCode(trimmed);
  const pairingCode = inferredCode ?? codeFromUrl ?? codeFromText;
  const base = new URL(parsed.toString());
  base.search = "";
  base.hash = "";
  const cleanPath = base.pathname.replace(/\/+$/, "");
  base.pathname = cleanPath.endsWith("/pair") ? cleanPath.slice(0, -5) || "/" : cleanPath || "/";
  const baseUrl = base.toString().replace(/\/+$/, "");

  return {
    ok: true,
    pairingUrl: rawUrl,
    baseUrl,
    host: parsed.hostname,
    pairingCode,
    suggestedName: defaultNameFromHost(parsed.hostname),
  };
}

export function formatProviderName(key: string): string {
  return PROVIDER_LABELS[key.toLowerCase()] ?? key;
}

export function t3DeviceProviders(runner: RunnerView): string[] {
  const backends = runner.capabilities?.backends;
  if (!backends || typeof backends !== "object" || Array.isArray(backends)) return [];
  return Object.entries(backends as Record<string, unknown>)
    .filter(([, enabled]) => enabled === true)
    .map(([key]) => formatProviderName(key))
    .sort((a, b) => a.localeCompare(b));
}

export function t3DeviceProjects(runner: RunnerView): T3ProjectSummary[] {
  const raw = runner.capabilities?.projects;
  if (!Array.isArray(raw)) return [];
  const out: T3ProjectSummary[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== "object") continue;
    const obj = entry as Record<string, unknown>;
    const id = typeof obj.id === "string" ? obj.id : "";
    const name = typeof obj.name === "string" ? obj.name : typeof obj.path === "string" ? obj.path : "";
    if (!name) continue;
    out.push({ id: id || name, name, path: typeof obj.path === "string" ? obj.path : undefined });
  }
  return out;
}

export function t3DeviceSummary(runner: RunnerView, allRunners: RunnerView[] = []): T3DeviceSummary {
  const caps = (runner.capabilities ?? {}) as Record<string, unknown>;
  const host = t3DeviceHost(runner.remote_url);
  const providers = t3DeviceProviders(runner);
  const projects = t3DeviceProjects(runner);
  const bridge = runner.bridge_runner_id ? allRunners.find((r) => r.id === runner.bridge_runner_id) ?? null : null;
  const bridgeName =
    (typeof caps.bridge_name === "string" && caps.bridge_name.trim()) ||
    bridge?.name ||
    null;
  const bridgeOnline =
    caps.bridge_online === false
      ? false
      : bridge
        ? bridge.status === "online"
        : caps.t3_status !== "bridge_offline";
  const serverVersion =
    typeof caps.t3_server_version === "string" && caps.t3_server_version.trim()
      ? caps.t3_server_version.trim()
      : null;
  const rawError =
    typeof caps.t3_error === "string" && caps.t3_error.trim()
      ? caps.t3_error.trim()
      : null;
  const errorCode =
    typeof caps.t3_error_code === "string" && caps.t3_error_code.trim()
      ? caps.t3_error_code.trim()
      : null;
  const t3Status =
    typeof caps.t3_status === "string" && caps.t3_status.trim()
      ? caps.t3_status.trim()
      : null;

  let status: T3DeviceStatus;
  if (runner.status === "online" && bridgeOnline && t3Status !== "needs_repair") {
    status = "connected";
  } else if (!bridgeOnline || t3Status === "bridge_offline" || errorCode === "bridge_offline") {
    status = "bridge_offline";
  } else if (t3Status === "needs_repair" || errorCode === "auth_expired" || errorCode === "auth_revoked") {
    status = "needs_repair";
  } else if (errorCode === "protocol_mismatch") {
    status = "protocol_mismatch";
  } else if (errorCode === "network_unreachable") {
    status = "network_unreachable";
  } else {
    status = "offline";
  }

  let statusTitle: string;
  let statusDetail: string | null = rawError;

  switch (status) {
    case "connected":
      statusTitle = "Connected";
      statusDetail = null;
      break;
    case "bridge_offline":
      statusTitle = bridgeName ? `Bridge Mac (${bridgeName}) is offline` : "Bridge Mac is offline";
      statusDetail = rawError ?? "Open Loka on your bridge Mac to restore the Tailscale tunnel.";
      break;
    case "needs_repair":
      statusTitle = "30-day session expired or revoked";
      statusDetail = "Re-pair to reconnect without losing this device's ID or session history.";
      break;
    case "protocol_mismatch":
      statusTitle = "Protocol version mismatch";
      statusDetail = rawError ?? "Update the T3 Code server on your remote box to a compatible protocol version.";
      break;
    case "network_unreachable":
      statusTitle = `Offline - cannot reach ${host ?? "remote host"} over Tailscale`;
      statusDetail = rawError;
      break;
    default:
      statusTitle = host ? `Offline - ${host}` : "Offline";
      statusDetail = rawError;
      break;
  }

  return {
    host,
    providers,
    projects,
    projectsCount: projects.length,
    bridgeName,
    bridgeOnline,
    serverVersion,
    status,
    statusTitle,
    statusDetail,
    canRetry: status === "network_unreachable" || status === "offline",
    needsRepair: status === "needs_repair",
    protocolMismatch: status === "protocol_mismatch",
  };
}
export const OPEN_T3_PAIR_EVENT = "world:open-t3-pair";
export const DEVICES_STALE_EVENT = "world:devices-stale";
export const OPEN_DEVICE_EVENT = "world:open-device";

export interface T3PairRequestEventDetail {
  deviceId?: string;
}

export function requestT3Pair(deviceId?: string) {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent<T3PairRequestEventDetail>(OPEN_T3_PAIR_EVENT, { detail: { deviceId } }));
}

export function resolveT3PairMode(deviceId?: string | null): "pair" | "repair" {
  return deviceId && deviceId.trim() ? "repair" : "pair";
}

export const T3_PAIR_ENDPOINT = "/api/world/runners/t3/pair";

export function t3RepairEndpoint(id: string): string {
  return `/api/world/runners/${id}/t3/repair`;
}

export function t3RetryEndpoint(id: string): string {
  return `/api/world/runners/${id}/t3/retry`;
}

export interface T3PairBody {
  bridge_runner_id: string;
  pairing_url?: string;
  pairing_code?: string;
  name?: string;
}

export interface T3RepairBody {
  bridge_runner_id?: string;
  pairing_url?: string;
  pairing_code?: string;
}

export function buildT3PairPayload(params: {
  bridgeRunnerId: string;
  pairingUrl: string;
  pairingCode: string;
  name?: string;
}): T3PairBody {
  const trimmedName = params.name?.trim();
  return {
    bridge_runner_id: params.bridgeRunnerId,
    pairing_url: params.pairingUrl,
    pairing_code: params.pairingCode,
    ...(trimmedName ? { name: trimmedName } : {}),
  };
}

export function buildT3RepairPayload(params: {
  bridgeRunnerId: string;
  pairingUrl: string;
  pairingCode: string;
}): T3RepairBody {
  return {
    bridge_runner_id: params.bridgeRunnerId,
    pairing_url: params.pairingUrl,
    pairing_code: params.pairingCode,
  };
}

type T3FetchResult<T> =
  | { ok: true; data: T }
  | { ok: false; status: number; message: string; code?: string };

async function readT3Response<T>(res: Response): Promise<T3FetchResult<T>> {
  if (!res.ok) {
    const err = (await res.json().catch(() => null)) as { error?: string; message?: string } | null;
    return {
      ok: false,
      status: res.status,
      message: err?.message ?? res.statusText,
      code: err?.error,
    };
  }
  return { ok: true, data: (await res.json()) as T };
}

export async function postT3Pair(body: T3PairBody, fetchImpl: typeof fetch = fetch): Promise<T3FetchResult<RunnerView>> {
  const res = await fetchImpl(T3_PAIR_ENDPOINT, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return readT3Response<RunnerView>(res);
}

export async function postT3Repair(id: string, body: T3RepairBody, fetchImpl: typeof fetch = fetch): Promise<T3FetchResult<RunnerView>> {
  const res = await fetchImpl(t3RepairEndpoint(id), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return readT3Response<RunnerView>(res);
}

export async function postT3Retry(id: string, fetchImpl: typeof fetch = fetch): Promise<T3FetchResult<{ ok: boolean }>> {
  const res = await fetchImpl(t3RetryEndpoint(id), {
    method: "POST",
  });
  return readT3Response<{ ok: boolean }>(res);
}
export function notifyDevicesStale() {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(DEVICES_STALE_EVENT));
}

export function openDeviceSettings(id: string) {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(OPEN_DEVICE_EVENT, { detail: { id } }));
}

export function pickDefaultBridgeRunner(runners: RunnerView[], preferredId?: string | null): RunnerView | null {
  const candidates = runners.filter((r) => r.platform !== "t3code");
  if (preferredId) {
    const preferred = candidates.find((r) => r.id === preferredId && r.status === "online");
    if (preferred) return preferred;
  }
  const onlineMac = candidates.find((r) => r.platform === "macos" && r.status === "online");
  if (onlineMac) return onlineMac;
  const anyOnline = candidates.find((r) => r.status === "online");
  if (anyOnline) return anyOnline;
  if (preferredId) {
    const offlinePreferred = candidates.find((r) => r.id === preferredId);
    if (offlinePreferred) return offlinePreferred;
  }
  return candidates[0] ?? null;
}

export function formatT3Confirmation(runner: RunnerView): string {
  const providers = t3DeviceProviders(runner);
  const count = t3DeviceProjects(runner).length;
  const projectLabel = count === 1 ? "1 project" : `${count} projects`;
  const providerLabel = providers.length > 0 ? providers.join(", ") : "T3 Code";
  return `Connected: ${runner.name} (${providerLabel} - ${projectLabel})`;
}
