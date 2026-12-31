"use client";

import { queryOptions, useMutation, useQueries, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { clearEmbedCaches } from "@/components/world/embeds";
import {
  INPUTS_CLEARED_EVENT,
  applyInputEventToMessages,
  applyInputsClearedToMessages,
  type InputsClearedDetail,
} from "./chat-input-anchors";
import { applyMessageEditedEvent } from "./agent-chat";
import { resetLiveStore } from "./live-stream";
import {
  applyOptimisticReasoningPatch,
  persistentSummaryFromLedger,
  rollbackOptimisticReasoning,
} from "./persistent-reasoning";
import { qk } from "./query-keys";
import { reportCollection, reportsApi, type ReportBrief, type ReportCollection, type ReportDetail, type ReportListFilter } from "./reports";
import {
  createSseWatermarkStore,
  createTombstoneStore,
  guardedResourceRead,
  nextClientMutationId,
  worldScopeTag,
  type AgentAccessScope,
} from "./world-cache-guard";
import {
  LIVE_EVENTS,
  worldApi,
  type AgentMessage,
  type AgentSchedule,
  type ChannelDetail,
  type ChannelMessage,
  type ChannelSummary,
  type ChatInputAnchor,
  type InputTag,
  type Person,
  type QuestRoomPage,
  type ReasoningLedgerResponse,
  type ReasoningPatch,
  type WorldAgent,
  type WorldEvent,
} from "./world";

export const PREFETCH_INTENT_MS = 80;
const REPORT_PAGE = 100;

export const worldCacheGuard = createSseWatermarkStore();
export const dismissalTombstones = createTombstoneStore();

let activeScopeTag = worldScopeTag(null, 0);
let activeViewer: { id: string; role: string } | null = null;
const scopeListeners = new Set<() => void>();

export function setWorldViewer(viewer: { id: string; role: string } | null): void {
  activeViewer = viewer;
}

export function resolveAgentAccess(agent: Pick<WorldAgent, "owner_user_id" | "visibility"> | null | undefined): {
  access: AgentAccessScope;
  owns: boolean;
} {
  if (!agent || !activeViewer) return { access: "none", owns: false };
  const isAdmin = activeViewer.role === "admin";
  const canWrite = isAdmin || activeViewer.role === "write";
  const canRead = canWrite || activeViewer.role === "read";
  const owns = agent.owner_user_id === activeViewer.id;
  if (isAdmin || (canWrite && owns)) return { access: "manage", owns };
  if (canWrite && agent.visibility === "public") return { access: "use", owns };
  if (canRead) return { access: "read", owns };
  return { access: "none", owns };
}

export function getWorldScopeTag(): string {
  return activeScopeTag;
}

export function setWorldScopeTag(next: string): void {
  if (activeScopeTag === next) return;
  activeScopeTag = next;
  for (const listener of scopeListeners) listener();
}

export function initWorldScope(scope: string | null, generation: number): string {
  const wanted = worldScopeTag(scope, generation);
  if (worldCacheGuard.scopeTag() !== wanted) {
    worldCacheGuard.resetScope(scope, generation);
  }
  setWorldScopeTag(wanted);
  return wanted;
}

export function useWorldScopeTag(): string {
  return useSyncExternalStore(
    (listener) => {
      scopeListeners.add(listener);
      return () => scopeListeners.delete(listener);
    },
    getWorldScopeTag,
    getWorldScopeTag,
  );
}

const pendingInvalidations = new Map<string, number>();
const reasoningRevisions = new Map<string, number>();

function reasoningRevisionKey(scopeTag: string, taskId: string): string {
  return `${scopeTag}:${taskId}`;
}

function recordReasoningRevision(scopeTag: string, taskId: string, revision: number): void {
  const key = reasoningRevisionKey(scopeTag, taskId);
  reasoningRevisions.set(key, Math.max(reasoningRevisions.get(key) ?? 0, revision));
}

function latestReasoningRevision(scopeTag: string, taskId: string): number {
  return reasoningRevisions.get(reasoningRevisionKey(scopeTag, taskId)) ?? 0;
}

export function scheduleQueryInvalidation(
  queryClient: QueryClient,
  coalesceKey: string,
  queryKey: readonly unknown[],
  delayMs = 150,
): void {
  if (typeof window === "undefined") return;
  if (pendingInvalidations.has(coalesceKey)) return;
  const timer = window.setTimeout(() => {
    pendingInvalidations.delete(coalesceKey);
    void queryClient.invalidateQueries({ queryKey });
  }, delayMs);
  pendingInvalidations.set(coalesceKey, timer);
}

function clearPendingInvalidations(): void {
  if (typeof window === "undefined") return;
  for (const timer of pendingInvalidations.values()) window.clearTimeout(timer);
  pendingInvalidations.clear();
}

export function flushWorldScopeCaches(
  queryClient: QueryClient,
  scope: string | null,
  generation: number,
): string {
  clearPendingInvalidations();
  reasoningRevisions.clear();
  const nextTag = worldCacheGuard.resetScope(scope, generation);
  dismissalTombstones.clear();
  clearEmbedCaches();
  resetLiveStore();
  setWorldScopeTag(nextTag);
  void queryClient.cancelQueries({ queryKey: qk.worldRoot() });
  queryClient.removeQueries({ queryKey: qk.worldRoot() });
  return nextTag;
}

export function syncAgentsIntoQueryCache(queryClient: QueryClient, scopeTag: string, agents: WorldAgent[]): void {
  queryClient.setQueryData<WorldAgent[]>(qk.scoped(scopeTag).agents(), agents);
  queryClient.setQueryData<WorldAgent[]>(qk.agents(), agents);
}

export async function readFullReportCollection(
  filter: ReportListFilter,
  signal?: AbortSignal,
): Promise<ReportBrief[]> {
  if (filter.kind !== "canvas") {
    return reportsApi.list(filter, signal);
  }
  const reports: ReportBrief[] = [];
  const seen = new Set<string>();
  for (let offset = 0; ; offset += REPORT_PAGE) {
    const page = await reportsApi.list({ ...filter, limit: REPORT_PAGE, offset }, signal);
    let added = 0;
    for (const report of page) {
      if (seen.has(report.id)) continue;
      seen.add(report.id);
      reports.push(report);
      added += 1;
    }
    if (page.length < REPORT_PAGE || added === 0) return reports;
  }
}
export function todosQueryOptions(scopeTag: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).todos(),
    queryFn: () => worldApi.todos(),
    staleTime: 30_000,
  });
}


