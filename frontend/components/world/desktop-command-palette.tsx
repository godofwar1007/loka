"use client";

import { SOLO } from "@/lib/edition";
import { AgentFace, PersonAvatar } from "./channel-ui";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { qk } from "@/lib/query-keys";
import { runningTerminals, terminalSummaries, watchTerminals, type TerminalDevice, type TerminalSummary } from "@/lib/terminal-layout";
import { keyProfile, shortcutKeycaps } from "@/lib/terminal-keys";
import { Command } from "cmdk";
import Glide from "./glide";
import { Notepad, ChatsTeardrop, FolderOpen, AppleLogo, Globe, ArrowsClockwise, Crown, ArrowCounterClockwise, Bell, BookOpenText, Buildings, CalendarDots, ChatCircleDots, CheckSquare, CircleHalf, ClockCounterClockwise, Code, Coins, Compass, Star, Desktop, DeviceMobile, DownloadSimple, FileText, FlowArrow, Gavel, GearSix, GraduationCap, Hash, Hammer, House, IdentificationBadge, IdentificationCard, Key, Keyboard, Lightning, ListChecks, MagnifyingGlass, MapTrifold, Microphone, Monitor, Moon, MusicNotes, Pause, PaperPlaneRight, Play, Plugs, Plus, PuzzlePiece, Rss, Scroll, ShareNetwork, SignOut, SkipForward, SlackLogo, Smiley, SpeakerHigh, SpeakerSlash, Square, SquareSplitHorizontal, SquareSplitVertical, SquaresFour, Student, Sun, Sword, TerminalWindow, TextAa, Timer, Trophy, UploadSimple, User, UserCircle, UserSwitch, UsersThree, X, ShieldCheck, ArrowLeft, ArrowRight, ArrowsIn, Broom, HandPalm, Lightbulb, LockKey, Package, Storefront, Tray } from "@phosphor-icons/react";
import { GitHubMark, SlackMark } from "../brand-marks";
import { DEFAULT_BINDINGS, comboKeys, type ShortcutId } from "@/lib/shortcuts";
import { useShortcutBindings } from "./shortcuts";
import { useChatThinkingPref } from "./live-thinking";
import { setEveryone, useEveryoneEverywhere } from "./scope";
import { openBrowser } from "./in-app-browser";
import { openQuickChat } from "./quick-chat";
import { cn } from "@/lib/utils";
import { Shimmer } from "./shimmer";
import { DragHandle, SHEET_ON_PHONE } from "./mobile-shell";
import { formatMonthDay, messageTime, worldApi, type ChatInputAnchor, type Person, type SearchResults, type WorldAgent } from "@/lib/world";
import { INPUT_TAG_TONE_STYLES, cleanAnchorLabel, resolveInputTag } from "@/lib/chat-input-anchors";
import { useNeedsInputQuery } from "@/lib/world-queries";
import { useInputTags } from "./chat-input-anchors";
import { CATALOG_CATEGORY_LABELS, catalogScore } from "./kit-catalog";
import { marketplaceApi, openKitInstall } from "@/lib/kits";
import { requestView } from "@/lib/view-tabs";
import { openMessage, plainExcerpt } from "./message-links";
import { StatusIcon } from "./quest-ui";
import { CHUNKY, PILL_NEUTRAL } from "./styles";
import { useCopy } from "@/lib/copy";
import { focusTodo } from "./todos-ui";
import { CANVAS_KIND_LABEL, openReport, type CanvasKind } from "@/lib/reports";
import { openPractice, startPractice, subjectLabel } from "@/lib/practice";
import { CHANGELOG, changelogDate, openChangelog } from "@/lib/changelog";
import { desktopApi, isDesktopApp } from "@/lib/desktop";
import { stepTextScale } from "@/lib/text-scale";
import { COARSE_HIDE, KeyHints, Keys, hintKeys, isMac } from "./keycap";
import { useDarkPalette, useThemeMode } from "./theme";
import { DARK_PALETTES } from "@/lib/theme";
import { useSoundPrefs } from "./sounds";
import { latestOnly } from "@/lib/latest";
import { setMusicOn, skipMusic, toggleMusicPause, useMusic } from "./music";
import { watchBrowser } from "@/lib/browser-view";
import { MeaningIcon } from "@/lib/meaning-icons";
import type { NavigationRequest } from "@/lib/exact-world-navigation";
import { boardQuests, summaryText } from "@/lib/quest-board";
import { useLiveQuests } from "./live-quests";
import { needsYouFirst, questNeedsYou } from "@/lib/quest-status";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import { ConnectionMark, deviceConnection } from "./connection-mark";
import { requestT3Pair, t3DeviceHost } from "@/lib/t3-devices";
import { paletteScore, TELL, termsScore, words } from "@/lib/palette-search";

export { paletteScore, TELL };

export type PaletteJump =
  | { kind: "schedules" | "feeds"; agentId: string; id: string }
  | { kind: "kit"; agentId: string; id: string; itemKind: "skill" | "mcp" }
  | { kind: "catalog"; agentId: string; slug?: string }
  | { kind: "surface"; surface: "usage" | "schedules" | "feeds" }
  | { kind: "you"; page: string; focus?: string }
  | { kind: "academy"; tab?: "progress"; challengeId?: string | null; courseId?: string | null }
  | { kind: "map" | "travel" | "notifications" | "music" | "new-agent" }
  | { kind: "agents" }
  | { kind: "teams"; id?: string }
  | { kind: "list"; id: string }
  | { kind: "rules" | "device" | "person"; id: string }
  | { kind: "region"; id: string; name: string }
  | { kind: "place"; id: string };

const RECENT_KEY = "world.palette.recent";
const RECENT_MAX = 5;
const SKIP_RECENT = new Set(["action:sign-out"]);

