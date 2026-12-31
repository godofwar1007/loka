import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, extname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  applyLiveEvent,
  clearLiveRun,
  formatThoughtDuration,
  getLiveAgentVersion,
  getLiveChatDraft,
  getLiveRun,
  getLiveRunVersion,
  markRunCompleted,
  resetLiveStore,
  settleCompletedRuns,
  stableMessageKey,
  stripControlBlocks,
  subscribeLiveAgent,
  subscribeLiveRun,
  thoughtDurationOf,
  wasRunStreamed,
} from "./live-stream.ts";
import {
  DRAFT_EVENT,
  flushDrafts,
  readDraft,
  resetDraftsForTests,
  saveDraft,
} from "../components/world/drafts.ts";
import {
  dayLabel,
  formatDateTime,
  formatMediumDateTime,
  formatMonthDay,
  messageStamp,
  messageTime,
  sameDay,
} from "./date-format.ts";
const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (path) => readFileSync(join(root, path), "utf8");

function rustConst(file, name) {
  const found = read(file).match(new RegExp(`pub const ${name}: &str = "([^"]+)";`));
  assert.ok(found, `${name} in ${file}`);
  return found[1];
}

function rustKinds() {
  const list = read("shared/src/signals.rs").match(/pub const KINDS: \[&str; \d+\] = \[([^\]]+)\];/);
  assert.ok(list, "KINDS in shared/src/signals.rs");
  const consts = { "crate::typing::EVENT": rustConst("shared/src/typing.rs", "EVENT"), "crate::canvas::PRESENCE_EVENT": rustConst("shared/src/canvas.rs", "PRESENCE_EVENT") };
  return list[1].split(",").map((part) => part.trim()).filter(Boolean).map((part) => consts[part] ?? JSON.parse(part));
}

function listed(file, pattern) {
  const found = read(file).match(pattern);
  assert.ok(found, `live event list in ${file}`);
  return [...found[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

test("web and server agree on which events are live only", () => {
  const server = rustKinds().sort();
  assert.deepEqual(listed("frontend/lib/world.ts", /LIVE_EVENTS: ReadonlySet<string> = new Set\(\[([^\]]+)\]\)/).sort(), server);
  assert.ok(server.includes("agent.typing") && server.includes("presence.canvas"));
});

const TEMPLATE_HEADINGS = ["Quest folder:", "Workspace:", "Your brief:", "Focus especially on", "Address every finding", "[follow-up from", "pulled you aside", "Task: "];
const SOURCES = ["frontend/components", "frontend/app", "frontend/lib"];

function files(dir) {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "node_modules" ? [] : files(path);
    return [".ts", ".tsx", ".swift"].includes(extname(entry.name)) && !entry.name.includes(".test.") ? [path] : [];
  });
}

test("no client reads what was asked out of a run's prompt text", () => {
  const offenders = SOURCES.flatMap(files).flatMap((path) => {
    const text = read(path);
    return TEMPLATE_HEADINGS.filter((heading) => text.includes(heading) && /prompt/i.test(text.slice(Math.max(0, text.indexOf(heading) - 300), text.indexOf(heading) + 300))).map((heading) => `${relative(root, join(root, path))}: ${heading}`);
  });
  assert.deepEqual(offenders, []);
});

function rustSources(dir) {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name).split(sep).join("/");
    if (entry.isDirectory()) return rustSources(path);
    return extname(entry.name) === ".rs" ? [path] : [];
  });
}

