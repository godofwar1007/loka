import { test } from "node:test";
import assert from "node:assert/strict";
import {
  applyMessageEditedEvent,
  buildQuestStageRail,
  canonicalQuestRowIds,
  cardReceiptSummary,
  createAgentMessageCache,
  createAgentProgressStore,
  createRetainedCache,
  dedupeLegacyQuestMessages,
  deriveCardState,
  groupSettledReceipts,
  isCardSettled,
  isDeclineAction,
  isHighRiskChoice,
  isSettledReceiptMessage,
  latestMessageCreatedAt,
  mergeMessageDelta,
  questReceiptLabel,
  receiptGroupKeyForFoldedMessage,
  renderedQuestIdsInWindow,
  shouldCollapseQuestCard,
} from "./agent-chat.ts";

const message = (id, created_at, body = id) => ({ id, created_at, body });

test("agent progress only wakes subscribers for that agent", () => {
  const store = createAgentProgressStore();
  let alpha = 0;
  let beta = 0;
  const stopAlpha = store.subscribe("alpha", () => alpha++);
  store.subscribe("beta", () => beta++);

  store.set("alpha", "Reading");
  store.set("alpha", "Reading");
  store.set("beta", "Writing");
  store.clear("alpha");
  stopAlpha();
  store.set("alpha", "Done");

  assert.equal(alpha, 2);
  assert.equal(beta, 1);
  assert.equal(store.get("alpha"), "Done");
  assert.equal(store.get("beta"), "Writing");
});

test("agent progress records bounded step trails with completion timestamps", () => {
  const store = createAgentProgressStore();
  assert.deepEqual(store.getSteps("alpha"), []);

  store.set("alpha", "Reading live-thinking.tsx", 1000);
  store.set("alpha", "Reading live-thinking.tsx", 1500);
  store.set("alpha", "Running tests", 3200);
  store.set("alpha", "Drafting reply", 5400);

  const steps = store.getSteps("alpha");
  assert.equal(steps.length, 3);
  assert.equal(steps[0].text, "Reading live-thinking.tsx");
  assert.equal(steps[0].startedAt, 1000);
  assert.equal(steps[0].finishedAt, 3200);
  assert.equal(steps[1].text, "Running tests");
  assert.equal(steps[1].finishedAt, 5400);
  assert.equal(steps[2].text, "Drafting reply");
  assert.equal(steps[2].finishedAt, null);

  for (let i = 0; i < 30; i += 1) {
    store.set("alpha", `Step ${i}`, 6000 + i * 100);
  }
  assert.equal(store.getSteps("alpha").length, 24);
  assert.equal(store.getSteps("alpha").at(-1).text, "Step 29");

  store.clear("alpha");
  assert.equal(store.get("alpha"), null);
  assert.deepEqual(store.getSteps("alpha"), []);
});

test("message deltas retain history, replace edits, and sort ties", () => {
  const first = message("a", "2026-01-01T00:00:00.000Z", "old");
  const second = message("b", "2026-01-01T00:01:00.000Z");
  const current = [first, second];
  const next = mergeMessageDelta(current, [message("c", second.created_at), message("a", first.created_at, "edited")]);

  assert.deepEqual(next.map(({ id, body }) => ({ id, body })), [
    { id: "a", body: "edited" },
    { id: "b", body: "b" },
    { id: "c", body: "c" },
  ]);
  assert.equal(next[1], second);
  assert.equal(mergeMessageDelta(next, []), next);
  assert.equal(latestMessageCreatedAt(next), second.created_at);
});

test("message cache keeps the latest rows and evicts the least recently used agent", () => {
  const cache = createAgentMessageCache({ maxAgents: 2, maxBytes: 100_000, maxMessages: 2 });
  cache.set("alpha", [message("a1", "1"), message("a2", "2"), message("a3", "3")]);
  cache.set("beta", [message("b1", "1")]);

  assert.deepEqual(cache.get("alpha").map(({ id }) => id), ["a2", "a3"]);
  cache.set("gamma", [message("g1", "1")]);

  assert.equal(cache.get("beta"), undefined);
  assert.equal(cache.get("alpha")[1].id, "a3");
  assert.equal(cache.get("gamma")[0].id, "g1");
});

