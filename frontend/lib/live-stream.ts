"use client";

import { useCallback, useSyncExternalStore } from "react";
import { formatDuration } from "./duration.ts";
import type { ReplyFailure } from "./reply-outcome";
import type { AgentMessage, LiveChatSurface, LiveKind, WorldEvent } from "./world";

export type { LiveChatSurface, LiveKind };

export interface LiveBlock {
  id: number;
  kind: LiveKind;
  text: string;
  done: boolean;
  startedAtMs: number;
  durationMs: number | null;
  lastSeq: number;
}

export interface LiveRunState {
  runId: string;
  agentId: string;
  sessionId: string | null;
  taskId: string | null;
  runKind: string;
  chat: boolean;
  chatSurface: LiveChatSurface | null;
  quickSessionId: string | null;
  replyTo: string | null;
  blocks: LiveBlock[];
  startedAt: string;
  updatedAt: number;
  completedAt: number | null;
}

export interface LiveChatDraft {
  runId: string;
  text: string;
  thinking: LiveBlock | null;
  streaming: boolean;
  startedAt: string;
  failure?: ReplyFailure;
}

export interface LiveChatDraftOptions {
  surface: "main" | "aside" | "quick";
  quickSessionId?: string | null;
  persistedRunIds: ReadonlySet<string>;
}
export const MAX_COMPLETED_RUNS = 16;
const MAX_COMPLETED_THINKING_CHARS = 16_000;
const MAX_STREAMED_IDS = 128;
const MAX_THOUGHT_DURATIONS = 256;
const COMPLETED_TTL_MS = 4000;
const CONTROL_OPEN = /<!--\s*(?:actions|report|verdict|clarify)\b[\s\S]*?(?:-->|$)/gi;

const runs = new Map<string, LiveRunState>();
const streamedRunIds = new Set<string>();
const thoughtDurations = new Map<string, number>();
const failedReplies = new Map<string, LiveChatDraft>();
const completedTimers = new Map<string, () => void>();
const listeners = new Set<() => void>();
const agentListeners = new Map<string, Set<() => void>>();
const runListeners = new Map<string, Set<() => void>>();
const agentVersions = new Map<string, number>();
const runVersions = new Map<string, number>();
let version = 0;
const pendingAgents = new Set<string>();
const pendingRuns = new Set<string>();
let flushFrame: number | null = null;

function notifyBucket(
  map: Map<string, Set<() => void>>,
  versions: Map<string, number>,
  ids: Iterable<string>,
) {
  for (const id of ids) {
    if (!id) continue;
    versions.set(id, (versions.get(id) ?? 0) + 1);
    const bucket = map.get(id);
    if (bucket) {
      for (const listener of bucket) listener();
    }
  }
}

function flushPending() {
  if (flushFrame !== null && typeof cancelAnimationFrame === "function") {
    cancelAnimationFrame(flushFrame);
  }
  flushFrame = null;
  if (pendingAgents.size === 0 && pendingRuns.size === 0) return;
  const agents = [...pendingAgents];
  const runIds = [...pendingRuns];
  pendingAgents.clear();
  pendingRuns.clear();
  version += 1;
  for (const listener of listeners) listener();
  notifyBucket(agentListeners, agentVersions, agents);
  notifyBucket(runListeners, runVersions, runIds);
}

function emitScoped(agentIds: Iterable<string>, runIds: Iterable<string>, immediate = false) {
  for (const id of agentIds) if (id) pendingAgents.add(id);
  for (const id of runIds) if (id) pendingRuns.add(id);
  if (immediate || typeof requestAnimationFrame !== "function") {
    flushPending();
    return;
  }
  if (flushFrame === null) {
    flushFrame = requestAnimationFrame(flushPending);
  }
}

function emitAll() {
  if (flushFrame !== null && typeof cancelAnimationFrame === "function") {
    cancelAnimationFrame(flushFrame);
  }
  flushFrame = null;
  pendingAgents.clear();
  pendingRuns.clear();
  version += 1;
  for (const listener of listeners) listener();
  notifyBucket(agentListeners, agentVersions, [...agentListeners.keys()]);
  notifyBucket(runListeners, runVersions, [...runListeners.keys()]);
}

function subscribeBucket(
  map: Map<string, Set<() => void>>,
  id: string,
  listener: () => void,
): () => void {
  if (!id) return () => {};
  let bucket = map.get(id);
  if (!bucket) {
    bucket = new Set();
    map.set(id, bucket);
  }
  bucket.add(listener);
  return () => {
    const current = map.get(id);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) map.delete(id);
  };
}