export function needsInputQueryOptions(scopeTag: string) {
  const key = qk.scoped(scopeTag).needsInput();
  return queryOptions({
    queryKey: key,
    queryFn: async ({ signal, client }): Promise<ChatInputAnchor[]> => {
      const list = await guardedResourceRead(
        worldCacheGuard,
        "needs-input",
        (s) => worldApi.needsInput(s),
        {
          signal,
          fallback: () => client.getQueryData<ChatInputAnchor[]>(key),
          onStillStale: () => scheduleQueryInvalidation(client, "needs-input", key, 200),
        },
      );
      return dismissalTombstones.filterAnchors(list);
    },
    staleTime: 30_000,
  });
}

export function agentNeedsInputQueryOptions(scopeTag: string, agentId: string) {
  const key = qk.scoped(scopeTag).agentNeedsInput(agentId);
  const resourceKey = `needs-input:${agentId}`;
  return queryOptions({
    queryKey: key,
    queryFn: async ({ signal, client }): Promise<ChatInputAnchor[]> => {
      const list = await guardedResourceRead(
        worldCacheGuard,
        resourceKey,
        (s) => worldApi.agentNeedsInput(agentId, s),
        {
          signal,
          fallback: () => client.getQueryData<ChatInputAnchor[]>(key),
          onStillStale: () => scheduleQueryInvalidation(client, resourceKey, key, 200),
        },
      );
      return dismissalTombstones.filterAnchors(list);
    },
    staleTime: 30_000,
  });
}

export function inputTagsQueryOptions(scopeTag: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).inputTags(),
    queryFn: ({ signal }) => worldApi.inputTags(signal),
    staleTime: 120_000,
  });
}

export function homeReportsQueryOptions(scopeTag: string, kind: "doc" | "canvas") {
  const key = qk.scoped(scopeTag).homeReports(kind);
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, "reports", (s) => reportsApi.list({ kind, limit: 12 }, s), {
        signal,
        fallback: () => client.getQueryData<ReportBrief[]>(key),
        onStillStale: () => scheduleQueryInvalidation(client, "home-reports", ["world", "scoped", scopeTag, "home-reports"], 250),
      }),
    staleTime: 60_000,
  });
}

export function agentSchedulesQueryOptions(scopeTag: string, agentId: string) {
  const key = qk.scoped(scopeTag).schedules(agentId);
  const resourceKey = `schedules:${agentId}`;
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, resourceKey, (s) => worldApi.schedules(agentId, s), {
        signal,
        fallback: () => client.getQueryData<AgentSchedule[]>(key),
        onStillStale: () => scheduleQueryInvalidation(client, resourceKey, key, 250),
      }),
    staleTime: 60_000,
  });
}

export function channelsQueryOptions(scopeTag: string) {
  const key = qk.scoped(scopeTag).channels();
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, "channels", (s) => worldApi.channels(s), {
        signal,
        fallback: () => client.getQueryData<ChannelSummary[]>(key),
        onStillStale: () => scheduleQueryInvalidation(client, "channels", key, 250),
      }),
    staleTime: 45_000,
  });
}

export function peopleQueryOptions(scopeTag: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).people(),
    queryFn: ({ signal }) => worldApi.people(signal),
    staleTime: 120_000,
  });
}

export function channelDetailQueryOptions(scopeTag: string, channelId: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).channelDetail(channelId),
    queryFn: ({ signal }) => worldApi.channel(channelId, signal),
    staleTime: 60_000,
  });
}

export function channelMessagesQueryOptions(scopeTag: string, channelId: string) {
  const key = qk.scoped(scopeTag).channelMessages(channelId);
  const resourceKey = `channel:${channelId}`;
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, resourceKey, (s) => worldApi.channelMessages(channelId, undefined, s), {
        signal,
        fallback: () => client.getQueryData<ChannelMessage[]>(key),
        onStillStale: () => scheduleQueryInvalidation(client, resourceKey, key, 250),
      }),
    staleTime: 30_000,
  });
}

