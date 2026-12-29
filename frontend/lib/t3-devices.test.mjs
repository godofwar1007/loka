import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  OPEN_T3_PAIR_EVENT,
  buildT3PairPayload,
  buildT3RepairPayload,
  formatT3Confirmation,
  parseDeviceRef,
  parseT3PairingInput,
  pickDefaultBridgeRunner,
  postT3Pair,
  postT3Repair,
  postT3Retry,
  requestT3Pair,
  resolveT3PairMode,
  t3DeviceSummary,
} from "./t3-devices.ts";

function makeRunner(overrides = {}) {
  return {
    id: "11111111-1111-1111-1111-111111111111",
    name: "Devbox",
    platform: "t3code",
    status: "online",
    last_seen_at: "2026-12-17T00:00:00Z",
    created_at: "2026-12-17T00:00:00Z",
    capabilities: {},
    shared: false,
    org_id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
    bridge_runner_id: "22222222-2222-2222-2222-222222222222",
    remote_url: "https://devbox.tailnet.ts.net",
    remote_environment_id: "env-1",
    ...overrides,
  };
}

test("parseDeviceRef accepts full UUID and short hex prefixes only", () => {
  assert.equal(
    parseDeviceRef("device:11111111-1111-1111-1111-111111111111"),
    "11111111-1111-1111-1111-111111111111",
  );
  assert.equal(parseDeviceRef("device:deadbeef"), "deadbeef");
  assert.equal(parseDeviceRef("device:abc"), null);
  assert.equal(parseDeviceRef("quest:11111111-1111-1111-1111-111111111111"), null);
  assert.equal(parseDeviceRef("device:../etc/passwd"), null);
});

test("parseT3PairingInput extracts URL and code from CLI output, query params, and bare re-pair codes", () => {
  const fromCli = parseT3PairingInput("Pair on Tailscale:\nhttps://devbox.tailnet.ts.net/pair?code=pair-abc-123\n");
  assert.equal(fromCli.ok, true);
  assert.equal(fromCli.baseUrl, "https://devbox.tailnet.ts.net");
  assert.equal(fromCli.host, "devbox.tailnet.ts.net");
  assert.equal(fromCli.pairingCode, "pair-abc-123");
  assert.equal(fromCli.suggestedName, "devbox");

  const withManualCode = parseT3PairingInput("https://gpu-01.tailnet.ts.net:8443/pair", "manual-code-9");
  assert.equal(withManualCode.ok, true);
  assert.equal(withManualCode.baseUrl, "https://gpu-01.tailnet.ts.net:8443");
  assert.equal(withManualCode.pairingCode, "manual-code-9");

  const multilineLabeled = parseT3PairingInput("URL: https://gpu-02.tailnet.ts.net\nPairing code: line-code-77");
  assert.equal(multilineLabeled.ok, true);
  assert.equal(multilineLabeled.baseUrl, "https://gpu-02.tailnet.ts.net");
  assert.equal(multilineLabeled.pairingCode, "line-code-77");

  const urlOnly = parseT3PairingInput("https://gpu-03.tailnet.ts.net");
  assert.equal(urlOnly.ok, true);
  assert.equal(urlOnly.baseUrl, "https://gpu-03.tailnet.ts.net");
  assert.equal(urlOnly.pairingCode, null);

  const bareRepairCode = parseT3PairingInput("fresh-repair-code", undefined, "https://devbox.tailnet.ts.net");
  assert.equal(bareRepairCode.ok, true);
  assert.equal(bareRepairCode.baseUrl, "https://devbox.tailnet.ts.net");
  assert.equal(bareRepairCode.pairingCode, "fresh-repair-code");

  const badScheme = parseT3PairingInput("ftp://devbox.tailnet.ts.net/pair?code=x");
  assert.equal(badScheme.ok, false);
});