test("message cache evicts agents to stay within its retained byte budget", () => {
  const cache = createAgentMessageCache({ maxAgents: 8, maxBytes: 1_500 });
  cache.set("alpha", [message("a", "1", "a".repeat(400))]);
  cache.set("beta", [message("b", "1", "b".repeat(400))]);

  assert.equal(cache.get("alpha"), undefined);
  assert.equal(cache.get("beta")[0].id, "b");
});

test("message cache drops an oversized replacement instead of retaining stale rows", () => {
  const cache = createAgentMessageCache({ maxAgents: 8, maxBytes: 2_000 });
  cache.set("alpha", [message("small", "1")]);
  cache.set("alpha", [message("large", "2", "x".repeat(2_000))]);

  assert.equal(cache.get("alpha"), undefined);
});

test("retained cache keeps full values within its limits and releases deleted entries", () => {
  const cache = createRetainedCache(2, 2_000);
  const full = { messages: [message("old", "1"), message("new", "2")] };
  cache.set("alpha", full);
  cache.set("beta", { messages: [message("beta", "1")] });

  assert.equal(cache.get("alpha"), full);
  cache.set("gamma", { messages: [message("gamma", "1")] });
  assert.equal(cache.get("beta"), undefined);
  cache.delete("alpha");
  assert.equal(cache.get("alpha"), undefined);
});

test("retained cache drops an oversized replacement", () => {
  const cache = createRetainedCache(8, 1_000);
  cache.set("alpha", { body: "small" });
  cache.set("alpha", { body: "x".repeat(1_000) });

  assert.equal(cache.get("alpha"), undefined);
});

const questMessage = (id, created_at, task_id, extraMeta = {}, extra = {}) => ({
  id,
  created_at,
  body: extra.body ?? "Summary",
  author_kind: "system",
  edited_at: extra.edited_at ?? null,
  meta: { kind: "quest", task_id, status: "done", ...extraMeta },
});

test("dedupeLegacyQuestMessages collapses repeated rows per task_id to the single newest canonical card", () => {
  const taskA = "11111111-1111-4111-8111-111111111111";
  const taskB = "22222222-2222-4222-8222-222222222222";
  const rows = [
    message("u1", "2026-12-22T09:00:00Z", "Start it"),
    questMessage("q1", "2026-12-22T09:01:00Z", taskA, { status: "started" }),
    questMessage("q2", "2026-12-22T09:05:00Z", taskA, { status: "done" }),
    questMessage("q3", "2026-12-22T09:10:00Z", taskA, { status: "done", merged: true }),
    questMessage("b1", "2026-12-22T09:11:00Z", taskB, { status: "started" }),
    message("a1", "2026-12-22T09:12:00Z", "All set"),
  ];

  const canonical = canonicalQuestRowIds(rows);
  assert.equal(canonical.get(taskA), "q3");
  assert.equal(canonical.get(taskB), "b1");

  const deduped = dedupeLegacyQuestMessages(rows);
  assert.deepEqual(
    deduped.map((m) => m.id),
    ["u1", "q3", "b1", "a1"],
  );
  assert.deepEqual(renderedQuestIdsInWindow(deduped), [taskA, taskB]);

  const withJump = dedupeLegacyQuestMessages(rows, "q1");
  assert.deepEqual(
    withJump.map((m) => m.id),
    ["u1", "q1", "q3", "b1", "a1"],
  );
});

test("canonicalQuestRowIds prefers a row updated via edited_at over a newer created_at duplicate", () => {
  const taskA = "11111111-1111-4111-8111-111111111111";
  const rows = [
    questMessage("q-canonical", "2026-12-22T09:01:00Z", taskA, { status: "done" }, { edited_at: "2026-12-22T09:30:00Z" }),
    questMessage("q-legacy", "2026-12-22T09:10:00Z", taskA, { status: "started" }),
  ];

  assert.equal(canonicalQuestRowIds(rows).get(taskA), "q-canonical");
  assert.deepEqual(
    dedupeLegacyQuestMessages(rows).map((m) => m.id),
    ["q-canonical"],
  );
});