export function agentMessagesQueryOptions(scopeTag: string, agentId: string, access: AgentAccessScope) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).agentMessages(agentId, access, "latest"),
    queryFn: ({ signal }) => worldApi.messages(agentId, undefined, signal),
    staleTime: 30_000,
  });
}

export function questRoomQueryOptions(scopeTag: string, taskId: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).questRoom(taskId),
    queryFn: ({ signal }) => worldApi.questRoom(taskId, undefined, undefined, undefined, signal),
    staleTime: 30_000,
  });
}

export function taskReasoningQueryOptions(scopeTag: string, taskId: string) {
  const key = qk.scoped(scopeTag).taskReasoning(taskId);
  const resourceKey = `reasoning:${taskId}`;
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, resourceKey, (s) => worldApi.taskReasoning(taskId, s), {
        signal,
        fallback: () => client.getQueryData<ReasoningLedgerResponse>(key),
        onStillStale: () => scheduleQueryInvalidation(client, resourceKey, key, 200),
      }),
    staleTime: 30_000,
  });
}

export function reportCollectionQueryOptions(scopeTag: string, collection: ReportCollection) {
  const key = qk.scoped(scopeTag).reports(collection);
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(
        worldCacheGuard,
        "reports",
        async (s) => {
          const list = await readFullReportCollection({ kind: collection === "workspaces" ? "canvas" : "doc" }, s);
          return list.filter((report) => reportCollection(report) === collection);
        },
        {
          signal,
          fallback: () => client.getQueryData<ReportBrief[]>(key),
          onStillStale: () => scheduleQueryInvalidation(client, "reports:list", ["world", "scoped", scopeTag, "reports"], 250),
        },
      ),
    staleTime: 60_000,
  });
}

export function reportDetailQueryOptions(scopeTag: string, reportId: string) {
  const key = qk.scoped(scopeTag).reportDetail(reportId);
  const resourceKey = `report:${reportId}`;
  return queryOptions({
    queryKey: key,
    queryFn: ({ signal, client }) =>
      guardedResourceRead(worldCacheGuard, resourceKey, (s) => reportsApi.get(reportId, s), {
        signal,
        fallback: () => client.getQueryData<ReportDetail>(key),
        onStillStale: () => scheduleQueryInvalidation(client, resourceKey, key, 200),
      }),
    staleTime: 60_000,
  });
}
export function reportRevisionsQueryOptions(scopeTag: string, reportId: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).reportRevisions(reportId),
    queryFn: ({ signal }) => reportsApi.revisions(reportId, signal),
    staleTime: 60_000,
  });
}

export function reportRevisionQueryOptions(scopeTag: string, reportId: string, revision: number) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).reportRevision(reportId, revision),
    queryFn: ({ signal }) => reportsApi.revision(reportId, revision, signal),
    staleTime: 120_000,
  });
}

export function runTextQueryOptions(scopeTag: string, runId: string) {
  return queryOptions({
    queryKey: qk.scoped(scopeTag).runText(runId),
    queryFn: ({ signal }) => worldApi.runText(runId, signal),
    staleTime: 120_000,
  });
}

const EMPTY_ANCHORS: ChatInputAnchor[] = [];
const EMPTY_TAGS: InputTag[] = [];
const EMPTY_REPORTS: ReportBrief[] = [];
const EMPTY_CHANNELS: ChannelSummary[] = [];
const EMPTY_PEOPLE: Person[] = [];

export function useNeedsInputQuery(enabled: boolean): ChatInputAnchor[] {
  const scopeTag = useWorldScopeTag();
  const query = useQuery({
    ...needsInputQueryOptions(scopeTag),
    enabled,
  });
  return useMemo(
    () => (enabled && query.data ? dismissalTombstones.filterAnchors(query.data) : EMPTY_ANCHORS),
    [enabled, query.data],
  );
}

export function useAgentNeedsInputQuery(agentId: string, enabled: boolean): ChatInputAnchor[] {
  const scopeTag = useWorldScopeTag();
  const query = useQuery({
    ...agentNeedsInputQueryOptions(scopeTag, agentId),
    enabled: enabled && !!agentId,
  });
  return useMemo(
    () => (enabled && query.data ? dismissalTombstones.filterAnchors(query.data) : EMPTY_ANCHORS),
    [enabled, query.data],
  );
}

export function useInputTagsQuery(enabled: boolean): InputTag[] {
  const scopeTag = useWorldScopeTag();
  const query = useQuery({
    ...inputTagsQueryOptions(scopeTag),
    enabled,
  });
  return enabled ? (query.data ?? EMPTY_TAGS) : EMPTY_TAGS;
}

export function useHomeReportsQuery(enabled: boolean): { pages: ReportBrief[]; workspaces: ReportBrief[]; ready: boolean } {
  const scopeTag = useWorldScopeTag();
  const docs = useQuery({ ...homeReportsQueryOptions(scopeTag, "doc"), enabled });
  const boards = useQuery({ ...homeReportsQueryOptions(scopeTag, "canvas"), enabled });
  return useMemo(() => {
    const ready = docs.isFetched && boards.isFetched;
    const newest = (list: ReportBrief[]) => [...list].sort((a, b) => b.updated_at.localeCompare(a.updated_at));
    return {
      pages: docs.data ? newest(docs.data).slice(0, 5) : EMPTY_REPORTS,
      workspaces: boards.data ? newest(boards.data.filter((b) => !b.practice)).slice(0, 6) : EMPTY_REPORTS,
      ready,
    };
  }, [docs.data, docs.isFetched, boards.data, boards.isFetched]);
}