export function subscribeLive(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function subscribeLiveAgent(agentId: string, listener: () => void): () => void {
  return subscribeBucket(agentListeners, agentId, listener);
}

export function subscribeLiveRun(runId: string, listener: () => void): () => void {
  return subscribeBucket(runListeners, runId, listener);
}

export function getLiveVersion(): number {
  return version;
}

export function getLiveAgentVersion(agentId: string): number {
  return agentId ? (agentVersions.get(agentId) ?? 0) : 0;
}

export function getLiveRunVersion(runId: string): number {
  return runId ? (runVersions.get(runId) ?? 0) : 0;
}
export function stripControlBlocks(text: string): string {
  if (!text) return "";
  const cleaned = text.replace(CONTROL_OPEN, "");
  const trailing = cleaned.search(/<!(?:--?)?$/);
  return (trailing >= 0 ? cleaned.slice(0, trailing) : cleaned).trimEnd();
}

function asLiveKind(value: unknown): LiveKind | null {
  return value === "thinking" || value === "submessage" || value === "text" ? value : null;
}

function asChatSurface(value: unknown): LiveChatSurface | null {
  return value === "main" || value === "aside" || value === "quick" || value === "thread" ? value : null;
}

function inferChatSurface(runKind: string, chat: boolean, quickSessionId: string | null, replyTo: string | null): LiveChatSurface | null {
  if (!chat) return null;
  if (quickSessionId || runKind === "quick") return "quick";
  if (replyTo) return "thread";
  if (runKind === "aside") return "aside";
  if (runKind === "turn") return "main";
  return null;
}

function clearCompletedTimer(runId: string) {
  const cancel = completedTimers.get(runId);
  if (cancel) {
    cancel();
    completedTimers.delete(runId);
  }
}

function pruneCompletedBlocks(blocks: LiveBlock[]): LiveBlock[] {
  const textBlocks: LiveBlock[] = [];
  let latestThinking: LiveBlock | null = null;
  for (const b of blocks) {
    const closed = b.done ? b : { ...b, done: true };
    if (closed.kind === "text") {
      textBlocks.push(closed);
    } else if (closed.kind === "thinking" && closed.text.trim().length > 0) {
      latestThinking =
        closed.text.length > MAX_COMPLETED_THINKING_CHARS
          ? { ...closed, text: closed.text.slice(-MAX_COMPLETED_THINKING_CHARS) }
          : closed;
    }
  }
  if (latestThinking) textBlocks.push(latestThinking);
  return textBlocks.sort((a, b) => a.id - b.id);
}

function pruneCompletedRuns(affectedAgents: Set<string>, affectedRuns: Set<string>): void {
  const completedIds: string[] = [];
  for (const [id, state] of runs.entries()) {
    if (state.completedAt !== null) completedIds.push(id);
  }
  const overflow = completedIds.length - MAX_COMPLETED_RUNS;
  if (overflow <= 0) return;
  for (let i = 0; i < overflow; i += 1) {
    const id = completedIds[i];
    const evicted = runs.get(id);
    if (evicted) affectedAgents.add(evicted.agentId);
    affectedRuns.add(id);
    clearCompletedTimer(id);
    runs.delete(id);
  }
}
export function applyLiveEvent(ev: WorldEvent): void {
  if (ev.type !== "run.live" || !ev.run_id || !ev.agent_id) return;
  const p = ev.payload ?? {};
  const kind = asLiveKind(p.kind);
  const blockId = typeof p.block_id === "number" ? p.block_id : null;
  const seq = typeof p.seq === "number" ? p.seq : null;
  if (!kind || blockId === null || seq === null) return;

  const delta = typeof p.delta === "string" ? p.delta : "";
  const done = p.done === true;
  const startedAtMs = typeof p.started_at_ms === "number" ? p.started_at_ms : 0;
  const durationMs = typeof p.duration_ms === "number" ? p.duration_ms : null;
  const runKind = typeof p.run_kind === "string" ? p.run_kind : "turn";
  const chat = p.chat === true;
  const quickSessionId = typeof p.quick_session_id === "string" ? p.quick_session_id : null;
  const replyTo = typeof p.reply_to === "string" ? p.reply_to : null;
  const explicitSurface = asChatSurface(p.chat_surface);

  const existing = runs.get(ev.run_id);
  const prevBlocks = existing?.blocks ?? [];
  const idx = prevBlocks.findIndex((b) => b.id === blockId);

  let nextBlocks: LiveBlock[];
  if (idx >= 0) {
    const prev = prevBlocks[idx];
    if (seq <= prev.lastSeq) return;
    const updated: LiveBlock = {
      ...prev,
      kind,
      text: delta ? prev.text + delta : prev.text,
      done: prev.done || done,
      durationMs: durationMs ?? prev.durationMs,
      lastSeq: seq,
    };
    nextBlocks = prevBlocks.slice();
    nextBlocks[idx] = updated;
  } else {
    if (!delta && !done) return;
    const created: LiveBlock = {
      id: blockId,
      kind,
      text: delta,
      done,
      startedAtMs,
      durationMs,
      lastSeq: seq,
    };
    nextBlocks = [...prevBlocks, created].sort((a, b) => a.id - b.id);
  }

  const nextQuick = quickSessionId ?? existing?.quickSessionId ?? null;
  const nextReply = replyTo ?? existing?.replyTo ?? null;
  const nextChat = chat || existing?.chat === true;
  const nextSurface = explicitSurface ?? existing?.chatSurface ?? inferChatSurface(runKind, nextChat, nextQuick, nextReply);

  const nextState: LiveRunState = {
    runId: ev.run_id,
    agentId: ev.agent_id,
    sessionId: ev.session_id ?? existing?.sessionId ?? null,
    taskId: ev.task_id ?? existing?.taskId ?? null,
    runKind,
    chat: nextChat,
    chatSurface: nextSurface,
    quickSessionId: nextQuick,
    replyTo: nextReply,
    blocks: nextBlocks,
    startedAt: existing?.startedAt ?? (ev.created_at || new Date().toISOString()),
    updatedAt: Date.now(),
    completedAt: existing?.completedAt ?? null,
  };

  if (nextState.chatSurface === "main" && failedReplies.get(ev.agent_id)?.runId !== ev.run_id) failedReplies.delete(ev.agent_id);
  const affectedAgents = new Set<string>([ev.agent_id]);
  const affectedRuns = new Set<string>([ev.run_id]);
  runs.delete(ev.run_id);
  runs.set(ev.run_id, nextState);
  pruneCompletedRuns(affectedAgents, affectedRuns);
  if (nextState.chat && nextBlocks.some((b) => b.kind === "text" && stripControlBlocks(b.text).trim().length > 0)) {
    streamedRunIds.add(ev.run_id);
    if (streamedRunIds.size > MAX_STREAMED_IDS) {
      const oldest = streamedRunIds.values().next().value;
      if (oldest) streamedRunIds.delete(oldest);
    }
  }
  emitScoped(affectedAgents, affectedRuns, done);
}

function rememberThoughtDuration(runId: string, blocks: readonly LiveBlock[]) {
  const total = blocks.reduce((sum, b) => sum + (b.kind === "thinking" ? (b.durationMs ?? 0) : 0), 0);
  if (total <= 0) return;
  thoughtDurations.delete(runId);
  thoughtDurations.set(runId, total);
  if (thoughtDurations.size > MAX_THOUGHT_DURATIONS) {
    const oldest = thoughtDurations.keys().next().value;
    if (oldest) thoughtDurations.delete(oldest);
  }
}

export function thoughtDurationOf(runId: string | null | undefined): number {
  return runId ? (thoughtDurations.get(runId) ?? 0) : 0;
}

export function markRunCompleted(runId: string | null | undefined, now = Date.now()): void {
  if (!runId) return;
  const existing = runs.get(runId);
  if (!existing) return;
  if (existing.completedAt !== null) return;
  rememberThoughtDuration(runId, existing.blocks);
  const nextBlocks = pruneCompletedBlocks(existing.blocks);
  runs.delete(runId);
  runs.set(runId, { ...existing, blocks: nextBlocks, completedAt: now });
  clearCompletedTimer(runId);
  const agentId = existing.agentId;
  const timer = setTimeout(() => {
    completedTimers.delete(runId);
    if (runs.delete(runId)) emitScoped([agentId], [runId], true);
  }, COMPLETED_TTL_MS);
  if (typeof timer === "object" && timer !== null && "unref" in timer && typeof timer.unref === "function") {
    timer.unref();
  }
  completedTimers.set(runId, () => clearTimeout(timer));
  const affectedAgents = new Set<string>([agentId]);
  const affectedRuns = new Set<string>([runId]);
  pruneCompletedRuns(affectedAgents, affectedRuns);
  emitScoped(affectedAgents, affectedRuns, true);
}

export function settleCompletedRun(
  runId: string | null | undefined,
  options?: { agentId?: string | null; quickSessionId?: string | null; surface?: LiveChatSurface },
): boolean {
  if (!runId) return false;
  const state = runs.get(runId);
  if (!state || state.completedAt === null) return false;
  if (options?.agentId && state.agentId !== options.agentId) return false;
  if (options?.surface && state.chatSurface !== options.surface) return false;
  if (options?.quickSessionId && state.quickSessionId !== options.quickSessionId) return false;
  clearCompletedTimer(runId);
  runs.delete(runId);
  emitScoped([state.agentId], [runId], true);
  return true;
}

export function settleCompletedRunsByIds(
  runIds: Iterable<string>,
  options?: { agentId?: string | null; quickSessionId?: string | null; surface?: LiveChatSurface },
): number {
  const affectedAgents = new Set<string>();
  const removedRunIds: string[] = [];
  for (const runId of runIds) {
    if (!runId) continue;
    const state = runs.get(runId);
    if (!state || state.completedAt === null) continue;
    if (options?.agentId && state.agentId !== options.agentId) continue;
    if (options?.surface && state.chatSurface !== options.surface) continue;
    if (options?.quickSessionId && state.quickSessionId !== options.quickSessionId) continue;
    clearCompletedTimer(runId);
    runs.delete(runId);
    affectedAgents.add(state.agentId);
    removedRunIds.push(runId);
  }
  if (removedRunIds.length > 0) emitScoped(affectedAgents, removedRunIds, true);
  return removedRunIds.length;
}
export function settleCompletedRuns(
  agentId: string | null | undefined,
  options?: { quickSessionId?: string | null; surface?: LiveChatSurface },
): void {
  if (!agentId) return;
  const removedRunIds: string[] = [];
  for (const [runId, state] of runs.entries()) {
    if (state.agentId !== agentId || state.completedAt === null) continue;
    if (options?.surface && state.chatSurface !== options.surface) continue;
    if (options?.quickSessionId && state.quickSessionId !== options.quickSessionId) continue;
    clearCompletedTimer(runId);
    runs.delete(runId);
    removedRunIds.push(runId);
  }
  if (removedRunIds.length > 0) emitScoped([agentId], removedRunIds, true);
}

export function clearLiveRun(runId: string | null | undefined): void {
  if (!runId) return;
  const existing = runs.get(runId);
  clearCompletedTimer(runId);
  if (runs.delete(runId)) emitScoped(existing ? [existing.agentId] : [], [runId], true);
}

export function failLiveReply(agentId: string, runId: string, failure: ReplyFailure, runKind: unknown, now = Date.now()): boolean {
  const live = runs.get(runId);
  const main = live ? live.chatSurface === "main" : runKind === "turn";
  clearLiveRun(runId);
  if (!main) return false;
  const shown = live ? draftOf(live) : null;
  const ended = shown?.thinking && !shown.thinking.done ? { ...shown.thinking, done: true, durationMs: shown.thinking.startedAtMs > 0 ? Math.max(0, now - shown.thinking.startedAtMs) : null } : (shown?.thinking ?? null);
  failedReplies.set(agentId, { runId, text: shown?.text ?? "", thinking: ended, streaming: false, startedAt: live?.startedAt ?? new Date(now).toISOString(), failure });
  emitScoped([agentId], [runId], true);
  return true;
}

export function clearFailedReply(agentId: string | null | undefined): void {
  if (agentId && failedReplies.delete(agentId)) emitScoped([agentId], [], true);
}

export function getFailedReply(agentId: string): LiveChatDraft | null {
  return failedReplies.get(agentId) ?? null;
}

export function useFailedReply(agentId: string): LiveChatDraft | null {
  const subscribe = useCallback((listener: () => void) => (agentId ? subscribeLiveAgent(agentId, listener) : () => {}), [agentId]);
  const getSnapshot = useCallback(() => getFailedReply(agentId), [agentId]);
  return useSyncExternalStore(subscribe, getSnapshot, () => null);
}

export function resetLiveStore(): void {
  for (const cancel of completedTimers.values()) cancel();
  completedTimers.clear();
  runs.clear();
  streamedRunIds.clear();
  thoughtDurations.clear();
  failedReplies.clear();
  emitAll();
}
export function wasRunStreamed(runId: string | null | undefined): boolean {
  return !!runId && streamedRunIds.has(runId);
}

export function getLiveRun(runId: string | null | undefined): LiveRunState | null {
  if (!runId) return null;
  return runs.get(runId) ?? null;
}

export function getLiveRunCounts(): { active: number; completed: number } {
  let active = 0;
  let completed = 0;
  for (const state of runs.values()) {
    if (state.completedAt === null) active += 1;
    else completed += 1;
  }
  return { active, completed };
}
export function getLiveChatDraft(
  agentId: string,
  options: LiveChatDraftOptions,
): LiveChatDraft | null {
  if (!agentId) return null;
  if (options.surface === "quick" && !options.quickSessionId) return null;
  const now = Date.now();
  let picked: LiveRunState | null = null;
  for (const state of runs.values()) {
    if (state.agentId !== agentId || !state.chat) continue;
    if (state.completedAt !== null && now - state.completedAt > COMPLETED_TTL_MS) continue;
    if (options.persistedRunIds.has(state.runId)) continue;
    if (state.chatSurface !== options.surface) continue;
    if (options.surface === "quick") {
      if (state.quickSessionId !== options.quickSessionId) continue;
    } else if (options.surface === "main") {
      if (state.quickSessionId || state.replyTo) continue;
    }
    if (!picked || state.updatedAt >= picked.updatedAt) picked = state;
  }
  return picked ? draftOf(picked) : null;
}

function draftOf(picked: LiveRunState): LiveChatDraft | null {
  const textParts = picked.blocks
    .filter((b) => b.kind === "text")
    .map((b) => stripControlBlocks(b.text))
    .filter((s) => s.trim().length > 0);
  const text = textParts.join("\n\n").trim();
  const thinkingBlocks = picked.blocks.filter((b) => b.kind === "thinking" && b.text.trim().length > 0);
  const thinking = thinkingBlocks.length ? thinkingBlocks[thinkingBlocks.length - 1] : null;
  if (!text && !thinking) return null;
  const streaming = picked.blocks.some((b) => !b.done);
  return { runId: picked.runId, text, thinking, streaming, startedAt: picked.startedAt };
}

export function stableMessageKey(
  message: Pick<AgentMessage, "id" | "author_kind" | "run_id">,
  seenRuns: Set<string>,
): string {
  if (message.author_kind === "agent" && message.run_id && !seenRuns.has(message.run_id)) {
    seenRuns.add(message.run_id);
    return `run:${message.run_id}`;
  }
  return message.id;
}

export function formatThoughtDuration(block: Pick<LiveBlock, "durationMs">): string {
  if (block.durationMs === null || block.durationMs < 1000) return "Thought for a moment";
  return `Thought for ${formatDuration(Math.round(block.durationMs / 1000))}`;
}

export function useLiveRun(runId: string | null | undefined): LiveRunState | null {
  const key = runId ?? "";
  const subscribe = useCallback(
    (listener: () => void) => (key ? subscribeLiveRun(key, listener) : () => {}),
    [key],
  );
  const getSnapshot = useCallback(() => getLiveRunVersion(key), [key]);
  useSyncExternalStore(subscribe, getSnapshot, () => 0);
  return getLiveRun(runId);
}

export function useLiveChatDraft(
  agentId: string,
  options: LiveChatDraftOptions,
): LiveChatDraft | null {
  const subscribe = useCallback(
    (listener: () => void) => (agentId ? subscribeLiveAgent(agentId, listener) : () => {}),
    [agentId],
  );
  const getSnapshot = useCallback(() => getLiveAgentVersion(agentId), [agentId]);
  useSyncExternalStore(subscribe, getSnapshot, () => 0);
  return getLiveChatDraft(agentId, options);
}

export function useLiveChatDraftRunId(
  agentId: string,
  options: LiveChatDraftOptions,
): string | null {
  const { surface, quickSessionId, persistedRunIds } = options;
  const subscribe = useCallback(
    (listener: () => void) => (agentId ? subscribeLiveAgent(agentId, listener) : () => {}),
    [agentId],
  );
  const getSnapshot = useCallback(
    () => getLiveChatDraft(agentId, { surface, quickSessionId, persistedRunIds })?.runId ?? null,
    [agentId, surface, quickSessionId, persistedRunIds],
  );
  return useSyncExternalStore(subscribe, getSnapshot, () => null);
}
