"use client";

import { useQueryClient } from "@tanstack/react-query";
import { handleWorldResync, patchWorldQueriesFromEvent } from "@/lib/world-queries";

import { useEffect, useRef, useState, type RefObject } from "react";
import type { AgentProgressStore } from "@/lib/agent-chat";
import { desktopApi, isDesktopApp } from "@/lib/desktop";
import { clearClientCachesForReset, isLocalFactoryResetInFlight, markLocalFactoryResetInFlight, shouldRunLocalDesktopReset } from "@/lib/factory-reset";
import { applyLiveEvent, clearFailedReply, clearLiveRun, failLiveReply, getLiveRun, markRunCompleted } from "@/lib/live-stream";
import { failureFromPayload } from "@/lib/reply-outcome";
import { isOwnNotificationsSync } from "@/lib/notifications-sync";
import { openPractice } from "@/lib/practice";
import { roomAsk } from "@/lib/quest-board";
import { clearRefusals } from "@/lib/refusals";
import { sharedWithMe } from "@/lib/report-sharing";
import { REPORTS_STALE } from "@/lib/reports";
import { isOrgSwitchedResync, newerSeq, resyncHead, streamUrl } from "@/lib/stream-resume";
import { browserOnline } from "@/lib/use-online";
import { LIVE_EVENTS, SIGNAL_EVENT, type WorldAgent, type WorldEvent } from "@/lib/world";
import { shouldRefreshAgentsForEvent, type WorldScopeIdentity } from "@/lib/world-startup";
import type { LokaEngine } from "../engine";
import { atLeast, type Me, type Toast } from "../hud";
import { LokaFailure, lokaApi } from "../loka-client";
import type { LokaSheet } from "../loka-ui";
import { RECONNECT_EVENT } from "../offline-banner";
import { everyoneNow, ownsAgent } from "../scope";
import { SEEN_EVENT } from "../seen";
import { playSound } from "../sounds";
import { speech, takeSpokenReply, voiceFor } from "../speech";
import { focusTodo } from "../todos-ui";
import { TYPING_EVENT } from "../typing";
import { WELCOME_TITLE } from "@/lib/welcome";
import { HEARTH } from "../world";
import { bellWorthy, describe } from "./helpers";
import type { NavigationTarget, WorldAgentRead, WorldLoadEntry } from "./types";

export interface WorldEventsDeps {
  activeScope: string | null;
  setControlPlane: (state: "connecting" | "online" | "offline") => void;
  setAgents: React.Dispatch<React.SetStateAction<WorldAgent[]>>;
  setAsides: React.Dispatch<React.SetStateAction<Set<string>>>;
  setFeed: React.Dispatch<React.SetStateAction<{ id: number; text: string; count: number }[]>>;
  setSightingAt: (at: number) => void;
  setBudgetAlarmAt: (at: number) => void;
  agentsRef: RefObject<WorldAgent[]>;
  meRef: RefObject<Me | null>;
  engineRef: RefObject<LokaEngine | null>;
  scopeIdentityRef: RefObject<WorldScopeIdentity>;
  loadInFlight: RefObject<WorldLoadEntry | null>;
  agentRefreshInFlight: RefObject<WorldAgentRead | null>;
  voiceRepliesRef: RefObject<boolean>;
  inCallRef: RefObject<boolean>;
  talkingToRef: RefObject<string | null>;
  navigateRef: RefObject<(target: NavigationTarget) => Promise<void>>;
  onOpenUsageSheet: () => void;
  onOpenLists: () => void;
  pushToast: (toast: Toast) => void;
  dismissToasts: (gone: (toast: Toast) => boolean) => void;
  load: () => Promise<WorldAgent[] | null>;
  refreshItems: () => Promise<void>;
  refreshSnapshot: () => Promise<WorldAgent[] | null>;
  scheduleItems: () => void;
  refreshAgents: () => void;
  invalidateAgentReads: () => void;
  loadNotes: () => void;
  loadChatUnread: () => Promise<void>;
  scheduleChatUnread: () => void;
  reloadMe: () => Promise<void>;
  progress: AgentProgressStore;
}