test("shouldCollapseQuestCard folds clean terminal tasks and keeps active, review, needs_you, and failed tasks open", () => {
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, undefined, false, true), true);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "cancelled" }, undefined, false, true), true);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done", merged: true }, { status: "done" }, false, true), true);

  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, { status: "done" }, true, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, { status: "done" }, false, false), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "started" }, { status: "in_progress" }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, { status: "review" }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, { status: "in_progress", plan_waiting: true }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done" }, { status: "in_progress", decisions: { passed_up: 1 } }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done", error: "Push failed" }, { status: "done" }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "done", watching: true }, { status: "done" }, false, true), false);
  assert.equal(shouldCollapseQuestCard({ kind: "quest", status: "failed" }, { status: "failed" }, false, true), false);

  assert.equal(
    questReceiptLabel({ kind: "quest", status: "done", merged: true, pr_url: "https://github.com/acme/castle/pull/427" }, { status: "done" }),
    "PR #427 merged",
  );
  assert.equal(questReceiptLabel({ kind: "quest", status: "cancelled" }, { status: "cancelled" }), "Cancelled");
  assert.equal(questReceiptLabel({ kind: "quest", status: "done" }, { status: "done" }), "Done");
});

test("applyMessageEditedEvent patches canonical quest rows in place without reordering", () => {
  const taskA = "11111111-1111-4111-8111-111111111111";
  const initial = [
    message("u1", "2026-12-22T09:00:00Z", "Go"),
    questMessage("q1", "2026-12-22T09:01:00Z", taskA, { status: "started" }, { body: "Starting..." }),
    message("a1", "2026-12-22T09:02:00Z", "On it"),
  ];

  const patched = applyMessageEditedEvent(initial, {
    seq: 42,
    type: "message.edited",
    payload: {
      message_id: "q1",
      body: "Merged cleanly.",
      edited_at: "2026-12-22T09:15:00Z",
      quiet: true,
      meta: { kind: "quest", task_id: taskA, status: "done", merged: true, history: [{ status: "done", summary: "Merged cleanly." }] },
    },
  });

  assert.ok(patched);
  assert.deepEqual(
    patched.map((m) => m.id),
    ["u1", "q1", "a1"],
  );
  assert.equal(patched[1].body, "Merged cleanly.");
  assert.equal(patched[1].edited_at, "2026-12-22T09:15:00Z");
  assert.equal(patched[1].meta.merged, true);
  assert.equal(patched[1].meta.history.length, 1);

  assert.equal(
    applyMessageEditedEvent(initial, {
      seq: 43,
      type: "message.edited",
      payload: { message_id: "missing", body: "Nope" },
    }),
    null,
  );
});