export type UpcomingSchedule = AgentSchedule & { at: string };

export function useUpcomingSchedulesQuery(agentIds: readonly string[], enabled: boolean): UpcomingSchedule[] {
  const scopeTag = useWorldScopeTag();
  const queries = useQueries({
    queries: enabled
      ? agentIds.map((id) => ({
          ...agentSchedulesQueryOptions(scopeTag, id),
          enabled: !!id,
        }))
      : [],
  });
  const dataKey = queries.map((q) => q.dataUpdatedAt).join(",");
  return useMemo(() => {
    if (!enabled || !agentIds.length) return [];
    const now = Date.now();
    const list: UpcomingSchedule[] = [];
    for (const q of queries) {
      if (!q.data) continue;
      for (const s of q.data) {
        if (s.enabled && s.kind !== "action" && s.next_run_at && Date.parse(s.next_run_at) > now - 60_000) {
          list.push({ ...s, at: s.next_run_at });
        }
      }
    }
    list.sort((a, b) => a.at.localeCompare(b.at));
    return list.slice(0, 4);
  }, [enabled, agentIds.length, dataKey]);
}

export function useChannelsQuery(enabled: boolean) {
  const scopeTag = useWorldScopeTag();
  const query = useQuery({ ...channelsQueryOptions(scopeTag), enabled });
  return {
    channels: query.data ?? EMPTY_CHANNELS,
    isPending: query.isPending,
    isError: query.isError,
    isFetched: query.isFetched,
    refetch: query.refetch,
  };
}

export function usePeopleQuery(enabled: boolean): Person[] {
  const scopeTag = useWorldScopeTag();
  const query = useQuery({ ...peopleQueryOptions(scopeTag), enabled });
  return query.data ?? EMPTY_PEOPLE;
}

function patchQuestRoomReasoning(page: QuestRoomPage | undefined, ledger: ReasoningLedgerResponse): QuestRoomPage | undefined {
  if (!page) return page;
  const persistentSummary = persistentSummaryFromLedger(ledger, page.task.persistent_summary);
  return {
    ...page,
    task: {
      ...page.task,
      persistent_mode: ledger.persistent_mode,
      persistent_deadline_at: ledger.state.deadline_at,
      persistent_paused_remaining_secs: ledger.state.paused_remaining_secs,
      persistent_summary: persistentSummary,
      verify_command: ledger.verify_command,
      persistent_config: ledger.persistent_config,
    },
  };
}

export function useTaskReasoningQuery(taskId: string, enabled = true) {
  const scopeTag = useWorldScopeTag();
  return useQuery({
    ...taskReasoningQueryOptions(scopeTag, taskId),
    enabled: enabled && !!taskId,
  });
}

export function useUpdateTaskReasoning(taskId: string) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const scoped = qk.scoped(scopeTag);
  const reasoningKey = scoped.taskReasoning(taskId);
  const roomKey = scoped.questRoom(taskId);
  return useMutation({
    mutationKey: ["update-task-reasoning", taskId],
    scope: { id: `task-reasoning:${scopeTag}:${taskId}` },
    mutationFn: (patch: ReasoningPatch) => worldApi.updateTaskReasoning(taskId, patch),
    onMutate: async (patch) => {
      await Promise.all([
        queryClient.cancelQueries({ queryKey: reasoningKey }),
        queryClient.cancelQueries({ queryKey: roomKey }),
      ]);
      const previous = queryClient.getQueryData<ReasoningLedgerResponse>(reasoningKey);
      const previousRoom = queryClient.getQueryData<QuestRoomPage>(roomKey);
      const nextReasoning = previous ? applyOptimisticReasoningPatch(previous, patch) : undefined;
      const optimistic = nextReasoning
        ? queryClient.setQueryData<ReasoningLedgerResponse>(reasoningKey, nextReasoning)
        : undefined;
      const nextRoom = optimistic ? patchQuestRoomReasoning(previousRoom, optimistic) : previousRoom;
      const optimisticRoom = nextRoom !== previousRoom
        ? queryClient.setQueryData<QuestRoomPage>(roomKey, nextRoom)
        : previousRoom;
      return { previous, previousRoom, optimistic, optimisticRoom };
    },
    onError: (_error, _patch, context) => {
      if (!context || worldCacheGuard.scopeTag() !== scopeTag) return;
      queryClient.setQueryData<ReasoningLedgerResponse>(reasoningKey, (current) =>
        rollbackOptimisticReasoning(current, context.optimistic, context.previous),
      );
      queryClient.setQueryData<QuestRoomPage>(roomKey, (current) =>
        current === context.optimisticRoom ? context.previousRoom : current,
      );
    },
    onSuccess: (ledger) => {
      if (worldCacheGuard.scopeTag() !== scopeTag || ledger.state.revision < latestReasoningRevision(scopeTag, taskId)) return;
      const committed = queryClient.setQueryData<ReasoningLedgerResponse>(reasoningKey, (current) => {
        return !current || current.state.revision <= ledger.state.revision ? ledger : current;
      });
      if (committed?.state.revision === ledger.state.revision) {
        queryClient.setQueryData<QuestRoomPage>(roomKey, (current) => patchQuestRoomReasoning(current, committed));
      }
    },
  });
}

