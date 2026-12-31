"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowLeft, ClockCounterClockwise, Desktop, FolderOpen, FolderPlus, Info, Plus, Trash, UsersThree, WifiSlash } from "@phosphor-icons/react";
import { escapeTaken } from "@/lib/escape";
import { cn } from "@/lib/utils";
import { desktopApi, isDesktopApp, type SharedFolder } from "@/lib/desktop";
import { matchesQuery, worldApi, type RunnerView, type SessionBrief, type WorldAgent } from "@/lib/world";
import { BAR_SEARCH, BTN_GHOST, BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, FOCUS, INPUT, ITEM_CARD, SIDEBAR, SIDEBAR_BAR, WINDOW, VIEW_BAR } from "./styles";
import { FilterField } from "./filter-field";
import Glide from "./glide";
import { AgentFace } from "./channel-ui";
import { WSelect, TextArea } from "./controls";
import { requestWorkshop, workbenchSupport, type PickedFolder } from "./workbench/bridge";
import { Shimmer } from "./work-ui";
import { EmptyStage, EmptyState, ListEmpty, Loaded, SidebarEdgeToggle, WindowHeader } from "./settings-shell";
import { PaneResizer, usePaneWidth } from "./pane-resizer";


function StepTitle({ step, title, description }: { step?: number; title: string; description?: string }) {
  return (
    <div className="mb-3 flex items-start gap-3">
      {step !== undefined && (
        <span className="mt-px grid size-5 shrink-0 place-items-center rounded-md bg-w-sand text-w-2xs font-semibold tabular-nums text-w-text2">{step}</span>
      )}
      <div className="min-w-0">
        <h3 className="text-w-base font-semibold text-w-strong">{title}</h3>
        {description && <p className="mt-0.5 text-w-sm text-w-muted">{description}</p>}
      </div>
    </div>
  );
}
import { runtimeName } from "@/lib/model-names";

const LAST_KEY = "world.folderWorkshop";

interface Last {
  agent?: string;
  folder?: string;
}

function readLast(): Last {
  try {
    return JSON.parse(window.localStorage.getItem(LAST_KEY) ?? "{}") as Last;
  } catch {
    return {};
  }
}

function saveLast(last: Last) {
  try {
    window.localStorage.setItem(LAST_KEY, JSON.stringify(last));
  } catch {}
}

function isT3Device(runner: RunnerView | undefined): boolean {
  return !!runner && runner.platform === "t3code";
}

function onMac(runner: RunnerView | undefined): boolean {
  return !!runner && (runner.platform === "macos" || runner.capabilities?.platform === "macos");
}


interface PlacedFolder extends SharedFolder {
  runner: RunnerView;
  projectId?: string;
  remotePath?: string;
  picked?: boolean;
}

function runnerFolders(runner: RunnerView | undefined): (SharedFolder & { projectId?: string; remotePath?: string })[] {
  if (!runner) return [];
  if (isT3Device(runner)) {
    const projects = runner.capabilities?.projects;
    if (!Array.isArray(projects)) return [];
    return (projects as { id?: unknown; name?: unknown; cwd?: unknown }[])
      .filter((p) => typeof p?.id === "string" && typeof p?.cwd === "string")
      .map((p) => ({
        id: `t3:${runner.id}:${p.id as string}`,
        name: typeof p.name === "string" && p.name.trim() ? p.name : (p.cwd as string).split("/").filter(Boolean).pop() ?? (p.id as string),
        path: p.cwd as string,
        projectId: p.id as string,
      }));
  }
  const list = runner.capabilities?.folders;
  return Array.isArray(list) ? (list as SharedFolder[]).filter((f) => typeof f?.id === "string") : [];
}
function ago(iso: string): string {
  const mins = Math.max(0, Math.round((Date.now() - new Date(iso).getTime()) / 60000));
  if (mins < 60) return mins <= 1 ? "just now" : `${mins} min ago`;
  const hours = Math.round(mins / 60);
  return hours < 24 ? `${hours} h ago` : `${Math.round(hours / 24)} d ago`;
}