test("deriveCardState, isHighRiskChoice, and cardReceiptSummary handle live and historical cards", () => {
  const draftsMsg = {
    body: "Ready to send renewal.",
    meta: {
      kind: "ask",
      drafts: [{ to: "dave@bellwether.io", subject: "Renewal", body: "Hi Dave" }],
    },
  };
  const draftsState = deriveCardState(draftsMsg, false);
  assert.ok(draftsState);
  assert.equal(draftsState.status, "waiting");
  assert.equal(draftsState.risk, "high");
  assert.equal(draftsState.steps?.length, 1);
  assert.equal(draftsState.steps?.[0].service, "email");
  assert.equal(isCardSettled(draftsState), false);

  const settledDrafts = deriveCardState(draftsMsg, true, "Send draft");
  assert.ok(settledDrafts);
  assert.equal(settledDrafts.status, "settled");
  assert.equal(settledDrafts.steps?.[0].status, "done");
  assert.equal(isCardSettled(settledDrafts), true);
  assert.equal(cardReceiptSummary(draftsMsg, settledDrafts), "Send draft");

  const hostMsg = {
    body: "Run build cleanup",
    meta: {
      kind: "ask",
      host_access: { command: "rm -rf build", scopes: ["this agent", "all agents"] },
    },
  };
  const dismissedHost = deriveCardState(hostMsg, true, "Not now");
  assert.ok(dismissedHost);
  assert.equal(dismissedHost.status, "dismissed");
  assert.equal(dismissedHost.risk, "high");
  assert.equal(isHighRiskChoice("Always allow", dismissedHost, hostMsg.meta), true);
  assert.equal(isHighRiskChoice("Allow once", dismissedHost, hostMsg.meta), false);
  assert.equal(isHighRiskChoice("Not now", dismissedHost, hostMsg.meta), false);

  const planMsg = {
    body: "Review plan",
    meta: { kind: "ask", plan: { task_id: "t1", session_id: "s1" } },
  };
  const planState = deriveCardState(planMsg, false);
  assert.ok(planState);
  assert.equal(planState.risk, "low");
  assert.equal(isHighRiskChoice("Approve plan", planState, planMsg.meta), false);
});

test("buildQuestStageRail maps plan, build milestones, review, publish, and failure states", () => {
  const runningSteps = buildQuestStageRail(
    { kind: "quest", status: "started" },
    {
      id: "t1",
      title: "Ship Phase 2",
      status: "in_progress",
      repo: "acme/castle",
      pr_url: null,
      assigned_agent_id: null,
      assignee_user_id: null,
      result_content: null,
      plan_first: true,
      plan_waiting: false,
      milestones: [
        { id: "m1", title: "Server", status: "done", position: 1 },
        { id: "m2", title: "Web", status: "done", position: 2 },
        { id: "m3", title: "iOS", status: "active", position: 3 },
      ],
    },
    true,
  );
  assert.deepEqual(
    runningSteps.map((s) => [s.id, s.label, s.status, s.detail ?? null]),
    [
      ["plan", "Plan", "done", null],
      ["build", "Build (2/3)", "running", "iOS"],
    ],
  );

  const mergedSteps = buildQuestStageRail(
    {
      kind: "quest",
      status: "done",
      merged: true,
      verdict: "approved",
      pr_url: "https://github.com/acme/castle/pull/429",
    },
    undefined,
    false,
  );
  assert.deepEqual(
    mergedSteps.map((s) => [s.id, s.label, s.status]),
    [
      ["build", "Build", "done"],
      ["review", "Review", "done"],
      ["publish", "Publish", "done"],
      ["pr", "PR #429", "done"],
    ],
  );

  const failedSteps = buildQuestStageRail(
    { kind: "quest", status: "failed", error: "cargo clippy failed" },
    undefined,
    false,
  );
  const failedBuild = failedSteps.find((s) => s.id === "build");
  assert.equal(failedBuild?.status, "failed");
  assert.equal(failedBuild?.error, "cargo clippy failed");
});

test("isDeclineAction uses explicit card decline slots and structured draft skips instead of free-text prefixes", () => {
  assert.equal(isDeclineAction("Deny", { status: "waiting", risk: "high", decline_choice: "Deny" }), true);
  assert.equal(isDeclineAction("Allow once", { status: "waiting", risk: "high", decline_choice: "Deny" }), false);
  assert.equal(isDeclineAction("No problem, allow it", { status: "waiting", risk: "high", decline_choice: "Deny" }), false);
  assert.equal(isDeclineAction("Redirect", null, { kind: "ask", plan: { task_id: "t1", session_id: "s1" } }), true);
  assert.equal(isDeclineAction("Approve", null, { kind: "ask", plan: { task_id: "t1", session_id: "s1" } }), false);
  assert.equal(isDeclineAction("Wrap up as is", null, { kind: "ask", quest_cap: { task_id: "t1" } }), true);
  assert.equal(isDeclineAction("I can't right now", null, { kind: "ask", browser_help: { site: "GitHub", url: "https://github.com" } }), true);

  const draftsMeta = { kind: "ask", drafts: [{ to: "dave@bellwether.io", body: "Hi" }] };
  assert.equal(
    isDeclineAction("My decisions on your drafts:\n- Draft 1: skip it, do not send.", null, draftsMeta),
    true,
  );
  assert.equal(
    isDeclineAction("My decisions on your drafts:\n- Draft 1: approved, send it as written.", null, draftsMeta),
    false,
  );
  assert.equal(isDeclineAction("No problem, ship it!"), false);
  assert.equal(isDeclineAction("Not now"), true);
});

