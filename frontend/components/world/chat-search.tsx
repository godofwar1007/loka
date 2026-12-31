"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowLeft,
  ArrowUpRight,
  ArrowsDownUp,
  At,
  CaretDoubleRight,
  CaretLeft,
  CaretRight,
  ClockCounterClockwise,
  Code,
  FunnelSimple,
  Hash,
  LinkSimple,
  MagnifyingGlass,
  Paperclip,
  User,
  UsersThree,
  X,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import {
  matchesQuery,
  worldApi,
  type ChannelSummary,
  type Person,
  type SearchMessageHit,
  type WorldAgent,
} from "@/lib/world";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { ErrorState, errorText } from "./error-ui";
import { KeyHints } from "./keycap";
import { openMessage } from "./message-links";
import { EASE_SMOOTH, SIDE_CONTENT_MOTION, SPRING_SNAPPY, SWAP_MOTION } from "./motion";
import { RelativeTime } from "./relative-time";
import { EmptyState, GHOST_ICON_BTN } from "./settings-shell";
import { LoadingState } from "./skeleton";
import {
  BTN_GHOST_SM,
  BTN_SECONDARY_SM,
  FIELD,
  FIELD_FOCUS_WITHIN,
  FOCUS,
} from "./styles";

export type ChatSearchFilterKind = "from" | "in" | "has" | "mentions";

export interface ChatSearchChip {
  kind: ChatSearchFilterKind;
  value: string;
}

export type ChatSearchSort = "newest" | "oldest" | "relevant";

export interface ChatSearchState {
  open: boolean;
  text: string;
  chips: ChatSearchChip[];
  submittedTerm: string;
  submittedChips: ChatSearchChip[];
  sort: ChatSearchSort;
  page: number;
  loading: boolean;
  error: string | null;
  messages: SearchMessageHit[];
  history: string[];
  focusNonce: number;
  setText: (next: string) => void;
  addChip: (chip: ChatSearchChip) => void;
  removeChip: (index: number) => void;
  clearAll: () => void;
  submit: (overrideText?: string, overrideChips?: ChatSearchChip[]) => void;
  openDrawer: () => void;
  toggleDrawer: () => void;
  close: () => void;
  setSort: (sort: ChatSearchSort) => void;
  setPage: (page: number) => void;
  removeHistory: (item: string) => void;
  clearHistory: () => void;
  retry: () => void;
}

const HISTORY_KEY = "world.chat.search.history";
const PAGE_SIZE = 8;

const FILTER_DEFS: { kind: ChatSearchFilterKind; short: string; label: string; hint: string; icon: typeof User }[] = [
  { kind: "from", short: "From", label: "From a specific sender", hint: "from: user or agent", icon: User },
  { kind: "in", short: "In", label: "Sent in a channel or chat", hint: "in: channel or agent", icon: Hash },
  { kind: "has", short: "Has", label: "Includes a specific type", hint: "has: link, code, mention", icon: Paperclip },
  { kind: "mentions", short: "Mentions", label: "Mentions someone", hint: "mentions: user or agent", icon: At },
];

const HAS_OPTIONS = [
  { value: "link", label: "Link", icon: LinkSimple },
  { value: "code", label: "Code block", icon: Code },
  { value: "mention", label: "Mention", icon: At },
];

function readHistory(): string[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(HISTORY_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === "string").slice(0, 6) : [];
  } catch {
    return [];
  }
}

function writeHistory(items: string[]) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(HISTORY_KEY, JSON.stringify(items.slice(0, 6)));
  } catch {}
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return Boolean(target.closest(".cm-editor, .xterm, [contenteditable='true']"));
}

function personDisplay(p: Person): string {
  return p.name?.trim() || p.email?.split("@")[0] || "Someone";
}

function highlightText(text: string, query: string): React.ReactNode {
  const clean = query.trim();
  if (!clean) return text;
  const words = clean.split(/\s+/).filter((w) => w.length > 0);
  if (words.length === 0) return text;
  const escaped = words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const rx = new RegExp(`(${escaped.join("|")})`, "gi");
  const parts = text.split(rx);
  return parts.map((part, idx) =>
    words.some((w) => part.toLowerCase() === w.toLowerCase()) ? (
      <mark key={idx} className="rounded-xs bg-w-gold/25 px-0.5 font-semibold text-w-strong">
        {part}
      </mark>
    ) : (
      part
    ),
  );
}