export function useSwitchTaskModel(taskId: string) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const scoped = qk.scoped(scopeTag);
  const reasoningKey = scoped.taskReasoning(taskId);
  const roomKey = scoped.questRoom(taskId);
  return useMutation({
    mutationKey: ["switch-task-model", taskId],
    scope: { id: `task-reasoning:${scopeTag}:${taskId}` },
    mutationFn: (body: { cli: string; model: string; note?: string | null }) => worldApi.switchTaskModel(taskId, body),
    onSuccess: () => {
      if (worldCacheGuard.scopeTag() !== scopeTag) return;
      scheduleQueryInvalidation(queryClient, `reasoning:${taskId}`, reasoningKey, 200);
      scheduleQueryInvalidation(queryClient, `quest-room:${taskId}`, roomKey, 250);
    },
  });
}

export interface OptimisticDismissHandle {
  opId: string;
  acknowledge: () => void;
  rollback: () => void;
}

export function beginOptimisticInputClear(
  queryClient: QueryClient,
  scopeTag: string,
  detail: InputsClearedDetail,
): OptimisticDismissHandle {
  const opId = nextClientMutationId("dismiss");
  const scoped = qk.scoped(scopeTag);
  const idSet = detail.messageIds?.length ? new Set(detail.messageIds) : null;
  const wantedTag = detail.tag ? detail.tag.trim().toLowerCase() : null;

  worldCacheGuard.invalidateResource("needs-input");
  if (detail.agentId) {
    worldCacheGuard.invalidateResource(`needs-input:${detail.agentId}`);
  }
  if (detail.all || (detail.agentId && !idSet)) {
    dismissalTombstones.addScopeClear({ all: detail.all, agentId: detail.agentId, tag: detail.tag }, opId);
  }
  if (detail.messageIds?.length) {
    dismissalTombstones.add(detail.messageIds, opId);
  }
  const matches = (anchor: ChatInputAnchor) =>
    Boolean(
      detail.all ||
        (idSet
          ? idSet.has(anchor.id)
          : detail.agentId === anchor.agent_id && (!wantedTag || (anchor.input_tag ?? "").trim().toLowerCase() === wantedTag)),
    );

  const prevGlobal = queryClient.getQueryData<ChatInputAnchor[]>(scoped.needsInput());
  const prevAgentEntries = queryClient.getQueriesData<ChatInputAnchor[]>({
    queryKey: ["world", "scoped", scopeTag, "needs-input", "agent"],
  });

  if (prevGlobal) {
    queryClient.setQueryData<ChatInputAnchor[]>(
      scoped.needsInput(),
      (cur) => (cur ? cur.filter((a) => !matches(a)) : cur),
    );
  }
  for (const [key, data] of prevAgentEntries) {
    if (!data) continue;
    const filtered = data.filter((a) => !matches(a));
    if (filtered.length !== data.length) {
      queryClient.setQueryData<ChatInputAnchor[]>(key, filtered);
    }
  }

  const prevMessageEntries = detail.agentId
    ? queryClient.getQueriesData<AgentMessage[]>({
        queryKey: ["world", "scoped", scopeTag, "messages", "agent", detail.agentId],
      })
    : [];
  const resolvedAt = new Date().toISOString();
  for (const [key, data] of prevMessageEntries) {
    if (!data) continue;
    const patched = applyInputsClearedToMessages(data, detail, resolvedAt);
    if (patched) queryClient.setQueryData<AgentMessage[]>(key, patched);
  }

  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent<InputsClearedDetail>(INPUTS_CLEARED_EVENT, { detail }));
  }

  return {
    opId,
    acknowledge: () => {
      dismissalTombstones.acknowledge(opId);
      scheduleQueryInvalidation(queryClient, "needs-input", scoped.needsInput(), 400);
      if (detail.agentId) {
        scheduleQueryInvalidation(queryClient, `needs-input:${detail.agentId}`, scoped.agentNeedsInput(detail.agentId), 400);
      }
    },
    rollback: () => {
      dismissalTombstones.rollback(opId);
      if (prevGlobal !== undefined) {
        queryClient.setQueryData<ChatInputAnchor[]>(scoped.needsInput(), (cur) => {
          if (!cur) return prevGlobal;
          const present = new Set(cur.map((a) => a.id));
          const restored = prevGlobal.filter((a) => matches(a) && !present.has(a.id));
          return restored.length ? [...restored, ...cur] : cur;
        });
      }
      for (const [key, data] of prevAgentEntries) {
        if (!data) continue;
        queryClient.setQueryData<ChatInputAnchor[]>(key, (cur) => {
          if (!cur) return data;
          const present = new Set(cur.map((a) => a.id));
          const restored = data.filter((a) => matches(a) && !present.has(a.id));
          return restored.length ? [...restored, ...cur] : cur;
        });
      }
      void queryClient.invalidateQueries({ queryKey: scoped.needsInput() });
      if (detail.agentId) {
        void queryClient.invalidateQueries({ queryKey: scoped.agentNeedsInput(detail.agentId) });
      }
    },
  };
}