test("runs are copied only through clone_run, which always carries what was asked", () => {
  const copies = ["shared/src", "agent/src", "api/src"].flatMap(rustSources).filter((path) => !path.includes("/tests/")).flatMap((path) => {
    const text = read(path);
    const shipped = text.replace(/\n#\[cfg\(test\)\]\n(pub )?mod [\s\S]*?\n}\n/g, (block) => "\n".repeat(block.split("\n").length - 1));
    return [...shipped.matchAll(/INSERT INTO session_runs[^"]*?FROM session_runs/g)].map((m) => `${path}:${shipped.slice(0, m.index).split("\n").length}`);
  });
  assert.equal(copies.length, 1, `only clone_run may copy a run: ${copies.join(", ")}`);
  assert.match(copies[0], /^shared\/src\/world\/runs\.rs:/);
  const clone = read("shared/src/world/runs.rs").match(/pub async fn clone_run[\s\S]*?\n}\n/);
  assert.ok(clone && /request\)/.test(clone[0]) && /ELSE request END/.test(clone[0]), "clone_run copies request");
});

test("agent tools and voice calls read activity only through agent_feed, which drops quiet notes", () => {
  const readers = [...rustSources("agent/src/world"), "api/src/routes/voice.rs"].filter((path) => !path.includes("/tests/")).flatMap((path) => {
    const shipped = read(path).replace(/\n#\[cfg\(test\)\]\n(pub )?mod [\s\S]*?\n}\n/g, "\n");
    return /\.recent_events(_in|_of)?\(/.test(shipped) ? [path] : [];
  });
  assert.deepEqual(readers, []);
  assert.match(read("shared/src/world/messages.rs"), /pub async fn agent_feed[\s\S]*?payload->>'quiet', ''\) <> 'true'/);
});

function liveFrame(overrides = {}) {
  return {
    seq: 0,
    type: "run.live",
    agent_id: "agent-1",
    session_id: "sess-1",
    run_id: "run-1",
    task_id: null,
    payload: {
      kind: "text",
      run_kind: "turn",
      block_id: 1,
      seq: 1,
      delta: "Hello ",
      done: false,
      started_at_ms: 100,
      chat: true,
      chat_surface: "main",
    },
    created_at: "2026-12-09T00:00:00Z",
    ...overrides,
  };
}

test("applyLiveEvent coalesces deltas, deduplicates seq, reclassifies commentary, and strips control blocks", () => {
  resetLiveStore();
  applyLiveEvent(liveFrame());
  applyLiveEvent(liveFrame({ payload: { ...liveFrame().payload, seq: 1, delta: "DUP" } }));
  applyLiveEvent(liveFrame({ payload: { ...liveFrame().payload, seq: 2, delta: "world <!-- actions [{\"type\":\"status\"}] actions -->", done: true } }));

  let run = getLiveRun("run-1");
  assert.ok(run);
  assert.equal(run.blocks.length, 1);
  assert.equal(run.blocks[0].done, true);
  assert.equal(stripControlBlocks(run.blocks[0].text), "Hello world");
  assert.equal(wasRunStreamed("run-1"), true);

  applyLiveEvent(liveFrame({ payload: { ...liveFrame().payload, kind: "submessage", seq: 3, delta: "", done: true } }));
  run = getLiveRun("run-1");
  assert.equal(run?.blocks[0].kind, "submessage");
  assert.equal(getLiveChatDraft("agent-1", { surface: "main", persistedRunIds: new Set() }), null);
});

test("getLiveChatDraft routes main, aside, and quick strictly by chat_surface and ignores direct runs", () => {
  resetLiveStore();
  applyLiveEvent(liveFrame({ run_id: "run-direct", payload: { kind: "submessage", run_kind: "direct", block_id: 1, seq: 1, delta: "Folder work", done: false, started_at_ms: 5, chat: false } }));
  applyLiveEvent(liveFrame({ run_id: "run-talk", payload: { kind: "text", run_kind: "turn", block_id: 1, seq: 1, delta: "Main reply", done: false, started_at_ms: 10, chat: true, chat_surface: "main" } }));
  applyLiveEvent(liveFrame({ run_id: "run-aside", payload: { kind: "text", run_kind: "aside", block_id: 1, seq: 1, delta: "Side reply", done: false, started_at_ms: 10, chat: true, chat_surface: "aside" } }));
  applyLiveEvent(liveFrame({ run_id: "run-quick", payload: { kind: "text", run_kind: "quick", block_id: 1, seq: 1, delta: "Quick reply", done: false, started_at_ms: 10, chat: true, chat_surface: "quick", quick_session_id: "qs-1" } }));

  const talk = getLiveChatDraft("agent-1", { surface: "main", persistedRunIds: new Set() });
  assert.equal(talk?.runId, "run-talk");
  assert.equal(talk?.text, "Main reply");

  const aside = getLiveChatDraft("agent-1", { surface: "aside", persistedRunIds: new Set() });
  assert.equal(aside?.runId, "run-aside");
  assert.equal(aside?.text, "Side reply");

  assert.equal(getLiveChatDraft("agent-1", { surface: "quick", quickSessionId: null, persistedRunIds: new Set() }), null);
  const quick = getLiveChatDraft("agent-1", { surface: "quick", quickSessionId: "qs-1", persistedRunIds: new Set() });
  assert.equal(quick?.runId, "run-quick");
  assert.equal(quick?.text, "Quick reply");

  assert.equal(getLiveChatDraft("agent-1", { surface: "main", persistedRunIds: new Set(["run-talk"]) }), null);

  markRunCompleted("run-aside");
  assert.equal(getLiveChatDraft("agent-1", { surface: "aside", persistedRunIds: new Set() })?.runId, "run-aside");
  settleCompletedRuns("agent-1", { surface: "aside" });
  assert.equal(getLiveChatDraft("agent-1", { surface: "aside", persistedRunIds: new Set() }), null);
  assert.equal(getLiveChatDraft("agent-1", { surface: "main", persistedRunIds: new Set() })?.runId, "run-talk");

  clearLiveRun("run-talk");
  assert.equal(getLiveRun("run-talk"), null);
  assert.equal(wasRunStreamed("run-talk"), true);
});

test("stableMessageKey matches live run key for primary agent message only", () => {
  const seen = new Set();
  assert.equal(stableMessageKey({ id: "u1", author_kind: "user", run_id: "r1" }, seen), "u1");
  assert.equal(stableMessageKey({ id: "a1", author_kind: "agent", run_id: "r1" }, seen), "run:r1");
  assert.equal(stableMessageKey({ id: "a2", author_kind: "agent", run_id: "r1" }, seen), "a2");
  assert.equal(stableMessageKey({ id: "a3", author_kind: "agent", run_id: null }, seen), "a3");
  assert.equal(formatThoughtDuration({ durationMs: 420 }), "Thought for a moment");
  assert.equal(formatThoughtDuration({ durationMs: 4200 }), "Thought for 4s");
});

test("live-stream per-agent and per-run subscriptions isolate Agent A from Agent B tokens", () => {
  resetLiveStore();
  let agentACalls = 0;
  let agentBCalls = 0;
  let runACalls = 0;
  let runBCalls = 0;
  const unsubA = subscribeLiveAgent("agent-a", () => {
    agentACalls += 1;
  });
  const unsubB = subscribeLiveAgent("agent-b", () => {
    agentBCalls += 1;
  });
  const unsubRunA = subscribeLiveRun("run-a", () => {
    runACalls += 1;
  });
  const unsubRunB = subscribeLiveRun("run-b", () => {
    runBCalls += 1;
  });
  const startAgentAVer = getLiveAgentVersion("agent-a");
  const startRunAVer = getLiveRunVersion("run-a");

  try {
    for (let i = 1; i <= 5; i += 1) {
      applyLiveEvent(
        liveFrame({
          agent_id: "agent-b",
          session_id: "sess-b",
          run_id: "run-b",
          payload: {
            ...liveFrame().payload,
            seq: i,
            delta: `chunk-${i}`,
            done: false,
            chat: true,
            chat_surface: "main",
          },
        }),
      );
    }
    assert.equal(agentACalls, 0);
    assert.equal(runACalls, 0);
    assert.equal(getLiveAgentVersion("agent-a"), startAgentAVer);
    assert.equal(getLiveRunVersion("run-a"), startRunAVer);
    assert.equal(agentBCalls, 5);
    assert.equal(runBCalls, 5);
    assert.equal(getLiveChatDraft("agent-b", { surface: "main", persistedRunIds: new Set() })?.text, "chunk-1chunk-2chunk-3chunk-4chunk-5");
    assert.equal(getLiveChatDraft("agent-a", { surface: "main", persistedRunIds: new Set() }), null);

    markRunCompleted("run-b");
    assert.equal(agentACalls, 0);
    assert.equal(runACalls, 0);
    assert.equal(agentBCalls, 6);
    assert.equal(runBCalls, 6);
  } finally {
    unsubA();
    unsubB();
    unsubRunA();
    unsubRunB();
    resetLiveStore();
  }
});

test("drafts debounce localStorage writes, flush immediately on flushDrafts, and emit world:drafts only on empty flip", () => {
  const prevWindow = globalThis.window;
  const stored = new Map();
  let setCalls = 0;
  let removeCalls = 0;
  const draftEvents = [];
  const listeners = new Map();

  globalThis.window = {
    localStorage: {
      getItem: (k) => (stored.has(k) ? stored.get(k) : null),
      setItem: (k, v) => {
        setCalls += 1;
        stored.set(k, v);
      },
      removeItem: (k) => {
        removeCalls += 1;
        stored.delete(k);
      },
    },
    addEventListener: (type, fn) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener: () => {},
    dispatchEvent: (ev) => {
      if (ev.type === DRAFT_EVENT) draftEvents.push(ev.detail);
      return true;
    },
  };

  try {
    resetDraftsForTests();
    saveDraft("agent:a1", "h");
    saveDraft("agent:a1", "he");
    saveDraft("agent:a1", "hello");
    assert.equal(readDraft("agent:a1"), "hello");
    assert.equal(setCalls, 0);
    assert.deepEqual(draftEvents, ["agent:a1"]);

    flushDrafts("agent:a1");
    assert.equal(setCalls, 1);
    assert.equal(stored.get("world.draft.agent:a1"), "hello");

    saveDraft("agent:a1", "hello!");
    assert.deepEqual(draftEvents, ["agent:a1"]);

    saveDraft("agent:a1", "   ");
    assert.deepEqual(draftEvents, ["agent:a1", "agent:a1"]);
    flushDrafts();
    assert.equal(removeCalls, 1);
    assert.equal(stored.has("world.draft.agent:a1"), false);
  } finally {
    resetDraftsForTests();
    if (prevWindow === undefined) delete globalThis.window;
    else globalThis.window = prevWindow;
  }
});

test("performance guards: refetchOnWindowFocus is false and world Shimmer/SkeletonBar use GPU-composited transform", () => {
  const providers = read("frontend/app/providers.tsx");
  assert.match(providers, /refetchOnWindowFocus:\s*false/);
  const shimmer = read("frontend/components/world/shimmer.tsx");
  assert.doesNotMatch(shimmer, /animate-text-shimmer/);
  assert.match(shimmer, /animate-w-shimmer/);
  const skeleton = read("frontend/components/world/skeleton.tsx");
  assert.doesNotMatch(skeleton, /animate-text-shimmer/);
  assert.match(skeleton, /animate-w-shimmer/);
});

test("live-stream coalesces run.live token notifications to one rAF frame and flushes completion immediately", () => {
  resetLiveStore();
  const prevRaf = globalThis.requestAnimationFrame;
  const prevCancel = globalThis.cancelAnimationFrame;
  const frames = new Map();
  let nextFrameId = 1;
  globalThis.requestAnimationFrame = (cb) => {
    const id = nextFrameId++;
    frames.set(id, cb);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    frames.delete(id);
  };

  let calls = 0;
  const unsub = subscribeLiveAgent("agent-raf", () => {
    calls += 1;
  });
  try {
    for (let i = 1; i <= 5; i += 1) {
      applyLiveEvent(
        liveFrame({
          agent_id: "agent-raf",
          session_id: "sess-raf",
          run_id: "run-raf",
          payload: { ...liveFrame().payload, seq: i, delta: `t${i}`, done: false, chat: true, chat_surface: "main" },
        }),
      );
    }
    assert.equal(calls, 0);
    assert.equal(frames.size, 1);

    const [frameId, runFrame] = [...frames.entries()][0];
    frames.delete(frameId);
    runFrame(16);
    assert.equal(calls, 1);
    assert.equal(getLiveChatDraft("agent-raf", { surface: "main", persistedRunIds: new Set() })?.text, "t1t2t3t4t5");

    applyLiveEvent(
      liveFrame({
        agent_id: "agent-raf",
        session_id: "sess-raf",
        run_id: "run-raf",
        payload: { ...liveFrame().payload, seq: 6, delta: "!", done: false, chat: true, chat_surface: "main" },
      }),
    );
    assert.equal(calls, 1);
    assert.equal(frames.size, 1);

    markRunCompleted("run-raf");
    assert.equal(calls, 2);
    assert.equal(frames.size, 0);
  } finally {
    unsub();
    resetLiveStore();
    if (prevRaf === undefined) delete globalThis.requestAnimationFrame;
    else globalThis.requestAnimationFrame = prevRaf;
    if (prevCancel === undefined) delete globalThis.cancelAnimationFrame;
    else globalThis.cancelAnimationFrame = prevCancel;
  }
});

test("cached Intl.DateTimeFormat helpers match direct Date toLocale* formatting across sample timestamps", () => {
  const now = new Date(2026, 11, 12, 18, 30, 0);
  const samples = [
    new Date(2026, 11, 12, 9, 5, 12).toISOString(),
    new Date(2026, 11, 11, 16, 45, 0).toISOString(),
    new Date(2026, 11, 9, 14, 15, 30).toISOString(),
    new Date(2026, 6, 4, 12, 0, 0).toISOString(),
    new Date(2024, 0, 15, 15, 30, 59).toISOString(),
  ];
  for (const iso of samples) {
    const d = new Date(iso);
    assert.equal(messageTime(iso), d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }));
    assert.equal(formatDateTime(iso), d.toLocaleString());
    assert.equal(formatMonthDay(d, false), d.toLocaleDateString(undefined, { month: "short", day: "numeric" }));
    assert.equal(formatMonthDay(d, true), d.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" }));
    assert.equal(formatMediumDateTime(d), d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }));
  }
  assert.equal(messageStamp(samples[0], now), new Date(samples[0]).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }));
  assert.equal(messageStamp(samples[1], now), `Yesterday at ${new Date(samples[1]).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}`);
  assert.equal(
    messageStamp(samples[3], now),
    `${new Date(samples[3]).toLocaleDateString(undefined, { day: "numeric", month: "numeric", year: "2-digit" })}, ${new Date(samples[3]).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}`,
  );
  assert.equal(dayLabel(samples[0], now), "Today");
  assert.equal(dayLabel(samples[1], now), "Yesterday");
  assert.equal(dayLabel(samples[2], now), new Date(samples[2]).toLocaleDateString(undefined, { weekday: "long" }));
  assert.equal(dayLabel(samples[3], now), new Date(samples[3]).toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" }));
  assert.equal(dayLabel(samples[4], now), new Date(samples[4]).toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric" }));
  assert.equal(sameDay(new Date(2026, 11, 12, 8, 0, 0).toISOString(), new Date(2026, 11, 12, 17, 0, 0).toISOString()), true);
  assert.equal(sameDay(new Date(2026, 11, 11, 12, 0, 0).toISOString(), new Date(2026, 11, 12, 12, 0, 0).toISOString()), false);
});

test("a saved reply keeps how long the agent thought", () => {
  resetLiveStore();
  const live = (payload) => applyLiveEvent({ type: "run.live", agent_id: "agent-1", run_id: "run-thought", payload: { run_kind: "turn", chat: true, chat_surface: "main", ...payload } });
  live({ kind: "thinking", block_id: 1, seq: 1, delta: "First", done: true, duration_ms: 2000 });
  live({ kind: "thinking", block_id: 2, seq: 2, delta: "Second", done: true, duration_ms: 3000 });
  markRunCompleted("run-thought");
  settleCompletedRuns("agent-1", { surface: "main" });
  assert.equal(getLiveRun("run-thought"), null);
  assert.equal(thoughtDurationOf("run-thought"), 5000);
  resetLiveStore();
  assert.equal(thoughtDurationOf("run-thought"), 0);
});