function matchesHas(hit: SearchMessageHit, kind: string): boolean {
  const body = hit.excerpt || "";
  if (kind === "link") return /https?:\/\/|www\./i.test(body);
  if (kind === "code") return /`/.test(body);
  if (kind === "mention") return /@[a-z0-9_-]+/i.test(body);
  return true;
}

function matchesChip(hit: SearchMessageHit, chip: ChatSearchChip): boolean {
  const v = chip.value.trim().toLowerCase();
  if (!v) return true;
  if (chip.kind === "from") return (hit.author || "").toLowerCase().includes(v);
  if (chip.kind === "in") {
    const target = hit.kind === "channel" ? hit.channel_name ?? "" : hit.agent_name ?? "";
    return target.toLowerCase().includes(v.replace(/^#/, ""));
  }
  if (chip.kind === "has") return matchesHas(hit, v);
  if (chip.kind === "mentions") {
    const slug = v.replace(/^@/, "");
    return (hit.excerpt || "").toLowerCase().includes(`@${slug}`) || (hit.excerpt || "").toLowerCase().includes(slug);
  }
  return true;
}

function pageButtons(current: number, total: number): (number | "dots")[] {
  if (total <= 5) return Array.from({ length: total }, (_, i) => i + 1);
  if (current <= 3) return [1, 2, 3, "dots", total];
  if (current >= total - 2) return [1, "dots", total - 2, total - 1, total];
  return [1, "dots", current - 1, current, current + 1, "dots", total];
}

export function useChatSearch(): ChatSearchState {
  const [open, setOpen] = useState(false);
  const [focusNonce, setFocusNonce] = useState(0);
  const [text, setText] = useState("");
  const [chips, setChips] = useState<ChatSearchChip[]>([]);
  const [submittedTerm, setSubmittedTerm] = useState("");
  const [submittedChips, setSubmittedChips] = useState<ChatSearchChip[]>([]);
  const [sort, setSort] = useState<ChatSearchSort>("newest");
  const [page, setPage] = useState(1);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [messages, setMessages] = useState<SearchMessageHit[]>([]);
  const [history, setHistory] = useState<string[]>([]);
  const [runNonce, setRunNonce] = useState(0);

  useEffect(() => {
    setHistory(readHistory());
  }, []);

  const execute = useCallback((term: string, activeChips: ChatSearchChip[]) => {
    const clean = term.trim();
    setOpen(true);
    if (!clean && activeChips.length === 0) {
      setSubmittedTerm("");
      setSubmittedChips([]);
      setMessages([]);
      setLoading(false);
      setError(null);
      return;
    }
    setLoading(true);
    setError(null);
    setSubmittedTerm(clean);
    setSubmittedChips(activeChips);
    setPage(1);
    setRunNonce((n) => n + 1);
    const entry = [...activeChips.map((c) => `${c.kind}:${c.value}`), clean].filter(Boolean).join(" ").trim();
    if (entry) {
      setHistory((prev) => {
        const next = [entry, ...prev.filter((item) => item !== entry)].slice(0, 6);
        writeHistory(next);
        return next;
      });
    }
  }, []);

  useEffect(() => {
    if (!open || (!submittedTerm && submittedChips.length === 0)) return;
    const ac = new AbortController();
    setLoading(true);
    setError(null);
    const backendQuery = submittedTerm || submittedChips.find((c) => c.kind === "mentions")?.value || submittedChips.find((c) => c.kind === "from")?.value || " ";
    worldApi
      .search(backendQuery, ac.signal, { limit: 60 })
      .then((res) => {
        if (ac.signal.aborted) return;
        setMessages(res.messages ?? []);
      })
      .catch((err) => {
        if (ac.signal.aborted) return;
        setError(errorText(err, "Could not search messages."));
        setMessages([]);
      })
      .finally(() => {
        if (!ac.signal.aborted) setLoading(false);
      });
    return () => ac.abort();
  }, [open, submittedTerm, submittedChips, runNonce]);

  const addChip = useCallback((chip: ChatSearchChip) => {
    setChips((prev) => [...prev.filter((c) => !(c.kind === chip.kind && c.value.toLowerCase() === chip.value.toLowerCase())), chip]);
  }, []);

  const removeChip = useCallback(
    (index: number) => {
      setChips((prev) => {
        const next = prev.filter((_, i) => i !== index);
        if (open) execute(text, next);
        return next;
      });
    },
    [open, text, execute],
  );

  const clearAll = useCallback(() => {
    setText("");
    setChips([]);
    setSubmittedTerm("");
    setSubmittedChips([]);
    setMessages([]);
    setLoading(false);
    setError(null);
  }, []);

  const submit = useCallback(
    (overrideText?: string, overrideChips?: ChatSearchChip[]) => {
      const raw = overrideText ?? text;
      const baseChips = overrideChips ?? chips;
      const tokens = raw.split(/\s+/).filter(Boolean);
      const parsedChips: ChatSearchChip[] = [...baseChips];
      const freeWords: string[] = [];
      for (const tok of tokens) {
        const match = tok.match(/^(from|in|has|mentions):(.+)$/i);
        if (match) {
          const kind = match[1].toLowerCase() as ChatSearchFilterKind;
          const val = match[2].replace(/^[@#]/, "").trim();
          if (val) parsedChips.push({ kind, value: val });
        } else {
          freeWords.push(tok);
        }
      }
      const nextText = freeWords.join(" ");
      setText(nextText);
      setChips(parsedChips);
      execute(nextText, parsedChips);
    },
    [text, chips, execute],
  );

  const openDrawer = useCallback(() => {
    setOpen(true);
    setFocusNonce((n) => n + 1);
  }, []);

  const toggleDrawer = useCallback(() => {
    setOpen((prev) => {
      const next = !prev;
      if (next) setFocusNonce((n) => n + 1);
      return next;
    });
  }, []);

  const removeHistory = useCallback((entry: string) => {
    setHistory((prev) => {
      const next = prev.filter((item) => item !== entry);
      writeHistory(next);
      return next;
    });
  }, []);

  const clearHistory = useCallback(() => {
    setHistory([]);
    writeHistory([]);
  }, []);

  const retry = useCallback(() => {
    setLoading(true);
    setError(null);
    setRunNonce((n) => n + 1);
  }, []);
  const close = useCallback(() => setOpen(false), []);

  return {
    open,
    text,
    chips,
    submittedTerm,
    submittedChips,
    sort,
    page,
    loading,
    error,
    messages,
    history,
    focusNonce,
    setText,
    addChip,
    removeChip,
    clearAll,
    submit,
    openDrawer,
    toggleDrawer,
    close,
    setSort,
    setPage,
    removeHistory,
    clearHistory,
    retry,
  };
}

export function ChatSearchTrigger({
  search,
  className,
}: {
  search: ChatSearchState;
  className?: string;
}) {
  const active = search.open || Boolean(search.submittedTerm) || search.submittedChips.length > 0;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (isEditableTarget(e.target)) return;
      const openModal = document.querySelector('[aria-modal="true"]');
      if (openModal && !openModal.querySelector("[data-chat-search-trigger]")) return;
      e.preventDefault();
      search.openDrawer();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [search]);

  return (
    <button
      type="button"
      data-chat-search-trigger
      onClick={search.toggleDrawer}
      aria-pressed={search.open}
      aria-label="Search chat"
      title="Search chat (/)"
      className={cn(
        GHOST_ICON_BTN,
        active && "bg-w-aqua/75 text-w-link ring-1 ring-inset ring-w-teal/35 hover:bg-w-aqua hover:text-w-link",
        className,
      )}
    >
      <MagnifyingGlass size={15} weight="bold" />
    </button>
  );
}

export function ChatSearchDrawer({
  search,
  channels,
  agents,
  people,
  onSelectChannel,
  onSelectAgent,
}: {
  search: ChatSearchState;
  channels: ChannelSummary[];
  agents: WorldAgent[];
  people: Person[];
  onSelectChannel: (id: string) => void;
  onSelectAgent: (id: string) => void;
}) {
  const [pickingKind, setPickingKind] = useState<ChatSearchFilterKind | null>(null);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const byAgentId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);

  useEffect(() => {
    if (!search.open) {
      setPickingKind(null);
      setFiltersOpen(false);
      return;
    }
    const frame = window.requestAnimationFrame(() => {
      inputRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [search.open, search.focusNonce]);

  const activePrefix = useMemo(() => {
    if (pickingKind) return { kind: pickingKind, needle: search.text.trim() };
    const m = search.text.match(/(?:^|\s)(from|in|has|mentions):([^\s]*)$/i);
    if (!m) return null;
    return { kind: m[1].toLowerCase() as ChatSearchFilterKind, needle: m[2] };
  }, [pickingKind, search.text]);

  const applyFilterValue = (kind: ChatSearchFilterKind, value: string) => {
    const cleaned = pickingKind
      ? ""
      : search.text.replace(/(?:^|\s)(from|in|has|mentions):[^\s]*$/i, "").trim();
    const nextChips = [...search.chips.filter((c) => !(c.kind === kind && c.value.toLowerCase() === value.toLowerCase())), { kind, value }];
    setPickingKind(null);
    search.setText(cleaned);
    search.addChip({ kind, value });
    search.submit(cleaned, nextChips);
    inputRef.current?.focus();
  };

  const senderChoices = useMemo(() => {
    const needle = activePrefix?.needle ?? "";
    const agentOpts = agents
      .filter((a) => !needle || matchesQuery(needle, a.name, a.slug ?? ""))
      .slice(0, 6)
      .map((a) => ({ key: `a:${a.id}`, value: a.name, label: a.name, sub: a.slug ? `@${a.slug}` : "Agent", node: <AgentFace agent={a} size={20} rounded="rounded-sm" /> }));
    const peopleOpts = people
      .filter((p) => !needle || matchesQuery(needle, personDisplay(p), p.email ?? ""))
      .slice(0, 6)
      .map((p) => ({ key: `p:${p.id}`, value: personDisplay(p), label: personDisplay(p), sub: p.email ?? "Person", node: <PersonAvatar id={p.id} name={personDisplay(p)} size={20} soft /> }));
    return [...agentOpts, ...peopleOpts].slice(0, 8);
  }, [agents, people, activePrefix]);

  const placeChoices = useMemo(() => {
    const needle = activePrefix?.needle ?? "";
    const chOpts = channels
      .filter((c) => c.kind !== "dm" && (!needle || matchesQuery(needle, c.name, c.topic ?? "")))
      .slice(0, 6)
      .map((c) => ({
        key: `c:${c.id}`,
        value: c.name,
        label: `#${c.name}`,
        sub: c.topic ?? (c.kind === "team" ? "Team channel" : "Channel"),
        node: c.kind === "team" ? <UsersThree size={14} weight="bold" className="text-w-muted" /> : <Hash size={14} weight="bold" className="text-w-muted" />,
      }));
    const agOpts = agents
      .filter((a) => !needle || matchesQuery(needle, a.name))
      .slice(0, 4)
      .map((a) => ({
        key: `ag:${a.id}`,
        value: a.name,
        label: a.name,
        sub: "Agent chat",
        node: <AgentFace agent={a} size={20} rounded="rounded-sm" />,
      }));
    return [...chOpts, ...agOpts].slice(0, 8);
  }, [channels, agents, activePrefix]);

  const filteredMessages = useMemo(() => {
    const filtered = search.messages.filter((hit) => search.submittedChips.every((chip) => matchesChip(hit, chip)));
    if (search.sort === "oldest") {
      return [...filtered].sort((a, b) => a.created_at.localeCompare(b.created_at));
    }
    if (search.sort === "relevant" && search.submittedTerm) {
      const needle = search.submittedTerm.toLowerCase();
      return [...filtered].sort((a, b) => {
        const scoreA = (a.excerpt.toLowerCase().split(needle).length - 1) * 10;
        const scoreB = (b.excerpt.toLowerCase().split(needle).length - 1) * 10;
        if (scoreB !== scoreA) return scoreB - scoreA;
        return b.created_at.localeCompare(a.created_at);
      });
    }
    return [...filtered].sort((a, b) => b.created_at.localeCompare(a.created_at));
  }, [search.messages, search.submittedChips, search.sort, search.submittedTerm]);

  const quickChats = useMemo(() => {
    const q = search.submittedTerm.trim();
    if (!q || search.submittedChips.length > 0) return { channels: [], agents: [], dms: [] };
    return {
      channels: channels.filter((c) => c.kind !== "dm" && matchesQuery(q, c.name, c.topic ?? "")).slice(0, 4),
      agents: agents.filter((a) => matchesQuery(q, a.name, a.slug ?? "", a.expertise ?? "")).slice(0, 4),
      dms: channels.filter((c) => c.kind === "dm" && matchesQuery(q, c.name, c.peers ?? "")).slice(0, 4),
    };
  }, [search.submittedTerm, search.submittedChips.length, channels, agents]);

  const totalPages = Math.max(1, Math.ceil(filteredMessages.length / PAGE_SIZE));
  const safePage = Math.min(search.page, totalPages);
  const pageHits = useMemo(
    () => filteredMessages.slice((safePage - 1) * PAGE_SIZE, safePage * PAGE_SIZE),
    [filteredMessages, safePage],
  );

  const groupedHits = useMemo(() => {
    const groups: { key: string; label: string; kind: "channel" | "agent"; hits: SearchMessageHit[] }[] = [];
    const map = new Map<string, { key: string; label: string; kind: "channel" | "agent"; hits: SearchMessageHit[] }>();
    for (const hit of pageHits) {
      const key = hit.kind === "channel" ? `ch:${hit.channel_id ?? hit.channel_name}` : `ag:${hit.agent_id ?? hit.agent_name}`;
      const label = hit.kind === "channel" ? hit.channel_name ?? "channel" : hit.agent_name ?? hit.author;
      let group = map.get(key);
      if (!group) {
        group = { key, label, kind: hit.kind, hits: [] };
        map.set(key, group);
        groups.push(group);
      }
      group.hits.push(hit);
    }
    return groups;
  }, [pageHits]);

  const hasSubmitted = Boolean(search.submittedTerm) || search.submittedChips.length > 0;
  const hasQuickMatches = quickChats.channels.length > 0 || quickChats.agents.length > 0 || quickChats.dms.length > 0;
  const totalCount = filteredMessages.length + quickChats.channels.length + quickChats.agents.length + quickChats.dms.length;

  const goToPage = (next: number) => {
    search.setPage(next);
    scrollRef.current?.scrollTo({ top: 0, behavior: "smooth" });
  };

  const cycleSort = () => {
    search.setSort(search.sort === "newest" ? "relevant" : search.sort === "relevant" ? "oldest" : "newest");
  };

  const sortLabel = search.sort === "newest" ? "Newest" : search.sort === "oldest" ? "Oldest" : "Relevant";

  return (
    <AnimatePresence>
      {search.open && (
        <motion.aside
          key="chat-search-drawer"
          {...SIDE_CONTENT_MOTION}
          aria-label="Search chat"
          className="absolute inset-0 z-30 flex min-h-0 flex-col border-l border-w-line bg-w-paper @3xl/thread:static @3xl/thread:w-84 @3xl/thread:shrink-0 @5xl/thread:w-92"
        >
          <header className="flex h-12 shrink-0 items-center gap-2 border-b border-w-line px-3">
            <div
              onClick={() => inputRef.current?.focus()}
              className={cn(
                "group/drawer-search flex h-8 min-w-0 flex-1 cursor-text items-center gap-1.5 px-2.5 touch:h-9",
                FIELD,
                FIELD_FOCUS_WITHIN,
                "transition-[border-color,box-shadow,background-color] duration-200 ease-w-out motion-reduce:transition-none",
                (search.text || search.chips.length > 0) && "border-w-teal/65 bg-w-paper",
              )}
            >
              <MagnifyingGlass
                size={14}
                weight="bold"
                className={cn(
                  "shrink-0 transition-colors duration-150 group-focus-within/drawer-search:text-w-link",
                  search.text || search.chips.length > 0 ? "text-w-link" : "text-w-muted",
                )}
              />
              <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto scrollbar-none">
                <AnimatePresence initial={false}>
                  {search.chips.map((chip, idx) => (
                    <motion.span
                      key={`${chip.kind}:${chip.value}:${idx}`}
                      layout
                      initial={{ opacity: 0, scale: 0.86 }}
                      animate={{ opacity: 1, scale: 1, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.84, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
                      className="inline-flex h-5 shrink-0 items-center gap-1 rounded bg-w-sand px-1.5 text-w-3xs font-semibold text-w-strong ring-1 ring-inset ring-w-line2"
                    >
                      <span className="text-w-muted">{chip.kind}:</span>
                      <span className="max-w-18 truncate">{chip.value}</span>
                      <button
                        type="button"
                        aria-label={`Remove ${chip.kind} filter`}
                        onClick={(e) => {
                          e.stopPropagation();
                          search.removeChip(idx);
                        }}
                        className="text-w-muted hover:text-w-strong"
                      >
                        <X size={10} weight="bold" />
                      </button>
                    </motion.span>
                  ))}
                </AnimatePresence>
                <input
                  ref={inputRef}
                  type="text"
                  value={search.text}
                  onChange={(e) => {
                    search.setText(e.target.value);
                    if (pickingKind && !e.target.value) setPickingKind(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      setPickingKind(null);
                      search.submit();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      if (pickingKind) {
                        setPickingKind(null);
                      } else if (search.text || search.chips.length > 0 || hasSubmitted) {
                        search.clearAll();
                      } else {
                        search.close();
                      }
                    } else if (e.key === "Backspace" && !search.text && search.chips.length > 0) {
                      search.removeChip(search.chips.length - 1);
                    }
                  }}
                  placeholder={pickingKind ? `${pickingKind}: ...` : search.chips.length ? "Add keywords..." : "Search chat"}
                  aria-label="Search chat"
                  className="min-w-12 flex-1 bg-transparent text-w-sm text-w-text outline-hidden placeholder:text-w-faint"
                />
              </div>
              <AnimatePresence mode="popLayout" initial={false}>
                {(search.text || search.chips.length > 0 || hasSubmitted) && (
                  <motion.button
                    key="clear"
                    type="button"
                    initial={{ opacity: 0, scale: 0.78 }}
                    animate={{ opacity: 1, scale: 1, transition: { duration: 0.14, ease: EASE_SMOOTH } }}
                    exit={{ opacity: 0, scale: 0.78, transition: { duration: 0.1, ease: EASE_SMOOTH } }}
                    onClick={(e) => {
                      e.stopPropagation();
                      search.clearAll();
                      setPickingKind(null);
                      inputRef.current?.focus();
                    }}
                    aria-label="Clear search"
                    className="-mr-1 grid size-5 shrink-0 place-items-center rounded-sm text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong"
                  >
                    <X size={12} weight="bold" />
                  </motion.button>
                )}
              </AnimatePresence>
            </div>
            <button
              type="button"
              onClick={search.close}
              aria-label="Close search panel"
              title="Close search panel (Esc)"
              className={cn(BTN_GHOST_SM, "size-8 shrink-0 px-0")}
            >
              <CaretDoubleRight size={15} weight="bold" />
            </button>
          </header>

          {(activePrefix || hasSubmitted) && (
            <div className="shrink-0 border-b border-w-line bg-w-sand/25 px-3 py-1.5">
              {hasSubmitted && !activePrefix ? (
                <>
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate text-w-xs font-semibold tabular-nums text-w-text2">
                      {search.loading ? "Searching..." : totalCount === 0 ? "No results" : `${totalCount} ${totalCount === 1 ? "result" : "results"}`}
                    </span>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        onClick={() => setFiltersOpen((v) => !v)}
                        aria-expanded={filtersOpen}
                        title="Filter search results"
                        className={cn(
                          BTN_GHOST_SM,
                          "h-6! gap-1 px-2! text-w-2xs!",
                          filtersOpen && "bg-w-paper text-w-strong ring-1 ring-inset ring-w-line2",
                        )}
                      >
                        <FunnelSimple size={11} weight="bold" />
                        <span>Filter</span>
                      </button>
                      <button
                        type="button"
                        onClick={cycleSort}
                        title={`Sort order: ${sortLabel}`}
                        className={cn(BTN_GHOST_SM, "h-6! gap-1 px-2! text-w-2xs!")}
                      >
                        <ArrowsDownUp size={11} weight="bold" />
                        <span>{sortLabel}</span>
                      </button>
                    </div>
                  </div>
                  <AnimatePresence initial={false}>
                    {filtersOpen && (
                      <motion.div
                        key="result-filters"
                        initial={{ opacity: 0, height: 0 }}
                        animate={{ opacity: 1, height: "auto", transition: { duration: 0.16, ease: EASE_SMOOTH } }}
                        exit={{ opacity: 0, height: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
                        className="overflow-hidden"
                      >
                        <div className="flex items-center gap-1 overflow-x-auto pt-2 scrollbar-none">
                          {FILTER_DEFS.map((f) => (
                            <button
                              key={f.kind}
                              type="button"
                              onClick={() => {
                                setFiltersOpen(false);
                                setPickingKind(f.kind);
                                inputRef.current?.focus();
                              }}
                              title={f.hint}
                              className={cn(
                                "inline-flex h-6 shrink-0 items-center gap-1 rounded-md bg-w-paper/85 px-2 text-w-2xs font-medium text-w-text2 ring-1 ring-inset ring-w-line transition-colors hover:bg-w-paper hover:text-w-strong",
                                FOCUS,
                                "focus-visible:ring-offset-0",
                              )}
                            >
                              <f.icon size={11} weight="bold" />
                              <span>{f.short}</span>
                            </button>
                          ))}
                        </div>
                      </motion.div>
                    )}
                  </AnimatePresence>
                </>
              ) : (
                <div className="flex min-w-0 items-center gap-1 overflow-x-auto scrollbar-none">
                  {FILTER_DEFS.map((f) => {
                    const on = activePrefix?.kind === f.kind;
                    return (
                      <button
                        key={f.kind}
                        type="button"
                        onClick={() => {
                          setPickingKind(on ? null : f.kind);
                          inputRef.current?.focus();
                        }}
                        className={cn(
                          "inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-w-2xs font-medium transition-colors",
                          FOCUS,
                          "focus-visible:ring-offset-0",
                          on ? "bg-w-invert text-w-oninvert" : "bg-w-paper/80 text-w-text2 ring-1 ring-inset ring-w-line hover:bg-w-paper hover:text-w-strong",
                        )}
                      >
                        <f.icon size={11} weight="bold" />
                        <span>{f.short}</span>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable p-3">
            <AnimatePresence mode="wait" initial={false}>
              {activePrefix ? (
                <motion.div key={`picker:${activePrefix.kind}`} {...SWAP_MOTION} className="space-y-1.5">
                  <div className="flex items-center justify-between px-1">
                    <span className="text-w-xs font-semibold text-w-muted">
                      {activePrefix.kind === "from"
                        ? "From sender"
                        : activePrefix.kind === "in"
                          ? "In channel or chat"
                          : activePrefix.kind === "has"
                            ? "Message contains"
                            : "Mentions"}
                    </span>
                    <button
                      type="button"
                      onClick={() => setPickingKind(null)}
                      className="inline-flex items-center gap-1 text-w-2xs font-medium text-w-muted hover:text-w-strong"
                    >
                      <ArrowLeft size={11} weight="bold" />
                      Back
                    </button>
                  </div>
                  {activePrefix.kind === "has" ? (
                    <div className="space-y-0.5">
                      {HAS_OPTIONS.map((opt) => (
                        <button
                          key={opt.value}
                          type="button"
                          onClick={() => applyFilterValue("has", opt.value)}
                          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-w-sm text-w-text transition-colors hover:bg-w-sand hover:text-w-strong"
                        >
                          <opt.icon size={14} weight="bold" className="shrink-0 text-w-muted" />
                          <span className="font-medium">{opt.label}</span>
                          <span className="ml-auto font-mono text-w-2xs text-w-muted">has:{opt.value}</span>
                        </button>
                      ))}
                    </div>
                  ) : (
                    <div className="space-y-0.5">
                      {(activePrefix.kind === "in" ? placeChoices : senderChoices).map((opt) => (
                        <button
                          key={opt.key}
                          type="button"
                          onClick={() => applyFilterValue(activePrefix.kind, opt.value)}
                          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-w-sm text-w-text transition-colors hover:bg-w-sand hover:text-w-strong"
                        >
                          <span className="grid size-5 shrink-0 place-items-center">{opt.node}</span>
                          <span className="min-w-0 flex-1 truncate font-medium">{opt.label}</span>
                          <span className="max-w-24 shrink-0 truncate text-w-2xs text-w-muted">{opt.sub}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </motion.div>
              ) : !hasSubmitted ? (
                <motion.div key="idle" {...SWAP_MOTION} className="space-y-4">
                  <section className="space-y-1.5">
                    <p className="px-1 text-w-xs font-semibold text-w-muted">Search filters</p>
                    <div className="divide-y divide-w-line/60 overflow-hidden rounded-xl border border-w-line bg-w-card/55">
                      {FILTER_DEFS.map((f) => (
                        <button
                          key={f.kind}
                          type="button"
                          onClick={() => {
                            setPickingKind(f.kind);
                            inputRef.current?.focus();
                          }}
                          className={cn(
                            "group flex w-full items-center gap-2.5 px-2.5 py-2 text-left transition-colors hover:bg-w-sand/65",
                            FOCUS,
                            "focus-visible:ring-offset-0",
                          )}
                        >
                          <span className="grid size-7 shrink-0 place-items-center rounded-lg bg-w-sand/85 text-w-text2 transition-colors group-hover:bg-w-paper group-hover:text-w-strong">
                            <f.icon size={13} weight="bold" />
                          </span>
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-w-sm font-medium text-w-strong">{f.label}</span>
                            <span className="block truncate font-mono text-w-2xs text-w-muted">{f.hint}</span>
                          </span>
                          <CaretRight size={12} weight="bold" className="shrink-0 text-w-faint transition-[transform,color] duration-150 group-hover:translate-x-0.5 group-hover:text-w-text2" />
                        </button>
                      ))}
                    </div>
                  </section>
                  {search.history.length > 0 && (
                    <section className="space-y-1.5">
                      <div className="flex items-center justify-between px-1">
                        <span className="text-w-xs font-semibold text-w-muted">Recent searches</span>
                        <button
                          type="button"
                          onClick={search.clearHistory}
                          className={cn("rounded px-1.5 py-0.5 text-w-2xs font-medium text-w-muted transition-colors hover:bg-w-sand hover:text-w-danger", FOCUS, "focus-visible:ring-offset-0")}
                        >
                          Clear all
                        </button>
                      </div>
                      <div className="divide-y divide-w-line/60 overflow-hidden rounded-xl border border-w-line bg-w-card/55">
                        {search.history.map((item) => (
                          <div
                            key={item}
                            className="group/recent relative flex items-center transition-colors hover:bg-w-sand/65"
                          >
                            <button
                              type="button"
                              onClick={() => search.submit(item, [])}
                              className={cn(
                                "flex min-w-0 flex-1 items-center gap-2.5 px-2.5 py-2 pr-9 text-left",
                                FOCUS,
                                "focus-visible:ring-offset-0",
                              )}
                            >
                              <span className="grid size-6 shrink-0 place-items-center rounded-md bg-w-sand/80 text-w-muted transition-colors group-hover/recent:bg-w-paper group-hover/recent:text-w-strong">
                                <ClockCounterClockwise size={12} weight="bold" />
                              </span>
                              <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-text group-hover/recent:text-w-strong">
                                {item}
                              </span>
                              <ArrowUpRight size={12} weight="bold" className="shrink-0 text-w-faint opacity-0 transition-opacity group-hover/recent:opacity-100" />
                            </button>
                            <button
                              type="button"
                              onClick={() => search.removeHistory(item)}
                              aria-label={`Remove "${item}" from recent searches`}
                              title="Remove"
                              className={cn(
                                "absolute right-2 grid size-6 place-items-center rounded-md text-w-muted opacity-0 transition-[opacity,background-color,color] hover:bg-w-paper hover:text-w-strong group-hover/recent:opacity-100 focus-visible:opacity-100 touch:opacity-100",
                                FOCUS,
                                "focus-visible:ring-offset-0",
                              )}
                            >
                              <X size={11} weight="bold" />
                            </button>
                          </div>
                        ))}
                      </div>
                    </section>
                  )}
                </motion.div>
              ) : search.loading ? (
                <motion.div key="loading" {...SWAP_MOTION}>
                  <LoadingState label="Searching conversations" rows={4} />
                </motion.div>
              ) : search.error ? (
                <motion.div key="error" {...SWAP_MOTION}>
                  <ErrorState title="Could not search chat" description={search.error} onRetry={search.retry} />
                </motion.div>
              ) : totalCount === 0 ? (
                <motion.div key="empty" {...SWAP_MOTION} className="flex min-h-60 flex-col items-center justify-center">
                  <EmptyState
                    size="lg"
                    icon={MagnifyingGlass}
                    title="No results found"
                    description="Try a different keyword or remove a filter."
                    action={
                      <button type="button" onClick={search.clearAll} className={BTN_SECONDARY_SM}>
                        Clear search
                      </button>
                    }
                  />
                </motion.div>
              ) : (
                <motion.div key={`results-${safePage}-${search.sort}-${search.submittedTerm}`} {...SWAP_MOTION} className="space-y-4">
                  {hasQuickMatches && safePage === 1 && (
                    <section className="space-y-1.5">
                      <h3 className="px-1 text-w-xs font-semibold text-w-muted">Conversations</h3>
                      <div className="divide-y divide-w-line/70 overflow-hidden rounded-xl border border-w-line bg-w-card/75">
                        {quickChats.channels.map((ch) => (
                          <button
                            key={`qch:${ch.id}`}
                            type="button"
                            onClick={() => {
                              onSelectChannel(ch.id);
                              search.close();
                            }}
                            className={cn("flex w-full items-center gap-2.5 px-3 py-2 text-left transition-colors hover:bg-w-sand/60", FOCUS, "focus-visible:ring-offset-0")}
                          >
                            <span className="grid size-6 shrink-0 place-items-center rounded-md bg-w-sand text-w-muted">
                              {ch.kind === "team" ? <UsersThree size={13} weight="bold" /> : <Hash size={13} weight="bold" />}
                            </span>
                            <span className="min-w-0 flex-1">
                              <span className="block truncate text-w-sm font-semibold text-w-strong">{highlightText(ch.name, search.submittedTerm)}</span>
                              {ch.topic && <span className="block truncate text-w-2xs text-w-muted">{ch.topic}</span>}
                            </span>
                            <ArrowUpRight size={13} weight="bold" className="shrink-0 text-w-muted" />
                          </button>
                        ))}
                        {quickChats.agents.map((ag) => (
                          <button
                            key={`qag:${ag.id}`}
                            type="button"
                            onClick={() => {
                              onSelectAgent(ag.id);
                              search.close();
                            }}
                            className={cn("flex w-full items-center gap-2.5 px-3 py-2 text-left transition-colors hover:bg-w-sand/60", FOCUS, "focus-visible:ring-offset-0")}
                          >
                            <AgentFace agent={ag} size={24} rounded="rounded-md" />
                            <span className="min-w-0 flex-1">
                              <span className="block truncate text-w-sm font-semibold text-w-strong">{highlightText(ag.name, search.submittedTerm)}</span>
                              {ag.expertise && <span className="block truncate text-w-2xs text-w-muted">{ag.expertise}</span>}
                            </span>
                            <ArrowUpRight size={13} weight="bold" className="shrink-0 text-w-muted" />
                          </button>
                        ))}
                        {quickChats.dms.map((dm) => {
                          const label = dm.peers?.trim() || dm.name;
                          return (
                            <button
                              key={`qdm:${dm.id}`}
                              type="button"
                              onClick={() => {
                                onSelectChannel(dm.id);
                                search.close();
                              }}
                              className={cn("flex w-full items-center gap-2.5 px-3 py-2 text-left transition-colors hover:bg-w-sand/60", FOCUS, "focus-visible:ring-offset-0")}
                            >
                              <PersonAvatar id={dm.peer_id ?? dm.id} name={label} size={24} soft />
                              <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">
                                {highlightText(label, search.submittedTerm)}
                              </span>
                              <ArrowUpRight size={13} weight="bold" className="shrink-0 text-w-muted" />
                            </button>
                          );
                        })}
                      </div>
                    </section>
                  )}

                  {groupedHits.length > 0 && (
                    <div className="space-y-3.5">
                      {groupedHits.map((group) => (
                        <section key={group.key} className="space-y-1.5">
                          <h3 className="flex items-center gap-1.5 px-1 text-w-xs font-semibold text-w-text2">
                            {group.kind === "channel" ? <Hash size={12} weight="bold" className="text-w-muted" /> : <User size={12} weight="bold" className="text-w-muted" />}
                            <span className="truncate">{group.label}</span>
                          </h3>
                          <ul className="space-y-1.5">
                            {group.hits.map((hit) => {
                              const ag = hit.agent_id ? byAgentId.get(hit.agent_id) : agents.find((a) => a.name.toLowerCase() === hit.author.toLowerCase());
                              const person = people.find((p) => personDisplay(p).toLowerCase() === hit.author.toLowerCase());
                              return (
                                <li
                                  key={hit.ref}
                                  className="group/hit relative rounded-xl border border-w-line bg-w-card/75 p-2.5 transition-colors hover:border-w-line2 hover:bg-w-card"
                                >
                                  <div className="flex items-start gap-2">
                                    <span className="mt-0.5 shrink-0">
                                      {hit.author_kind === "agent" && ag ? (
                                        <AgentFace agent={ag} size={24} rounded="rounded-md" />
                                      ) : (
                                        <PersonAvatar id={person?.id ?? hit.author} name={hit.author || "?"} size={24} soft />
                                      )}
                                    </span>
                                    <div className="min-w-0 flex-1">
                                      <div className="flex items-center justify-between gap-2">
                                        <span className="truncate text-w-xs font-semibold text-w-strong">{hit.author || "Someone"}</span>
                                        <span className="shrink-0 text-w-3xs tabular-nums text-w-faint transition-opacity group-hover/hit:opacity-0">
                                          <RelativeTime at={hit.created_at} />
                                        </span>
                                      </div>
                                      <p className="mt-0.5 line-clamp-3 wrap-break-word text-w-xs leading-relaxed text-w-text2">
                                        {highlightText(hit.excerpt, search.submittedTerm)}
                                      </p>
                                    </div>
                                  </div>
                                  <button
                                    type="button"
                                    onClick={() => openMessage(hit)}
                                    className={cn(
                                      BTN_SECONDARY_SM,
                                      "absolute right-2 top-2 h-6! px-2! text-w-3xs! opacity-0 transition-opacity group-hover/hit:opacity-100 focus-visible:opacity-100 touch:opacity-100",
                                    )}
                                  >
                                    Jump
                                  </button>
                                </li>
                              );
                            })}
                          </ul>
                        </section>
                      ))}
                    </div>
                  )}
                </motion.div>
              )}
            </AnimatePresence>
          </div>

          {!hasSubmitted && !activePrefix && (
            <footer className="hidden shrink-0 items-center border-t border-w-line bg-w-paper/75 px-3 py-2 @3xl/thread:flex">
              <KeyHints
                hints={[
                  { keys: ["Enter"], label: "Search" },
                  { keys: ["Esc"], label: "Close" },
                ]}
              />
            </footer>
          )}
          {hasSubmitted && !activePrefix && !search.loading && !search.error && totalPages > 1 && (
            <footer className="flex shrink-0 items-center justify-between gap-1 border-t border-w-line bg-w-paper px-3 py-2">
              <button
                type="button"
                disabled={safePage <= 1}
                onClick={() => goToPage(safePage - 1)}
                className={cn(BTN_GHOST_SM, "gap-1 px-2")}
              >
                <CaretLeft size={12} weight="bold" />
                <span>Previous</span>
              </button>
              <div className="flex items-center gap-1">
                {pageButtons(safePage, totalPages).map((entry, idx) =>
                  entry === "dots" ? (
                    <span key={`d:${idx}`} className="px-1 text-w-xs text-w-muted">...</span>
                  ) : (
                    <button
                      key={entry}
                      type="button"
                      onClick={() => goToPage(entry)}
                      aria-current={entry === safePage ? "page" : undefined}
                      className={cn(
                        "grid h-7 min-w-7 place-items-center rounded-md px-1.5 text-w-xs font-semibold tabular-nums transition-colors",
                        FOCUS,
                        "focus-visible:ring-offset-0",
                        entry === safePage ? "bg-w-invert text-w-oninvert" : "text-w-text2 hover:bg-w-sand hover:text-w-strong",
                      )}
                    >
                      {entry}
                    </button>
                  ),
                )}
              </div>
              <button
                type="button"
                disabled={safePage >= totalPages}
                onClick={() => goToPage(safePage + 1)}
                className={cn(BTN_GHOST_SM, "gap-1 px-2")}
              >
                <span>Next</span>
                <CaretRight size={12} weight="bold" />
              </button>
            </footer>
          )}
        </motion.aside>
      )}
    </AnimatePresence>
  );
}