test("groupSettledReceipts stacks consecutive receipts, folds 4+ older entries, and preserves safety invariants", () => {
  const agentId = "agent-1";
  const doneQuest = (id, created_at) => ({
    id,
    agent_id: agentId,
    author_kind: "system",
    author_agent_id: agentId,
    body: "Merged",
    created_at,
    meta: { kind: "quest", task_id: `task-${id}`, title: `Task ${id}`, status: "done", merged: true },
  });
  const settledDrafts = (id, created_at) => ({
    id,
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: agentId,
    body: "Send quote",
    created_at,
    meta: {
      kind: "ask",
      drafts: [{ to: "dave@bellwether.io", body: "Quote" }],
      card_state: { status: "settled", risk: "high", approved_choice: "Send draft" },
    },
  });
  const settledRule = (id, created_at) => ({
    id,
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: agentId,
    body: "Rule",
    created_at,
    meta: {
      kind: "rule_offer",
      rule_offer: { agent_name: "Abhi", body: "Be brief", reason: "Clarity" },
      rule_offer_answered: { status: "saved", target: "agent", body: "Be brief" },
    },
  });
  const relayMsg = (id, created_at) => ({
    id,
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: "agent-2",
    body: "Handing back findings",
    created_at,
    meta: {},
  });
  const settledOutcome = (id, created_at) => ({
    id,
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: agentId,
    body: "Outcome",
    created_at,
    meta: {
      kind: "outcome_offer",
      outcome_offer: { title: "Create schedule", summary: "Run daily", accept_label: "Create", accept_message: "Create it" },
      outcome_offer_answered: { status: "dismissed" },
    },
  });
  const hiddenEcho = {
    id: "echo-1",
    agent_id: agentId,
    author_kind: "user",
    author_user_id: "u1",
    body: "Send draft",
    created_at: "2026-12-22T10:02:30Z",
    meta: { answers: "r2" },
  };
  const openAsk = {
    id: "open-ask",
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: agentId,
    body: "Should we deploy?",
    created_at: "2026-12-22T10:10:00Z",
    meta: { kind: "ask", choices: ["Deploy", "Not now"], card_state: { status: "waiting", risk: "low" } },
  };
  const activeQuest = {
    id: "active-q",
    agent_id: agentId,
    author_kind: "system",
    author_agent_id: agentId,
    body: "Building",
    created_at: "2026-12-22T10:11:00Z",
    meta: { kind: "quest", task_id: "task-live", title: "Live task", status: "started" },
  };
  const failedQuest = {
    id: "failed-q",
    agent_id: agentId,
    author_kind: "system",
    author_agent_id: agentId,
    body: "Failed",
    created_at: "2026-12-22T10:12:00Z",
    meta: { kind: "quest", task_id: "task-fail", title: "Failed task", status: "failed", error: "tests failed" },
  };
  const unifiedProseCard = {
    id: "prose-card",
    agent_id: agentId,
    author_kind: "agent",
    author_agent_id: agentId,
    body: "Important context.",
    created_at: "2026-12-22T10:13:00Z",
    meta: {
      kind: "ask",
      reply_context: "Important context that must stay visible.",
      choices: ["Yes"],
      card_state: { status: "settled", risk: "low", approved_choice: "Yes" },
    },
  };
  const userMsg = {
    id: "u-msg",
    agent_id: agentId,
    author_kind: "user",
    author_user_id: "u1",
    body: "Thanks!",
    created_at: "2026-12-22T10:14:00Z",
    meta: {},
  };

  const timeline = [
    doneQuest("r1", "2026-12-22T10:01:00Z"),
    settledDrafts("r2", "2026-12-22T10:02:00Z"),
    hiddenEcho,
    settledRule("r3", "2026-12-22T10:03:00Z"),
    doneQuest("r4", "2026-12-22T10:04:00Z"),
    settledOutcome("r5", "2026-12-22T10:05:00Z"),
    openAsk,
    activeQuest,
    failedQuest,
    unifiedProseCard,
    userMsg,
    doneQuest("d1", "2026-12-22T11:01:00Z"),
    doneQuest("d2", "2026-12-22T11:02:00Z"),
    relayMsg("relay-1", "2026-12-22T11:03:00Z"),
    relayMsg("relay-2", "2026-12-22T11:04:00Z"),
    doneQuest("d3", "2026-12-23T09:01:00Z"),
    doneQuest("d4", "2026-12-23T09:02:00Z"),
  ];

  const grouped = groupSettledReceipts(timeline, {
    agentId,
    ownsAgent: true,
    ignoredIds: new Set(["echo-1"]),
    openInputIds: new Set(["open-ask"]),
    sameDayFn: (a, b) => a.slice(0, 10) === b.slice(0, 10),
  });

  assert.equal(grouped[0].kind, "receipt_group");
  assert.deepEqual(
    grouped[0].messages.map((m) => m.id),
    ["r1", "r2", "r3", "r4", "r5"],
  );
  assert.equal(grouped[0].foldedCount, 3);
  assert.equal(grouped[0].visibleTailStart, 3);
  assert.equal(receiptGroupKeyForFoldedMessage(grouped, "r2"), "receipt-group:r1");
  assert.equal(receiptGroupKeyForFoldedMessage(grouped, "r4"), null);

  const nonGroupIds = grouped.filter((item) => item.kind === "message").map((item) => item.message.id);
  assert.deepEqual(nonGroupIds, ["open-ask", "active-q", "failed-q", "prose-card", "u-msg", "relay-1", "relay-2"]);

  const laterGroups = grouped.filter((item) => item.kind === "receipt_group").slice(1);
  assert.equal(laterGroups.length, 2);
  assert.deepEqual(laterGroups[0].messages.map((m) => m.id), ["d1", "d2"]);
  assert.equal(laterGroups[0].foldedCount, 0);
  assert.deepEqual(laterGroups[1].messages.map((m) => m.id), ["d3", "d4"]);
  assert.equal(laterGroups[1].foldedCount, 0);

  const relayRun = ["a", "b", "c", "d", "e"].map((id, i) => relayMsg(id, `2026-12-22T12:0${i}:00Z`));
  const shape = (items) => items.map((item) => (item.kind === "message" ? item.message.id : [item.kind, ...item.messages.map((m) => m.id)]));
  const relayFold = groupSettledReceipts([doneQuest("q1", "2026-12-22T11:59:00Z"), ...relayRun], { agentId });
  assert.deepEqual(shape(relayFold), ["q1", ["relay_fold", "a", "b", "c"], "d", "e"]);
  assert.equal(receiptGroupKeyForFoldedMessage(relayFold, "b"), "relay-fold:a");
  assert.equal(receiptGroupKeyForFoldedMessage(relayFold, "d"), null);
  assert.deepEqual(shape(groupSettledReceipts(relayRun.slice(0, 3), { agentId })), ["a", "b", "c"]);
  assert.deepEqual(
    shape(groupSettledReceipts(relayRun.map((m) => (m.id === "c" ? { ...m, reply_count: 1 } : m)), { agentId })),
    ["a", "b", "c", "d", "e"],
  );

  assert.equal(
    isSettledReceiptMessage(doneQuest("live-job-q", "2026-12-22T12:00:00Z"), {
      agentId,
      liveJobTaskIds: new Set(["task-live-job-q"]),
    }),
    false,
  );
});