const workshopCache: {
  runners: RunnerView[] | null;
  local: { runner: string | null; folders: SharedFolder[] } | null;
  localKnown: boolean;
  recent: SessionBrief[] | null;
} = { runners: null, local: null, localKnown: false, recent: null };

export function FolderWorkshop({
  agents,
  meId,
  onClose,
  onHistory,
  startNew = false,
}: {
  agents: WorldAgent[];
  meId: string | null;
  onClose: () => void;
  onHistory: () => void;
  startNew?: boolean;
}) {
  const [mode, setMode] = useState<"home" | "new">(startNew ? "new" : "home");
  const [runners, setRunners] = useState<RunnerView[] | null>(() => workshopCache.runners);
  const [local, setLocal] = useState<{ runner: string | null; folders: SharedFolder[] } | null>(() => workshopCache.local);
  const [localKnown, setLocalKnown] = useState(() => workshopCache.localKnown);
  const [recent, setRecent] = useState<SessionBrief[] | null>(() => workshopCache.recent);
  const [agentId, setAgentId] = useState<string | null>(() => {
    const own = agents.filter((a) => !meId || a.owner_user_id === meId);
    if (own.length === 0) return null;
    const last = readLast();
    return own.find((a) => a.id === last.agent)?.id ?? own.find((a) => a.is_main)?.id ?? own[0].id;
  });
  const [folderId, setFolderId] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [needsUpdate, setNeedsUpdate] = useState(false);
  const [filter, setFilter] = useState("");
  const sessionsPane = usePaneWidth("folders.sessions", 18, 13, 34);
  const [sidebarHidden, setSidebarHidden] = useState(false);
  const [sidebarMoving, setSidebarMoving] = useState(false);
  const sidebarMoveTimer = useRef<number | null>(null);
  useEffect(() => {
    try {
      setSidebarHidden(window.localStorage.getItem("world.folders.sidebar") === "hidden");
    } catch {}
    return () => {
      if (sidebarMoveTimer.current !== null) window.clearTimeout(sidebarMoveTimer.current);
    };
  }, []);
  const toggleSidebar = () => {
    if (sidebarHidden) sessionsPane.set(null);
    setSidebarMoving(true);
    if (sidebarMoveTimer.current !== null) window.clearTimeout(sidebarMoveTimer.current);
    sidebarMoveTimer.current = window.setTimeout(() => setSidebarMoving(false), 360);
    setSidebarHidden((hidden) => {
      try {
        window.localStorage.setItem("world.folders.sidebar", hidden ? "shown" : "hidden");
      } catch {}
      return !hidden;
    });
  };
  const [added, setAdded] = useState<Record<string, PickedFolder[]>>({});
  const [dropped, setDropped] = useState<Set<string>>(() => new Set());
  const desktop = isDesktopApp();

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e)) return;
      if (mode === "new" && !startNew) setMode("home");
      else onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, mode, startNew]);

  const loadLocal = useCallback(async () => {
    const known = () => {
      workshopCache.localKnown = true;
      setLocalKnown(true);
    };
    if (!desktop) return known();
    try {
      const status = await desktopApi.status();
      if (!status.features?.includes("folders")) {
        setNeedsUpdate(true);
        return known();
      }
      const found = { runner: status.runner_id, folders: await desktopApi.folders() };
      workshopCache.local = found;
      setLocal(found);
    } catch {
      workshopCache.local = null;
      setLocal(null);
    }
    known();
  }, [desktop]);

  useEffect(() => {
    void worldApi
      .runners()
      .then((list) => {
        workshopCache.runners = list;
        setRunners(list);
      })
      .catch(() => setRunners((current) => current ?? []));
    void worldApi
      .sessions()
      .then((list) => {
        const found = list.filter((s) => s.role === "direct" && s.status !== "archived").slice(0, 40);
        workshopCache.recent = found;
        setRecent(found);
      })
      .catch(() => setRecent((current) => current ?? []));
    void loadLocal();
  }, [loadLocal]);

  const mine = useMemo(() => agents.filter((a) => !meId || a.owner_user_id === meId), [agents, meId]);
  const macs = useMemo(() => (runners ?? []).filter((r) => (onMac(r) || isT3Device(r)) && (!meId || r.owner_user_id === meId)), [runners, meId]);

  useEffect(() => {
    if (agentId || mine.length === 0) return;
    const last = readLast();
    setAgentId(mine.find((a) => a.id === last.agent)?.id ?? mine.find((a) => a.is_main)?.id ?? mine[0].id);
  }, [mine, agentId]);

  const agent = agents.find((a) => a.id === agentId);
  const folders = useMemo(() => {
    const seen = new Map<string, PlacedFolder>();
    for (const runner of macs) {
      const own = local && local.runner === runner.id ? local.folders : [];
      for (const f of own) {
        if (!seen.has(f.id) && !dropped.has(f.id)) seen.set(f.id, { ...f, runner });
      }
      for (const f of added[runner.id] ?? []) {
        if (!seen.has(f.id) && !dropped.has(f.id)) seen.set(f.id, { ...f, runner, picked: true });
      }
      for (const f of runnerFolders(runner)) {
        if (!seen.has(f.id) && !dropped.has(f.id)) seen.set(f.id, { ...f, runner });
      }
    }
    return [...seen.values()];
  }, [macs, local, dropped]);
  const folder = folders.find((f) => f.id === folderId);

  useEffect(() => {
    if (folderId && folders.some((f) => f.id === folderId)) return;
    const last = readLast();
    setFolderId(folders.find((f) => f.id === last.folder)?.id ?? folders[0]?.id ?? null);
  }, [folders, folderId]);

  const open = async (detail: { sessionId: string; agentId: string }) => {
    if ((await workbenchSupport()) !== "ready") {
      setProblem("Update the Loka app to open folders.");
      return;
    }
    requestWorkshop(detail);
  };

  const start = async () => {
    if (!agent || !folderId || !folder || busy) return;
    setBusy(true);
    setProblem(null);
    try {
      const isT3 = isT3Device(folder.runner);
      const made = await worldApi.startDirect(
        agent.id,
        isT3
          ? {
              runner_id: folder.runner.id,
              project_id: folder.projectId,
              remote_path: folder.remotePath,
              folder_name: folder.name,
              text: text.trim() || undefined,
            }
          : { folder_id: folderId, folder_name: folder.name, text: text.trim() || undefined },
      );
      saveLast({ agent: agent.id, folder: folderId });
      if (isT3) {
        onHistory();
      } else {
        await open({ sessionId: made.session_id, agentId: agent.id });
      }
    } catch (error) {
      setProblem(error instanceof Error ? error.message : "Could not start the session.");
    } finally {
      setBusy(false);
    }
  };

  const addFolder = async () => {
    setProblem(null);
    try {
      const added = await desktopApi.addFolder();
      await loadLocal();
      if (added) setFolderId(added.id);
    } catch (error) {
      setProblem(error instanceof Error ? error.message : String(error));
    }
  };

  const removeFolder = async (f: PlacedFolder) => {
    setProblem(null);
    try {
      if (isT3Device(f.runner)) {
        setAdded((current) => ({
          ...current,
          [f.runner.id]: (current[f.runner.id] ?? []).filter((item) => item.id !== f.id),
        }));
      } else {
        const left = await desktopApi.removeFolder(f.id);
        setLocal((current) => (current ? { ...current, folders: left } : current));
      }
      setDropped((current) => new Set(current).add(f.id));
      if (folderId === f.id) setFolderId(null);
    } catch (error) {
      setProblem(error instanceof Error ? error.message : String(error));
    }
  };

  const nameOf = (id: string) => agents.find((a) => a.id === id)?.name ?? "Agent";
  const ready = runners !== null && recent !== null && localKnown;
  const nativeAdd = desktop && !!local?.runner && macs.some((m) => m.id === local.runner) && !needsUpdate;

  const hasRecent = !!recent && recent.length > 0;
  const shownRecent = (recent ?? []).filter((s) => !filter.trim() || matchesQuery(filter, s.title, nameOf(s.agent_id)));
  const newButton = (
    <button type="button" onClick={() => setMode("new")} className={BTN_PRIMARY}>
      <Plus size={14} weight="bold" />
      New folder
    </button>
  );

  return (
    <div role="dialog" aria-modal="true" aria-label="Folders" className={cn(WINDOW, "@container pointer-events-auto relative flex h-full w-full flex-col overflow-hidden")}>
      <WindowHeader
        title="Folders"
        subtitle="Quick questions and edits in a folder on your Mac"
        onClose={onClose}
        className="group-data-tabs/app:hidden"
      />
      {recent === null ? (
        <Loaded ready={false} label="Opening Folders" className="flex-1">{null}</Loaded>
      ) : !hasRecent && mode === "home" ? (
        <EmptyStage className="animate-w-fade motion-reduce:animate-none">
          <EmptyState
            size="lg"
            icon={FolderOpen}
            title="Your folders will live here"
            description="Pick an agent and a folder on your Mac for quick questions and edits. No task, branch or review."
            action={newButton}
            docs={{ slug: "devices", label: "How folders work" }}
          />
        </EmptyStage>
      ) : (
        <div className="flex min-h-0 flex-1">
          {hasRecent && (
            <div className={cn("relative flex min-h-0 shrink-0", mode === "new" ? "hidden @2xl:flex" : "w-full @2xl:w-auto")}>
            <aside
              aria-label="Folder sessions"
              style={sessionsPane.style}
              className={cn(
                SIDEBAR,
                "flex min-h-0 w-full flex-col overflow-hidden",
                sidebarMoving && "transition-[width,opacity,padding,visibility] duration-300 ease-w-drawer motion-reduce:transition-none",
                sidebarHidden ? "@2xl:invisible @2xl:w-0! @2xl:border-r-0 @2xl:opacity-0" : cn("@2xl:border-r @2xl:border-w-line", sessionsPane.custom ? "@2xl:w-(--pane-w)" : "@2xl:w-72 @5xl:w-80"),
              )}
            >
              <div className={cn(SIDEBAR_BAR, "border-w-line @max-2xl:border-b @2xl:min-w-52")}>
                <span className="hidden min-w-0 items-center gap-2 text-w-sm font-semibold text-w-strong @2xl:inline-flex">
                  <span className="truncate">Recent folders</span>
                  <span className="inline-grid h-5 min-w-5 place-items-center rounded-[0.3rem] bg-w-paper px-1.5 text-w-3xs font-semibold tabular-nums text-w-text2 ring-1 ring-inset ring-w-line">
                    {shownRecent.length}
                  </span>
                </span>
                <FilterField value={filter} onChange={setFilter} placeholder="Search folders" className={cn(BAR_SEARCH, "flex-1 @2xl:hidden")} />
                <button type="button" onClick={() => setMode("new")} aria-label="New folder" title="New folder" className={cn(BTN_PRIMARY, "ml-auto w-8 shrink-0 px-0! touch:w-10 @lg:w-auto @lg:px-3! @2xl:hidden")}>
                  <Plus size={14} weight="bold" />
                  <span className="sr-only @lg:not-sr-only">New folder</span>
                </button>
              </div>
              <div className="relative min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable px-2 py-2 @2xl:min-w-52">
                <Glide hover=".folder-row" className="rounded-md bg-w-paper/70" />
                {shownRecent.length === 0 ? (
                  <ListEmpty search className="m-1">No folders match.</ListEmpty>
                ) : (
                  <ul className="space-y-px">
                    {shownRecent.map((s) => (
                      <li key={s.id}>
                        <button
                          type="button"
                          onClick={() => void open({ sessionId: s.id, agentId: s.agent_id })}
                          title={s.title ?? "Folder"}
                          className={cn("folder-row relative z-1 flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left", FOCUS, "focus-visible:ring-offset-0")}
                        >
                          <FolderOpen size={16} weight="duotone" className="shrink-0 text-w-link" />
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-w-sm font-medium text-w-strong">{s.title ?? "Folder"}</span>
                            <span className="block truncate text-w-2xs text-w-muted">
                              {nameOf(s.agent_id)} · {ago(s.updated_at)}
                            </span>
                          </span>
                          {s.running && <Shimmer className="shrink-0 text-w-2xs">working</Shimmer>}
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
              <div className="shrink-0 border-t border-w-line p-2 @2xl:min-w-52">
                <button type="button" onClick={onHistory} title="Session history (H)" className={cn(BTN_GHOST, "justify-start")}>
                  <ClockCounterClockwise size={14} weight="bold" />
                  All sessions
                </button>
              </div>
            </aside>
            {!sidebarHidden && <PaneResizer pane={sessionsPane} edge="right" label="Resize the folder list" className="hidden @2xl:block" onCollapse={toggleSidebar} />}
            <SidebarEdgeToggle open={!sidebarHidden} onToggle={toggleSidebar} showLabel="Show folders" hideLabel="Hide folders" className="hidden @2xl:grid" />
            </div>
          )}
          <div className={cn("flex min-w-0 flex-1 flex-col", hasRecent && mode === "home" && "hidden @2xl:flex")}>
          <div className={VIEW_BAR}>
            {!startNew && (
              <button type="button" onClick={() => setMode("home")} aria-label="Back to folders" title="Back to folders" className={cn(BTN_GHOST, "size-8 px-0", hasRecent && "@2xl:hidden")}>
                <ArrowLeft size={15} weight="bold" />
              </button>
            )}
            <h2 className="min-w-0 truncate text-w-sm font-semibold text-w-strong">New folder session</h2>
            {hasRecent && (
              <div className="ml-auto hidden items-center gap-2 @2xl:flex">
                <FilterField value={filter} onChange={setFilter} placeholder="Search folders" className={BAR_SEARCH} />
              </div>
            )}
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto">
            <Loaded ready={ready} label="Opening Folders" className="mx-auto grid w-full max-w-3xl gap-7 px-4 py-6 @lg:px-6">
          <section>
            <StepTitle step={1} title="Agent" description="It works in your folder with its own persona and model." />
            {runners === null ? (
              <Shimmer className="text-w-sm">Loading your agents</Shimmer>
            ) : macs.length === 0 ? (
              <EmptyState size="lg" icon={Desktop} title="No Mac paired yet" description="Folder sessions run on this Mac. Connect it in Settings, under Devices." />
            ) : mine.length === 0 ? (
              <EmptyState size="lg" icon={UsersThree} title="You have no agents yet" description="Create an agent in Agents first, then pair it with a folder here." />
            ) : (
              <WSelect
                ariaLabel="Agent"
                className="w-full @lg:w-80"
                value={agentId ?? ""}
                onChange={setAgentId}
                options={mine.map((a) => ({
                  value: a.id,
                  label: a.name,
                  hint: runtimeName(a.cli, a.model),
                  icon: <AgentFace agent={a} size={18} rounded="rounded-[0.25rem]" />,
                }))}
              />
            )}
            {agent && folder && agent.runner_id !== folder.runner.id && (
              <p className="mt-2 text-w-xs text-w-muted">
                {agent.name} works in this folder on {folder.runner.name} and stays where it lives for everything else.
              </p>
            )}
          </section>

          {agent && macs.length > 0 && (
            <section>
              <div className="flex flex-wrap items-start justify-between gap-x-3">
                <StepTitle step={2} title={`Folder on ${macs[0].name}`} description="Edits land in your real files, not a copy." />
                {folders.length > 0 && (
                  <div className="mb-3 flex flex-wrap items-center gap-2">
                    {nativeAdd && (
                      <button type="button" onClick={() => void addFolder()} className={BTN_SECONDARY_SM}>
                        <FolderPlus size={14} weight="bold" />
                        Share a folder
                      </button>
                    )}
                  </div>
                )}
              </div>
              {needsUpdate && <p className="mb-2 text-w-sm text-w-danger">Update the Loka app to share folders from this Mac.</p>}
              {folders.length === 0 ? (
                nativeAdd ? (
                  <EmptyState
                    size="lg"
                    icon={FolderPlus}
                    title="No folders shared yet"
                    description="Share a project folder so your agent can read, edit, and run commands directly in your files."
                    docs={{ slug: "devices", label: "How folders work" }}
                    action={
                      <div className="flex flex-wrap items-center justify-center gap-2">
                        {nativeAdd && (
                          <button type="button" onClick={() => void addFolder()} className={BTN_PRIMARY}>
                            <FolderPlus size={15} weight="bold" />
                            Share a folder
                          </button>
                        )}
                      </div>
                    }
                  />
                ) : (
                  <EmptyState size="lg" icon={WifiSlash} title="Open the Loka app" description="Folders are shared from the Loka app on this Mac." />
                )
              ) : (
                <ul className="grid gap-2 @xl:grid-cols-2">
                  {folders.map((f) => (
                    <li key={f.id} className="relative">
                      <button
                        type="button"
                        aria-pressed={f.id === folderId}
                        onClick={() => setFolderId(f.id)}
                        className={cn(ITEM_CARD, FOCUS, "flex min-h-14 w-full items-center gap-2.5 px-3 py-2 pr-10 text-left", f.id === folderId && "border-w-teal bg-w-aqua/60 hover:border-w-teal")}
                      >
                        <span className={cn("grid size-8 shrink-0 place-items-center rounded-md", f.id === folderId ? "bg-w-teal text-w-strong" : "bg-w-sand text-w-link")}>
                          <FolderOpen size={18} weight="duotone" />
                        </span>
                        <span className="min-w-0">
                          <span className="block truncate text-w-sm font-semibold text-w-strong">{f.name}</span>
                          <span className="block truncate font-mono text-w-2xs text-w-text2">{f.path}</span>
                          <span className="flex items-center gap-1 truncate text-w-2xs text-w-muted">
                            <Desktop size={11} weight="bold" className="shrink-0" />
                            {f.runner.name}
                            {f.runner.status !== "online" && " (offline)"}
                          </span>
                        </span>
                      </button>
                      {((!isT3Device(f.runner) && local?.runner === f.runner.id && nativeAdd) || (isT3Device(f.runner) && f.picked)) && (
                        <button
                          type="button"
                          onClick={() => void removeFolder(f)}
                          aria-label={isT3Device(f.runner) ? `Remove ${f.name}` : `Stop sharing ${f.name}`}
                          title={isT3Device(f.runner) ? "Remove folder" : "Stop sharing"}
                          className={cn(FOCUS, "absolute right-2 top-1/2 grid size-7 -translate-y-1/2 place-items-center rounded-md text-w-muted transition-colors hover:bg-w-rose hover:text-w-danger")}
                        >
                          <Trash size={14} weight="bold" />
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}

          {agent && folders.length > 0 && (
            <section>
              <StepTitle step={3} title="First message" description="Optional. You can also start empty." />
              <TextArea
                minRows={3}
                maxRows={20}
                value={text}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                    e.preventDefault();
                    void start();
                  }
                }}
                placeholder={`Ask ${agent.name} something about this folder, or say what to change`}
                className={cn(INPUT, "block w-full py-2")}
              />
              <p className="mt-2 flex items-center gap-1.5 text-w-xs text-w-muted">
                <Info size={13} weight="bold" className="shrink-0" />
                {agent.name} will not commit or push unless you ask.
              </p>
            </section>
          )}

          {problem && (
            <p role="alert" className="rounded-md border border-w-danger/40 bg-w-rose px-3 py-2 text-w-sm text-w-danger">
              {problem}
            </p>
          )}
        </Loaded>
          </div>
      <div className="flex h-14 shrink-0 items-center justify-end gap-3 border-t border-w-line px-4">
        <p className="mr-auto hidden min-w-0 truncate text-w-xs text-w-muted @md:block">
          {!agent ? "Pick an agent to start" : !folderId ? "Pick a folder to start" : `${agent.name} in ${folders.find((f) => f.id === folderId)?.name ?? "your folder"}`}
        </p>
        <button
          type="button"
          disabled={!agent || !folderId || busy}
          onClick={() => void start()}
          className={BTN_PRIMARY}
        >
          <FolderOpen size={15} weight="bold" />
          {busy ? <Shimmer>Opening</Shimmer> : "Open folder"}
        </button>
      </div>
          </div>
        </div>
      )}
    </div>
  );
}
