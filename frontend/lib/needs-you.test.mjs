import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { askAllowsReply, choiceAnswers, needsYouItems, questionContext, questionLabel, uiReplyChoices, withoutReplyButtons } from "./needs-you.ts";
const anchor = (id, extra = {}) => ({
  id,
  agent_id: "a1",
  author_kind: "agent",
  input_label: "Needs your input",
  excerpt: "",
  created_at: `2026-12-15T10:0${id.slice(-1)}:00Z`,
  has_choices: false,
  has_drafts: false,
  ...extra,
});

const message = (id, extra = {}) => ({
  id,
  agent_id: "a1",
  author_kind: "agent",
  body: "",
  created_at: `2026-12-15T10:0${id.slice(-1)}:00Z`,
  session_role: null,
  meta: null,
  ...extra,
});

test("needsYouItems turns open anchors into questions in time order", () => {
  const anchors = [anchor("m2"), anchor("m1")];
  const messages = [
    message("m1", { body: "Who should see the 429 dashboard?\n\nMore detail here.", meta: { kind: "ask", choices: ["Admins", " Everyone "], suggestion: "Admins" } }),
    message("m2", { body: "Here is the plan.", input_label: "Approve the plan", input_tag: "decision", meta: { next: ["Go ahead", "Change step 2"] } }),
  ];
  const items = needsYouItems(anchors, messages, new Set());
  assert.deepEqual(items.map((item) => item.id), ["m1", "m2"]);
  assert.equal(items[0].label, "Who should see the 429 dashboard?");
  assert.deepEqual(items[0].choices, ["Admins", "Everyone"]);
  assert.equal(items[0].recommended, "Admins");
  assert.equal(items[0].ask, true);
  assert.equal(items[1].label, "Approve the plan");
  assert.equal(items[1].tag, "decision");
  assert.deepEqual(items[1].choices, ["Go ahead", "Change step 2"]);
  assert.equal(items[1].ask, false);
});

test("needsYouItems drops questions being answered and sends review asks to the chat", () => {
  const anchors = [anchor("m1"), anchor("m2")];
  const messages = [
    message("m1", { meta: { kind: "ask", choices: ["Yes"] } }),
    message("m2", { body: "Send these?", meta: { kind: "ask", choices: ["Approve", "Skip"], drafts: [{ body: "hi" }] } }),
  ];
  const items = needsYouItems(anchors, messages, new Set(["m1"]));
  assert.deepEqual(items.map((item) => item.id), ["m2"]);
  assert.equal(items[0].review, true);
  assert.deepEqual(items[0].choices, []);
  assert.equal(items[0].approval?.label, "Approve draft");
});

test("choiceAnswers folds picked options into the question and keeps typed answers", () => {
  const messages = [
    message("m1", { meta: { kind: "ask", choices: ["Admins", "Everyone"] } }),
    message("m2", { author_kind: "user", body: "admins", meta: { answers: "m1" } }),
    message("m3", { meta: { kind: "ask", choices: ["Yes", "No"] } }),
    message("m4", { author_kind: "user", body: "Only on weekdays", meta: { answers: "m3" } }),
    message("m5", { meta: { kind: "ask", choices: ["Ship it"] } }),
    message("m6", { author_kind: "user", body: "Ship it", reply_count: 2, meta: { answers: "m5" } }),
  ];
  const { byAsk, folded } = choiceAnswers(messages);
  assert.equal(byAsk.get("m1"), "Admins");
  assert.ok(folded.has("m2"));
  assert.equal(byAsk.has("m3"), false);
  assert.equal(folded.has("m4"), false);
  assert.equal(folded.has("m6"), false);
});

test("questionLabel picks the line that asks and context keeps the rest short", () => {
  const body = "Kube Rick is blocked on the cleanup:\n\n```bash\nrm -rf ~/DerivedData\n```\n\nThat is the 22 GB folder. **Allow it?**";
  const label = questionLabel(body);
  assert.equal(label, "That is the 22 GB folder. Allow it?");
  assert.equal(questionContext(body, label), "Kube Rick is blocked on the cleanup: rm -rf ~/DerivedData");
  assert.equal(questionLabel("## Plan ready:\nDetails"), "Plan ready");
  const long = questionLabel(`${"x".repeat(200)}`);
  assert.equal(long.length, 96);
  assert.ok(long.endsWith("..."));
});

test("needsYouItems keeps the newest unanswered asks that have no anchor", () => {
  const messages = [
    message("m1", { meta: { kind: "ask", choices: ["Old"] } }),
    message("m2", { author_kind: "user", body: "something else" }),
    message("m3", { meta: { kind: "ask", choices: ["Yes", "No"] } }),
    message("m4", { meta: { kind: "ask", choices: ["Linked"] } }),
    message("m5", { body: "Working on it" }),
  ];
  const items = needsYouItems([], messages, new Set(), new Set(["m4"]));
  assert.deepEqual(items.map((item) => item.id), ["m3"]);
  assert.deepEqual(items[0].choices, ["Yes", "No"]);
});