export function patchWorldQueriesFromEvent(queryClient: QueryClient, ev: WorldEvent): void {
  if (LIVE_EVENTS.has(ev.type)) return;
  const scopeTag = activeScopeTag;
  const scoped = qk.scoped(scopeTag);

  if (ev.type === "agent.status" && ev.agent_id) {
    const status = (ev.payload.status as WorldAgent["status"]) ?? "idle";
    const detail = (ev.payload.detail as string | null) ?? null;
    worldCacheGuard.recordAgentStatusPatch(ev.seq, ev.agent_id, status, detail);
    const patch = (list: WorldAgent[] | undefined) =>
      list?.map((a) => (a.id === ev.agent_id ? { ...a, status, status_detail: detail } : a));
    queryClient.setQueryData<WorldAgent[]>(scoped.agents(), patch);
    queryClient.setQueryData<WorldAgent[]>(qk.agents(), patch);
    return;
  }

  if (ev.type === "run.activity" && ev.agent_id) {
    const runId = ev.run_id ?? (ev.payload.run_id as string | undefined);
    const text = String(ev.payload.text ?? "");
    if (runId) {
      worldCacheGuard.recordAgentJobPatch(ev.seq, ev.agent_id, runId, { activity: text, status: "running" });
      const patch = (list: WorldAgent[] | undefined) =>
        list?.map((a) =>
          a.id === ev.agent_id && a.jobs?.some((j) => j.run_id === runId)
            ? { ...a, jobs: a.jobs.map((j) => (j.run_id === runId ? { ...j, activity: text, status: "running" as const } : j)) }
            : a,
        );
      queryClient.setQueryData<WorldAgent[]>(scoped.agents(), patch);
      queryClient.setQueryData<WorldAgent[]>(qk.agents(), patch);
    }
    return;
  }

  if (ev.type === "run.waiting" && ev.agent_id) {
    const runId = ev.run_id ?? (ev.payload.run_id as string | undefined);
    const waiting: "disk" | null = ev.payload.waiting === false ? null : "disk";
    if (runId) {
      worldCacheGuard.recordAgentJobPatch(ev.seq, ev.agent_id, runId, { waiting });
      const patch = (list: WorldAgent[] | undefined) =>
        list?.map((a) =>
          a.id === ev.agent_id && a.jobs?.some((j) => j.run_id === runId)
            ? { ...a, jobs: a.jobs.map((j) => (j.run_id === runId ? { ...j, waiting } : j)) }
            : a,
        );
      queryClient.setQueryData<WorldAgent[]>(scoped.agents(), patch);
      queryClient.setQueryData<WorldAgent[]>(qk.agents(), patch);
    }
    return;
  }
  if (ev.type === "reasoning.updated" || ev.type === "deadline.updated") {
    const taskId = ev.task_id ?? (typeof ev.payload.task_id === "string" ? ev.payload.task_id : null);
    if (!taskId) return;
    const resourceKey = `reasoning:${taskId}`;
    const reasoningKey = scoped.taskReasoning(taskId);
    const roomKey = scoped.questRoom(taskId);
    worldCacheGuard.recordEvent(ev.seq, [resourceKey]);
    const revision = typeof ev.payload.revision === "number" ? ev.payload.revision : null;
    if (revision !== null) recordReasoningRevision(scopeTag, taskId, revision);
    if (ev.type === "deadline.updated") {
      const deadlineAt = typeof ev.payload.deadline_at === "string" ? ev.payload.deadline_at : null;
      const pausedRemainingSecs = typeof ev.payload.paused_remaining_secs === "number" ? ev.payload.paused_remaining_secs : null;
      queryClient.setQueryData<ReasoningLedgerResponse>(reasoningKey, (current) =>
        current
          ? {
              ...current,
              persistent_mode: true,
              state: {
                ...current.state,
                deadline_at: deadlineAt,
                paused_remaining_secs: pausedRemainingSecs,
              },
            }
          : current,
      );
      queryClient.setQueryData<QuestRoomPage>(roomKey, (current) =>
        current
          ? {
              ...current,
              task: {
                ...current.task,
                persistent_mode: true,
                persistent_deadline_at: deadlineAt,
                persistent_paused_remaining_secs: pausedRemainingSecs,
                persistent_summary: current.task.persistent_summary
                  ? {
                      ...current.task.persistent_summary,
                      deadline_at: deadlineAt,
                      paused_remaining_secs: pausedRemainingSecs,
                    }
                  : current.task.persistent_summary,
              },
            }
          : current,
      );
    }
    scheduleQueryInvalidation(queryClient, resourceKey, reasoningKey, 200);
    scheduleQueryInvalidation(queryClient, `quest-room:${taskId}`, roomKey, 300);
    return;
  }
  if (ev.type === "message.input_updated" || ev.type === "messages.input_cleared") {
    const resourceKeys = ev.agent_id ? ["needs-input", `needs-input:${ev.agent_id}`] : ["needs-input"];
    worldCacheGuard.recordEvent(ev.seq, resourceKeys);
    if (ev.type === "message.input_updated" && typeof ev.payload.message_id === "string") {
      const messageId = ev.payload.message_id;
      if (ev.payload.input_resolved_at === null) {
        dismissalTombstones.removeIds([messageId]);
      } else if (ev.payload.input_resolved_at != null) {
        queryClient.setQueryData<ChatInputAnchor[]>(scoped.needsInput(), (cur) =>
          cur ? cur.filter((a) => a.id !== messageId) : cur,
        );
        if (ev.agent_id) {
          queryClient.setQueryData<ChatInputAnchor[]>(scoped.agentNeedsInput(ev.agent_id), (cur) =>
            cur ? cur.filter((a) => a.id !== messageId) : cur,
          );
        }
      }
    }
    if (ev.type === "messages.input_cleared" && Array.isArray(ev.payload.message_ids)) {
      const cleared = new Set(ev.payload.message_ids.filter((id): id is string => typeof id === "string"));
      if (cleared.size > 0) {
        queryClient.setQueryData<ChatInputAnchor[]>(scoped.needsInput(), (cur) =>
          cur ? cur.filter((a) => !cleared.has(a.id)) : cur,
        );
        if (ev.agent_id) {
          queryClient.setQueryData<ChatInputAnchor[]>(scoped.agentNeedsInput(ev.agent_id), (cur) =>
            cur ? cur.filter((a) => !cleared.has(a.id)) : cur,
          );
        }
      }
    }
    if (ev.agent_id) {
      const entries = queryClient.getQueriesData<AgentMessage[]>({
        queryKey: ["world", "scoped", scopeTag, "messages", "agent", ev.agent_id],
      });
      for (const [key, data] of entries) {
        if (!data) continue;
        const patched = applyInputEventToMessages(data, ev);
        if (patched) queryClient.setQueryData<AgentMessage[]>(key, patched);
      }
      scheduleQueryInvalidation(queryClient, `needs-input:${ev.agent_id}`, scoped.agentNeedsInput(ev.agent_id), 350);
    }
    scheduleQueryInvalidation(queryClient, "needs-input", scoped.needsInput(), 350);
    return;
  }

  if (ev.type === "message.edited" && ev.agent_id) {
    const entries = queryClient.getQueriesData<AgentMessage[]>({
      queryKey: ["world", "scoped", scopeTag, "messages", "agent", ev.agent_id],
    });
    for (const [key, data] of entries) {
      if (!data) continue;
      const patched = applyMessageEditedEvent(data, ev);
      if (patched) queryClient.setQueryData<AgentMessage[]>(key, patched);
    }
    return;
  }

  if (ev.type === "attention.requested" || ev.type === "message.created") {
    worldCacheGuard.recordEvent(ev.seq, ev.agent_id ? ["needs-input", `needs-input:${ev.agent_id}`] : ["needs-input"]);
    scheduleQueryInvalidation(queryClient, "needs-input", scoped.needsInput(), 350);
    if (ev.agent_id) {
      scheduleQueryInvalidation(queryClient, `needs-input:${ev.agent_id}`, scoped.agentNeedsInput(ev.agent_id), 350);
    }
  }

  if (ev.type.startsWith("report.") || ev.type.startsWith("canvas.")) {
    const reportId = typeof ev.payload.report_id === "string" ? ev.payload.report_id : null;
    worldCacheGuard.recordEvent(ev.seq, reportId ? ["reports", `report:${reportId}`] : ["reports"]);
    if (ev.type === "report.deleted" && reportId) {
      queryClient.removeQueries({ queryKey: scoped.reportDetail(reportId) });
      for (const col of ["reports", "workspaces"] as const) {
        queryClient.setQueryData<ReportBrief[]>(scoped.reports(col), (cur) =>
          cur ? cur.filter((r) => r.id !== reportId) : cur,
        );
      }
    } else if (reportId) {
      scheduleQueryInvalidation(queryClient, `report:${reportId}`, scoped.reportDetail(reportId), 200);
    }
    scheduleQueryInvalidation(queryClient, "reports:list", ["world", "scoped", scopeTag, "reports"], 350);
    scheduleQueryInvalidation(queryClient, "home-reports", ["world", "scoped", scopeTag, "home-reports"], 400);
    return;
  }

  if (ev.type === "channel.message" || ev.type === "channel.edited" || ev.type === "channel.deleted") {
    const channelId = typeof ev.payload.channel_id === "string" ? ev.payload.channel_id : null;
    worldCacheGuard.recordEvent(ev.seq, channelId ? ["channels", `channel:${channelId}`] : ["channels"]);
    if (ev.type === "channel.deleted" && channelId) {
      const msgId = Number(ev.payload.message_id);
      if (Number.isFinite(msgId)) {
        queryClient.setQueryData<ChannelMessage[]>(scoped.channelMessages(channelId), (cur) =>
          cur ? cur.filter((m) => m.id !== msgId) : cur,
        );
      }
    }
    scheduleQueryInvalidation(queryClient, "channels", scoped.channels(), 350);
    return;
  }

  if (ev.type.startsWith("schedule.") && ev.agent_id) {
    worldCacheGuard.recordEvent(ev.seq, [`schedules:${ev.agent_id}`]);
    scheduleQueryInvalidation(queryClient, `schedules:${ev.agent_id}`, scoped.schedules(ev.agent_id), 350);
    return;
  }

  if (ev.type.startsWith("todo.")) {
    worldCacheGuard.recordEvent(ev.seq, ["todos"]);
    scheduleQueryInvalidation(queryClient, "todos", scoped.todos(), 150);
    return;
  }

  if (ev.seq > 0) {
    worldCacheGuard.recordEvent(ev.seq);
  }
}