test("t3DeviceSummary reports all actionable T3 failure and connected states", () => {
  const onlineMac = makeRunner({
    id: "22222222-2222-2222-2222-222222222222",
    name: "Studio Mac",
    platform: "macos",
    status: "online",
    bridge_runner_id: null,
    remote_url: null,
  });

  const connected = makeRunner({
    status: "online",
    capabilities: {
      backends: { claude: true, codex: true, cursor: false },
      projects: [
        { id: "p1", name: "world", path: "/repo/world" },
        { id: "p2", name: "infra", path: "/repo/infra" },
      ],
      bridge_online: true,
      bridge_name: "Studio Mac",
      t3_status: "connected",
    },
  });
  const okSummary = t3DeviceSummary(connected, [onlineMac]);
  assert.equal(okSummary.status, "connected");
  assert.deepEqual(okSummary.providers, ["Claude", "Codex"]);
  assert.equal(okSummary.projectsCount, 2);
  assert.equal(formatT3Confirmation(connected), "Connected: Devbox (Claude, Codex - 2 projects)");

  const unreachable = makeRunner({
    status: "offline",
    capabilities: {
      bridge_online: true,
      bridge_name: "Studio Mac",
      t3_error_code: "network_unreachable",
      t3_error: "Cannot reach devbox.tailnet.ts.net over Tailscale",
    },
  });
  const unreachSummary = t3DeviceSummary(unreachable, [onlineMac]);
  assert.equal(unreachSummary.status, "network_unreachable");
  assert.equal(unreachSummary.canRetry, true);
  assert.equal(unreachSummary.statusTitle, "Offline - cannot reach devbox.tailnet.ts.net over Tailscale");

  const bridgeDown = makeRunner({
    status: "offline",
    capabilities: {
      bridge_online: false,
      bridge_name: "Studio Mac",
      t3_status: "bridge_offline",
      t3_error_code: "bridge_offline",
    },
  });
  const bridgeSummary = t3DeviceSummary(bridgeDown, [{ ...onlineMac, status: "offline" }]);
  assert.equal(bridgeSummary.status, "bridge_offline");
  assert.equal(bridgeSummary.canRetry, false);
  assert.equal(bridgeSummary.statusTitle, "Bridge Mac (Studio Mac) is offline");

  const expired = makeRunner({
    status: "offline",
    capabilities: {
      bridge_online: true,
      t3_status: "needs_repair",
      t3_error_code: "auth_expired",
    },
  });
  const repairSummary = t3DeviceSummary(expired, [onlineMac]);
  assert.equal(repairSummary.status, "needs_repair");
  assert.equal(repairSummary.needsRepair, true);
  assert.equal(repairSummary.statusTitle, "30-day session expired or revoked");

  const mismatch = makeRunner({
    status: "offline",
    capabilities: {
      bridge_online: true,
      t3_error_code: "protocol_mismatch",
      t3_error: "T3 Code protocol mismatch on host: expected 2, got 1",
    },
  });
  const mismatchSummary = t3DeviceSummary(mismatch, [onlineMac]);
  assert.equal(mismatchSummary.status, "protocol_mismatch");
  assert.equal(mismatchSummary.protocolMismatch, true);
  assert.match(mismatchSummary.statusDetail ?? "", /expected 2, got 1/);
});

test("pickDefaultBridgeRunner prefers online macOS bridge and excludes t3code devices", () => {
  const t3 = makeRunner({ id: "t3-1", platform: "t3code", status: "online" });
  const offlineMac = makeRunner({ id: "mac-off", platform: "macos", status: "offline" });
  const onlineLinux = makeRunner({ id: "lin-on", platform: "linux", status: "online" });
  const onlineMac = makeRunner({ id: "mac-on", platform: "macos", status: "online" });

  assert.equal(pickDefaultBridgeRunner([t3, offlineMac, onlineLinux, onlineMac])?.id, "mac-on");
  assert.equal(pickDefaultBridgeRunner([t3, offlineMac, onlineLinux])?.id, "lin-on");
  assert.equal(pickDefaultBridgeRunner([t3]), null);
});

