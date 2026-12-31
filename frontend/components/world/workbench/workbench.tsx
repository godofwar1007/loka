"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type RefObject } from "react";
import { ArrowLeft, FolderOpen, FolderSimple, GitBranch, MagnifyingGlass, Plus, Robot, SidebarSimple, TerminalWindow, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { PANE_TAB_STRIP } from "../styles";
import { worldApi, type SessionBrief, type WorldAgent, type WorldEvent } from "@/lib/world";
import { SessionDetail, sessionTitle, useWorldRefresh } from "../panels";
import { PIXEL } from "../styles";
import { AgentFace } from "../channel-ui";
import { Shimmer } from "../work-ui";
import { sessionKeyFor, setOpenWorkshop, wb, type OpenWorkshopDetail, type WbChange, type WbMatch, type WbOpen } from "./bridge";
import { EditorPane, type EditorHandle, type Tab, type TabMode } from "./editor-pane";
import { fileMediaKind } from "./media-viewer";
import { baseName, FileTree, STATUS_COLOR } from "./file-tree";
import { TerminalPane } from "./terminal-pane";
import { TerminalTargetContext } from "../run-command";
import { sendQuote, type MessageQuote } from "../quote";
import type { TerminalReader } from "../terminal";
import { scrollWithin } from "@/lib/scroll";
import { consumeDiffHref } from "@/lib/feature-links";
import { confirmAction } from "../confirm-dialog";

interface Layout {
  tabs: Tab[];
  active: string | null;
  expanded: string[];
  left: number;
  right: number;
  bottom: number;
  terminal: boolean;
  rightOpen: boolean;
  split: boolean;
  pane: string;
  extra: string[];
}

interface DirectDiffRequest {
  sessionId: string;
  nonce: number;
}

const DEFAULT_LAYOUT: Layout = {
  tabs: [],
  active: null,
  expanded: [],
  left: 260,
  right: 380,
  bottom: 240,
  terminal: true,
  rightOpen: true,
  split: true,
  pane: "executor",
  extra: [],
};

function storageKey(sessionId: string) {
  return `world.workbench.v1:${sessionId}`;
}

function diffSession(request: OpenWorkshopDetail): string | null {
  if (typeof request === "object") return request.diff && request.sessionId ? request.sessionId : null;
  if (typeof window === "undefined") return null;
  return new URLSearchParams(window.location.search).get("diff")?.toLowerCase() === request.toLowerCase() ? request : null;
}

const OLD_DEFAULT_RIGHT = 380;

function defaultRight(): number {
  return Math.round(Math.max(340, Math.min(900, window.innerWidth * 0.36)));
}

function maxRight(): number {
  return Math.max(400, Math.round(window.innerWidth * 0.6));
}

function readLayout(sessionId: string): Layout {
  const base = { ...DEFAULT_LAYOUT, right: defaultRight() };
  try {
    const raw = window.localStorage.getItem(storageKey(sessionId));
    if (raw) {
      const stored = JSON.parse(raw) as Partial<Layout>;
      if (stored.right === OLD_DEFAULT_RIGHT) delete stored.right;
      return { ...base, ...stored };
    }
  } catch {}
  return base;
}

const COMPACT_QUERY = "(max-width: 900px)";
const COMPACT_WIDTH = 56.25;

function useCompact(el: HTMLElement | null): boolean {
  const [compact, setCompact] = useState(() => typeof window !== "undefined" && window.matchMedia(COMPACT_QUERY).matches);
  useEffect(() => {
    if (!el) return;
    const update = () => setCompact(el.getBoundingClientRect().width < COMPACT_WIDTH * (parseFloat(getComputedStyle(document.documentElement).fontSize) || 16));
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [el]);
  return compact;
}

function typingIn(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) return false;
  return el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable || !!el.closest(".cm-editor, .xterm");
}

function score(path: string, query: string): number {
  if (!query) return 1;
  const hay = path.toLowerCase();
  const name = baseName(hay);
  const q = query.toLowerCase();
  if (name.startsWith(q)) return 1000 - path.length;
  if (name.includes(q)) return 800 - path.length;
  if (hay.includes(q)) return 600 - path.length;
  let i = 0;
  let gaps = 0;
  let last = -1;
  for (let j = 0; j < hay.length && i < q.length; j++) {
    if (hay[j] === q[i]) {
      if (last >= 0) gaps += j - last - 1;
      last = j;
      i++;
    }
  }
  return i === q.length ? 300 - gaps - path.length * 0.1 : -1;
}

function Resizer({ axis, onDrag }: { axis: "x" | "y"; onDrag: (delta: number) => void }) {
  const start = (event: React.PointerEvent) => {
    event.preventDefault();
    let last = axis === "x" ? event.clientX : event.clientY;
    const move = (e: PointerEvent) => {
      const now = axis === "x" ? e.clientX : e.clientY;
      onDrag(now - last);
      last = now;
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      document.body.style.cursor = "";
    };
    document.body.style.cursor = axis === "x" ? "col-resize" : "row-resize";
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  return (
    <div
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      onPointerDown={start}
      className={cn(
        "relative z-10 shrink-0 touch-none bg-w-term-raise before:absolute before:content-[''] hover:bg-w-term-cursor/60",
        axis === "x" ? "w-1 cursor-col-resize before:-inset-x-2 before:inset-y-0" : "h-1 cursor-row-resize before:-inset-y-2 before:inset-x-0",
      )}
    />
  );
}

function QuickOpen({
  sessionKey,
  mode,
  onMode,
  onPick,
  onClose,
}: {
  sessionKey: string;
  mode: "files" | "text";
  onMode: (mode: "files" | "text") => void;
  onPick: (path: string, line?: number, column?: number) => void;
  onClose: () => void;
}) {
  const [files, setFiles] = useState<string[] | null>(null);
  const [query, setQuery] = useState("");
  const [matches, setMatches] = useState<WbMatch[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchedQuery, setSearchedQuery] = useState("");
  const [index, setIndex] = useState(0);
  const list = useRef<HTMLUListElement>(null);

  useEffect(() => {
    void wb.files(sessionKey).then(setFiles).catch(() => setFiles([]));
  }, [sessionKey]);

  useEffect(() => {
    if (mode !== "text") return;
    const trimmed = query.trim();
    if (trimmed.length < 2) {
      setMatches([]);
      setSearching(false);
      setSearchedQuery("");
      return;
    }
    setSearching(true);
    let active = true;
    const id = window.setTimeout(() => {
      wb.find(sessionKey, query)
        .then((found) => {
          if (!active) return;
          setMatches(found);
          setSearchedQuery(trimmed);
        })
        .catch(() => {
          if (!active) return;
          setMatches([]);
          setSearchedQuery(trimmed);
        })
        .finally(() => {
          if (active) setSearching(false);
        });
    }, 220);
    return () => {
      active = false;
      window.clearTimeout(id);
    };
  }, [mode, query, sessionKey]);

  const ranked = useMemo(
    () =>
      (files ?? [])
        .map((path) => ({ path, s: score(path, query.trim()) }))
        .filter((item) => item.s >= 0)
        .sort((a, b) => b.s - a.s)
        .slice(0, 60),
    [files, query],
  );
  const textPending = mode === "text" && query.trim().length >= 2 && (searching || searchedQuery !== query.trim());
  const count = mode === "files" ? ranked.length : matches.length;
  useEffect(() => setIndex(0), [query, mode]);
  useEffect(() => {
    scrollWithin(list.current?.querySelector(`[data-index="${index}"]`), { block: "nearest" });
  }, [index]);

  const pick = (i: number) => {
    if (mode === "files") {
      const item = ranked[i];
      if (item) onPick(item.path);
    } else {
      const m = matches[i];
      if (m) onPick(m.path, m.line, m.column);
    }
  };

  return (
    <div className="absolute inset-0 z-30 bg-w-ink/50" onPointerDown={onClose}>
      <div onPointerDown={(e) => e.stopPropagation()} className="mx-auto mt-[8vh] w-[min(40rem,calc(100%-2rem))] overflow-hidden rounded-lg border-2 border-w-term-line bg-w-term-bar shadow-[0_4px_0_rgb(var(--w-ink)),0_18px_48px_-28px_rgb(var(--w-ink)/0.7)]">
        <div className="flex items-center gap-2 border-b border-w-term-line px-3">
          <MagnifyingGlass size={15} className="text-w-term-dim" />
          <input
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setIndex((i) => Math.min(count - 1, i + 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setIndex((i) => Math.max(0, i - 1));
              } else if (e.key === "Enter") {
                e.preventDefault();
                pick(index);
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                onClose();
              } else if (e.key === "Tab") {
                e.preventDefault();
                onMode(mode === "files" ? "text" : "files");
              }
            }}
            placeholder={mode === "files" ? "Go to file" : "Search text in every file"}
            className="h-10 min-w-0 flex-1 bg-transparent text-w-base text-w-term-text outline-hidden placeholder:text-w-term-dim"
          />
          <span className="flex overflow-hidden rounded-md border border-w-term-line text-w-2xs text-w-term-dim">
            {(["files", "text"] as const).map((m) => (
              <button key={m} type="button" onClick={() => onMode(m)} className={cn("px-2 py-0.5", mode === m && "bg-w-term-line text-w-term-text")}>
                {m === "files" ? "Files" : "Text"}
              </button>
            ))}
          </span>
        </div>
        <ul ref={list} className="max-h-[50vh] overflow-y-auto py-1 text-w-xs">
          {mode === "files"
            ? ranked.map((item, i) => (
                <li key={item.path}>
                  <button
                    type="button"
                    data-index={i}
                    onMouseEnter={() => setIndex(i)}
                    onClick={() => pick(i)}
                    className={cn("flex w-full items-baseline gap-2 px-3 py-1 text-left", i === index ? "bg-w-term-line text-w-term-text" : "text-w-term-text")}
                  >
                    <span className="shrink-0">{baseName(item.path)}</span>
                    <span className="min-w-0 truncate text-w-2xs text-w-term-dim">{item.path}</span>
                  </button>
                </li>
              ))
            : matches.map((m, i) => (
                <li key={`${m.path}:${m.line}:${i}`}>
                  <button
                    type="button"
                    data-index={i}
                    onMouseEnter={() => setIndex(i)}
                    onClick={() => pick(i)}
                    className={cn("block w-full px-3 py-1 text-left", i === index ? "bg-w-term-line text-w-term-text" : "text-w-term-text")}
                  >
                    <span className="block truncate font-mono text-w-xs">{m.text.trim()}</span>
                    <span className="block truncate text-w-2xs text-w-term-dim">
                      {m.path}:{m.line}
                    </span>
                  </button>
                </li>
              ))}
          {count === 0 && (
            <li className="px-3 py-4 text-center text-w-xs text-w-term-dim">
              {mode === "text" ? (textPending ? <Shimmer>Searching</Shimmer> : query.trim().length < 2 ? "Type at least two characters." : "No matches.") : files === null ? <Shimmer>Loading files</Shimmer> : "No files match."}
            </li>
          )}
        </ul>
        <p className="border-t border-w-term-line px-3 py-1.5 text-w-2xs text-w-term-dim">Enter opens, Tab switches between files and text, Esc closes.</p>
      </div>
    </div>
  );
}

function Picker({ sessions, agentName, onPick, onClose }: { sessions: SessionBrief[]; agentName: string; onPick: (s: SessionBrief) => void; onClose: () => void }) {
  return (
    <div className="grid h-full place-items-center p-4">
      <div className="w-[min(30rem,100%)] rounded-lg border-2 border-w-term-line bg-w-term-bar p-4 text-w-term-text shadow-[0_4px_0_rgb(var(--w-ink))]">
        <p className={cn(PIXEL, "text-w-lg")}>Which folder?</p>
        <p className="mt-1 text-w-xs text-w-term-dim">{agentName} has more than one task going. Pick the one to open.</p>
        <ul className="mt-3 space-y-1.5">
          {sessions.map((s) => (
            <li key={s.id}>
              <button type="button" onClick={() => onPick(s)} className="flex w-full items-center gap-2 rounded-md border border-w-term-line px-3 py-2 text-left text-w-sm hover:border-w-term-cursor hover:bg-w-term-raise">
                {s.running && <span className="shrink-0 font-mono text-w-3xs font-semibold uppercase text-w-term-green">Live</span>}
                <span className="min-w-0 flex-1 truncate">{sessionTitle(s, agentName)}</span>
              </button>
            </li>
          ))}
        </ul>
        <button type="button" onClick={onClose} className="mt-3 text-w-xs text-w-term-dim hover:text-w-term-text">
          Never mind
        </button>
      </div>
    </div>
  );
}

export function Workbench({
  request,
  agents,
  meId,
  renderAgent,
  onOpenAgent,
  onClose,
  closeRequest,
  frame,
  framed = true,
  inline = false,
  onSession,
  sessionShown = false,
}: {
  inline?: boolean;
  sessionShown?: boolean;
  onSession?: (sessionId: string, agentId: string | null, title: string, show: boolean) => void;
  frame?: CSSProperties;
  framed?: boolean;
  request: OpenWorkshopDetail;
  agents: WorldAgent[];
  meId: string | null;
  renderAgent: (agent: WorldAgent, attach: { on: string; off: string; read: () => MessageQuote | null }) => React.ReactNode;
  onOpenAgent: (id: string) => void;
  onClose: () => void;
  closeRequest: RefObject<(() => Promise<boolean>) | null>;
}) {
  const frameStyle: CSSProperties | undefined = frame ? { right: 0, bottom: 0, ...frame } : undefined;
  const frameClass = inline ? "@container/bench relative h-full w-full overflow-hidden" : cn("@container/bench fixed", frame ? cn("z-40 overflow-hidden", framed && "rounded-tl-2xl") : "inset-0 z-70");
  const [session, setSession] = useState<SessionBrief | null>(null);
  const [sessionFor, setSessionFor] = useState<OpenWorkshopDetail | null>(null);
  const [choices, setChoices] = useState<SessionBrief[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [info, setInfo] = useState<WbOpen | null>(null);
  const [infoFor, setInfoFor] = useState<string | null>(null);
  const [layout, setLayout] = useState<Layout>(DEFAULT_LAYOUT);
  const [changes, setChanges] = useState<WbChange[]>([]);
  const [changesLoadedFor, setChangesLoadedFor] = useState<string | null>(null);
  const [changesLoadedForToken, setChangesLoadedForToken] = useState<OpenWorkshopDetail | DirectDiffRequest | null>(null);
  const [directDiff, setDirectDiff] = useState<DirectDiffRequest | null>(null);
  const [changeRetry, setChangeRetry] = useState(0);
  const [refresh, setRefresh] = useState<{ nonce: number; paths: string[] }>({ nonce: 0, paths: [] });
  const [dirty, setDirty] = useState<string[]>([]);
  const [cursor, setCursor] = useState<{ line: number; column: number; language: string } | null>(null);
  const [quick, setQuick] = useState<"files" | "text" | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [rootEl, rootRef] = useState<HTMLDivElement | null>(null);
  const compact = useCompact(rootEl);
  const sideOwned = Boolean(inline && onSession);
  const compactRef = useRef(compact);
  compactRef.current = compact;
  useEffect(() => {
    if (compact) setLayout((l) => (l.left > 0 || l.rightOpen ? { ...l, left: 0, rightOpen: false } : l));
  }, [compact]);
  const editor = useRef<EditorHandle>(null);
  const restored = useRef<string | null>(null);
  const changeLoads = useRef(0);
  const directDiffNonce = useRef(0);
  const openedDiff = useRef<OpenWorkshopDetail | DirectDiffRequest | null>(null);
  const diffRetry = useRef<number | null>(null);
  const diffRetriedFor = useRef<OpenWorkshopDetail | DirectDiffRequest | null>(null);
  const pendingDiffSession = useRef<string | null>(null);
  const pendingDiffToken = useRef<OpenWorkshopDetail | DirectDiffRequest | null>(null);
  const currentRequest = useRef(request);
  currentRequest.current = request;
  const currentSession = useRef(session);
  currentSession.current = session;

  const say = useCallback((text: string) => setToast(text), []);
  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 4200);
    return () => window.clearTimeout(id);
  }, [toast]);

  const agentId = session?.agent_id ?? (typeof request === "object" ? request.agentId ?? null : null);
  const agent = agents.find((a) => a.id === agentId) ?? null;
  const requestedDiff = directDiff?.sessionId ?? diffSession(request);
  const requestedDiffToken = directDiff ?? request;
  pendingDiffSession.current = requestedDiff;
  pendingDiffToken.current = requestedDiffToken;

  useEffect(() => setDirectDiff(null), [request]);

  const requestedSessionId = typeof request === "string" ? request : request.sessionId ?? null;

  const reloadSession = useCallback(async (onChoices?: (sessions: SessionBrief[]) => void) => {
    const wantId = typeof request === "string" ? request : request.sessionId ?? null;
    const wantTask = typeof request === "object" ? request.taskId ?? null : null;
    const wantAgent = typeof request === "object" ? request.agentId ?? null : null;
    const list = await worldApi.sessions(wantAgent ?? undefined, wantId ?? undefined);
    if (wantId) return list.find((s) => s.id === wantId) ?? null;
    if (wantTask) return list.find((s) => s.task_id === wantTask && s.role === "task") ?? list.find((s) => s.task_id === wantTask) ?? null;
    const tasks = list.filter((s) => s.role === "task");
    const live = tasks.filter((s) => s.running);
    if (live.length > 1) {
      onChoices?.(live);
      return undefined;
    }
    return live[0] ?? tasks[0] ?? null;
  }, [request]);

  const refreshSelectedSession = useCallback(
    async (expectedId: string, keepSelection: boolean) => {
      const expectedRequest = request;
      const found = await reloadSession();
      if (!found || currentRequest.current !== expectedRequest || currentSession.current?.id !== expectedId || (keepSelection && found.id !== expectedId)) return;
      setSession(found);
    },
    [reloadSession, request],
  );

  useEffect(() => {
    let gone = false;
    if (!requestedSessionId && sessionFor !== null && sessionFor !== request) {
      setSession(null);
      setSessionFor(null);
      setInfo(null);
      setInfoFor(null);
    }
    setProblem(null);
    setChoices(null);
    reloadSession((next) => {
      if (!gone) setChoices(next);
    })
      .then((found) => {
        if (gone) return;
        if (found) {
          setSession(found);
          setSessionFor(request);
        } else if (found === null) {
          setProblem((p) => p ?? "That task has no session yet.");
        }
      })
      .catch(() => {
        if (gone) return;
        setProblem("Could not load the session.");
      });
    return () => {
      gone = true;
    };
  }, [reloadSession, requestedSessionId]);

  const sessionIsTarget = requestedSessionId ? session?.id === requestedSessionId : sessionFor === request;
  const key = session && sessionIsTarget ? sessionKeyFor(session) : null;

  useEffect(() => {
    changeLoads.current += 1;
    if (diffRetry.current !== null) window.clearTimeout(diffRetry.current);
    diffRetry.current = null;
    diffRetriedFor.current = null;
    setChanges([]);
    setChangesLoadedFor(null);
    setChangesLoadedForToken(null);
    return () => {
      if (diffRetry.current !== null) window.clearTimeout(diffRetry.current);
      diffRetry.current = null;
    };
  }, [session?.id]);

  useEffect(() => {
    if (!session || !key) {
      if (session && sessionIsTarget && !key) setProblem("This session has no folder.");
      return;
    }
    let gone = false;
    setChoices(null);
    setInfo(null);
    setInfoFor(null);
    wb.open(key, session.base_branch ?? null)
      .then((opened) => {
        if (gone || !opened) return;
        setInfo(opened);
        setInfoFor(session.id);
        if (restored.current !== session.id) {
          restored.current = session.id;
          const stored = readLayout(session.id);
          const initial = requestedDiff === session.id ? { ...stored, terminal: false } : stored;
          setLayout(compactRef.current ? { ...initial, left: 0, rightOpen: false } : initial);
        }
      })
      .catch((error: Error) => !gone && setProblem(error.message));
    return () => {
      gone = true;
    };
  }, [session?.id, key]);

  useEffect(() => {
    if (!session || restored.current !== session.id) return;
    try {
      window.localStorage.setItem(storageKey(session.id), JSON.stringify(layout));
    } catch {}
  }, [layout, session]);

  const wkey = sessionIsTarget && infoFor === session?.id ? info?.key ?? null : null;
  const loadChanges = useCallback(async () => {
    if (!wkey) return;
    const load = ++changeLoads.current;
    const sessionId = session?.id ?? null;
    const loadToken = pendingDiffSession.current === sessionId ? pendingDiffToken.current : null;
    if (diffRetry.current !== null) window.clearTimeout(diffRetry.current);
    diffRetry.current = null;
    try {
      const result = await wb.changes(wkey, info?.base ?? null);
      if (load !== changeLoads.current) return;
      setChanges(result.files);
      setChangesLoadedFor(sessionId);
      setChangesLoadedForToken(loadToken);
    } catch {
      if (load !== changeLoads.current) return;
      setChanges([]);
      setChangesLoadedFor(sessionId);
      setChangesLoadedForToken(loadToken);
      const retrySession = sessionId;
      const retryToken = loadToken;
      if (retrySession === sessionId && retryToken && openedDiff.current !== retryToken && diffRetriedFor.current !== retryToken && diffRetry.current === null) {
        diffRetry.current = window.setTimeout(() => {
          diffRetry.current = null;
          if (changeLoads.current !== load || pendingDiffSession.current !== retrySession || pendingDiffToken.current !== retryToken) return;
          diffRetriedFor.current = retryToken;
          setChangeRetry((value) => value + 1);
        }, 400);
      }
    }
  }, [wkey, info?.base, session?.id]);

  useEffect(() => {
    void loadChanges();
  }, [loadChanges, changeRetry, directDiff]);

  useEffect(() => {
    const sessionId = session?.id;
    if (!wkey || !sessionId) return;
    let active = true;
    let timer: number | null = null;
    void wb
      .watch(wkey, (paths) => {
        if (!active) return;
        setRefresh((prev) => ({ nonce: prev.nonce + 1, paths }));
        if (timer !== null) window.clearTimeout(timer);
        timer = window.setTimeout(() => {
          if (active) void loadChanges();
        }, 250);
      })
      .catch(() => {});
    return () => {
      active = false;
      if (timer !== null) window.clearTimeout(timer);
      void wb.unwatch(wkey).catch(() => {});
    };
  }, [wkey, loadChanges]);

  useEffect(() => {
    const onEvent = (event: Event) => {
      const detail = (event as CustomEvent<{ type: string; agent_id?: string | null }>).detail;
      if (!session || detail.agent_id !== session.agent_id) return;
      if (/^(run|session|review|task)\./.test(detail.type)) {
        void refreshSelectedSession(session.id, true);
        void loadChanges();
      }
    };
    window.addEventListener("world-event", onEvent);
    return () => window.removeEventListener("world-event", onEvent);
  }, [session, refreshSelectedSession, loadChanges]);

  const patch = useCallback((next: Partial<Layout> | ((l: Layout) => Partial<Layout>)) => {
    setLayout((l) => ({ ...l, ...(typeof next === "function" ? next(l) : next) }));
  }, []);

  const terminalReader = useRef<TerminalReader | null>(null);
  const [typeRequest, setTypeRequest] = useState<{ id: number; command: string; shell?: string | null } | null>(null);
  const terminalTarget = useMemo(
    () => ({
      where: "the folder terminal",
      type: (command: string, shell?: string | null) => {
        patch({ terminal: true });
        setTypeRequest({ id: Date.now(), command, shell: shell ?? null });
      },
    }),
    [patch],
  );
  const terminalAttach = useMemo(
    () => ({ on: "Sends your folder terminal selection, or its last lines", off: "Terminal not sent", read: () => terminalReader.current?.() ?? null }),
    [],
  );
  const requestTaken = useCallback((id: number) => setTypeRequest((current) => (current?.id === id ? null : current)), []);
  const quoteToAgent = useCallback(
    (quote: MessageQuote) => {
      if (!agentId) return;
      patch({ pane: "agent", rightOpen: true });
      sendQuote(`agent:${agentId}`, quote);
    },
    [agentId, patch],
  );

  const [extras, setExtras] = useState<SessionBrief[]>([]);
  const [adding, setAdding] = useState(false);
  const [addingFor, setAddingFor] = useState<string | null>(null);
  const folderId = session?.role === "direct" && session.working_dir?.startsWith("folders/") ? session.working_dir.slice("folders/".length) : null;
  const extraIds = layout.extra.join(",");
  const loadExtras = useCallback(async () => {
    const ids = extraIds ? extraIds.split(",") : [];
    if (!ids.length) {
      setExtras([]);
      return;
    }
    try {
      const list = await worldApi.sessions();
      const found = ids.map((id) => list.find((s) => s.id === id)).filter((s): s is SessionBrief => !!s && s.status !== "archived");
      setExtras(found);
      if (found.length !== ids.length) patch((l) => ({ extra: l.extra.filter((id) => found.some((s) => s.id === id)) }));
    } catch {}
  }, [extraIds, patch]);
  useEffect(() => {
    void loadExtras();
  }, [loadExtras]);
  const extraAgents = useMemo(() => new Set(extras.map((s) => s.agent_id)), [extras]);
  const extraEvent = useCallback(
    (e: WorldEvent) => !!e.agent_id && extraAgents.has(e.agent_id) && ["run.started", "run.completed", "run.failed", "run.timed_out"].includes(e.type),
    [extraAgents],
  );
  const reloadExtras = useCallback(() => void loadExtras(), [loadExtras]);
  useWorldRefresh(reloadExtras, extraEvent);
  const helpers = useMemo(
    () => (agent?.owner_user_id ? agents.filter((a) => a.owner_user_id === agent.owner_user_id) : []),
    [agents, agent],
  );
  const addTab = async (helper: WorldAgent) => {
    if (!folderId || addingFor) return;
    setAddingFor(helper.id);
    try {
      const made = await worldApi.startDirect(helper.id, { folder_id: folderId, folder_name: session?.title ?? undefined });
      const list = await worldApi.sessions(helper.id);
      const brief = list.find((s) => s.id === made.session_id);
      const insertAt = layout.pane === "executor" ? 0 : layout.extra.includes(layout.pane) ? layout.extra.indexOf(layout.pane) + 1 : layout.extra.length;
      if (brief) {
        setExtras((prev) => {
          const next = [...prev];
          next.splice(Math.min(insertAt, next.length), 0, brief);
          return next;
        });
      }
      patch((l) => {
        const at = l.pane === "executor" ? 0 : l.extra.includes(l.pane) ? l.extra.indexOf(l.pane) + 1 : l.extra.length;
        const extra = [...l.extra];
        extra.splice(at, 0, made.session_id);
        return { extra, pane: made.session_id, rightOpen: true };
      });
      setAdding(false);
    } catch (error) {
      say(error instanceof Error ? error.message : "Could not add that agent.");
    } finally {
      setAddingFor(null);
    }
  };
  const closeTab = (id: string) => patch((l) => ({ extra: l.extra.filter((x) => x !== id), pane: l.pane === id ? "executor" : l.pane }));
  const tabLabel = (s: SessionBrief) => {
    const name = agents.find((a) => a.id === s.agent_id)?.name ?? "Agent";
    const same = [session, ...extras].filter((x): x is SessionBrief => !!x && x.agent_id === s.agent_id);
    return same.length > 1 ? `${name} ${same.findIndex((x) => x.id === s.id) + 1}` : name;
  };

  const openFile = useCallback(
    (path: string, mode?: TabMode) => {
      const targetMode = mode ?? (fileMediaKind(path) ? "preview" : "code");
      patch((l) => {
        const exists = l.tabs.find((t) => t.path === path);
        let tabs: typeof l.tabs;
        if (exists) {
          tabs = l.tabs.map((t) => (t.path === path ? { ...t, mode: mode ?? t.mode } : t));
        } else {
          const at = l.tabs.findIndex((t) => t.path === l.active);
          tabs = [...l.tabs];
          tabs.splice(at < 0 ? tabs.length : at + 1, 0, { path, mode: targetMode });
        }
        return { tabs, active: path, ...(compact ? { left: 0, rightOpen: false } : {}) };
      });
    },
    [patch, compact],
  );

  const openChange = useCallback((change: WbChange) => openFile(change.path, "diff"), [openFile]);

  useEffect(() => {
    if (!requestedDiff || session?.id !== requestedDiff || changesLoadedFor !== requestedDiff || changesLoadedForToken !== requestedDiffToken || openedDiff.current === requestedDiffToken || !changes[0]) return;
    openedDiff.current = requestedDiffToken;
    if (typeof request === "string") {
      const consumed = consumeDiffHref(window.location.href, requestedDiff);
      if (consumed) window.history.replaceState(null, "", consumed);
    }
    openChange(changes[0]);
  }, [changes, changesLoadedFor, changesLoadedForToken, openChange, request, requestedDiff, requestedDiffToken, session?.id]);

  useEffect(() => {
    if (!session || !info || !wkey) return;
    setOpenWorkshop({
      sessionId: session.id,
      agentId: session.agent_id,
      runnerId: agent?.runner_id ?? null,
      root: info.root,
      openDiff: () => setDirectDiff({ sessionId: session.id, nonce: ++directDiffNonce.current }),
    });
    return () => setOpenWorkshop(null);
  }, [session, info, wkey, agent?.runner_id]);

  useEffect(() => {
    if (!info || !wkey || typeof request !== "object" || !request.file) return;
    const wanted = typeof request === "object" ? request.sessionId : null;
    if (wanted && session && wanted !== session.id) return;
    const file = request.file;
    const line = request.line ?? null;
    openFile(file);
    const reveal = line ? window.setTimeout(() => editor.current?.reveal(file, line, 1), 120) : null;
    return () => {
      if (reveal !== null) window.clearTimeout(reveal);
    };
  }, [request, info, wkey, session, openFile]);

  const step = useCallback(
    (direction: 1 | -1) => {
      if (!changes.length) return;
      const at = changes.findIndex((c) => c.path === layout.active);
      const next = at < 0 ? (direction === 1 ? 0 : changes.length - 1) : (at + direction + changes.length) % changes.length;
      openChange(changes[next]);
    },
    [changes, layout.active, openChange],
  );

  const attemptClose = useCallback(async () => {
    const unsaved = editor.current?.dirtyPaths() ?? [];
    if (unsaved.length && !(await confirmAction(`${unsaved.length} file${unsaved.length === 1 ? " has" : "s have"} unsaved changes. Leave this folder anyway?`, { action: "Leave", danger: true }))) return false;
    onClose();
    return true;
  }, [onClose]);

  useLayoutEffect(() => {
    closeRequest.current = attemptClose;
    return () => {
      closeRequest.current = null;
    };
  }, [closeRequest, attemptClose]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const mod = event.metaKey || event.ctrlKey;
      const k = event.key.toLowerCase();
      if (mod && !event.shiftKey && k === "p") {
        event.preventDefault();
        event.stopPropagation();
        if (wkey) setQuick("files");
        return;
      }
      if (mod && event.shiftKey && k === "f") {
        event.preventDefault();
        event.stopPropagation();
        if (wkey) setQuick("text");
        return;
      }
      if (mod && k === "s") {
        if ((event.target as HTMLElement | null)?.closest?.(".cm-editor")) return;
        event.preventDefault();
        editor.current?.saveActive();
        return;
      }
      if ((mod && k === "j") || (event.ctrlKey && event.key === "`")) {
        event.preventDefault();
        event.stopPropagation();
        patch((l) => ({ terminal: !l.terminal }));
        return;
      }
      if (mod && k === "b") {
        event.preventDefault();
        event.stopPropagation();
        patch((l) => ({ left: l.left > 0 ? 0 : 260 }));
        return;
      }
      if (mod && /^[1-9]$/.test(event.key)) {
        event.stopPropagation();
        return;
      }
      if (quick) return;
      const bracket = event.code === "BracketRight" || event.key === "]" ? 1 : event.code === "BracketLeft" || event.key === "[" ? -1 : 0;
      if (bracket && !mod && (event.altKey || (!event.shiftKey && !typingIn(event.target)))) {
        event.preventDefault();
        step(bracket);
        return;
      }
      if (event.key === "Escape" && !typingIn(event.target)) {
        event.preventDefault();
        event.stopPropagation();
        attemptClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [wkey, quick, step, attemptClose, patch]);

  const liveJobs = (agent?.jobs ?? []).filter((job) => job.session_id === session?.id);
  const live = !!session?.running || liveJobs.length > 0;
  const dirtyCount = dirty.length;

  const chromeBtn = "grid size-8 shrink-0 place-items-center rounded-md text-w-term-dim transition-colors duration-150 hover:bg-w-term-raise hover:text-w-term-text touch:size-10";
  const header = (
    <div className="flex h-12 shrink-0 items-center gap-1 border-b border-w-term-line bg-w-term-bar px-2 text-w-term-text">
      {inline ? (
        <button type="button" aria-label="Back to folders" onClick={attemptClose} className={chromeBtn}>
          <ArrowLeft size={15} weight="bold" />
        </button>
      ) : (
        <span className="grid size-8 shrink-0 place-items-center text-w-term-cursor">
          <FolderOpen size={15} weight="bold" />
        </span>
      )}
      {!inline && <span className={cn(PIXEL, "hidden shrink-0 text-w-md sm:inline")}>Folders</span>}
      {session && (
        <span className="ml-1 flex min-w-0 items-center gap-1.5 text-w-sm">
          {agent && <AgentFace agent={agent} size={18} />}
          <span className="min-w-0 truncate font-semibold text-w-term-text">{sessionTitle(session, agent?.name)}</span>
          {agent && <span className="hidden shrink-0 truncate text-w-term-dim @lg/bench:inline">{agent.name}</span>}
        </span>
      )}
      <span className="flex-1" />
      {wkey && (
        <button type="button" onClick={() => setQuick("files")} className="mr-1 hidden h-8 min-w-0 items-center gap-2 rounded-md border border-w-term-line bg-w-term-bg/60 px-2.5 text-w-xs text-w-term-dim transition-colors hover:border-w-term-dim hover:text-w-term-text @2xl/bench:flex">
          <MagnifyingGlass size={12} weight="bold" className="shrink-0" />
          <span className="truncate">Go to file</span>
          <kbd className="ml-3 shrink-0 font-mono text-w-3xs">⌘P</kbd>
        </button>
      )}
      <span aria-hidden className="mx-0.5 hidden h-4 w-px bg-w-term-line @2xl/bench:block" />
      <button type="button" title="Explorer (Cmd B)" aria-label="Toggle explorer" aria-pressed={layout.left > 0} onClick={() => patch((l) => ({ left: l.left > 0 ? 0 : 260, ...(compact ? { rightOpen: false } : {}) }))} className={cn(chromeBtn, layout.left > 0 && "text-w-term-text")}>
        <SidebarSimple size={15} weight={layout.left > 0 ? "fill" : "bold"} />
      </button>
      <button type="button" aria-label="Toggle terminal" aria-pressed={layout.terminal} onClick={() => patch((l) => ({ terminal: !l.terminal }))} className={cn(chromeBtn, layout.terminal && "text-w-term-text")}>
        <TerminalWindow size={15} weight={layout.terminal ? "fill" : "bold"} />
      </button>
      {sideOwned ? (
        <button type="button" aria-label={sessionShown ? "Hide this session's chat" : "Chat with this session"} aria-pressed={sessionShown} disabled={!session} onClick={() => session && onSession?.(session.id, session.agent_id ?? null, sessionTitle(session, agent?.name), !sessionShown)} className={cn(chromeBtn, sessionShown && "text-w-term-text")}>
          <Robot size={15} weight={sessionShown ? "fill" : "bold"} />
        </button>
      ) : (
        <button type="button" aria-label="Toggle agent panel" aria-pressed={layout.rightOpen} onClick={() => patch((l) => ({ rightOpen: !l.rightOpen, ...(compact ? { left: 0 } : {}) }))} className={cn(chromeBtn, layout.rightOpen && "text-w-term-text")}>
          <Robot size={15} weight={layout.rightOpen ? "fill" : "bold"} />
        </button>
      )}
      {!inline && (
        <button type="button" aria-label="Close folder" onClick={attemptClose} className={chromeBtn}>
          <X size={14} weight="bold" />
        </button>
      )}
    </div>
  );

  if (choices && !session) {
    return (
      <div ref={rootRef} role={inline ? "region" : "dialog"} aria-modal={inline ? undefined : true} aria-label="Folder" style={inline ? undefined : frameStyle} className={cn("flex flex-col bg-w-term-bg", frameClass)}>
        {header}
        <Picker
          sessions={choices}
          agentName={agent?.name ?? "This agent"}
          onPick={(s) => {
            setChoices(null);
            setSession(s);
            setSessionFor(request);
          }}
          onClose={onClose}
        />
      </div>
    );
  }

  if (problem || !info || !wkey || !session) {
    return (
      <div ref={rootRef} role={inline ? "region" : "dialog"} aria-modal={inline ? undefined : true} aria-label="Folder" style={inline ? undefined : frameStyle} className={cn("flex flex-col bg-w-term-bg", frameClass)}>
        {header}
        <div className="grid flex-1 place-items-center p-6 text-center">
          <div className="max-w-md text-w-term-dim">
            {problem ? (
              <p className="text-w-lg font-semibold tracking-[-0.01em] text-w-term-text">The folder could not open</p>
            ) : (
              <Shimmer className="text-w-sm">Opening folder</Shimmer>
            )}
            {problem && <p className="mt-1.5 text-w-sm leading-relaxed">{problem}</p>}
            {problem && /not on this Mac/i.test(problem) && (
              <p className="mt-2 text-w-xs">Folders open files on this Mac. Tasks that ran in the cloud or on another device are not here.</p>
            )}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div ref={rootRef} role={inline ? "region" : "dialog"} aria-modal={inline ? undefined : true} aria-label="Folder" style={inline ? undefined : frameStyle} className={cn("flex flex-col bg-w-term-bg text-w-term-text", frameClass)}>
      {header}
      {live && (
        <div className="flex shrink-0 items-center gap-2 border-b border-w-term-cursor/40 bg-w-term-cursor/10 px-3 py-1 text-w-xs text-w-term-cursor">
          <span className="min-w-0 flex-1 truncate">
            {agent?.name ?? "The agent"} is working here right now{liveJobs[0]?.activity ? `: ${liveJobs[0].activity}` : ""}. Saves only check the file you opened, so watch for changes on disk.
          </span>
        </div>
      )}
      <div className="relative flex min-h-0 flex-1">
        {compact && (layout.left > 0 || (layout.rightOpen && !sideOwned)) && (
          <button type="button" aria-label="Close panel" onClick={() => patch({ left: 0, rightOpen: false })} className="absolute inset-0 z-20 bg-black/40" />
        )}
        {layout.left > 0 && (
          <>
            <div style={compact ? undefined : { width: layout.left }} className={cn(compact ? "absolute inset-y-0 left-0 z-30 w-[min(20rem,85vw)] shadow-[8px_0_24px_-18px_rgb(var(--w-ink)/0.7)]" : "min-w-40 shrink-0")}>
              <FileTree
                key={session.id}
                sessionKey={wkey}
                rootEntries={info.root_entries}
                changes={changes}
                changesReady={changesLoadedFor === session.id}
                active={layout.active}
                refresh={refresh}
                expanded={layout.expanded}
                onExpandedChange={(expanded) => patch({ expanded })}
                onOpen={(path) => openFile(path)}
                onOpenChange={openChange}
                onRenamed={(from, to) =>
                  patch((l) => ({
                    tabs: l.tabs.map((t) => (t.path === from || t.path.startsWith(`${from}/`) ? { ...t, path: to + t.path.slice(from.length) } : t)),
                    active: l.active && (l.active === from || l.active.startsWith(`${from}/`)) ? to + l.active.slice(from.length) : l.active,
                  }))
                }
                onDeleted={(path) =>
                  patch((l) => {
                    const tabs = l.tabs.filter((t) => t.path !== path && !t.path.startsWith(`${path}/`));
                    return { tabs, active: tabs.some((t) => t.path === l.active) ? l.active : tabs[tabs.length - 1]?.path ?? null };
                  })
                }
                onError={say}
              />
            </div>
            {!compact && <Resizer axis="x" onDrag={(d) => patch((l) => ({ left: Math.max(160, Math.min(560, l.left + d)) }))} />}
          </>
        )}
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="min-h-0 flex-1">
            <EditorPane
              key={session.id}
              ref={editor}
              sessionKey={wkey}
              base={info.base}
              tabs={layout.tabs}
              active={layout.active}
              changes={changes}
              changesReady={changesLoadedFor === session.id}
              refresh={refresh}
              split={layout.split}
              onSplitChange={(split) => patch({ split })}
              onActivate={(active) => patch({ active })}
              onClose={(path) =>
                patch((l) => {
                  const at = l.tabs.findIndex((t) => t.path === path);
                  const tabs = l.tabs.filter((t) => t.path !== path);
                  return { tabs, active: l.active === path ? tabs[Math.min(at, tabs.length - 1)]?.path ?? null : l.active };
                })
              }
              onModeChange={(path, mode) => openFile(path, mode)}
              onCursor={setCursor}
              onDirtyChange={setDirty}
              onSaved={() => {
                say("Saved.");
                void loadChanges();
              }}
              onError={say}
            />
          </div>
          {layout.terminal && (
            <>
              <Resizer axis="y" onDrag={(d) => patch((l) => ({ bottom: Math.max(120, Math.min(window.innerHeight - 220, l.bottom - d)) }))} />
              <div style={{ height: layout.bottom }} className="shrink-0">
                <TerminalPane
                  sessionKey={wkey}
                  meId={meId}
                  readerRef={terminalReader}
                  request={typeRequest}
                  onRequestTaken={requestTaken}
                  onQuote={agent ? quoteToAgent : undefined}
                  onHide={() => patch({ terminal: false })}
                  onError={say}
                />
              </div>
            </>
          )}
        </div>
        {layout.rightOpen && !sideOwned && (
          <>
            {!compact && <Resizer axis="x" onDrag={(d) => patch((l) => ({ right: Math.max(300, Math.min(maxRight(), l.right - d)) }))} />}
            <div
              style={compact ? undefined : { width: layout.right }}
              className={cn(
                "flex flex-col border-l border-w-line bg-w-paper text-w-text",
                compact ? "absolute inset-y-0 right-0 z-30 w-[min(26rem,92vw)] shadow-[-8px_0_24px_-18px_rgb(var(--w-ink)/0.7)]" : "min-w-[18rem] shrink-0",
              )}
            >
              <div className={cn(PANE_TAB_STRIP, "relative overflow-visible")}>
                <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto py-1 scrollbar-none">
                  {["executor", ...extras.map((s) => s.id), "agent"].map((pane) => {
                    const extra = extras.find((s) => s.id === pane);
                    const label = extra
                      ? tabLabel(extra)
                      : pane === "executor"
                        ? session.role === "direct"
                          ? extras.length
                            ? tabLabel(session)
                            : "Chat"
                          : "Executor"
                        : session.role === "direct" && extras.length
                          ? "Main mind"
                          : agent?.name ?? "Agent";
                    return (
                      <span
                        key={pane}
                        className={cn("relative isolate flex h-7 max-w-44 shrink-0 items-center overflow-hidden rounded-md text-w-xs font-semibold", layout.pane === pane ? "text-w-strong" : "text-w-text2 hover:bg-w-card/60")}
                      >
                        {layout.pane === pane && <span aria-hidden className="absolute inset-0 -z-10 rounded-md border-2 border-w-ink bg-w-card shadow-[0_2px_0_rgb(var(--w-ink))]" />}
                        <button type="button" role="tab" aria-selected={layout.pane === pane} onClick={() => patch({ pane })} className={cn("flex h-full min-w-0 flex-1 items-center gap-1.5 overflow-hidden", extra ? "pl-2.5 pr-1" : "px-2.5")}>
                          {pane === "agent" && agent ? <AgentFace agent={agent} size={14} /> : <FolderSimple size={12} weight={layout.pane === pane ? "fill" : "bold"} className="shrink-0" />}
                          <span className="truncate">{extra?.running ? <Shimmer>{label}</Shimmer> : label}</span>
                        </button>
                        {extra && (
                          <button type="button" aria-label={`Close ${label}`} onClick={() => closeTab(extra.id)} className="mr-1.5 grid h-5 w-5 shrink-0 place-items-center rounded text-w-muted hover:bg-w-paper hover:text-w-text touch:h-7 touch:w-7">
                            <X size={10} weight="bold" />
                          </button>
                        )}
                      </span>
                    );
                  })}
                </div>
                {folderId && (
                  <button
                    type="button"
                    aria-label="Add an agent to this folder"
                    title="Add an agent, or another session of one, to this folder"
                    aria-expanded={adding}
                    onClick={() => setAdding((a) => !a)}
                    className={cn("grid h-7 w-7 shrink-0 place-items-center rounded-md hover:bg-w-card hover:text-w-strong", adding ? "bg-w-card text-w-strong" : "text-w-text2")}
                  >
                    <Plus size={12} weight="bold" />
                  </button>
                )}
                {adding && folderId && (
                  <div className="absolute right-2 top-full z-40 mt-1 w-64 rounded-lg border-2 border-w-ink bg-w-paper p-1.5 text-w-text shadow-[0_3px_0_rgb(var(--w-ink)),0_16px_32px_-22px_rgb(var(--w-ink)/0.5)]">
                    <p className="px-2 pb-1 pt-0.5 text-w-2xs text-w-muted">Each pick opens a new session in {session.title ?? "this folder"}.</p>
                    {helpers.length === 0 ? (
                      <p className="px-2 py-1.5 text-w-xs text-w-muted">No agents to add yet.</p>
                    ) : (
                      <ul>
                        {helpers.map((a) => (
                          <li key={a.id}>
                            <button
                              type="button"
                              disabled={!!addingFor}
                              onClick={() => void addTab(a)}
                              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-w-xs hover:bg-w-sand disabled:opacity-60"
                            >
                              <AgentFace agent={a} size={16} />
                              <span className="min-w-0 flex-1 truncate">{a.name}</span>
                              {addingFor === a.id ? <Shimmer className="text-w-2xs">opening</Shimmer> : <span className="truncate text-w-2xs text-w-muted">{a.id === agent?.id || extraAgents.has(a.id) ? "new session" : a.model}</span>}
                            </button>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                )}
              </div>
              <button
                type="button"
                onClick={() => changes[0] && openChange(changes[0])}
                disabled={!changes.length}
                className="flex h-9 shrink-0 items-center gap-2 border-b border-w-line px-3 text-left text-w-xs text-w-text hover:bg-w-sand disabled:cursor-default disabled:hover:bg-transparent"
              >
                <span className="font-semibold">
                  {changes.length} {changes.length === 1 ? "file" : "files"} changed
                </span>
                <span className="flex min-w-0 flex-1 gap-1 overflow-hidden">
                  {(["M", "A", "U", "D", "R"] as const).map((s) => {
                    const n = changes.filter((c) => c.status === s).length;
                    return n ? (
                      <span key={s} className={cn("font-mono text-w-2xs font-semibold", s === "A" || s === "U" ? "text-w-ok" : s === "D" ? "text-w-danger" : "text-w-warn")}>
                        {n}
                        {s}
                      </span>
                    ) : null;
                  })}
                </span>
                {changes.length > 0 && <span className="rounded-md border border-w-line2 bg-w-lemon px-1.5 py-px text-w-2xs font-semibold text-w-strong">Review</span>}
              </button>
              <div className="min-h-0 flex-1 overflow-hidden bg-w-paper text-w-text">
                {layout.pane === "executor" ? (
                  <SessionDetail
                    key={session.id}
                    session={session}
                    agents={agents}
                    onSessionRefresh={() => void refreshSelectedSession(session.id, false)}
                    onOpenAgent={onOpenAgent}
                    workshop={false}
                  />
                ) : extras.some((s) => s.id === layout.pane) ? (
                  <SessionDetail
                    key={layout.pane}
                    session={extras.find((s) => s.id === layout.pane)!}
                    agents={agents}
                    onSessionRefresh={reloadExtras}
                    onOpenAgent={onOpenAgent}
                    workshop={false}
                  />
                ) : layout.pane !== "agent" ? (
                  <p className="p-4 text-w-sm text-w-muted">This session is closed.</p>
                ) : agent ? (
                  <div className="h-full overflow-hidden">
                    <TerminalTargetContext.Provider value={terminalTarget}>{renderAgent(agent, terminalAttach)}</TerminalTargetContext.Provider>
                  </div>
                ) : (
                  <p className="p-4 text-w-sm text-w-muted">This agent is not visible to you.</p>
                )}
              </div>
            </div>
          </>
        )}
      </div>
      <div className="flex h-6 shrink-0 items-center gap-4 overflow-hidden whitespace-nowrap border-t border-w-term-line bg-w-term-bar px-3 text-w-2xs text-w-term-dim">
        {info.branch && (
          <span className="flex items-center gap-1 text-w-term-text">
            <GitBranch size={11} weight="bold" />
            {info.branch}
            {info.base && <span className="text-w-term-dim">→ {info.base}</span>}
          </span>
        )}
        <span className="hidden sm:inline">{info.name}</span>
        {dirtyCount > 0 && <span className="text-w-term-cursor">{dirtyCount} unsaved</span>}
        <span className="flex-1" />
        {toast && <span className="text-w-term-text">{toast}</span>}
        {cursor && (
          <>
            <span>
              Ln {cursor.line}, Col {cursor.column}
            </span>
            <span>UTF-8</span>
            <span>{cursor.language}</span>
          </>
        )}
      </div>
      {quick && (
        <QuickOpen
          sessionKey={wkey}
          mode={quick}
          onMode={setQuick}
          onClose={() => setQuick(null)}
          onPick={(path, line, column) => {
            setQuick(null);
            openFile(path);
            if (line) editor.current?.reveal(path, line, column ?? 1);
          }}
        />
      )}
    </div>
  );
}