export function handleWorldResync(queryClient: QueryClient): void {
  worldCacheGuard.invalidateAll();
  const scopeTag = activeScopeTag;
  const scoped = qk.scoped(scopeTag);
  scheduleQueryInvalidation(queryClient, "resync:needs-input", scoped.needsInput(), 100);
  scheduleQueryInvalidation(queryClient, "resync:channels", scoped.channels(), 100);
  scheduleQueryInvalidation(queryClient, "resync:reports", ["world", "scoped", scopeTag, "reports"], 150);
  scheduleQueryInvalidation(queryClient, "resync:home-reports", ["world", "scoped", scopeTag, "home-reports"], 150);
  scheduleQueryInvalidation(queryClient, "resync:quests", ["world", "scoped", scopeTag, "quest"], 150);
  scheduleQueryInvalidation(queryClient, "resync:todos", scoped.todos(), 100);
}

export function prefetchAgentChat(
  queryClient: QueryClient,
  scopeTag: string,
  agentId: string,
  access: AgentAccessScope = "use",
  ownsAgent = false,
): void {
  if (!agentId || access === "none" || access === "read") return;
  void queryClient.prefetchQuery(agentMessagesQueryOptions(scopeTag, agentId, access));
  if (ownsAgent) {
    void queryClient.prefetchQuery(agentNeedsInputQueryOptions(scopeTag, agentId));
  }
}