test("requestT3Pair dispatches OPEN_T3_PAIR_EVENT for pair and re-pair modes", () => {
  const previousWindow = globalThis.window;
  const previousCustomEvent = globalThis.CustomEvent;
  const target = new EventTarget();
  const seen = [];

  class TestCustomEvent extends Event {
    constructor(type, init) {
      super(type);
      this.detail = init?.detail;
    }
  }

  globalThis.CustomEvent = TestCustomEvent;
  globalThis.window = {
    dispatchEvent: (event) => target.dispatchEvent(event),
    addEventListener: (type, listener) => target.addEventListener(type, listener),
    removeEventListener: (type, listener) => target.removeEventListener(type, listener),
  };

  const onOpen = (event) => {
    seen.push({
      deviceId: event.detail?.deviceId ?? null,
      mode: resolveT3PairMode(event.detail?.deviceId),
    });
  };

  try {
    window.addEventListener(OPEN_T3_PAIR_EVENT, onOpen);
    requestT3Pair();
    requestT3Pair("11111111-1111-4111-8111-111111111111");
    window.removeEventListener(OPEN_T3_PAIR_EVENT, onOpen);
  } finally {
    globalThis.window = previousWindow;
    globalThis.CustomEvent = previousCustomEvent;
  }

  assert.deepEqual(seen, [
    { deviceId: null, mode: "pair" },
    { deviceId: "11111111-1111-4111-8111-111111111111", mode: "repair" },
  ]);
  assert.equal(resolveT3PairMode("   "), "pair");
  assert.equal(resolveT3PairMode(null), "pair");
});

test("postT3Pair, postT3Repair, and postT3Retry post exact API payloads and routes", async () => {
  const calls = [];
  const saved = makeRunner({
    id: "22222222-2222-4222-8222-222222222222",
    name: "gpu-devbox",
    platform: "t3code",
    status: "online",
    bridge_runner_id: "33333333-3333-4333-8333-333333333333",
    remote_url: "https://devbox.tailnet.ts.net",
  });

  const fakeFetch = async (url, init = {}) => {
    calls.push({
      url: String(url),
      method: init.method ?? "GET",
      headers: init.headers ?? {},
      body: typeof init.body === "string" ? JSON.parse(init.body) : null,
    });
    const payload = String(url).endsWith("/t3/retry") ? { ok: true } : saved;
    return new Response(JSON.stringify(payload), {
      status: String(url).endsWith("/t3/pair") ? 201 : 200,
      headers: { "content-type": "application/json" },
    });
  };

  const parsed = parseT3PairingInput("https://devbox.tailnet.ts.net/pair?code=pair-xyz-9");
  assert.equal(parsed.ok, true);

  const pairPayload = buildT3PairPayload({
    bridgeRunnerId: "33333333-3333-4333-8333-333333333333",
    pairingUrl: parsed.pairingUrl,
    pairingCode: parsed.pairingCode,
    name: "  gpu-devbox  ",
  });
  const paired = await postT3Pair(pairPayload, fakeFetch);
  assert.equal(paired.ok, true);
  assert.equal(paired.data.id, saved.id);

  const repairPayload = buildT3RepairPayload({
    bridgeRunnerId: "33333333-3333-4333-8333-333333333333",
    pairingUrl: parsed.pairingUrl,
    pairingCode: parsed.pairingCode,
  });
  const repaired = await postT3Repair(saved.id, repairPayload, fakeFetch);
  assert.equal(repaired.ok, true);
  assert.equal(repaired.data.id, saved.id);

  const retried = await postT3Retry(saved.id, fakeFetch);
  assert.equal(retried.ok, true);
  assert.equal(retried.data.ok, true);

  assert.deepEqual(calls, [
    {
      url: "/api/world/runners/t3/pair",
      method: "POST",
      headers: { "content-type": "application/json" },
      body: {
        bridge_runner_id: "33333333-3333-4333-8333-333333333333",
        pairing_url: "https://devbox.tailnet.ts.net/pair?code=pair-xyz-9",
        pairing_code: "pair-xyz-9",
        name: "gpu-devbox",
      },
    },
    {
      url: "/api/world/runners/22222222-2222-4222-8222-222222222222/t3/repair",
      method: "POST",
      headers: { "content-type": "application/json" },
      body: {
        bridge_runner_id: "33333333-3333-4333-8333-333333333333",
        pairing_url: "https://devbox.tailnet.ts.net/pair?code=pair-xyz-9",
        pairing_code: "pair-xyz-9",
      },
    },
    {
      url: "/api/world/runners/22222222-2222-4222-8222-222222222222/t3/retry",
      method: "POST",
      headers: {},
      body: null,
    },
  ]);

  const failed = await postT3Pair(
    pairPayload,
    async () => new Response(JSON.stringify({ error: "bridge_offline", message: "The selected bridge runner is offline" }), { status: 503 }),
  );
  assert.deepEqual(failed, {
    ok: false,
    status: 503,
    message: "The selected bridge runner is offline",
    code: "bridge_offline",
  });
});