export function useWorldEvents(deps: WorldEventsDeps) {
  const {
    activeScope,
    setControlPlane,
    setAgents,
    setAsides,
    setFeed,
    setSightingAt,
    setBudgetAlarmAt,
    agentsRef,
    meRef,
    engineRef,
    scopeIdentityRef,
    loadInFlight,
    agentRefreshInFlight,
    voiceRepliesRef,
    inCallRef,
    talkingToRef,
    navigateRef,
    onOpenUsageSheet,
    onOpenLists,
    pushToast,
    dismissToasts,
    load,
    refreshItems,
    refreshSnapshot,
    scheduleItems,
    refreshAgents,
    invalidateAgentReads,
    loadNotes,
    loadChatUnread,
    scheduleChatUnread,
    reloadMe,
    progress,
  } = deps;

  const queryClient = useQueryClient();
  const actionsRef = useRef({ onOpenUsageSheet, onOpenLists, pushToast, dismissToasts });
  actionsRef.current = { onOpenUsageSheet, onOpenLists, pushToast, dismissToasts };
  const lastSeqRef = useRef(0);
  const [streamEpoch, setStreamEpoch] = useState(0);
  const prevScopeRef = useRef<string | null>(activeScope);
  useEffect(() => {
    const prev = prevScopeRef.current;
    prevScopeRef.current = activeScope;
    if (prev !== null && activeScope !== null && prev !== activeScope) {
      lastSeqRef.current = 0;
      setStreamEpoch((n) => n + 1);
    }
  }, [activeScope]);
  useEffect(() => {
    let cancelled = false;
    let source: EventSource | null = null;
    let notesTimer: number | null = null;
    let retryTimer: number | null = null;
    let retryDelay = 3_000;
    const connect = () => {
      const next = new EventSource(streamUrl(lastSeqRef.current));
      next.onopen = () => {
        retryDelay = 3_000;
        setControlPlane("online");
        void refreshSnapshot();
        loadNotes();
        loadChatUnread();
        clearRefusals();
        window.dispatchEvent(new Event("world-reconnected"));
      };
      next.onerror = () => {
        setControlPlane(next.readyState === EventSource.CONNECTING ? "connecting" : "offline");
        if (next.readyState !== EventSource.CLOSED || retryTimer !== null) return;
        retryTimer = window.setTimeout(() => {
          retryTimer = null;
          retryDelay = Math.min(retryDelay * 2, 30_000);
          revive();
        }, retryDelay);
      };
      next.addEventListener("world", onWorld as EventListener);
      next.addEventListener("resync", onResync as EventListener);
      source = next;
    };
    const revive = () => {
      if (document.visibilityState !== "visible" || !browserOnline() || source?.readyState !== EventSource.CLOSED) return;
      setControlPlane("connecting");
      connect();
    };
    const handleOrgSwitched = () => {
      lastSeqRef.current = 0;
      if (notesTimer !== null) {
        window.clearTimeout(notesTimer);
        notesTimer = null;
      }
      if (retryTimer !== null) {
        window.clearTimeout(retryTimer);
        retryTimer = null;
      }
      source?.close();
      source = null;
      setControlPlane("connecting");
      void reloadMe().finally(() => {
        if (cancelled || source) return;
        if (browserOnline()) connect();
        else setControlPlane("offline");
      });
    };
    const onResync = (msg: MessageEvent<string>) => {
      if (isOrgSwitchedResync(msg.data)) {
        handleOrgSwitched();
        return;
      }
      const head = resyncHead(msg.data);
      if (head !== null) lastSeqRef.current = head;
      invalidateAgentReads();
      handleWorldResync(queryClient);
      void refreshSnapshot();
      void refreshItems();
      window.dispatchEvent(new Event("world:todos-stale"));
      window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: {} }));
      window.dispatchEvent(new Event("world-reconnected"));
    };
    const onWorld = (msg: MessageEvent<string>) => {
      let ev: WorldEvent;
      try {
        ev = JSON.parse(msg.data) as WorldEvent;
      } catch {
        return;
      }
      if (ev.type === "org.switched") {
        handleOrgSwitched();
        return;
      }
      if (ev.type === "workspace.reset") {
        if (isLocalFactoryResetInFlight()) return;
        markLocalFactoryResetInFlight(true);
        source?.close();
        const wipeKeys = Boolean(ev.payload.wipe_connections_and_keys);
        const runLocalReset = shouldRunLocalDesktopReset(ev, meRef.current?.id);
        void (async () => {
          if (runLocalReset && isDesktopApp()) {
            try {
              await desktopApi.factoryResetLocal(wipeKeys);
            } catch {}
          }
          await clearClientCachesForReset(queryClient);
          window.location.replace("/app");
        })();
        return;
      }
      if (LIVE_EVENTS.has(ev.type)) {
        if (ev.type === "run.live") {
          applyLiveEvent(ev);
          return;
        }
        window.dispatchEvent(new CustomEvent(ev.type === "agent.typing" ? TYPING_EVENT : SIGNAL_EVENT, { detail: ev }));
        return;
      }
      if ((ev.type === "run.failed" || ev.type === "run.timed_out" || ev.type === "run.cancelled") && ev.run_id) {
        const kept = ev.payload.stopped === true && getLiveRun(ev.run_id)?.blocks.some((block) => block.kind === "text" && block.text.trim());
        if (kept) markRunCompleted(ev.run_id);
        else if (ev.type !== "run.cancelled" && ev.agent_id && ev.payload.quiet !== true) failLiveReply(ev.agent_id, ev.run_id, failureFromPayload(ev.type, ev.payload), ev.payload.run_kind);
        else clearLiveRun(ev.run_id);
      } else if ((ev.type === "run.completed" || ev.type === "aside.answered") && ev.run_id) {
        markRunCompleted(ev.run_id);
      }
      lastSeqRef.current = newerSeq(lastSeqRef.current, ev.seq);
      patchWorldQueriesFromEvent(queryClient, ev);
      if (ev.type === "agent.seen") {
        window.dispatchEvent(new CustomEvent(SEEN_EVENT, { detail: ev }));
        return;
      }
      window.dispatchEvent(new CustomEvent("world-event", { detail: ev }));
      if (ev.type === "agent.progress" && ev.agent_id) {
        const agentId = ev.agent_id;
        const text = String(ev.payload.text ?? "");
        progress.set(agentId, text);
        return;
      }
      if (ev.agent_id && (ev.type === "agent.status" || (ev.type === "message.created" && ev.payload.author_kind === "agent"))) {
        progress.clear(ev.agent_id);
      }
      if (ev.type === "agent.status" && ev.agent_id) {
        const status = (ev.payload.status as WorldAgent["status"]) ?? "idle";
        const detail = (ev.payload.detail as string | null) ?? null;
        if (status !== "error") clearFailedReply(ev.agent_id);
        for (const pending of [loadInFlight.current, agentRefreshInFlight.current]) {
          if (pending?.identity === scopeIdentityRef.current) pending.patches.status.set(ev.agent_id, { status, status_detail: detail });
        }
        engineRef.current?.setAgentState(ev.agent_id, status, detail);
        setAgents((prev) => prev.map((a) => (a.id === ev.agent_id ? { ...a, status, status_detail: detail } : a)));
        if (status === "idle") refreshAgents();
      }
      const loka = engineRef.current;
      if (loka) {
        const author = ev.payload.author_agent_id;
        if (ev.type === "message.created" && ev.agent_id && ev.payload.author_kind === "agent" && typeof author === "string") loka.agentMessage(author, ev.agent_id, String(ev.payload.body ?? ""));
        if (ev.type === "attention.requested" && ev.agent_id) loka.agentAsks(ev.agent_id);
        if (ev.type === "task.merged" || (ev.type === "task.finished" && !ev.payload.error)) loka.celebrate();
        if (ev.type === "task.finished" && ev.payload.error && ev.agent_id) loka.questFailed(ev.agent_id);
        if (ev.type === "agent.budget") loka.budgetWarning();
      }
      if (
        (ev.type === "task.merged" || (ev.type === "task.finished" && !ev.payload.error)) &&
        !ev.payload.quiet &&
        ownsAgent(agentsRef.current.find((a) => a.id === ev.agent_id), meRef.current?.id)
      )
        playSound("done");
      if (ev.type === "agent.budget") setBudgetAlarmAt(Date.now());
      if (ev.type === "agent.budget" && ev.payload.paused !== true) {
        const spender = agentsRef.current.find((a) => a.id === ev.agent_id);
        if (spender && ownsAgent(spender, meRef.current?.id)) {
          actionsRef.current.pushToast({
            id: ev.seq,
            kind: "agent.budget",
            text: `${spender.name} near daily budget`,
            onClick: () => actionsRef.current.onOpenUsageSheet(),
          });
        }
      }
      if (ev.type === "feed.item") setSightingAt(Date.now());
      if (ev.type === "agent.created" || ev.type === "agent.updated" || ev.type === "agent.removed" || ev.type === "agent.transferred" || ev.type === "agent.archived" || ev.type === "agent.unarchived") {
        invalidateAgentReads();
        void refreshSnapshot();
      }
      if (ev.type === "agent.main_changed") {
        invalidateAgentReads();
        void refreshSnapshot();
        if (ev.payload.user_id === meRef.current?.id) void reloadMe();
      }
      if (ev.type.startsWith("item.")) scheduleItems();
      if (ev.type.startsWith("todo.")) window.dispatchEvent(new Event("world:todos-stale"));
      if (ev.type.startsWith("report.") || ev.type.startsWith("canvas.")) window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: { ...ev.payload, event_type: ev.type } }));
      if (ev.type === "report.shared" && sharedWithMe(ev.payload, meRef.current?.id ?? null)) {
        const id = String(ev.payload.report_id ?? "");
        const canvas = ev.payload.report_kind !== "doc";
        const by = typeof ev.payload.by_name === "string" && ev.payload.by_name.trim() ? ev.payload.by_name.trim() : null;
        const title = String(ev.payload.title ?? "");
        actionsRef.current.pushToast({
          id: ev.seq,
          kind: "report.shared",
          bell: true,
          text: by ? `${by} shared ${title}` : `Shared: ${title}`,
          onClick: () => void navigateRef.current(canvas ? { kind: "report", id, workspace: true } : { kind: "report", id }),
        });
      }
      if (ev.type === "report.created" && ev.agent_id && !ev.payload.quiet && ev.payload.owner_user_id === meRef.current?.id && ev.payload.title !== WELCOME_TITLE) {
        const id = String(ev.payload.report_id ?? "");
        const noun = ev.payload.report_kind === "canvas" ? "workspace" : "page";
        actionsRef.current.pushToast({ id: ev.seq, kind: "report.created", target: "reports", bell: true, text: `New ${noun}: ${String(ev.payload.title ?? "")}`, onClick: () => void navigateRef.current({ kind: "report", id }) });
      }
      if (ev.type === "practice.checked" && ev.payload.owner_user_id === meRef.current?.id && typeof ev.payload.attempt_id === "string") {
        const reportId = String(ev.payload.report_id ?? "");
        const attemptId = ev.payload.attempt_id;
        const coach = agentsRef.current.find((a) => a.id === ev.payload.coach_agent_id);
        actionsRef.current.pushToast({
          id: ev.seq,
          kind: "practice.checked",
          target: "reports",
          text: `${coach ? coach.name : "Coach"} graded ${String(ev.payload.title ?? "practice")}${ev.payload.grade_status === "passed" ? " (passed)" : ev.payload.grade_status === "failed" ? " (not yet)" : ""}`,
          onClick: () => openPractice(reportId, attemptId),
        });
      }
      if (ev.type === "todo.nudge" && ev.payload.owner_user_id === meRef.current?.id) {
        playSound("timer");
        const todoId = typeof ev.payload.todo_id === "string" ? ev.payload.todo_id : null;
        actionsRef.current.pushToast({ id: ev.seq, kind: ev.payload.timer ? "timer.done" : "todo.nudge", target: "lists", bell: true, text: `${ev.payload.timer ? "Time's up" : "Still open"}: ${String(ev.payload.text ?? "")}`, onClick: () => (todoId ? focusTodo(todoId) : actionsRef.current.onOpenLists()) });
      }
      if (ev.type === "timer.done") {
        scheduleItems();
        const mine = meRef.current?.id;
        if (!ev.payload.then && (!ev.payload.owner_user_id || ev.payload.owner_user_id === mine)) {
          playSound("timer");
          const todoId = typeof ev.payload.todo_id === "string" ? ev.payload.todo_id : null;
          actionsRef.current.pushToast({ id: ev.seq, kind: "timer.done", target: "lists", bell: true, text: `Timer done: ${String(ev.payload.label ?? "")}`, onClick: () => (todoId ? focusTodo(todoId) : actionsRef.current.onOpenLists()) });
        }
      }
      const ownSync = isOwnNotificationsSync(ev, meRef.current?.id ?? null);
      if (bellWorthy(ev, meRef.current?.id) || ev.type === "message.input_updated" || ev.type === "messages.input_cleared" || ownSync) {
        if (notesTimer === null) notesTimer = window.setTimeout(() => {
          notesTimer = null;
          loadNotes();
        }, ev.type === "message.input_updated" || ev.type === "messages.input_cleared" || ownSync ? 150 : 1200);
      }
      if (ev.type === "channel.message" || (ownSync && ev.payload.scope === "channel")) scheduleChatUnread();
      const spokenFrom =
        ev.type === "message.created" && ev.agent_id && ev.payload.author_kind === "agent" && !ev.payload.author_agent_id && !ev.payload.quiet
          ? takeSpokenReply(`agent:${ev.agent_id}`) && ev.agent_id
          : ev.type === "channel.message" && ev.payload.author_kind === "agent" && typeof ev.payload.author_agent_id === "string"
            ? takeSpokenReply(`channel:${String(ev.payload.channel_id)}`) && ev.payload.author_agent_id
            : null;
      if (spokenFrom) {
        const speaker = agentsRef.current.find((a) => a.id === spokenFrom);
        if (speaker && voiceRepliesRef.current && !inCallRef.current) void speech().speak(String(ev.payload.body ?? ""), voiceFor(speaker));
      }
      if (
        ev.type === "message.created" &&
        ev.agent_id &&
        ev.agent_id === talkingToRef.current &&
        ev.payload.author_kind === "agent" &&
        !ev.payload.author_agent_id &&
        !ev.payload.quiet &&
        (document.hidden || !document.hasFocus())
      )
        playSound("reply");
      const mine = meRef.current?.id;
      const mentioned = Array.isArray(ev.payload.mentions_users) && mine && (ev.payload.mentions_users as string[]).includes(mine);
      if ((ev.type === "channel.message" || ev.type === "channel.edited") && mentioned) {
        const channelId = ev.payload.channel_id as string;
        actionsRef.current.pushToast({
          id: ev.seq,
          kind: "channel.message",
          target: `channel:${channelId}`,
          bell: true,
          text: `${String(ev.payload.author ?? "")} in #${String(ev.payload.channel ?? "")}: ${(typeof ev.payload.body === "string" ? ev.payload.body : "").slice(0, 80)}`,
          onClick: () => void navigateRef.current({ kind: "channel", id: channelId }),
        });
      }
      const askingAgent = ev.agent_id ? agentsRef.current.find((a) => a.id === ev.agent_id) : undefined;
      if (ev.type === "attention.requested" && askingAgent?.owner_user_id === mine) {
        const agentId = ev.agent_id;
        actionsRef.current.pushToast({
          id: ev.seq,
          kind: "attention.requested",
          target: agentId ? `agent:${agentId}` : undefined,
          card: typeof ev.payload.message_id === "string" ? ev.payload.message_id : undefined,
          linkedOnly: ev.payload.clarification === true,
          bell: true,
          text: `${(ev.payload.agent as string) ?? "Agent"} needs your input`,
          onClick: () => {
            const ask = roomAsk(ev);
            if (ask) void navigateRef.current({ kind: "quest", id: ask.taskId, agentId, item: ask.focus });
            else if (agentId) void navigateRef.current({ kind: "agent", id: agentId });
          },
        });
      }
      if (ev.type === "message.created" && ev.agent_id && ev.payload.author_kind === "user" && askingAgent?.owner_user_id === mine) {
        const target = `agent:${ev.agent_id}`;
        const card = typeof ev.payload.answer_card === "string" ? ev.payload.answer_card : null;
        actionsRef.current.dismissToasts((t) => t.kind === "attention.requested" && t.target === target && (!t.linkedOnly || (!!card && t.card === card)));
      }
      if (ev.type === "message.input_updated" && typeof ev.payload.message_id === "string" && ev.payload.input_resolved_at != null) {
        const card = ev.payload.message_id;
        actionsRef.current.dismissToasts((t) => t.kind === "attention.requested" && t.card === card);
      }
      if (ev.type === "messages.input_cleared" && Array.isArray(ev.payload.message_ids)) {
        const cleared = new Set(ev.payload.message_ids.filter((id): id is string => typeof id === "string"));
        if (cleared.size > 0) {
          actionsRef.current.dismissToasts((t) => t.kind === "attention.requested" && !!t.card && cleared.has(t.card));
        }
      }
      if (ev.type === "run.waiting" && ev.agent_id) {
        const runId = ev.run_id ?? (ev.payload.run_id as string | undefined);
        const waiting = ev.payload.waiting === false ? null : "disk";
        if (runId) {
          const key = `${ev.agent_id}:${runId}`;
          for (const pending of [loadInFlight.current, agentRefreshInFlight.current]) {
            if (pending?.identity === scopeIdentityRef.current) pending.patches.jobs.set(key, { ...pending.patches.jobs.get(key), waiting });
          }
        }
        setAgents((prev) =>
          prev.map((a) =>
            a.id === ev.agent_id && a.jobs?.some((j) => j.run_id === runId)
              ? { ...a, jobs: a.jobs.map((j) => (j.run_id === runId ? { ...j, waiting } : j)) }
              : a,
          ),
        );
        if (!agentsRef.current.find((a) => a.id === ev.agent_id)?.jobs?.some((j) => j.run_id === runId)) {
          invalidateAgentReads();
          refreshAgents();
        }
        return;
      }
      if (ev.type === "run.activity" && ev.agent_id) {
        const runId = ev.run_id ?? (ev.payload.run_id as string | undefined);
        const text = String(ev.payload.text ?? "");
        if (runId) {
          const key = `${ev.agent_id}:${runId}`;
          for (const pending of [loadInFlight.current, agentRefreshInFlight.current]) {
            if (pending?.identity === scopeIdentityRef.current) pending.patches.jobs.set(key, { ...pending.patches.jobs.get(key), activity: text, status: "running" });
          }
        }
        setAgents((prev) =>
          prev.map((a) =>
            a.id === ev.agent_id && a.jobs?.some((j) => j.run_id === runId)
              ? { ...a, jobs: a.jobs.map((j) => (j.run_id === runId ? { ...j, activity: text, status: "running" } : j)) }
              : a,
          ),
        );
        if (!agentsRef.current.find((a) => a.id === ev.agent_id)?.jobs?.some((j) => j.run_id === runId)) {
          invalidateAgentReads();
          refreshAgents();
        }
        return;
      }
      if (shouldRefreshAgentsForEvent(ev.type)) {
        invalidateAgentReads();
        refreshAgents();
      }
      if (ev.type === "aside.answered") {
        const sid = ev.payload.aside_session_id as string | undefined;
        if (sid) setAsides((prev) => new Set(prev).add(sid));
      }
      if (ev.payload.quiet) return;
      const names = new Map(agentsRef.current.map((a) => [a.id, a.name]));
      const text = describe(ev, names);
      const fromOthers = !!ev.agent_id && !ownsAgent(agentsRef.current.find((a) => a.id === ev.agent_id), meRef.current?.id);
      if (text && (!fromOthers || everyoneNow("agents")))
        setFeed((prev) => {
          const same = prev.find((f) => f.text === text);
          if (same) return [...prev.filter((f) => f !== same), { id: ev.seq, text, count: same.count + 1 }];
          return [...prev.slice(-3), { id: ev.seq, text, count: 1 }];
        });
    };
    const offline = () => {
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      retryTimer = null;
      source?.close();
      setControlPlane("offline");
    };
    const online = () => {
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      retryTimer = null;
      retryDelay = 3_000;
      if (source?.readyState === EventSource.OPEN) return;
      source?.close();
      setControlPlane("connecting");
      connect();
    };
    if (browserOnline()) connect();
    else setControlPlane("offline");
    window.addEventListener("focus", revive);
    window.addEventListener("online", online);
    window.addEventListener("offline", offline);
    window.addEventListener(RECONNECT_EVENT, online);
    document.addEventListener("visibilitychange", revive);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", revive);
      window.removeEventListener("online", online);
      window.removeEventListener("offline", offline);
      window.removeEventListener(RECONNECT_EVENT, online);
      document.removeEventListener("visibilitychange", revive);
      if (notesTimer !== null) window.clearTimeout(notesTimer);
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      source?.close();
    };
  }, [streamEpoch, queryClient, load, refreshItems, refreshSnapshot, scheduleItems, refreshAgents, invalidateAgentReads, loadNotes, loadChatUnread, scheduleChatUnread, reloadMe, progress]);
}

