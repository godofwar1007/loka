import { test } from "node:test";
import assert from "node:assert/strict";
import { formatDuration, formatDurationMs } from "./duration.ts";
import { formatThoughtDuration } from "./live-stream.ts";

test("a running timer and its finished label read the same", () => {
  assert.equal(formatDuration(137), "2m 17s");
  assert.equal(formatThoughtDuration({ durationMs: 137000 }), "Thought for 2m 17s");
  assert.equal(formatDuration(125), "2m 05s");
  assert.equal(formatDuration(4503), "1h 15m");
});

test("short steps keep one decimal and never round into a wrong unit", () => {
  assert.equal(formatDurationMs(420), "420ms");
  assert.equal(formatDurationMs(2000), "2s");
  assert.equal(formatDurationMs(2340), "2.3s");
  assert.equal(formatDurationMs(9990), "10s");
  assert.equal(formatDurationMs(59900), "1m 00s");
});