test("T3 pairing modal uses full-screen body portal SCRIM above Settings and wires every entry point", () => {
  const readComponent = (rel) => readFileSync(new URL(rel, import.meta.url), "utf8");
  const modalSource = readComponent("../components/world/t3-device-modal.tsx");
  const overlaysSource = readComponent("../components/world/shell/shell-overlays.tsx");
  const devicesSource = readComponent("../components/world/desktop-devices.tsx");
  const setupSource = readComponent("../components/world/setup-hint.tsx");
  const paletteSource = readComponent("../components/world/desktop-command-palette.tsx");

  assert.ok(!modalSource.includes("SCRIM_PHONE"), "T3DeviceModal must use SCRIM, not bare SCRIM_PHONE");
  assert.ok(modalSource.includes('cn(SCRIM, "z-95")'), "T3DeviceModal scrim must use fixed full-screen SCRIM above Settings overlays");
  assert.ok(modalSource.includes("createPortal(") && modalSource.includes("document.body"), "T3PairHost must portal into document.body");
  assert.ok(modalSource.includes('contentClassName="z-100!"'), "WSelect dropdown inside T3DeviceModal must render above the z-95 modal");
  assert.ok(modalSource.includes("Loading bridge Macs"), "T3DeviceModal must render loading state while runners load");
  assert.ok(modalSource.includes("key={String(request.id)}"), "T3PairHost must keep a stable modal key while runners resolve");
  assert.ok(modalSource.includes("resolveT3PairMode(request?.deviceId)"), "T3PairHost must derive repair mode from request.deviceId");

  const globalStart = overlaysSource.indexOf("export const ShellGlobalOverlays");
  assert.ok(globalStart > 0, "ShellGlobalOverlays must exist");
  assert.ok(!overlaysSource.slice(0, globalStart).includes("<T3PairHost"), "T3PairHost must not mount inside ShellOverlays stage clip");
  assert.ok(overlaysSource.slice(globalStart).includes("<T3PairHost"), "T3PairHost must mount in ShellGlobalOverlays");

  assert.ok(devicesSource.includes("onClick={() => requestT3Pair()}"), "Settings > Devices Connect button must call requestT3Pair()");
  assert.ok(devicesSource.includes("onClick={() => requestT3Pair(runner.id)}"), "Settings > Devices Re-pair button must call requestT3Pair(runner.id)");
  assert.ok(setupSource.includes('feature.key === "t3code"') && setupSource.includes("onClick={() => requestT3Pair()}"), "setup:t3code card must call requestT3Pair()");
  assert.ok(paletteSource.includes('id: "connect-t3code"') && paletteSource.includes("run: () => requestT3Pair()"), "Cmd K connect-t3code action must call requestT3Pair()");
});