const syncCard = {
  root: "card1",
  elements: {
    card1: { type: "Card", props: { title: "Offline sync conflicts" }, children: ["table2", "stack5"] },
    table2: { type: "Table", props: { columns: ["Option"], rows: [["Keep both"]] } },
    button3: { type: "Button", props: { label: "Keep both copies" }, on: { press: { action: "reply", params: { text: "Keep both copies" } } } },
    button4: { type: "Button", props: { label: "Bodies only" }, on: { press: { action: "reply", params: { text: "Keep both, but only for bodies" } } } },
    stack5: { type: "Stack", props: { direction: "row" }, children: ["button3", "button4"] },
  },
};

test("card reply buttons become dock choices and leave the card", () => {
  assert.deepEqual(uiReplyChoices(syncCard).map((choice) => choice.label), ["Keep both copies", "Bodies only"]);
  const stripped = withoutReplyButtons(syncCard);
  assert.deepEqual(Object.keys(stripped.elements), ["card1", "table2"]);
  assert.deepEqual(stripped.elements.card1.children, ["table2"]);
  const form = { root: "a", elements: { a: { type: "Stack", props: {}, children: ["b", "c"] }, b: { type: "TextInput", props: { label: "Name" } }, c: syncCard.elements.button3 } };
  assert.deepEqual(uiReplyChoices(form), []);
  assert.equal(withoutReplyButtons(form), form);

  const messages = [message("m1", { body: "Here are the options.", meta: { kind: "ui", ui: syncCard } })];
  const [item] = needsYouItems([], messages, new Set());
  assert.deepEqual(item.choices, ["Keep both copies", "Bodies only"]);
  assert.deepEqual(item.replies, { "Bodies only": "Keep both, but only for bodies" });
  assert.equal(item.label, "Offline sync conflicts");
  assert.equal(item.context, "Here are the options.");
  assert.equal(item.ask, true);

  const answered = choiceAnswers([...messages, message("m2", { author_kind: "user", body: "Keep both, but only for bodies", meta: { answers: "m1" } })]);
  assert.equal(answered.byAsk.get("m1"), "Bodies only");
  assert.ok(answered.folded.has("m2"));
});

test("t3 user_input cards with allow_reply render a free-text reply box with or without choices", () => {
  const freeTextMeta = {
    kind: "ask",
    choices: [],
    t3_runtime_request: {
      request_id: "req-q-1",
      kind: "user_input",
      device_id: "dev-1",
      thread_id: "thr-1",
      allow_reply: true,
      question_ids: ["q1"],
    },
  };
  const presetMeta = {
    kind: "ask",
    choices: ["Postgres", "SQLite"],
    t3_runtime_request: {
      request_id: "req-q-2",
      kind: "user_input",
      device_id: "dev-1",
      thread_id: "thr-1",
      allow_reply: true,
      question_ids: ["q2"],
    },
  };
  const approvalMeta = {
    kind: "ask",
    choices: ["Allow once", "Allow for session", "Deny"],
    t3_runtime_request: {
      request_id: "req-cmd-1",
      kind: "command_execution",
      device_id: "dev-1",
      thread_id: "thr-1",
      allow_reply: false,
    },
  };

  assert.equal(askAllowsReply(freeTextMeta), true);
  assert.equal(askAllowsReply(presetMeta), true);
  assert.equal(askAllowsReply(approvalMeta), false);
  assert.equal(askAllowsReply({ kind: "ask", choices: ["Yes", "No"] }), false);

  const messages = [message("m1", { body: "Which target region should we use?", meta: freeTextMeta })];
  const items = needsYouItems([], messages, new Set());
  assert.equal(items.length, 1);
  assert.equal(items[0].id, "m1");
  assert.equal(items[0].ask, true);
  assert.deepEqual(items[0].choices, []);

  const dialogSource = readFileSync(new URL("../components/world/shell/agent-dialog.tsx", import.meta.url), "utf8");
  const chatKitSource = readFileSync(new URL("../components/world/chat-kit.tsx", import.meta.url), "utf8");
  assert.match(dialogSource, /allowReply=\{askAllowsReply\(m\.meta\)\}/);
  assert.match(chatKitSource, /if \(\(!choices\.length && !allowReply\) \|\| answered\) return null;/);
  assert.match(chatKitSource, /\{allowReply && \(replying \|\| !choices\.length\) && \(/);
});
