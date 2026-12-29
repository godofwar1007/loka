"use client";

import { useCallback, useState } from "react";
import type { AcademyTarget } from "@/lib/loka";
import type { ExactDestination, ExactWorldLink, NavigationRequest } from "@/lib/exact-world-navigation";
export type { NavigationRequest } from "@/lib/exact-world-navigation";
export { ATTEMPT_ID } from "@/lib/practice";
export type { ShellBoot } from "../app-rail";
export type { SessionFocus } from "../panels";
import type { CompanionTab } from "@/lib/companion";
import type { ReportCollection, ReportDetail } from "@/lib/reports";
import type { Team } from "@/lib/teams";
import type { TerminalSummary } from "@/lib/terminal-layout";
import type { AgentMessage, ChannelDetail, ChannelMessage, QuestRoomPage, Todo, WorldAgent, WorldItem } from "@/lib/world";
import type { WorldAgentLivePatches, WorldScopeIdentity } from "@/lib/world-startup";
import type { CompanionSource } from "../companion-source";
import type { SourceMenuAt } from "../dock-menu";
import type { Me, ProfileAction } from "../hud";
import type { LinkedMessage } from "../message-links";
import { EASE_SMOOTH } from "../motion";
import type { PatchPresentation } from "../ui-patch";

export type ReportTarget = {
  id: string | null;
  item?: string | null;
  title?: string;
  missing?: () => void;
  loaded?: boolean;
  detail?: ReportDetail;
  request?: number;
  workspace?: boolean;
  collection?: ReportCollection;
  draft?: { title: string; folder: string };
};

export type NavigationTarget =
  | { kind: "surface"; show: (request: NavigationRequest) => void; keepConversations?: boolean; preservePanels?: boolean }
  | { kind: "assistant"; keepConversations?: boolean }
  | { kind: "agent"; id: string; agent?: WorldAgent; tab?: "work" }
  | { kind: "quest"; id: string; agentId?: string | null; loaded?: boolean; page?: QuestRoomPage; item?: string | null }
  | ({ kind: "report" | "canvas"; keepConversations?: boolean } & ReportTarget)
  | { kind: "academy"; target: AcademyTarget }
  | { kind: "practice"; id: string }
  | { kind: "todo"; id: string; todo?: Todo }
  | { kind: "person"; id: string }
  | { kind: "channel" | "chat-agent" | "chat-person"; id: string; loaded?: boolean; detail?: ChannelDetail; quiet?: boolean }
  | { kind: "message"; ref: string }
  | (ExactWorldLink & { item?: WorldItem });

export type AgentMessageFocus = {
  agentId: string;
  nonce: number;
  surface: "chat" | "agent" | "side";
  message?: AgentMessage;
  thread?: { root: string; reply: string };
};

export type PreparedCompanionSource = {
  source?: CompanionSource;
  tab: CompanionTab;
  patch?: PatchPresentation;
  startUrl?: string;
  message?: LinkedMessage;
  onPlaced?: () => void;
};

export type CompanionSourceMenuState = { at: SourceMenuAt; prepared: PreparedCompanionSource };

export type ResolvedNavigation =
  | Exclude<NavigationTarget, ExactWorldLink | { kind: "assistant" } | { kind: "message"; ref: string } | { kind: "practice"; id: string } | { kind: "todo"; id: string }>
  | (ExactDestination & { item?: WorldItem; team?: Team; teamAccess?: number })
  | { kind: "message"; link: LinkedMessage; thread?: { root: number; reply: number }; message?: ChannelMessage; agentMessage?: AgentMessage; agentThread?: { root: string; reply: string } }
  | { kind: "practice"; reportId: string; attemptId: string }
  | { kind: "todo"; id: string; todo: Todo };

export type BoardView = "residents" | "quests" | "teams";
export type Gate = { checked: boolean; me: Me | null };
export type WorldAgentRead = { identity: WorldScopeIdentity; seq: number; patches: WorldAgentLivePatches; invalidated: boolean };
export type WorldLoadEntry = WorldAgentRead & { request: Promise<WorldAgent[] | null> };
export type OpenAction = "settings" | "notes" | "search" | "devices" | "marketplace" | "inbox" | ProfileAction;

export const OPEN_ACTIONS: Record<string, OpenAction> = {
  settings: "settings",
  notes: "notes",
  search: "search",
  devices: "devices",
  marketplace: "marketplace",
  inbox: "inbox",
  status: "status",
  appearance: "appearance",
  shortcuts: "shortcuts",
  progress: "progress",
  changelog: "changelog",
};
export const QUOTE_KEEP_MS = 10 * 60_000;
export const NOOP = () => {};
export const NO_TERMINAL_SUMMARIES: TerminalSummary[] = [];
export const noTerminalSummaries = () => NO_TERMINAL_SUMMARIES;
export const useForegroundState = useState;
export const useForegroundAction = useCallback;

