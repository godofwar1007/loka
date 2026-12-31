import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { FAILURE_OUTCOMES, failureFromPayload, failureOutcome, quietFor } from "./reply-outcome.ts";
import { applyLiveEvent, clearFailedReply, failLiveReply, getFailedReply, getLiveRun, resetLiveStore } from "./live-stream.ts";

const rust = readFileSync(new URL("../../shared/src/cli_errors.rs", import.meta.url), "utf8");
const failure = (kind, extra = {}) => ({ kind, timedOut: false, resetsAt: null, ...extra });
const live = (run, seq, payload) =>
  applyLiveEvent({ seq: 0, type: "run.live", agent_id: "a1", session_id: "s1", run_id: run, task_id: null, created_at: "2026-12-25T10:00:00Z", payload: { kind: "thinking", block_id: 1, seq, delta: "**Reading**\nnotes", done: false, started_at_ms: 1000, run_kind: "turn", chat: true, chat_surface: "main", ...payload } });

test("every failure the server can name has its own words", () => {
  const kinds = [...rust.matchAll(/FailureKind::\w+ => "([a-z_]+)"/g)].map((m) => m[1]);
  assert.ok(kinds.length >= 15);
  assert.deepEqual(Object.keys(FAILURE_OUTCOMES).sort(), kinds.sort());
  const labels = kinds.map((kind) => failureOutcome(failure(kind)).label);
  assert.equal(new Set(labels).size, labels.length);
});

test("limits say when they reset, and only while that is ahead", () => {
  const now = Date.parse("2026-12-25T10:00:00Z");
  assert.match(failureOutcome(failure("usage_limit", { resetsAt: "2026-12-25T12:00:00Z" }), now).label, /^Usage limit, resets .+/);
  assert.equal(failureOutcome(failure("usage_limit", { resetsAt: "2026-12-25T09:00:00Z" }), now).label, "Usage limit reached");
  assert.equal(failureOutcome(failure("auth", { resetsAt: "2026-12-25T12:00:00Z" }), now).label, "Sign-in needed");
});

test("a time limit and an unknown error stay honest", () => {
  assert.equal(failureOutcome(failureFromPayload("run.timed_out", {})).label, "Ran out of time");
  assert.equal(failureOutcome(failureFromPayload("run.failed", { failure: "brand_new" })).label, "Something went wrong");
  assert.equal(failureOutcome(failureFromPayload("run.failed", {})).hint, null);
});

test("silence is only mentioned once it is long", () => {
  assert.equal(quietFor(89), null);
  assert.equal(quietFor(125), "quiet for 2m");
  assert.equal(quietFor(7300), "quiet for 2h");
});

test("a failed reply keeps what was shown until the next one starts", () => {
  resetLiveStore();
  live("r1", 1, {});
  assert.equal(failLiveReply("a1", "r1", failure("network"), "turn", 5000), true);
  assert.equal(getLiveRun("r1"), null);
  assert.equal(getFailedReply("a1").thinking.done, true);
  assert.equal(getFailedReply("a1").thinking.durationMs, 4000);
  live("r2", 1, {});
  assert.equal(getFailedReply("a1"), null);
  resetLiveStore();
});

test("a turn that failed before showing anything still says so, other work does not", () => {
  resetLiveStore();
  assert.equal(failLiveReply("a1", "r1", failure("auth"), "turn"), true);
  assert.equal(getFailedReply("a1").thinking, null);
  clearFailedReply("a1");
  assert.equal(getFailedReply("a1"), null);
  assert.equal(failLiveReply("a1", "r2", failure("auth"), "task"), false);
  assert.equal(getFailedReply("a1"), null);
  resetLiveStore();
});

test("amber clears by waiting or sending again, red needs a change first", () => {
  const amber = Object.keys(FAILURE_OUTCOMES).filter((kind) => FAILURE_OUTCOMES[kind].tone === "warn");
  assert.deepEqual(amber.sort(), ["network", "overloaded", "rate_limited", "usage_limit"]);
});