export function prefetchChannel(queryClient: QueryClient, scopeTag: string, channelId: string): void {
  if (!channelId) return;
  void queryClient.prefetchQuery(channelDetailQueryOptions(scopeTag, channelId));
  void queryClient.prefetchQuery(channelMessagesQueryOptions(scopeTag, channelId));
}

export function prefetchQuestRoom(queryClient: QueryClient, scopeTag: string, taskId: string): void {
  if (!taskId) return;
  void queryClient.prefetchQuery(questRoomQueryOptions(scopeTag, taskId));
}

export function prefetchReportDetail(queryClient: QueryClient, scopeTag: string, reportId: string): void {
  if (!reportId) return;
  void queryClient.prefetchQuery(reportDetailQueryOptions(scopeTag, reportId));
}

export function usePrefetchIntent(run: () => void, enabled = true, delayMs = PREFETCH_INTENT_MS) {
  const timerRef = useRef<number | null>(null);
  const runRef = useRef(run);
  runRef.current = run;

  const cancel = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const schedule = useCallback(() => {
    if (!enabled || typeof window === "undefined") return;
    if (timerRef.current !== null) return;
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      runRef.current();
    }, delayMs);
  }, [enabled, delayMs]);

  useEffect(() => cancel, [cancel]);

  return useMemo(
    () => ({
      onPointerEnter: schedule,
      onPointerLeave: cancel,
      onFocus: schedule,
      onBlur: cancel,
    }),
    [schedule, cancel],
  );
}

export function useWorldPrefetchers() {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const timers = useRef(new Map<string, number>());

  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const timer of map.values()) window.clearTimeout(timer);
      map.clear();
    };
  }, []);

  const cancel = useCallback((key: string) => {
    const timer = timers.current.get(key);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timers.current.delete(key);
    }
  }, []);

  const schedule = useCallback((key: string, fn: () => void) => {
    if (typeof window === "undefined" || timers.current.has(key)) return;
    const timer = window.setTimeout(() => {
      timers.current.delete(key);
      fn();
    }, PREFETCH_INTENT_MS);
    timers.current.set(key, timer);
  }, []);

  const intentProps = useCallback(
    (key: string, fn: () => void, enabled = true) =>
      enabled
        ? {
            onPointerEnter: () => schedule(key, fn),
            onPointerLeave: () => cancel(key),
            onFocus: () => schedule(key, fn),
            onBlur: () => cancel(key),
          }
        : {},
    [schedule, cancel],
  );

  return useMemo(
    () => ({
      agentProps: (agent: Pick<WorldAgent, "id" | "owner_user_id" | "visibility"> | null | undefined) => {
        const resolved = resolveAgentAccess(agent);
        return intentProps(
          `agent:${agent?.id ?? ""}`,
          () => agent && prefetchAgentChat(queryClient, scopeTag, agent.id, resolved.access, resolved.owns),
          Boolean(agent?.id) && (resolved.access === "use" || resolved.access === "manage"),
        );
      },
      channelProps: (channelId: string) =>
        intentProps(`channel:${channelId}`, () => prefetchChannel(queryClient, scopeTag, channelId), Boolean(channelId)),
      questProps: (taskId: string) =>
        intentProps(`quest:${taskId}`, () => prefetchQuestRoom(queryClient, scopeTag, taskId), Boolean(taskId)),
      reportProps: (reportId: string) =>
        intentProps(`report:${reportId}`, () => prefetchReportDetail(queryClient, scopeTag, reportId), Boolean(reportId)),
    }),
    [intentProps, queryClient, scopeTag],
  );
}

export function seedQuestRoomCache(queryClient: QueryClient, scopeTag: string, page: QuestRoomPage): void {
  queryClient.setQueryData<QuestRoomPage>(qk.scoped(scopeTag).questRoom(page.task.id), page);
}

export function seedReportDetailCache(queryClient: QueryClient, scopeTag: string, detail: ReportDetail): void {
  queryClient.setQueryData<ReportDetail>(qk.scoped(scopeTag).reportDetail(detail.report.id), detail);
}