export const subscribeDocumentVisibility = (notify: () => void) => {
  document.addEventListener("visibilitychange", notify);
  return () => document.removeEventListener("visibilitychange", notify);
};
export const documentIsVisible = () => document.visibilityState === "visible";
export const documentVisibleOnServer = () => true;

export const WELCOMED_KEY = "world.welcomed";
export const HOST_SCOPED_CHOICES = ["Always allow", "Allow similar"];

export const QUEST_APPROACHES = [
  { value: "", label: "Just do it" },
  { value: "quick", label: "Quick", hint: "small change or a question" },
  { value: "urgent", label: "Urgent", hint: "runs first, fast mode" },
  { value: "plan", label: "Plan first", hint: "you approve the plan" },
  { value: "2", label: "Best of 2", hint: "2x the cost" },
  { value: "3", label: "Best of 3", hint: "3x the cost" },
];

export const ASKING_APPROACHES = [
  { value: "ask", label: "Ask the agent first", hint: "it answers instead of you" },
  { value: "crew", label: "Start with a swarm", hint: "helpers split the work" },
];

export const QUEST_TIME_LIMITS = [
  { value: "", label: "Standard limit" },
  { value: "30", label: "30 min" },
  { value: "120", label: "2 hours" },
  { value: "240", label: "4 hours" },
  { value: "480", label: "8 hours" },
  { value: "720", label: "12 hours" },
  { value: "1440", label: "24 hours" },
];

export const STEP_EASE = `cubic-bezier(${EASE_SMOOTH.join(", ")})`;

export const TAB_DRAG = "application/x-loka-tab";
export const TAB_ENTER = { opacity: 1, width: 0, marginRight: "-0.25rem" };
export const TAB_SHOWN = {
  opacity: 1,
  width: "auto",
  marginRight: "0rem",
  transition: {
    width: { type: "spring", bounce: 0, visualDuration: 0.26 },
    marginRight: { type: "spring", bounce: 0, visualDuration: 0.26 },
    opacity: { duration: 0 },
  },
} as const;
export const TAB_GROW_MS = 240;
export const TAB_POP_MS = 220;
export const TAB_POP_HOLD_MS = 1200;
export const TAB_POP_EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
export const TAB_PILL = "absolute inset-0 -z-10 rounded-lg border-2 border-w-ink bg-w-card shadow-[0_2px_0_rgb(var(--w-ink))]";
export const PANE_SEP = "\u0001";
export const KEEP_ALIVE = 5;
export const INACTIVE_KEEP_ALIVE = 2;
export const NO_KEEP_VIEWS = new Set(["chat", "workshop"]);
export const TAB_RELEASE_MS = 320;
export const TAB_OUT_MS = 160;
export const TAB_LEAVE = {
  opacity: 0,
  width: 0,
  marginRight: "-0.25rem",
  transition: {
    width: { duration: 0.2, ease: EASE_SMOOTH },
    marginRight: { duration: 0.2, ease: EASE_SMOOTH },
    opacity: { duration: 0.1 },
  },
} as const;

export const WINDOW_NAMES: Record<string, string> = {
  home: "Home",
  inbox: "Inbox",
  create: "New agent",
  you: "Settings",
  workshop: "Folders",
  changelog: "What's new",
  marketplace: "Marketplace",
  browser: "Browser",
  lists: "Lists",
  quick: "Quick chat",
  history: "Session history",
  board: "Tasks",
  reports: "Pages",
  terminal: "Terminal",
};

export const REPORT_WORTHY_CHARS = 1200;
export const CHAT_REFRESH_MS = 250;
export const ITEMS_REFRESH_MS = 300;
export const CHAT_STILL_EVENTS = new Set([
  "agent.status",
  "agent.progress",
  "agent.context",
  "agent.seen",
  "agent.typing",
  "run.activity",
  "run.waiting",
  "run.started",
  "run.steered",
  "run.retrying",
]);
export const HUD_FADE = "transition-[opacity,visibility] duration-200 ease-w-out motion-reduce:transition-none";
export const NOT_ASSIGNED_NOTE = /^Could not start task \S+: task is not assigned to this agent$/;

export const DOCK_HINT = {
  here: { top: "0.5rem", left: "0.5rem", right: "0.5rem", bottom: "0.5rem" },
  left: { top: "0.5rem", left: "0.5rem", right: "50%", bottom: "0.5rem" },
  right: { top: "0.5rem", left: "50%", right: "0.5rem", bottom: "0.5rem" },
  down: { top: "50%", left: "0.5rem", right: "0.5rem", bottom: "0.5rem" },
} as const;
