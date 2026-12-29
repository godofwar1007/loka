import { test } from "node:test";
import assert from "node:assert/strict";
import {
  closingCodeFence,
  codeFenceCommand,
  findMentionMarks,
  mentionQuery,
  mentionTriggerAction,
  normalizeComposerMarkdown,
  serializePlainText,
} from "./composer-markdown.ts";

test("mentionQuery triggers on @ and # without colliding with markdown headings", () => {
  assert.deepEqual(mentionQuery("@al"), { start: 0, query: "al", trigger: "@" });
  assert.deepEqual(mentionQuery("hi @"), { start: 3, query: "", trigger: "@" });
  assert.equal(mentionQuery("@alice_bob"), null);
  assert.deepEqual(mentionQuery("#"), { start: 0, query: "", trigger: "#" });
  assert.deepEqual(mentionQuery("#bu"), { start: 0, query: "bu", trigger: "#" });
  assert.deepEqual(mentionQuery("see #bugs-ui"), { start: 4, query: "bugs-ui", trigger: "#" });
  assert.equal(mentionQuery("# "), null);
  assert.equal(mentionQuery("##"), null);
  assert.equal(mentionQuery("## "), null);
  assert.equal(mentionQuery("### Heading"), null);
  assert.equal(mentionQuery("foo#bar"), null);
});

test("findMentionMarks distinguishes people, broadcasts, and channels", () => {
  const people = new Set(["alice", "bob"]);
  const broadcasts = new Set(["here", "channel"]);
  const channels = new Set(["bugs", "design-ops"]);
  const text = "Hey @alice and @here check #bugs (#design-ops) not @unknown or #nope";
  assert.deepEqual(findMentionMarks(text, people, channels, broadcasts), [
    { start: 4, end: 10, kind: "mention" },
    { start: 15, end: 20, kind: "broadcast" },
    { start: 27, end: 32, kind: "channel" },
    { start: 34, end: 45, kind: "channel" },
  ]);
});

test("codeFenceCommand and closingCodeFence detect fenced code blocks", () => {
  assert.deepEqual(codeFenceCommand("```"), { language: null });
  assert.deepEqual(codeFenceCommand("```ts"), { language: "ts" });
  assert.deepEqual(codeFenceCommand("```c++"), { language: "c++" });
  assert.equal(codeFenceCommand("hello ```"), null);
  assert.equal(closingCodeFence("```"), true);
  assert.equal(closingCodeFence("```  "), true);
  assert.equal(closingCodeFence("const x = 1;"), false);
});

test("serializePlainText keeps mentions, channels, wiki links, refs, and angle brackets unescaped", () => {
  const chunks = [];
  serializePlainText("Ask @alice @bob (#bugs) about todo:1234abcd, device:deadbeef, setup:t3code and x < y and [[Doc]]", (chunk, escape = true) => {
    chunks.push({ chunk, escape });
  });
  assert.deepEqual(chunks, [
    { chunk: "Ask ", escape: true },
    { chunk: "@alice", escape: false },
    { chunk: " ", escape: true },
    { chunk: "@bob", escape: false },
    { chunk: " (", escape: true },
    { chunk: "#bugs", escape: false },
    { chunk: ") about ", escape: true },
    { chunk: "todo:1234abcd", escape: false },
    { chunk: ", ", escape: true },
    { chunk: "device:deadbeef", escape: false },
    { chunk: ", ", escape: true },
    { chunk: "setup:t3code", escape: false },
    { chunk: " and x < y and ", escape: true },
    { chunk: "[[Doc]]", escape: false },
  ]);
});

test("normalizeComposerMarkdown normalizes CRLF and strips trailing newlines", () => {
  assert.equal(normalizeComposerMarkdown("hello\r\nworld\n\n"), "hello\nworld");
  assert.equal(normalizeComposerMarkdown(""), "");
});

test("mentionTriggerAction inserts cleanly and toggles off an open empty @ query", () => {
  assert.deepEqual(mentionTriggerAction(""), { kind: "insert", text: "@" });
  assert.deepEqual(mentionTriggerAction("hey "), { kind: "insert", text: "@" });
  assert.deepEqual(mentionTriggerAction("hey\n"), { kind: "insert", text: "@" });
  assert.deepEqual(mentionTriggerAction("hello"), { kind: "insert", text: " @" });
  assert.deepEqual(mentionTriggerAction("hi @"), { kind: "remove", count: 1 });
  assert.deepEqual(mentionTriggerAction("@"), { kind: "remove", count: 1 });
  assert.deepEqual(mentionTriggerAction("hi @pr"), { kind: "focus" });
  assert.deepEqual(mentionTriggerAction("see #"), { kind: "insert", text: " @" });
});
