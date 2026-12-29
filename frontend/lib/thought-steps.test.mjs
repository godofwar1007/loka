import { test } from "node:test";
import assert from "node:assert/strict";
import { formatDuration } from "./duration.ts";
import { buildThoughtProfile, extractSourceChips, parseThoughtSteps } from "./thought-steps.ts";

test("parseThoughtSteps splits bold and markdown headings into structured steps", () => {
  const raw = [
    "**Read chat components**",
    "Checked `live-thinking.tsx` and `agentic-ui.tsx` for spinner usage.",
    "",
    "### Verify house rules",
    "Confirmed `house-rules.test.mjs` bans pulse animations.",
  ].join("\n");

  const steps = parseThoughtSteps(raw);
  assert.equal(steps.length, 2);
  assert.equal(steps[0].title, "Read chat components");
  assert.match(steps[0].detail, /live-thinking\.tsx/);
  assert.deepEqual(steps[0].sources, ["live-thinking.tsx", "agentic-ui.tsx"]);
  assert.equal(steps[1].title, "Verify house rules");
  assert.deepEqual(steps[1].sources, ["house-rules.test.mjs"]);
});

test("extractSourceChips deduplicates basenames and respects limit", () => {
  const chips = extractSourceChips(
    "Read frontend/components/world/shimmer.tsx and shimmer.tsx, then edited agent-chat.ts and globals.css.",
    3,
  );
  assert.deepEqual(chips, ["shimmer.tsx", "agent-chat.ts", "globals.css"]);
});

test("buildThoughtProfile is deterministic and stays in normalized range", () => {
  const a = buildThoughtProfile("run-123", [0.4, 0.9, 0.5], 18);
  const b = buildThoughtProfile("run-123", [0.4, 0.9, 0.5], 18);
  assert.deepEqual(a, b);
  assert.equal(a.length, 18);
  for (const v of a) {
    assert.ok(v >= 0.16 && v <= 0.98, `expected value in [0.16, 0.98], got ${v}`);
  }
});

test("formatDuration formats seconds and minutes cleanly", () => {
  assert.equal(formatDuration(0), "0s");
  assert.equal(formatDuration(42), "42s");
  assert.equal(formatDuration(65), "1m 05s");
});