function loadRecent(): string[] {
  try {
    const saved = JSON.parse(window.localStorage.getItem(RECENT_KEY) ?? "[]") as unknown;
    return Array.isArray(saved) ? saved.filter((v): v is string => typeof v === "string" && !SKIP_RECENT.has(v)).slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}

function rememberRecent(value: string) {
  if ((!value.startsWith("action:") && !value.startsWith("agent:")) || SKIP_RECENT.has(value)) return;
  try {
    const next = [value, ...loadRecent().filter((v) => v !== value)].slice(0, RECENT_MAX);
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {}
}

type DocEntry = { slug: string; title: string; summary: string; group: string; head: string[]; body: Set<string> };

const NO_DOCS: DocEntry[] = [];

function useDocs(open: boolean): DocEntry[] {
  return open ? NO_DOCS : NO_DOCS;
}

function plainText(text: string): string {
  return text.replace(/\*\*|`/g, "");
}

const CHANGES = CHANGELOG.map((entry, index) => ({
  index,
  entry,
  head: words(entry.title),
  items: entry.items.map((item) => ({ text: plainText(item), words: words(item) })),
}));

const GROUP = "**:[[cmdk-group-heading]]:px-2 **:[[cmdk-group-heading]]:py-1 **:[[cmdk-group-heading]]:text-w-xs **:[[cmdk-group-heading]]:font-medium **:[[cmdk-group-heading]]:text-w-muted";
const ITEM = "relative flex cursor-pointer items-center gap-2 rounded-lg px-2.5 py-2 text-w-base outline-hidden";

function shortDate(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  const now = new Date();
  const isSameDay = date.getFullYear() === now.getFullYear() && date.getMonth() === now.getMonth() && date.getDate() === now.getDate();
  return isSameDay ? messageTime(iso) : formatMonthDay(date);
}

function useGlobalSearch(open: boolean, search: string) {
  const requests = useRef(latestOnly()).current;
  const query = search.trim();
  const key = open && query.length >= 2 ? query : "";
  const identity = useMemo(() => ({ key }), [key]);
  const [found, setFound] = useState<{ identity: typeof identity; results: SearchResults | null } | null>(null);
  useEffect(() => {
    const current = requests.begin();
    if (!key) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      worldApi
        .search(key, controller.signal, { skipAgents: true })
        .then((results) => {
          if (!current()) return;
          setFound({ identity, results });
        })
        .catch(() => {
          if (!controller.signal.aborted && current()) setFound({ identity, results: null });
        });
    }, 220);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [identity, key, requests]);
  return { results: found?.identity === identity ? found.results : null, pending: Boolean(key) && found?.identity !== identity };
}

function cronLabel(cron: string | null, next: string | null): string {
  if (next) return `next ${shortDate(next)}`;
  return cron ?? "";
}

function HitRow({ value, icon, title, detail, aside, onSelect }: { value: string; icon: ReactNode; title: string; detail?: string | null; aside?: string | null; onSelect: () => void }) {
  return (
    <Command.Item value={value} onSelect={onSelect} className={ITEM}>
      {icon}
      <span className="flex min-w-0 flex-1 items-baseline gap-2">
        <span className="min-w-0 truncate">{title}</span>
        {detail && <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">{detail}</span>}
      </span>
      {aside && <span className="shrink-0 text-w-2xs text-w-muted">{aside}</span>}
    </Command.Item>
  );
}

function HitGroup({ heading, children }: { heading: string; children: ReactNode }) {
  return (
    <Command.Group heading={heading} className={GROUP}>
      {children}
    </Command.Group>
  );
}

type ActionGroup = "Go to" | "Create" | "Tabs" | "Terminal" | "Settings" | "Preferences" | "Account" | "Help";

const ACTION_GROUPS: ActionGroup[] = ["Go to", "Create", "Tabs", "Terminal", "Settings", "Preferences", "Account", "Help"];

export type TerminalPaletteCommand = { action: "new_tab" | "split_right" | "split_down"; device?: string } | { focus: string } | { beside: "right" | "down" };

export interface PaletteTabActions {
  canNewBrowserTab: boolean;
  canCloseTab: boolean;
  canReopenTab: boolean;
  canSplitTab: boolean;
  canCycleTabs: boolean;
  newBrowserTab: () => void;
  closeTab: () => void;
  reopenTab: () => void;
  splitTab: (side: "left" | "right" | "down") => void;
  cycleTab: (step: -1 | 1) => void;
}

const NO_TERMINALS = (): TerminalSummary[] => [];

export type PaletteContext = { kind: "report" | "quest" | "agent"; id: string; title: string };

const CONTEXT_NOUN: Record<PaletteContext["kind"], string> = { report: "page", quest: "task", agent: "chat" };
const CONTEXT_LABEL: Record<PaletteContext["kind"], string> = { report: "Page", quest: "Task", agent: "Chat" };

interface PaletteAction {
  id: string;
  label: string;
  hint: string;
  icon: typeof Scroll;
  available: boolean;
  run: (request?: NavigationRequest) => void;
  group?: ActionGroup;
  keywords?: string;
  core?: boolean;
}

const ROOM_HIT: Record<string, string> = {
  question: "Question in a task",
  answer: "Answer in a task",
  decision: "Decision in a task",
  assumed: "Assumption in a task",
  needs_you: "Needs you, in a task",
};

export function DesktopCommandPalette({
  open,
  agents,
  canRead,
  canWrite,
  isAdmin,
  canWorkshop,
  onOpenWorkshop,
  onOpenChange,
  onBeginNavigation,
  onOpenAgent,
  onOpenHome,
  onOpenQuests,
  onOpenChat,
  onOpenHistory,
  onOpenFolderWorkshop,
  onOpenAssistant,
  onOpenYou,
  onOpenDevices,
  onOpenPro,
  onOpenLists,
  onOpenTerminal,
  onTerminalChat,
  onTerminal,
  terminalDevices = [],
  canTerminal,
  browserAgents,
  onOpenShortcuts,
  voiceReplies = true,
  onToggleVoice,
  exploring = false,
  onToggleExplore,
  hasAwayDigest = false,
  onOpenAway,
  tabActions,
  mainAgent,
  onJump,
  initialSearch = "",
  context = null,
}: {
  context?: PaletteContext | null;
  mainAgent: WorldAgent | null;
  onJump: (jump: PaletteJump, request?: NavigationRequest) => void;
  initialSearch?: string;
  open: boolean;
  agents: WorldAgent[];
  canRead: boolean;
  canWrite: boolean;
  isAdmin: boolean;
  canWorkshop: boolean;
  onOpenWorkshop: () => void;
  onOpenChange: (open: boolean, request?: NavigationRequest) => void;
  onBeginNavigation: () => NavigationRequest;
  onOpenAgent: (id: string, request?: NavigationRequest, tab?: "work") => void;
  onOpenHome: () => void;
  onOpenQuests: () => void;
  onOpenChat: () => void;
  onOpenHistory: () => void;
  onOpenFolderWorkshop: () => void;
  onOpenAssistant: (request?: NavigationRequest) => void;
  onOpenYou: () => void;
  onOpenDevices: () => void;
  onOpenPro: () => void;
  onOpenLists: () => void;
  onOpenTerminal: () => void;
  onTerminalChat: () => void;
  onTerminal: (command: TerminalPaletteCommand) => void;
  terminalDevices?: TerminalDevice[];
  canTerminal: boolean;
  browserAgents: WorldAgent[];
  onOpenShortcuts: (request?: NavigationRequest) => void;
  voiceReplies?: boolean;
  onToggleVoice?: () => void;
  exploring?: boolean;
  onToggleExplore?: () => void;
  hasAwayDigest?: boolean;
  onOpenAway?: () => void;
  tabActions?: PaletteTabActions;
}) {
  const terminals = useSyncExternalStore(watchTerminals, terminalSummaries, NO_TERMINALS);
  const liveQuests = useLiveQuests();
  const terminalsRunning = runningTerminals(terminals);
  const previousFocus = useRef<HTMLElement | null>(null);
  const [questControls, setQuestControls] = useState(0);
  const [search, setSearch] = useState("");
  const [scoped, setScoped] = useState(true);
  const [linkCopied, copyLink] = useCopy();
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    setScoped(true);
    if (!open) return setSearch("");
    setSearch(initialSearch);
    const frame = window.requestAnimationFrame(() => {
      const input = inputRef.current;
      if (!input) return;
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open, initialSearch]);
  const { results, pending } = useGlobalSearch(open, search);
  const inputTags = useInputTags(open && canWrite);
  const needsInputAnchors = useNeedsInputQuery(open && canWrite);
  const matchedNeedsInput = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q || !needsInputAnchors.length) return [];
    const general = /^(needs?|wait(ing)?|input|reply|approve|pending|ask)/.test(q);
    return needsInputAnchors.filter((anchor) => {
      if (general) return true;
      const tag = resolveInputTag(anchor.input_tag, inputTags);
      const hay = `${anchor.input_label} ${anchor.excerpt} ${anchor.agent_name ?? ""} ${anchor.input_tag ?? ""} ${tag?.label ?? ""}`.toLowerCase();
      return hay.includes(q);
    }).slice(0, 6);
  }, [search, needsInputAnchors, inputTags]);
  const catalogQuery = useQuery({
    queryKey: qk.kitCatalog(),
    queryFn: () => worldApi.kitCatalog(),
    enabled: open && canRead,
    staleTime: 60_000,
  });
  const communityMarketplaceQuery = useQuery({
    queryKey: qk.marketplace("community"),
    queryFn: () => marketplaceApi.list({ source: "community" }),
    enabled: open && canRead,
    staleTime: 60_000,
  });
  const [people, setPeople] = useState<Person[]>([]);
  const needsPeople = Boolean(results?.quests.some((q) => !q.assigned_agent_id && q.assignee_user_id));
  useEffect(() => {
    if (!open || !needsPeople || people.length > 0) return;
    let live = true;
    worldApi.people().then((list) => live && setPeople(list)).catch(() => {});
    return () => {
      live = false;
    };
  }, [open, needsPeople, people.length]);
  const [selected, setSelected] = useState("");
  const listRef = useRef<HTMLDivElement | null>(null);
  const [listEl, setListEl] = useState<HTMLDivElement | null>(null);
  const attachList = useCallback((node: HTMLDivElement | null) => {
    listRef.current = node;
    setListEl(node);
  }, []);
  const pinTop = useRef(false);
  useEffect(() => {
    const list = listEl;
    if (!list) return;
    const unpin = () => {
      pinTop.current = false;
    };
    const hold = () => {
      if (pinTop.current && list.scrollTop !== 0) list.scrollTop = 0;
    };
    list.addEventListener("wheel", unpin, { passive: true });
    list.addEventListener("touchstart", unpin, { passive: true });
    list.addEventListener("pointerdown", unpin);
    list.addEventListener("scroll", hold, { passive: true });
    return () => {
      list.removeEventListener("wheel", unpin);
      list.removeEventListener("touchstart", unpin);
      list.removeEventListener("pointerdown", unpin);
      list.removeEventListener("scroll", hold);
    };
  }, [listEl]);
  const shownSearch = useRef(search);
  const shownFor = useRef<string | null>(null);
  const openedFor = open ? `${context?.kind ?? ""}:${context?.id ?? ""}:${scoped}` : null;
  useLayoutEffect(() => {
    const changed = shownSearch.current !== search || shownFor.current !== openedFor;
    shownSearch.current = search;
    shownFor.current = openedFor;
    if (!changed && !results) return;
    const pick = () => {
      const list = listRef.current;
      const current = list?.querySelector('[cmdk-item][data-selected="true"]');
      if (!list || (!changed && current && current.getAttribute("data-value") !== TELL)) return Boolean(list);
      const first = list.querySelector(`[cmdk-item]:not([aria-disabled="true"]):not([data-value="${TELL}"])`) ?? list.querySelector('[cmdk-item]:not([aria-disabled="true"])');
      const value = first?.getAttribute("data-value");
      if (value) setSelected(value);
      if (changed) {
        pinTop.current = true;
        list.scrollTop = 0;
      }
      return true;
    };
    if (pick() || !changed) return;
    const frame = window.requestAnimationFrame(() => void pick());
    return () => window.cancelAnimationFrame(frame);
  }, [results, search, openedFor]);
  useEffect(() => {
    const onControls = (e: Event) => setQuestControls((n) => Math.max(0, n + ((e as CustomEvent<boolean>).detail ? 1 : -1)));
    window.addEventListener("world:quest-controls", onControls);
    return () => window.removeEventListener("world:quest-controls", onControls);
  }, []);
  const questCommand = (kind: "status" | "assignee") => () => window.dispatchEvent(new CustomEvent("world:quest-command", { detail: kind }));
  useEffect(() => {
    if (open) previousFocus.current = document.activeElement as HTMLElement | null;
    else previousFocus.current?.focus();
  }, [open]);
  const [themeMode, setThemeMode] = useThemeMode();
  const [darkPalette, setDarkPalette] = useDarkPalette();
  const [sounds, setSounds] = useSoundPrefs();
  const [showChatThinking, setShowChatThinking] = useChatThinkingPref();
  const everyone = useEveryoneEverywhere();
  const shortcutBindings = useShortcutBindings();
  const music = useMusic();
  const docs = useDocs(open);
  const [recent, setRecent] = useState<string[]>([]);
  useEffect(() => {
    if (open) setRecent(loadRecent());
  }, [open]);
  const mac = isMac();
  const mod = mac ? "⌘" : "Ctrl";
  const opt = mac ? "⌥" : "Alt";
  const tabHint = (id: ShortcutId) => comboKeys(shortcutBindings?.[id] ?? DEFAULT_BINDINGS[id], mac).join(" ");
  const go = (to: PaletteJump) => (request?: NavigationRequest) => onJump(to, request);
  const you = (page: string, focus?: string) => go({ kind: "you", page, focus });
  const openTab = (href: string) => () => window.open(href, "_blank", "noopener,noreferrer");
  const newQuest = (request?: NavigationRequest) => {
    if (!mainAgent) return onOpenQuests();
    onOpenAgent(mainAgent.id, request, "work");
  };
  const suggestSetup = () => {
    const request = onBeginNavigation();
    const openAssistant = () => {
      if (request.current()) onOpenAssistant(request);
    };
    void fetch("/api/world/setup-scan", { method: "POST" }).then(openAssistant, openAssistant);
  };
  const terminalKeys = keyProfile(isDesktopApp());
  const terminalActions: PaletteAction[] = [
    { id: "terminal-new", label: "New terminal", hint: shortcutKeycaps("new_tab", terminalKeys), icon: TerminalWindow, available: canTerminal, run: () => onTerminal({ action: "new_tab" }), group: "Terminal", keywords: "shell tab console open another" },
    { id: "terminal-split-right", label: "Split terminal right", hint: shortcutKeycaps("split_right", terminalKeys), icon: SquareSplitHorizontal, available: canTerminal, run: () => onTerminal({ action: "split_right" }), group: "Terminal", keywords: "shell pane side by side" },
    { id: "terminal-split-down", label: "Split terminal down", hint: shortcutKeycaps("split_down", terminalKeys), icon: SquareSplitVertical, available: canTerminal, run: () => onTerminal({ action: "split_down" }), group: "Terminal", keywords: "shell pane stacked below" },
    { id: "terminal-beside", label: "Open the terminal beside", hint: "", icon: SquareSplitHorizontal, available: canTerminal, run: () => onTerminal({ beside: "right" }), group: "Terminal", keywords: "shell split side panel place dock" },
    { id: "terminal-below", label: "Open the terminal below", hint: "", icon: SquareSplitVertical, available: canTerminal, run: () => onTerminal({ beside: "down" }), group: "Terminal", keywords: "shell split bottom panel drawer place dock" },
    ...(terminalDevices.length > 1
      ? terminalDevices.map((d) => ({
          id: `terminal-new-on-${d.id}`,
          label: `New terminal on ${d.name}`,
          hint: "",
          icon: TerminalWindow,
          available: canTerminal,
          run: () => onTerminal({ action: "new_tab", device: d.id }),
          group: "Terminal" as const,
          keywords: `shell tab console device runner machine open ${d.name}`,
        }))
      : []),
    ...terminals.map((t) => ({
      id: `terminal-tab-${t.id}`,
      label: `Jump to terminal ${t.label}`,
      hint: "",
      icon: TerminalWindow,
      available: canTerminal,
      run: () => onTerminal({ focus: t.id }),
      group: "Terminal" as const,
      keywords: `shell tab switch go ${t.label}`,
    })),
  ];
  const boards = boardQuests(liveQuests ?? []);
  const actions: PaletteAction[] = [
    ...boards.map((q) => ({
      id: `quest-board-${q.id}`,
      label: `Open task board: ${q.title}`,
      hint: "",
      icon: UsersThree,
      available: canRead,
      run: () => window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: q.id, agentId: q.assigned_agent_id, primary: true } })),
      keywords: `task quest room board swarm crew questions decisions needs you members ${q.decisions?.passed_up ? "waiting answer" : ""}`,
    })),
    { id: "quest-status", label: "Change task status", hint: "S", icon: CircleHalf, available: canWrite && questControls > 0, run: questCommand("status"), keywords: "quest task status", core: true },
    { id: "quest-assign", label: "Assign task to", hint: "A", icon: UserSwitch, available: canWrite && questControls > 0, run: questCommand("assignee"), keywords: "quest task assign", core: true },
    { id: "home", label: "Open Home", hint: "", icon: House, available: canWrite, run: onOpenHome, keywords: "home start dashboard overview today", core: true },
    { id: "new-tab", label: "Open a new tab", hint: tabHint("newTab"), icon: Plus, available: canRead, run: () => window.dispatchEvent(new CustomEvent("world:new-tab")), group: "Create", keywords: "new tab open split view chat page browser terminal", core: true },
    { id: "new-browser-tab", label: "New browser tab", hint: tabHint("browserTab"), icon: Globe, available: Boolean(tabActions?.canNewBrowserTab), run: () => tabActions?.newBrowserTab(), group: "Create", keywords: "web tab browser site url surf open" },
    { id: "quests", label: "Open tasks", hint: "Q", icon: Scroll, available: canRead, run: onOpenQuests, keywords: "board tasks quests quest work", core: true },
    { id: "agents", label: "Open agents", hint: "G", icon: UsersThree, available: canRead, run: go({ kind: "agents" }), keywords: "agents residents bots teammates crew", core: true },
    { id: "lists", label: "Open your lists (to-dos, lists, timers)", hint: "L", icon: Notepad, available: canWrite, run: onOpenLists, keywords: "todos reminders checklist", core: true },
    { id: "reports", label: "Open pages", hint: "R", icon: BookOpenText, available: canRead, run: () => openReport(), keywords: "library wiki notes docs reports pages", core: true },
    { id: "browser", label: "Open the browser", hint: "", icon: Globe, available: canRead, run: () => openBrowser(), keywords: "web page site internet surf profile logins chrome safari", core: true },
    { id: "workspace", label: "Open workspaces", hint: "B", icon: SquaresFour, available: canRead, run: () => window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE)), keywords: "workspace canvas board live cursors agents team channels call", core: true },
    { id: "chat", label: "Open chat", hint: "C", icon: ChatsTeardrop, available: canRead, run: onOpenChat, keywords: "channels messages dm post office", core: true },
    { id: "quick", label: "Quick chat with an agent", hint: "K", icon: Lightning, available: canWrite, run: () => openQuickChat(), keywords: "aside side question ask memory throwaway research", core: true },
    { id: "history", label: "Open session history", hint: "H", icon: ClockCounterClockwise, available: canWrite, run: onOpenHistory, keywords: "sessions runs rewind library main session conversation", core: true },
    { id: "folder-workshop", label: "Work in a folder with an agent", hint: "O", icon: FolderOpen, available: canWrite, run: onOpenFolderWorkshop, keywords: "workshop folders mac directory", core: true },
    { id: "terminal", label: terminalsRunning ? `Terminals, ${terminalsRunning} running` : "Open terminal", hint: "T", icon: TerminalWindow, available: canTerminal, run: onOpenTerminal, keywords: "terminals shell forge console minimized hidden running show back restore", core: true },
    { id: "terminal-chat", label: "Ask an agent about the terminal", hint: "", icon: ChatCircleDots, available: canTerminal && canWrite, run: onTerminalChat, keywords: "terminal shell output error side chat quote explain" },
    { id: "workshop", label: "Open folders", hint: "", icon: FolderOpen, available: canWorkshop, run: onOpenWorkshop, keywords: "workshop workbench files editor code folders", core: true },
    { id: "assistant", label: "Open your main agent", hint: "P", icon: Star, available: canWrite, run: onOpenAssistant, keywords: "assistant main", core: true },
    { id: "notifications", label: "Open notifications", hint: "N", icon: Bell, available: true, run: go({ kind: "notifications" }), keywords: "bell inbox alerts unread" },
    { id: "away-catchup", label: "Catch up on what you missed", hint: "", icon: ClockCounterClockwise, available: hasAwayDigest && Boolean(onOpenAway), run: () => onOpenAway?.(), keywords: "away digest summary missed updates catch up while you were away" },
    { id: "teams", label: "Open teams", hint: "", icon: UsersThree, available: canRead, run: go({ kind: "teams" }), keywords: "groups builders squad crew swarm" },
    { id: "map", label: "Show or hide the map", hint: "M", icon: MapTrifold, available: true, run: go({ kind: "map" }), keywords: "minimap" },
    { id: "travel", label: "Travel around Loka", hint: "", icon: Compass, available: true, run: go({ kind: "travel" }), keywords: "regions districts map go university learn academy workshop folders hilltop home" },
    { id: "academy", label: "Open Learn", hint: "", icon: GraduationCap, available: canWrite, run: go({ kind: "academy" }), keywords: "academy challenges exercises learn university classes" },
    { id: "progress", label: "Learn progress and XP", hint: "", icon: Trophy, available: canWrite, run: go({ kind: "academy", tab: "progress" }), keywords: "academy learn level xp unlocks cosmetics" },
    { id: "usage", label: "Usage and daily budgets", hint: "", icon: Coins, available: canWrite, run: go({ kind: "surface", surface: "usage" }), keywords: "cost spend money tokens budget limits market" },
    { id: "schedules", label: "Schedules and routines", hint: "", icon: CalendarDots, available: canWrite, run: go({ kind: "surface", surface: "schedules" }), keywords: "cron heartbeat timers clock tower" },
    { id: "feeds", label: "Feeds and webhooks", hint: "", icon: Rss, available: canWrite, run: go({ kind: "surface", surface: "feeds" }), keywords: "rss observatory" },
    { id: "devices", label: "Manage execution devices", hint: "", icon: DeviceMobile, available: canWrite, run: onOpenDevices, keywords: "runners mac computers machines t3code tailscale" },
    { id: "connect-t3code", label: "Connect T3 Code server", hint: "", icon: Plugs, available: canWrite, run: () => requestT3Pair(), keywords: "t3code t3 pair tailscale remote server device bridge" },
    { id: "you", label: "Open settings", hint: "Y", icon: GearSix, available: true, run: onOpenYou, keywords: "settings preferences profile account you powers permissions", core: true },
    { id: "new-quest", label: mainAgent ? `New task for ${mainAgent.name}` : "New task", hint: "", icon: Scroll, available: canWrite, run: newQuest, group: "Create", keywords: "create quest task assign work start" },
    { id: "new-practice", label: "New practice with a coach", hint: "", icon: Student, available: canWrite, run: startPractice, group: "Create", keywords: "practise practice japanese kanji kana drawing handwriting sketch coach pencil pen canvas" },
    { id: "suggest-setup", label: "Suggest a setup from how I already work", hint: "", icon: PuzzlePiece, available: canWrite && !!mainAgent, run: suggestSetup, group: "Create", keywords: "onboarding scan claude code codex cursor omp skills rules mcp team import" },
    { id: "new-agent", label: "New agent", hint: "", icon: Plus, available: canWrite, run: go({ kind: "new-agent" }), group: "Create", keywords: "create add hire resident residents agent agents" },
    { id: "close-tab", label: "Close current tab", hint: tabHint("closeTab"), icon: X, available: Boolean(tabActions?.canCloseTab), run: () => tabActions?.closeTab(), group: "Tabs", keywords: "close tab shut pane active" },
    { id: "reopen-tab", label: "Reopen closed tab", hint: tabHint("reopenTab"), icon: ArrowCounterClockwise, available: Boolean(tabActions?.canReopenTab), run: () => tabActions?.reopenTab(), group: "Tabs", keywords: "undo restore last closed tab" },
    { id: "split-tab-right", label: "Split current tab right", hint: `${mod} ${opt} →`, icon: SquareSplitHorizontal, available: Boolean(tabActions?.canSplitTab), run: () => tabActions?.splitTab("right"), group: "Tabs", keywords: "split pane beside side by side right layout" },
    { id: "split-tab-left", label: "Split current tab left", hint: `${mod} ${opt} ←`, icon: SquareSplitHorizontal, available: Boolean(tabActions?.canSplitTab), run: () => tabActions?.splitTab("left"), group: "Tabs", keywords: "split pane beside side by side left layout" },
    { id: "split-tab-down", label: "Split current tab down", hint: `${mod} ${opt} ↓`, icon: SquareSplitVertical, available: Boolean(tabActions?.canSplitTab), run: () => tabActions?.splitTab("down"), group: "Tabs", keywords: "split pane below bottom stacked down layout" },
    { id: "next-tab", label: "Switch to next tab", hint: "Ctrl Tab", icon: ArrowRight, available: Boolean(tabActions?.canCycleTabs), run: () => tabActions?.cycleTab(1), group: "Tabs", keywords: "cycle tab next switch forward" },
    { id: "prev-tab", label: "Switch to previous tab", hint: mac ? "Ctrl ⇧ Tab" : "Ctrl Shift Tab", icon: ArrowLeft, available: Boolean(tabActions?.canCycleTabs), run: () => tabActions?.cycleTab(-1), group: "Tabs", keywords: "cycle tab previous back switch" },
    { id: "set-profile", label: "Profile settings", hint: "", icon: UserCircle, available: true, run: you("profile"), group: "Settings", keywords: "name handle email status avatar picture" },
    { id: "set-factory-reset", label: "Factory reset workspace", hint: "", icon: ArrowCounterClockwise, available: canWrite, run: you("reset", "world-factory-reset"), group: "Settings", keywords: "factory reset wipe workspace start fresh clear data onboarding" },
    { id: "set-main-agent", label: "Main agent settings", hint: "", icon: Star, available: canWrite, run: you("main-agent"), group: "Settings", keywords: "assistant crown" },
    { id: "set-before-big-work", label: "Before big work", hint: "", icon: FlowArrow, available: canWrite, run: you("main-agent"), group: "Settings", keywords: "ask clarify unclear just build always show plan" },
    { id: "set-input-tags", label: "Needs-you tags", hint: "", icon: ListChecks, available: canWrite, run: you("main-agent", "world-input-tags"), group: "Settings", keywords: "needs you tags categories anchors decision draft reply action review" },
    { id: "set-rules", label: "Rules", hint: "", icon: Scroll, available: true, run: you("rules", "world-rules"), group: "Settings", keywords: "instructions talking working careful sandbox host permissions" },
    { id: "open-inbox", label: "Open Inbox", hint: "", icon: Tray, available: canWrite, run: () => requestView("inbox"), group: "Go to", keywords: "inbox needs you notifications questions approvals mentions reminders" },
    { id: "open-marketplace", label: "Open Marketplace", hint: "", icon: Storefront, available: canRead, run: () => requestView("marketplace"), group: "Go to", keywords: "marketplace community store skills agents teams mcp browse submit review catalog" },
    { id: "set-kits", label: "Shared setups", hint: "", icon: Package, available: canWrite, run: you("kits"), group: "Settings", keywords: "share kit kits setup tools skills equip agent team template install link" },
    { id: "install-kit", label: "Install shared setup from link", hint: "", icon: DownloadSimple, available: canWrite, run: () => openKitInstall(), group: "Settings", keywords: "install shared setup kit link url file import template" },
    { id: "kit-catalog", label: "Tool and skill catalog", hint: "", icon: Plugs, available: canRead && Boolean(mainAgent ?? agents[0]), run: go({ kind: "catalog", agentId: (mainAgent ?? agents[0])?.id ?? "" }), group: "Settings", keywords: "catalog tools skills mcp servers install linear sentry figma postgres playwright notion github vercel slack" },
    { id: "set-setup", label: "Setup status", hint: "", icon: ListChecks, available: canWrite, run: you("setup"), group: "Settings", keywords: "ready readiness checklist" },
    { id: "set-keys", label: "Keys and environment", hint: "", icon: Key, available: canWrite, run: you("keys", "world-environment"), group: "Settings", keywords: "api provider secrets openai anthropic values command rules shell allow block" },
    { id: "set-shared-keys", label: "Shared keys", hint: "", icon: ShareNetwork, available: isAdmin && !SOLO, run: you("shared-keys", "world-shared-keys"), group: "Settings", keywords: "team admin secrets" },
    { id: "set-github", label: "GitHub settings", hint: "", icon: GitHubMark as never, available: canWrite, run: you("github", "world-github"), group: "Settings", keywords: "github notifications pull requests pr reviews ci feed gh" },
    { id: "set-connections", label: "Connections", hint: "", icon: Plugs, available: canWrite, run: you("connections", "world-connections"), group: "Settings", keywords: "connections apps integrations linear google calendar gmail notion oauth webhook connect" },
    { id: "set-phone", label: "iPhone actions", hint: "", icon: DeviceMobile, available: true, run: you("phone", "world-phone"), group: "Settings", keywords: "iphone phone ios alarm reminder notes shortcut mobile" },
    { id: "set-tokens", label: SOLO ? "Connect other tools" : "API tokens", hint: "", icon: Code, available: true, run: you("tokens", "world-tokens"), group: "Settings", keywords: "mcp claude cursor external" },
    { id: "set-storage", label: "Storage and cleanup", hint: "", icon: Broom, available: canWrite, run: you("storage"), group: "Settings", keywords: "storage space size cleanup clean delete old disk usage tidy" },
    { id: "set-appearance", label: "Appearance settings", hint: "", icon: CircleHalf, available: true, run: you("appearance"), group: "Settings", keywords: "theme dark light art preview chat thinking reasoning thoughts" },
    { id: "set-sounds", label: "Sound settings", hint: "", icon: SpeakerHigh, available: true, run: you("sounds"), group: "Settings", keywords: "volume audio effects" },
    { id: "set-terminal", label: "Terminal settings", hint: "", icon: TerminalWindow, available: canWrite, run: you("terminal"), group: "Settings", keywords: "terminal shell close minimize ask running close all" },
    { id: "set-voice", label: "Voice settings", hint: "", icon: Microphone, available: canWrite, run: you("voice"), group: "Settings", keywords: "speech dictate speak wispr" },
    { id: "set-shortcuts", label: "Customize keyboard shortcuts", hint: "", icon: Keyboard, available: true, run: you("shortcuts"), group: "Settings", keywords: "rebind edit change shortcuts hotkeys keybindings tabs" },
    { id: "set-updates", label: "Update settings", hint: "", icon: ArrowsClockwise, available: isDesktopApp(), run: you("updates"), group: "Settings", keywords: "auto update version release install desktop" },
    { id: "theme-dark", label: "Use dark theme", hint: "", icon: Moon, available: themeMode !== "dark", run: () => setThemeMode("dark"), group: "Preferences", keywords: "appearance night mode" },
    { id: "theme-light", label: "Use light theme", hint: "", icon: Sun, available: themeMode !== "light", run: () => setThemeMode("light"), group: "Preferences", keywords: "appearance day mode" },
    { id: "theme-system", label: "Match the system theme", hint: "", icon: Monitor, available: themeMode !== "system", run: () => setThemeMode("system"), group: "Preferences", keywords: "appearance automatic mode" },
    ...DARK_PALETTES.map((palette): PaletteAction => ({ id: `dark-palette-${palette.value}`, label: `Use ${palette.label} dark palette`, hint: "", icon: CircleHalf, available: darkPalette !== palette.value, run: () => setDarkPalette(palette.value), group: "Preferences", keywords: `appearance dark theme colours colors ${palette.label}` })),
    { id: "chat-thinking-toggle", label: showChatThinking ? "Hide thinking in chat" : "Show thinking in chat", hint: "", icon: Lightbulb, available: true, run: () => setShowChatThinking(!showChatThinking), group: "Preferences", keywords: "reasoning thoughts chain of thought chat appearance" },
    { id: "sounds-toggle", label: sounds.on ? "Turn sound effects off" : "Turn sound effects on", hint: "", icon: sounds.on ? SpeakerSlash : SpeakerHigh, available: true, run: () => setSounds({ ...sounds, on: !sounds.on }), group: "Preferences", keywords: "mute audio volume" },
    { id: "voice-replies-toggle", label: voiceReplies ? "Turn spoken replies off" : "Turn spoken replies on", hint: "", icon: Microphone, available: canWrite && Boolean(onToggleVoice), run: () => onToggleVoice?.(), group: "Preferences", keywords: "voice speak speech dictate tts read aloud" },
    { id: "explore-toggle", label: exploring ? "Stop exploring Loka" : "Explore Loka", hint: `${mod} \\`, icon: exploring ? ArrowsIn : Compass, available: Boolean(onToggleExplore), run: () => onToggleExplore?.(), group: "Preferences", keywords: "town world walk full screen immersive stage map" },
    { id: "music-open", label: "Open the music player", hint: "", icon: MusicNotes, available: true, run: go({ kind: "music" }), group: "Preferences", keywords: "songs youtube playlist" },
    { id: "music-play", label: music.prefs.on && music.playing ? "Pause music" : "Play music", hint: "", icon: music.prefs.on && music.playing ? Pause : Play, available: true, run: toggleMusicPause, group: "Preferences", keywords: "songs background resume" },
    { id: "music-skip", label: "Skip to the next song", hint: "", icon: SkipForward, available: music.prefs.on, run: skipMusic, group: "Preferences", keywords: "music next track" },
    { id: "music-off", label: "Turn music off", hint: "", icon: SpeakerSlash, available: music.prefs.on, run: () => setMusicOn(false), group: "Preferences", keywords: "stop songs mute" },
    { id: "text-bigger", label: "Make text bigger", hint: `${mod} +`, icon: TextAa, available: true, run: () => stepTextScale(1), group: "Preferences", keywords: "text size zoom in larger font" },
    { id: "text-smaller", label: "Make text smaller", hint: `${mod} -`, icon: TextAa, available: true, run: () => stepTextScale(-1), group: "Preferences", keywords: "text size zoom out font" },
    { id: "text-reset", label: "Reset text size", hint: `${mod} 0`, icon: ArrowCounterClockwise, available: true, run: () => stepTextScale(0), group: "Preferences", keywords: "text size zoom default font" },
    { id: "upgrade-pro", label: "Upgrade to Pro", hint: "", icon: Crown, available: isDesktopApp(), run: onOpenPro, group: "Help", keywords: "loka pro team organizations devices move" },
    { id: "pro", label: "Loka Pro", hint: "", icon: Crown, available: !isDesktopApp(), run: onOpenPro, group: "Help", keywords: "team organizations devices waitlist" },
    { id: "set-status", label: "Set your status", hint: "", icon: Smiley, available: true, run: you("profile"), group: "Account", keywords: "status emoji away focusing meeting lunch vacation availability" },
    { id: "check-updates", label: "Check for updates", hint: "", icon: ArrowsClockwise, available: isDesktopApp(), run: () => void desktopApi.checkForUpdates().catch(() => {}), group: "Help", keywords: "update upgrade version new release" },
    { id: "changelog", label: "What's new", hint: "", icon: MeaningIcon.whatsNew, available: true, run: openChangelog, group: "Help", keywords: "changelog updates release notes" },
    { id: "shortcuts", label: "Keyboard shortcuts", hint: "?", icon: Keyboard, available: true, run: onOpenShortcuts, group: "Help", keywords: "keys hotkeys" },
    { id: "docs", label: "Read the docs", hint: "", icon: BookOpenText, available: !SOLO, run: openTab("/docs"), group: "Help", keywords: "help guide documentation manual" },
    ...terminalActions,
  ];
  for (const agent of browserAgents) {
    actions.push({ id: `watch-browser:${agent.id}`, label: `Watch ${agent.name}'s browser`, hint: "", icon: MeaningIcon.watchBrowser, available: true, run: () => watchBrowser({ agentId: agent.id }), keywords: `browser live view screen sign in captcha take control ${agent.slug}` });
  }
  const shown = actions.filter((action) => action.available);
  const select = (run: (request: NavigationRequest) => void, value?: string, navigation?: NavigationRequest) => {
    const request = navigation ?? onBeginNavigation();
    if (value) rememberRecent(value);
    setSearch("");
    onOpenChange(false, request);
    run(request);
  };
  const selectRecord = (run: (request: NavigationRequest) => void, value?: string) => select((request) => {
    if (value) rememberRecent(value);
    run(request);
  });
  const scope = scoped && context ? context : null;
  const scopeAgent = scope?.kind === "agent" ? agents.find((a) => a.id === scope.id) ?? null : null;
  const tellTarget = canWrite ? scopeAgent ?? mainAgent ?? null : null;
  const tellAbout = scope && scope.kind !== "agent" ? scope : null;
  const tellText = search.trim();
  const [sending, setSending] = useState(false);
  const [tellError, setTellError] = useState<string | null>(null);
  useEffect(() => setTellError(null), [search, open]);
  const tell = async () => {
    if (!tellTarget || !tellText || sending) return;
    const request = onBeginNavigation();
    setSending(true);
    setTellError(null);
    try {
      await worldApi.send(tellTarget.id, tellAbout ? `${tellText}\n\n${tellAbout.kind}:${tellAbout.id}` : tellText);
      if (request.current()) select(() => onOpenAgent(tellTarget.id, request), undefined, request);
    } catch {
      if (request.current()) setTellError(`Could not send that to ${tellTarget.name}. Try again.`);
    } finally {
      setSending(false);
    }
  };
  const agentName = (id: string | null) => (id ? agents.find((a) => a.id === id)?.name ?? null : null);
  const jump = (to: PaletteJump) => () => {
    const run = (request: NavigationRequest) => onJump(to, request);
    if (to.kind === "teams" || to.kind === "list" || to.kind === "region" || to.kind === "place") select(run);
    else selectRecord(run);
  };
  const academyHits = (results?.places ?? []).filter((p) => p.kind === "challenge" || p.kind === "adventure");
  const mapPlaces = (results?.places ?? []).filter((p) => p.kind === "building" || p.kind === "npc");
  const giveQuest = (agentId: string, request: NavigationRequest) => {
    onOpenAgent(agentId, request, "work");
  };
  const query = search.trim().toLowerCase();
  const terms = useMemo(() => words(query), [query]);
  const agentMatches = useMemo(
    () => {
      if (!open || !query) return [];
      return agents
        .map((agent, index) => ({ agent, index, score: paletteScore(`agent:${agent.id}`, query, [agent.name, agent.slug, agent.expertise ?? "", ...(agent.tags ?? [])]) }))
        .filter((match) => match.score > 0)
        .sort((left, right) => right.score - left.score || left.index - right.index);
    },
    [agents, open, query],
  );
  const actionGroups = !open || !query ? [] : ACTION_GROUPS.map((group) => ({
    group,
    items: shown
      .filter((action) => (action.group ?? "Go to") === group)
      .map((action, index) => ({ action, index, score: paletteScore(`action:${action.id}`, query, [action.label, action.keywords ?? ""]) }))
      .filter((match) => match.score > 0)
      .sort((left, right) => right.score - left.score || left.index - right.index)
      .map((match) => match.action),
  }));
  const agentScore = agentMatches[0]?.score ?? 0;
  const giveTargets = useMemo(() => {
    if (!canWrite) return [];
    const verbs = terms.filter((t) => t.length >= 3 && termsScore([t], ["give", "task", "quest"]) > 0);
    if (!verbs.length) return [];
    const rest = terms.filter((t) => !verbs.includes(t) && t !== "a" && t !== "to");
    if (!rest.length) return agents.slice(0, 8);
    return agents
      .map((agent, index) => ({ agent, index, score: termsScore(rest, words(`${agent.name} ${agent.slug}`)) }))
      .filter((match) => match.score > 0)
      .sort((left, right) => right.score - left.score || left.index - right.index)
      .map((match) => match.agent)
      .slice(0, 8);
  }, [agents, canWrite, terms]);
  const docHits = useMemo(() => {
    if (query.length < 2 || !terms.length) return [];
    const scored: { doc: DocEntry; index: number; score: number }[] = [];
    docs.forEach((doc, index) => {
      const head = termsScore(terms, doc.head);
      if (head > 0) {
        scored.push({ doc, index, score: head + 1 });
        return;
      }
      if (query.length < 3) return;
      const body = termsScore(terms, doc.body);
      if (body > 0) scored.push({ doc, index, score: body });
    });
    return scored
      .sort((left, right) => right.score - left.score || left.index - right.index)
      .slice(0, 5)
      .map((match) => match.doc);
  }, [docs, query, terms]);
  const catalogHits = useMemo(() => {
    if (!open || !query || !canRead) return [];
    const list = catalogQuery.data ?? [];
    return list
      .map((item, index) => ({ item, index, score: catalogScore(item, query) }))
      .filter((match) => match.score > 0)
      .sort((left, right) => right.score - left.score || left.index - right.index)
      .slice(0, 6)
      .map((match) => match.item);
  }, [catalogQuery.data, canRead, open, query]);
  const communityMarketplaceHits = useMemo(() => {
    if (!open || !query || !canRead) return [];
    const list = communityMarketplaceQuery.data ?? [];
    return list
      .map((item, index) => ({
        item,
        index,
        score: paletteScore(`marketplace:${item.id}`, query, [
          item.title,
          item.summary,
          item.author,
          item.category,
          item.kind,
          ...item.tags,
        ]),
      }))
      .filter((match) => match.score > 0)
      .sort((left, right) => right.score - left.score || left.index - right.index)
      .slice(0, 6)
      .map((match) => match.item);
  }, [communityMarketplaceQuery.data, canRead, open, query]);
  const changeHits = useMemo(() => {
    if (query.length < 3 || !terms.length) return [];
    const found: { index: number; title: string; detail: string; date: string; score: number }[] = [];
    for (const change of CHANGES) {
      const head = termsScore(terms, change.head);
      let bestItem: { text: string; score: number } | null = null;
      for (const item of change.items) {
        const s = termsScore(terms, item.words);
        if (s > 0 && (!bestItem || s > bestItem.score)) bestItem = { text: item.text, score: s };
      }
      if (head === 0 && !bestItem) continue;
      found.push({
        index: change.index,
        title: change.entry.title,
        detail: (bestItem ?? change.items[0])?.text ?? "",
        date: changelogDate(change.entry.date),
        score: head > 0 ? head + 1 : bestItem!.score,
      });
    }
    return found.sort((x, y) => y.score - x.score || x.index - y.index).slice(0, 4);
  }, [query, terms]);
  const recentItems = recent.flatMap((value): ({ kind: "agent"; agent: WorldAgent } | { kind: "action"; action: PaletteAction })[] => {
    if (value.startsWith("agent:")) {
      const agent = agents.find((a) => a.id === value.slice("agent:".length));
      return agent ? [{ kind: "agent", agent }] : [];
    }
    const action = shown.find((a) => `action:${a.id}` === value);
    return action ? [{ kind: "action", action }] : [];
  });
  const agentItem = (agent: WorldAgent) => (
    <Command.Item key={agent.id} value={`agent:${agent.id}`} onSelect={() => selectRecord(() => onOpenAgent(agent.id), `agent:${agent.id}`)} className={ITEM}>
      <AgentFace agent={agent} size={20} />
      <span className="min-w-0 flex-1 truncate font-medium">{agent.name}</span>
      <span className="max-w-2/5 shrink-0 truncate text-w-xs text-w-muted">@{agent.slug}</span>
    </Command.Item>
  );
  const actionItem = (action: PaletteAction) => (
    <Command.Item key={action.id} value={`action:${action.id}`} onSelect={() => select(action.run, `action:${action.id}`)} className={ITEM}>
      <action.icon size={17} weight="bold" className="text-w-link" />
      <span className="min-w-0 flex-1 truncate">{action.label}</span>
      {action.hint && <Keys keys={hintKeys(action.hint)} size="sm" className={cn("shrink-0", COARSE_HIDE)} />}
    </Command.Item>
  );
  const conversationGroup = agentMatches.length > 0 ? (
    <Command.Group heading="Conversations" className={GROUP}>
      {agentMatches.map(({ agent }) => agentItem(agent))}
    </Command.Group>
  ) : null;
  const actionSections = actionGroups.map(({ group, items }) =>
    items.length > 0 ? (
      <Command.Group key={group} heading={group} className={GROUP}>
        {items.map(actionItem)}
      </Command.Group>
    ) : null,
  );
  const giveSection = giveTargets.length > 0 ? (
    <Command.Group heading="Give a task" className={GROUP}>
      {giveTargets.map((agent) => (
        <Command.Item key={agent.id} value={`give:${agent.id}`} onSelect={() => select((request) => giveQuest(agent.id, request))} className={ITEM}>
          <Scroll size={17} weight="duotone" className="text-w-link" />
          <span className="min-w-0 flex-1 truncate">Give {agent.name} a task</span>
          <AgentFace agent={agent} size={18} />
        </Command.Item>
      ))}
    </Command.Group>
  ) : null;

  return (
    <Command.Dialog
      open={open}
      onOpenChange={onOpenChange}
      label="Loka commands"
      className="max-md:flex max-md:h-full max-md:min-h-0 max-md:flex-col"
      loop
      shouldFilter={false}
      value={selected}
      onValueChange={setSelected}
      onKeyDown={(e) => {
        if (/^(Arrow|Page|Home|End)/.test(e.key) || (e.ctrlKey && /^[jknp]$/.test(e.key))) pinTop.current = false;
        if (e.key === "Backspace" && scope && !search && !e.nativeEvent.isComposing) {
          e.preventDefault();
          setScoped(false);
          return;
        }
        if (e.key !== "Enter" || !tellTarget || !tellText || e.nativeEvent.isComposing) return;
        if (e.metaKey || e.ctrlKey) {
          e.preventDefault();
          void tell();
        } else if (selected === TELL && pending) e.preventDefault();
      }}
      overlayClassName="fixed inset-0 z-80 bg-w-scrim/55 data-[state=open]:animate-w-fade-quick max-md:data-[state=closed]:animate-[w-fade_200ms_ease_reverse] motion-reduce:animate-none!"
      contentClassName={cn("fixed inset-x-0 top-[12vh] z-81 mx-auto w-[calc(100%-1.5rem)] max-w-xl md:data-[state=open]:animate-w-fade-quick motion-reduce:animate-none! overflow-clip rounded-xl border-[3px] border-w-ink bg-w-paper text-w-text shadow-[0_6px_0_rgb(var(--w-ink))] motion-reduce:animate-none", SHEET_ON_PHONE, "max-md:h-[calc(100svh-3rem)]")}
    >
        <DragHandle onClose={() => onOpenChange(false)} panel="[cmdk-dialog]" className="-mb-1" />
        {scope && (
          <div className="flex min-w-0 items-center gap-2 px-3 pt-2.5 motion-safe:animate-w-fade-quick">
            <span className={cn(PILL_NEUTRAL, "min-w-0 max-w-full gap-1.5 py-1 pl-2 pr-1 text-w-xs")}>
              <span className="shrink-0 text-w-muted">{CONTEXT_LABEL[scope.kind]}</span>
              <span aria-hidden className="shrink-0 text-w-faint">·</span>
              <span className="min-w-0 truncate text-w-strong">{scope.title}</span>
              <button type="button" onClick={() => { setScoped(false); inputRef.current?.focus(); }} aria-label={`Search everything instead of this ${CONTEXT_NOUN[scope.kind]}`} title="Remove (Backspace)" className="grid size-5 shrink-0 place-items-center rounded-sm text-w-muted transition-colors duration-100 hover:bg-w-sand hover:text-w-strong">
                <X size={11} weight="bold" />
              </button>
            </span>
          </div>
        )}
        <div className="flex items-center gap-2 border-b border-w-line px-3">
          <MagnifyingGlass size={18} weight="bold" className="text-w-muted" />
          <Command.Input ref={inputRef} autoFocus value={search} onValueChange={setSearch} placeholder={tellTarget ? (tellAbout ? `Ask ${tellTarget.name} about this ${CONTEXT_NOUN[tellAbout.kind]}, or search` : `Search everything, or type a message for ${tellTarget.name}`) : "Search everything in Loka"} className="h-12 min-w-0 flex-1 bg-transparent text-w-md outline-hidden placeholder:text-w-faint" />
          <button type="button" onClick={() => onOpenChange(false)} aria-label="Close command palette" className={cn(CHUNKY, "bg-w-card p-1 hover:bg-w-sand")}>
            <X size={14} weight="bold" />
          </button>
        </div>
        <Command.List ref={attachList} className="max-h-[min(60vh,28rem)] overflow-y-auto overscroll-contain p-2 max-md:max-h-none max-md:min-h-0 max-md:flex-1 **:[[cmdk-list-sizer]]:relative">
          <Glide target={"[cmdk-item][data-selected=\"true\"]"} className="rounded-lg bg-w-sand" />
          <Command.Empty className={cn("px-3 py-8 text-center text-w-sm text-w-muted", pending && "hidden")}>Nothing matches.</Command.Empty>
          {search.trim() ? (
            <>
          {matchedNeedsInput.length > 0 && (
            <HitGroup heading="Needs you">
              {matchedNeedsInput.map((anchor) => {
                const agent = agents.find((a) => a.id === anchor.agent_id);
                const tag = resolveInputTag(anchor.input_tag, inputTags);
                const tone = tag ? INPUT_TAG_TONE_STYLES[tag.tone] : INPUT_TAG_TONE_STYLES.amber;
                return (
                  <Command.Item
                    key={`needs:${anchor.id}`}
                    value={`hit:needs-input:${anchor.id}`}
                    onSelect={() =>
                      selectRecord(() =>
                        openMessage({
                          ref: anchor.id,
                          kind: "agent",
                          agent_id: anchor.agent_id,
                          channel_id: null,
                          channel_name: null,
                          channel_kind: null,
                          author: agent?.name ?? anchor.agent_name ?? "",
                          author_kind: anchor.author_kind,
                          author_emoji: agent?.avatar_emoji ?? "",
                          excerpt: anchor.excerpt,
                          created_at: anchor.created_at,
                        }),
                      )
                    }
                    className={ITEM}
                  >
                    <span aria-hidden="true" className="shrink-0">
                      {agent ? <AgentFace agent={agent} size={16} /> : <ChatCircleDots size={16} weight="duotone" className="text-w-warn" />}
                    </span>
                    <span className="flex min-w-0 flex-1 items-baseline gap-2">
                      <span className="min-w-0 truncate font-medium text-w-strong">{cleanAnchorLabel(anchor.input_label)}</span>
                      <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">{[agent?.name ?? anchor.agent_name, plainExcerpt(anchor.excerpt)].filter(Boolean).join(" · ")}</span>
                    </span>
                    <span className={cn("shrink-0 font-mono text-w-2xs font-semibold", tone.text)}>
                      {tag ? tag.label : "Needs you"}
                    </span>
                  </Command.Item>
                );
              })}
            </HitGroup>
          )}
          {agentScore > 0.6 && conversationGroup}
          {actionSections}
          {giveSection}
          {agentScore >= 0.3 && agentScore <= 0.6 && conversationGroup}
          {results && (
            <>
              {(results.reports?.length ?? 0) > 0 && (
                <HitGroup heading="Pages and workspaces">
                  {results.reports?.map((report) => [
                    <Command.Item key={report.id} value={`hit:report:${report.id}`} onSelect={() => selectRecord(() => (report.practice ? openPractice(report.id) : openReport(report.id, null, true)))} className={ITEM}>
                      {report.practice ? <Student size={16} weight="duotone" className="shrink-0 text-w-link" /> : report.kind === "canvas" ? <FlowArrow size={16} weight="duotone" className="shrink-0 text-w-link" /> : <FileText size={16} weight="duotone" className="shrink-0 text-w-link" />}
                      <span className="flex min-w-0 flex-1 items-baseline gap-2">
                        <span className="min-w-0 truncate">{report.title}</span>
                        <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">
                          {[report.practice ? `Practice · ${subjectLabel(report.practice.subject)}` : report.kind === "canvas" ? "Workspace" : null, report.folder, report.excerpt && !report.items?.length ? report.excerpt : null].filter(Boolean).join(" · ")}
                        </span>
                      </span>
                      <span className="shrink-0 text-w-2xs text-w-muted">{shortDate(report.updated_at)}</span>
                    </Command.Item>,
                    ...(report.items ?? []).map((item) => (
                      <Command.Item
                        key={`${report.id}#${item.id}`}
                        value={`hit:canvas-item:${report.id}#${item.id}`}
                        onSelect={() => selectRecord(() => openReport(report.id, item.id, true))}
                        className={cn(ITEM, "pl-9")}
                      >
                        <span className="w-12 shrink-0 text-w-2xs font-semibold text-w-muted">{CANVAS_KIND_LABEL[item.kind as CanvasKind] ?? "Item"}</span>
                        <span className="min-w-0 flex-1 truncate text-w-sm">{item.label.replace(/[#*_`>]+/g, " ").replace(/\s+/g, " ").trim()}</span>
                      </Command.Item>
                    )),
                  ])}
                </HitGroup>
              )}
              {results.messages.length > 0 && (
                <HitGroup heading="Messages">
                  {results.messages.map((hit) => (
                    <Command.Item
                      key={hit.ref}
                      value={`hit:message:${hit.ref}`}
                      onSelect={() => selectRecord(() => openMessage(hit))}
                      className={ITEM}
                    >
                      <span aria-hidden="true" className="shrink-0">{(() => {
                        const agent = hit.kind === "agent" ? agents.find((a) => a.id === hit.agent_id) : null;
                        if (agent) return <AgentFace agent={agent} size={16} />;
                        return hit.channel_kind === "dm" ? <ChatCircleDots size={16} weight="duotone" className="text-w-link" /> : <ChatsTeardrop size={16} weight="duotone" className="text-w-link" />;
                      })()}</span>
                      <span className="flex min-w-0 flex-1 items-baseline gap-2">
                        <span className="flex max-w-1/2 shrink-0 items-baseline gap-1.5 text-w-xs text-w-muted">
                          {(() => {
                            const room = hit.room_kind && hit.room_kind !== "chat" ? ROOM_HIT[hit.room_kind] : hit.kind === "agent" ? hit.agent_name : hit.channel_kind === "dm" ? "Direct message" : `#${hit.channel_name}`;
                            return (
                              <>
                                <span className="truncate font-medium text-w-text">{room}</span>
                                {hit.author && hit.author !== room && <span className="truncate">{hit.author}</span>}
                              </>
                            );
                          })()}
                          {hit.needs_input && !hit.input_resolved_at && (() => {
                            const tag = resolveInputTag(hit.input_tag, inputTags);
                            const tone = tag ? INPUT_TAG_TONE_STYLES[tag.tone] : INPUT_TAG_TONE_STYLES.amber;
                            return (
                              <span className={cn("shrink-0 font-mono font-semibold", tone.text)}>
                                {tag ? tag.label : hit.input_label ? cleanAnchorLabel(hit.input_label) : "Needs you"}
                              </span>
                            );
                          })()}
                        </span>
                        <span className="min-w-0 flex-1 truncate text-w-sm">{plainExcerpt(hit.excerpt)}</span>
                      </span>
                      <span className="shrink-0 text-w-2xs text-w-muted">{shortDate(hit.created_at)}</span>
                    </Command.Item>
                  ))}
                </HitGroup>
              )}
              {results.quests.length > 0 && (
                <HitGroup heading="Tasks">
                  {needsYouFirst(results.quests).map((quest) => {
                    const agent = agents.find((a) => a.id === quest.assigned_agent_id);
                    const person = !agent && quest.assignee_user_id
                      ? people.find((p) => p.id === quest.assignee_user_id) ??
                        results.people?.find((p) => p.id === quest.assignee_user_id)
                      : undefined;
                    const assigneeLabel = agent?.name ?? (person ? (person.name || person.email?.split("@")[0] || "Someone") : undefined);
                    const summary = summaryText(quest.decisions, assigneeLabel);
                    return (
                      <Command.Item
                        key={quest.id}
                        value={`hit:quest:${quest.id}`}
                        onSelect={() => selectRecord(() => window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: quest.id, agentId: quest.assigned_agent_id, primary: true } })))}
                        className={ITEM}
                      >
                        <StatusIcon status={quest.status} />
                        <span className="flex min-w-0 flex-1 items-baseline gap-2">
                          <span className="min-w-0 truncate">{quest.title}</span>
                          {summary && <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">{summary}</span>}
                        </span>
                        {questNeedsYou(quest) && <span className="shrink-0 text-w-xs font-semibold text-w-warn">Needs you</span>}
                        {agent && <span className="flex shrink-0 items-center gap-1.5 text-w-xs text-w-muted"><AgentFace agent={agent} size={16} />{agent.name}</span>}
                        {!agent && person && (
                          <span className="flex shrink-0 items-center gap-1.5 text-w-xs text-w-muted">
                            <PersonAvatar id={person.id} name={assigneeLabel ?? "Someone"} size={16} soft />
                            {assigneeLabel}
                          </span>
                        )}
                      </Command.Item>
                    );
                  })}
                </HitGroup>
              )}
              {results.todos.length > 0 && (
                <HitGroup heading="To-dos">
                  {results.todos.map((todo) => (
                    <Command.Item key={todo.id} value={`hit:todo:${todo.id}`} onSelect={() => selectRecord(() => focusTodo(todo.id))} className={ITEM}>
                      {todo.status === "done" ? <CheckSquare size={16} weight="duotone" className="text-w-ok" /> : <Square size={16} weight="duotone" className="text-w-muted" />}
                      <span className={cn("min-w-0 flex-1 truncate", todo.status !== "open" && "text-w-muted line-through")}>{todo.text}</span>
                      <span className="shrink-0 text-w-2xs text-w-muted">{shortDate(todo.added_at)}</span>
                    </Command.Item>
                  ))}
                </HitGroup>
              )}
              {results.lists.length > 0 && (
                <HitGroup heading="Lists and timers">
                  {results.lists.map((list) => (
                    <Command.Item key={list.id} value={`hit:list:${list.id}`} onSelect={jump({ kind: "list", id: list.id })} className={ITEM}>
                      {list.kind === "timer" ? <Timer size={16} weight="duotone" className="text-w-link" /> : <ListChecks size={16} weight="duotone" className="text-w-link" />}
                      <span className="min-w-0 flex-1 truncate">{list.name}</span>
                    </Command.Item>
                  ))}
                </HitGroup>
              )}
              {results.channels.length > 0 && (
                <HitGroup heading="Channels">
                  {results.channels.map((channel) => (
                    <Command.Item
                      key={channel.id}
                      value={`hit:channel:${channel.id}`}
                      onSelect={() => selectRecord(() => window.dispatchEvent(new CustomEvent("world:open-channel", { detail: { id: channel.id } })))}
                      className={ITEM}
                    >
                      <Hash size={16} weight="duotone" className="text-w-link" />
                      <span className="shrink-0 font-medium">{channel.name}</span>
                      {channel.topic && <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">{channel.topic}</span>}
                    </Command.Item>
                  ))}
                </HitGroup>
              )}
              {(results.schedules?.length ?? 0) > 0 && (
                <HitGroup heading="Schedules and routines">
                  {results.schedules?.map((s) => (
                    <HitRow
                      key={s.id}
                      value={`hit:schedule:${s.id}`}
                      icon={<CalendarDots size={16} weight="duotone" className={cn("shrink-0", s.enabled ? "text-w-link" : "text-w-muted")} />}
                      title={s.name}
                      detail={[agentName(s.agent_id), s.kind === "heartbeat" ? "heartbeat" : s.kind === "action" ? "pull request action" : s.kind === "script" ? "script check" : s.kind === "http" ? "HTTP check" : s.kind === "tool" ? "tool check" : "routine", s.enabled ? null : "off"].filter(Boolean).join(" · ")}
                      aside={s.enabled ? cronLabel(s.cron_expression, s.next_run_at) : null}
                      onSelect={jump({ kind: "schedules", agentId: s.agent_id, id: s.id })}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.teams?.length ?? 0) > 0 && (
                <HitGroup heading="Teams">
                  {results.teams?.map((t) => (
                    <HitRow
                      key={t.id}
                      value={`hit:team:${t.id}`}
                      icon={<UsersThree size={16} weight="duotone" className="shrink-0 text-w-link" />}
                      title={t.name}
                      detail={t.purpose || (t.lead_agent_id ? `Led by ${agentName(t.lead_agent_id) ?? "an agent"}` : null)}
                      onSelect={jump({ kind: "teams", id: t.id })}
                    />
                  ))}
                </HitGroup>
              )}
              {academyHits.length > 0 && (
                <HitGroup heading="Learn">
                  {academyHits.map((p) => {
                    const report = p.kind === "challenge" && typeof p.data.report_id === "string" ? p.data.report_id : null;
                    return (
                      <HitRow
                        key={p.id}
                        value={`hit:academy:${p.id}`}
                        icon={p.kind === "adventure" ? <Compass size={16} weight="duotone" className="shrink-0 text-w-warn" /> : <GraduationCap size={16} weight="duotone" className="shrink-0 text-w-ok" />}
                        title={p.name}
                        detail={p.kind === "adventure" ? `Course${typeof p.data.skill === "string" ? ` in ${p.data.skill}` : ""}` : `${report ? "Practice workspace" : "Exercise"}${typeof p.data.skill === "string" ? ` in ${p.data.skill}` : ""}`}
                        aside="Open"
                        onSelect={report ? () => select(() => openPractice(report)) : jump({ kind: "academy", challengeId: p.kind === "challenge" ? p.id : null, courseId: p.kind === "adventure" ? p.id : null })}
                      />
                    );
                  })}
                </HitGroup>
              )}
              {((results.regions?.length ?? 0) > 0 || mapPlaces.length > 0) && (
                <HitGroup heading="Places in Loka">
                  {results.regions?.map((r) => (
                    <HitRow
                      key={r.id}
                      value={`hit:region:${r.id}`}
                      icon={<MapTrifold size={16} weight="duotone" className="shrink-0 text-w-link" />}
                      title={r.name}
                      detail={`${r.mine ? "Your" : "Shared"} ${r.theme} region`}
                      aside="Travel"
                      onSelect={jump({ kind: "region", id: r.id, name: r.name })}
                    />
                  ))}
                  {mapPlaces.map((p) => (
                    <HitRow
                      key={p.id}
                      value={`hit:place:${p.id}`}
                      icon={p.kind === "npc" ? <Smiley size={16} weight="duotone" className="shrink-0 text-w-link" /> : <House size={16} weight="duotone" className="shrink-0 text-w-link" />}
                      title={p.name}
                      detail={`${p.kind === "npc" ? "Character" : "Building"} in ${p.region_name ?? "Home"}`}
                      aside={p.kind === "npc" ? "Talk" : "Visit"}
                      onSelect={jump({ kind: "place", id: p.id })}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.feeds?.length ?? 0) > 0 && (
                <HitGroup heading="Feeds">
                  {results.feeds?.map((f) => (
                    <HitRow
                      key={f.id}
                      value={`hit:feed:${f.id}`}
                      icon={<Rss size={16} weight="duotone" className={cn("shrink-0", f.paused ? "text-w-muted" : "text-w-link")} />}
                      title={f.name}
                      detail={[agentName(f.agent_id), f.kind === "rss" ? "RSS" : "webhook", f.paused ? "paused" : null].filter(Boolean).join(" · ")}
                      onSelect={jump({ kind: "feeds", agentId: f.agent_id, id: f.id })}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.rules?.length ?? 0) > 0 && (
                <HitGroup heading="Rules">
                  {results.rules?.map((r) => (
                    <HitRow
                      key={r.id}
                      value={`hit:rule:${r.id}`}
                      icon={<Gavel size={16} weight="duotone" className={cn("shrink-0", r.enabled ? "text-w-link" : "text-w-muted")} />}
                      title={r.excerpt}
                      detail={[r.global ? "For everyone" : "Yours", r.scope === "talk" ? "when talking" : r.scope === "work" ? "when working" : "always", r.enabled ? null : "off"].filter(Boolean).join(" · ")}
                      onSelect={jump({ kind: "rules", id: r.id })}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.kit?.length ?? 0) > 0 && (
                <HitGroup heading="Tools and skills">
                  {results.kit?.map((k) => (
                    <HitRow
                      key={`${k.kind}:${k.id}`}
                      value={`hit:kit:${k.kind}:${k.id}`}
                      icon={k.kind === "skill" ? <PuzzlePiece size={16} weight="duotone" className="shrink-0 text-w-link" /> : <Plugs size={16} weight="duotone" className="shrink-0 text-w-link" />}
                      title={k.name}
                      detail={[k.kind === "skill" ? "Skill" : "MCP server", k.description].filter(Boolean).join(" · ")}
                      aside={agentName(k.agent_id) ? `${agentName(k.agent_id)}'s tools` : null}
                      onSelect={jump({ kind: "kit", agentId: k.agent_id, id: k.id, itemKind: k.kind })}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.shared_kits?.length ?? 0) > 0 && (
                <HitGroup heading="Shared setups">
                  {results.shared_kits?.map((k) => (
                    <HitRow
                      key={k.id}
                      value={`hit:shared-kit:${k.id}`}
                      icon={<Package size={16} weight="duotone" className={cn("shrink-0", k.revoked_at ? "text-w-muted" : "text-w-link")} />}
                      title={k.title}
                      detail={[k.kind === "team" ? "Team setup" : "Agent setup", `v${k.version}`, k.revoked_at ? "revoked" : k.summary].filter(Boolean).join(" · ")}
                      aside={`${k.install_count} ${k.install_count === 1 ? "install" : "installs"}`}
                      onSelect={k.revoked_at ? () => select(you("kits")) : () => select(openTab(`/kit/${k.token}`))}
                    />
                  ))}
                </HitGroup>
              )}
              {(results.devices?.length ?? 0) > 0 && (
                <HitGroup heading="Devices">
                  {results.devices?.map((d) => {
                    const isT3 = d.platform === "t3code";
                    const host = isT3 ? t3DeviceHost(d.remote_url) : null;
                    const detail = isT3
                      ? ["T3 Code", d.bridge_name ? `via ${d.bridge_name}` : host, d.status].filter(Boolean).join(" · ")
                      : `${d.platform === "macos" ? "Mac" : d.platform} · ${d.status}`;
                    return (
                      <HitRow
                        key={d.id}
                        value={`hit:device:${d.id}`}
                        icon={<ConnectionMark state={deviceConnection(d.status)} />}
                        title={d.name}
                        detail={detail}
                        onSelect={jump({ kind: "device", id: d.id })}
                      />
                    );
                  })}
                </HitGroup>
              )}
              {(results.connections?.length ?? 0) > 0 && (
                <HitGroup heading="Connections">
                  {results.connections?.map((c) => (
                    <HitRow
                      key={c.id}
                      value={`hit:connection:${c.id}`}
                      icon={<Plugs size={16} weight="duotone" className={cn("shrink-0", c.state === "connected" ? "text-w-ok" : "text-w-warn")} />}
                      title={c.name}
                      detail={[c.account, c.state === "needs_reauth" ? "Needs reconnect" : c.state].filter(Boolean).join(" · ")}
                      onSelect={you("connections", "world-connections")}
                    />
                  ))}
                </HitGroup>
              )}
            </>
          )}
          {catalogHits.length > 0 && (mainAgent ?? agents[0]) && (
            <HitGroup heading="Tool and skill catalog">
              {catalogHits.map((item) => (
                <HitRow
                  key={item.slug}
                  value={`hit:catalog:${item.slug}`}
                  icon={item.kind === "skill" ? <PuzzlePiece size={16} weight="duotone" className="shrink-0 text-w-link" /> : <Plugs size={16} weight="duotone" className="shrink-0 text-w-link" />}
                  title={item.name}
                  detail={[item.kind === "skill" ? "Skill" : "MCP server", CATALOG_CATEGORY_LABELS[item.category], item.summary].join(" · ")}
                  aside={item.installed ? "Installed" : item.missing_keys.length > 0 ? "Needs key" : "Install"}
                  onSelect={jump({ kind: "catalog", agentId: (mainAgent ?? agents[0])!.id, slug: item.slug })}
                />
              ))}
            </HitGroup>
          )}
          {communityMarketplaceHits.length > 0 && (
            <HitGroup heading="Community Marketplace">
              {communityMarketplaceHits.map((item) => (
                <HitRow
                  key={item.id}
                  value={`hit:marketplace:${item.id}`}
                  icon={<Storefront size={16} weight="duotone" className="shrink-0 text-w-link" />}
                  title={item.title}
                  detail={[item.kind, `by ${item.author}`, item.summary].join(" · ")}
                  aside="Preview & install"
                  onSelect={() => select(() => (item.token ? openKitInstall(`kit:${item.token}`) : requestView("marketplace")))}
                />
              ))}
            </HitGroup>
          )}
          {docHits.length > 0 && (
            <HitGroup heading="Docs">
              {docHits.map((doc) => (
                <HitRow
                  key={doc.slug}
                  value={`doc:${doc.slug}`}
                  icon={<BookOpenText size={16} weight="duotone" className="shrink-0 text-w-link" />}
                  title={doc.title}
                  detail={doc.summary}
                  aside={doc.group}
                  onSelect={() => select(() => window.open(`/docs/${doc.slug}`, "_blank", "noopener,noreferrer"))}
                />
              ))}
            </HitGroup>
          )}
          {agentScore > 0 && agentScore < 0.3 && conversationGroup}
          {changeHits.length > 0 && (
            <HitGroup heading="What's new">
              {changeHits.map((hit) => (
                <HitRow
                  key={hit.index}
                  value={`log:${hit.index}`}
                  icon={<MeaningIcon.whatsNew size={16} weight="duotone" className="shrink-0 text-w-link" />}
                  title={hit.title}
                  detail={hit.detail}
                  aside={hit.date}
                  onSelect={() => select(openChangelog)}
                />
              ))}
            </HitGroup>
          )}
          {pending && <Command.Loading className="px-3 py-2 text-w-xs text-w-muted"><Shimmer>Searching everything</Shimmer></Command.Loading>}
          {tellTarget && tellText && (
            <Command.Group heading={`Ask ${tellTarget.name}`} className={GROUP}>
              <Command.Item value={TELL} onSelect={() => void tell()} disabled={sending} className={ITEM}>
                <PaperPlaneRight size={16} weight="bold" className="shrink-0 text-w-link" />
                <span className="min-w-0 flex-1 truncate" title="Sends this as a message and opens the chat">
                  <span className="font-medium text-w-strong">{tellAbout ? `Ask ${tellTarget.name} about this ${CONTEXT_NOUN[tellAbout.kind]}:` : `Tell ${tellTarget.name}:`}</span> {tellText}
                </span>
                {tellError ? (
                  <span className="max-w-1/3 shrink-0 truncate text-w-xs text-w-alert" title={tellError}>{tellError}</span>
                ) : sending ? (
                  <span className="shrink-0 text-w-xs text-w-muted"><Shimmer>Sending</Shimmer></span>
                ) : (
                  <Keys keys={[mod, "↵"]} size="sm" className={cn("shrink-0", COARSE_HIDE)} />
                )}
              </Command.Item>
            </Command.Group>
          )}
            </>
          ) : (
            <>
          {scope && (
            <Command.Group heading={`This ${CONTEXT_NOUN[scope.kind]}`} className={GROUP}>
              {tellTarget && scope.kind !== "agent" && (
                <Command.Item value="context:ask" onSelect={() => inputRef.current?.focus()} className={ITEM}>
                  <PaperPlaneRight size={17} weight="bold" className="text-w-link" />
                  <span className="min-w-0 flex-1 truncate">{`Ask ${tellTarget.name} about this ${CONTEXT_NOUN[scope.kind]}`}</span>
                  <span className={cn("text-w-xs text-w-muted", COARSE_HIDE)}>Type above</span>
                </Command.Item>
              )}
              {scope.kind === "agent" && scopeAgent && (
                <Command.Item value="context:work" onSelect={() => select((request) => onOpenAgent(scopeAgent.id, request, "work"))} className={ITEM}>
                  <ListChecks size={17} weight="bold" className="text-w-link" />
                  <span className="min-w-0 flex-1 truncate">Open {scopeAgent.name}&apos;s work</span>
                </Command.Item>
              )}
              {scope.kind === "report" && (
                <Command.Item value="context:link" onSelect={() => void copyLink(`${window.location.origin}/app?report=${encodeURIComponent(scope.id)}`)} className={ITEM}>
                  <ShareNetwork size={17} weight="bold" className="text-w-link" />
                  <span className="min-w-0 flex-1 truncate">{linkCopied ? "Link copied" : "Copy link to this page"}</span>
                </Command.Item>
              )}
              {tabActions?.canSplitTab && (
                <Command.Item value="context:split" onSelect={() => select(() => tabActions.splitTab("right"))} className={ITEM}>
                  <SquareSplitHorizontal size={17} weight="bold" className="text-w-link" />
                  <span className="min-w-0 flex-1 truncate">Open beside</span>
                </Command.Item>
              )}
              {tabActions?.canCloseTab && (
                <Command.Item value="context:close" onSelect={() => select(() => tabActions.closeTab())} className={ITEM}>
                  <X size={17} weight="bold" className="text-w-link" />
                  <span className="min-w-0 flex-1 truncate">Close this tab</span>
                  <Keys keys={hintKeys(tabHint("closeTab"))} size="sm" className={COARSE_HIDE} />
                </Command.Item>
              )}
            </Command.Group>
          )}
          {recentItems.length > 0 && (
            <Command.Group heading="Recent" className={GROUP}>
              {recentItems.map((item) => (item.kind === "agent" ? agentItem(item.agent) : actionItem(item.action)))}
            </Command.Group>
          )}
          <Command.Group heading="Go to" className={GROUP}>
            {shown.filter((action) => action.core && !recent.includes(`action:${action.id}`)).map(actionItem)}
          </Command.Group>
          <Command.Group heading="Create" className={GROUP}>
            {shown.filter((action) => action.group === "Create" && !recent.includes(`action:${action.id}`)).map(actionItem)}
          </Command.Group>
          {terminals.length > 0 && (
            <Command.Group heading="Terminals" className={GROUP}>
              {shown.filter((action) => action.id.startsWith("terminal-tab-") && !recent.includes(`action:${action.id}`)).map(actionItem)}
            </Command.Group>
          )}
          <Command.Separator className="my-2 border-t-2 border-w-line" />
          <Command.Group heading="Conversations" className={GROUP}>
            {agents.filter((agent) => !recent.includes(`agent:${agent.id}`)).map(agentItem)}
          </Command.Group>
          <Command.Separator className="my-2 border-t-2 border-w-line" />
          <Command.Group heading="Account" className={GROUP}>
            {shown.filter((action) => action.group === "Account" && !recent.includes(`action:${action.id}`)).map(actionItem)}
          </Command.Group>
          <p className="px-2 pb-1 pt-2 text-w-2xs text-w-muted">Type to search settings, tabs, preferences, docs and everything in Loka.</p>
            </>
          )}
        </Command.List>
        <div className={cn("border-t-2 border-w-line px-3 py-2", COARSE_HIDE)}>
          <KeyHints
            hints={[
              { keys: ["↑", "↓"], label: "Move" },
              { keys: ["Enter"], label: "Open" },
              { keys: ["Esc"], label: "Close" },
              ...(tellTarget ? [{ keys: [isMac() ? "⌘" : "Ctrl", "Enter"], label: `Tell ${tellTarget.name}` }] : []),
            ]}
          />
        </div>
    </Command.Dialog>
  );
}