export function useLokaEvents({
  meRef,
  agentsRef,
  regionRef,
  lokaRef,
  offerRef,
  academyOn,
  engineRef,
  travelRef,
  navigateRef,
  loadRegions,
  loadRegion,
  showOffer,
  setWaitingOn,
  onOpenHistoryForAgent,
  pushToast,
}: {
  meRef: RefObject<Me | null>;
  agentsRef: RefObject<WorldAgent[]>;
  regionRef: RefObject<string>;
  lokaRef: RefObject<LokaSheet | null>;
  offerRef: RefObject<{ id: string; challengeId: string; title: string; minutes: number } | null>;
  academyOn: RefObject<boolean>;
  engineRef: RefObject<LokaEngine | null>;
  travelRef: RefObject<(to: string, label?: string) => Promise<void>>;
  navigateRef: RefObject<(target: NavigationTarget) => Promise<void>>;
  loadRegions: () => void;
  loadRegion: (id: string) => void;
  showOffer: (next: { id: string; challengeId: string; title: string; minutes: number }) => void;
  setWaitingOn: (value: string | null) => void;
  onOpenHistoryForAgent: (agentId: string) => void;
  pushToast: (toast: Toast) => void;
}) {
  const callbacksRef = useRef({ onOpenHistoryForAgent, pushToast });
  callbacksRef.current = { onOpenHistoryForAgent, pushToast };

  useEffect(() => {
    const onLoka = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      const mine = meRef.current?.id;
      const p = ev.payload;
      if (ev.type.startsWith("region.")) {
        loadRegions();
        if (p.region_id === regionRef.current) {
          if (ev.type === "region.archived") void travelRef.current(HEARTH);
          else loadRegion(regionRef.current);
        }
      }
      if (ev.type.startsWith("item.") && p.region_id && p.region_id === regionRef.current) loadRegion(regionRef.current);
      if (ev.type === "npc.replied" && typeof p.reply === "string" && lokaRef.current?.kind !== "npc") engineRef.current?.folkSay(String(p.npc_id ?? ""), p.reply);
      if (typeof p.owner_user_id === "string" && p.owner_user_id !== mine) return;
      if (ev.type === "academy.offer_ready" && typeof p.challenge_id === "string") {
        showOffer({ id: String(p.offer_id ?? ""), challengeId: p.challenge_id, title: String(p.title ?? "An exercise"), minutes: Number(p.minutes) || 10 });
      }
      if (ev.type === "challenge.graded" && p.type !== "canvas" && lokaRef.current?.kind !== "academy") {
        const challengeId = String(p.challenge_id ?? "");
        const xp = Number(p.xp_awarded) || 0;
        callbacksRef.current.pushToast({
          id: ev.seq,
          kind: p.status === "passed" ? "challenge.passed" : "challenge.graded",
          target: "academy",
          text: `${String(p.title ?? "Exercise")}: ${p.status === "passed" ? "passed" : "try again"}${xp ? ` (+${xp} XP)` : ""}`,
          onClick: () => void navigateRef.current({ kind: "academy", target: { challengeId } }),
        });
      }
      if (ev.type === "academy.unlocked" && p.unlock && typeof p.unlock === "object" && lokaRef.current?.kind !== "academy") {
        const name = String((p.unlock as { name?: unknown }).name ?? "something new");
        callbacksRef.current.pushToast({ id: ev.seq, kind: "academy.unlocked", target: "academy", text: `Unlocked ${name}`, onClick: () => void navigateRef.current({ kind: "academy", target: {} }) });
      }
      if ((ev.type === "task.finished" || ev.type === "task.merged") && lokaRef.current?.kind === "academy" && ev.agent_id) {
        const agent = agentsRef.current.find((a) => a.id === ev.agent_id);
        if (!ownsAgent(agent, mine)) return;
        const agentId = ev.agent_id;
        const taskId = ev.task_id ?? (typeof p.task_id === "string" ? p.task_id : null);
        callbacksRef.current.pushToast({
          id: ev.seq,
          kind: "task.finished",
          target: `history:${agentId}`,
          bell: true,
          text: `${agent?.name ?? "Agent"} finished${p.title ? `: ${String(p.title)}` : " the task"}`,
          onClick: () => taskId
            ? void navigateRef.current({ kind: "quest", id: taskId, agentId, loaded: true })
            : callbacksRef.current.onOpenHistoryForAgent(agentId),
        });
      }
    };
    window.addEventListener("world-event", onLoka);
    return () => window.removeEventListener("world-event", onLoka);
  }, [loadRegions, loadRegion, showOffer]);

  const lastInput = useRef(Date.now());
  const offerAsked = useRef(false);
  const offerQuietUntil = useRef(0);
  useEffect(() => {
    const bump = () => {
      lastInput.current = Date.now();
      offerAsked.current = false;
    };
    const events = ["keydown", "pointerdown", "pointermove", "wheel", "touchstart"] as const;
    for (const name of events) window.addEventListener(name, bump, { passive: true });
    const tick = window.setInterval(() => {
      if (offerAsked.current || document.hidden || Date.now() - lastInput.current < 60_000 || Date.now() < offerQuietUntil.current) return;
      if (!academyOn.current || offerRef.current || lokaRef.current?.kind === "academy") return;
      const me = meRef.current;
      if (!me || !atLeast(me, "write")) return;
      const busy = agentsRef.current.filter((a) => ownsAgent(a, me.id) && a.jobs?.some((j) => j.kind !== "publish"));
      if (!busy.length) return;
      offerAsked.current = true;
      const job = busy.flatMap((a) => a.jobs ?? []).find((j) => j.task_id && j.kind !== "publish");
      setWaitingOn(job?.title ?? null);
      lokaApi
        .offer(job?.task_id ?? null)
        .then(async ({ offer: o }) => {
          if (o.status !== "ready" || !o.challenge_id) return;
          const d = await lokaApi.challenge(o.challenge_id);
          if (d.card.state === "passed") return;
          showOffer({ id: o.id, challengeId: o.challenge_id, title: d.card.title, minutes: d.card.minutes });
        })
        .catch((err) => {
          if (err instanceof LokaFailure && err.status === 429) offerQuietUntil.current = Date.now() + 20 * 60_000;
          if (err instanceof LokaFailure && err.code === "academy_off") academyOn.current = false;
        });
    }, 10_000);
    return () => {
      for (const name of events) window.removeEventListener(name, bump);
      window.clearInterval(tick);
    };
  }, [showOffer]);
}
