import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { parseReportChecks, withTaskVerifyCommand } from "./report-checks.ts";

test("parseReportChecks hides verification when unset and no runner check exists", () => {
  const empty = parseReportChecks(undefined, null);
  assert.deepEqual(empty.runner, []);
  assert.deepEqual(empty.author, []);

  const authorOnly = parseReportChecks(
    [{ check: "unit tests", how: "npm test", result: "pass" }],
    "   ",
  );
  assert.deepEqual(authorOnly.runner, []);
  assert.equal(authorOnly.author.length, 1);
});

test("parseReportChecks extracts runner-verified pass and fail rows with redacted output", () => {
  const passed = parseReportChecks(
    [
      { check: "unit tests", how: "npm test", result: "pass" },
      {
        check: "verify_command",
        how: "z3 specs/pr_actions.smt2",
        result: "pass",
        output: "unsat",
        runner: true,
      },
    ],
    "z3 specs/pr_actions.smt2",
  );
  assert.deepEqual(passed.runner, [
    {
      command: "z3 specs/pr_actions.smt2",
      status: "pass",
      output: "unsat",
      runnerVerified: true,
    },
  ]);
  assert.equal(passed.author.length, 1);

  const failedWithoutOutputField = parseReportChecks(
    [
      {
        check: "verify_command",
        how: "cargo test --locked",
        result: "fail: assertion failed at line 42",
        runner: true,
      },
    ],
    null,
  );
  assert.deepEqual(failedWithoutOutputField.runner, [
    {
      command: "cargo test --locked",
      status: "fail",
      output: "assertion failed at line 42",
      runnerVerified: true,
    },
  ]);
});

test("parseReportChecks shows pending row when verify_command is configured without a runner check", () => {
  const pending = parseReportChecks([], "cargo test --locked state_machine_bfs");
  assert.deepEqual(pending.runner, [
    {
      command: "cargo test --locked state_machine_bfs",
      status: "pending",
      output: "",
      runnerVerified: false,
    },
  ]);
});

test("withTaskVerifyCommand enriches report cards only and leaves verdict cards untouched", () => {
  const report = { kind: "report", data: { status: "done", summary: "Shipped" } };
  const verdict = { kind: "verdict", data: { verdict: "approve", summary: "Looks good" } };
  assert.equal(withTaskVerifyCommand(report, null), report);
  assert.deepEqual(withTaskVerifyCommand(report, "cargo test --locked"), {
    kind: "report",
    data: { status: "done", summary: "Shipped", verify_command: "cargo test --locked" },
  });
  assert.equal(withTaskVerifyCommand(verdict, "cargo test --locked"), verdict);
});

test("Task Room ReportCard wires parseReportChecks and StatusMark without colored status dots", () => {
  const panels = readFileSync(new URL("../components/world/panels.tsx", import.meta.url), "utf8");
  const room = readFileSync(new URL("../components/world/quest-room.tsx", import.meta.url), "utf8");
  assert.match(panels, /parseReportChecks\(d\.checks/);
  assert.match(panels, /<StatusMark status=\{check\.status\}/);
  assert.match(panels, /Runner verified/);
  assert.match(room, /withTaskVerifyCommand\(/);
});
