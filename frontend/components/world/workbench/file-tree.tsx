"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowsClockwise, CaretRight, FilePlus, FolderPlus, PencilSimple, Trash } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { CollapsibleContent } from "../controls";
import { PIXEL } from "../styles";
import { wb, type WbChange, type WbEntry } from "./bridge";
import { confirmAction } from "../confirm-dialog";

export const STATUS_COLOR: Record<string, string> = {
  M: "text-w-term-cursor",
  A: "text-w-term-green",
  U: "text-w-term-green",
  D: "text-w-term-red",
  R: "text-w-term-blue",
  C: "text-w-term-blue",
  T: "text-w-term-magenta",
};

export const STATUS_WORD: Record<string, string> = {
  M: "Modified",
  A: "Added",
  U: "Untracked",
  D: "Deleted",
  R: "Renamed",
  C: "Copied",
  T: "Type changed",
};

export function baseName(path: string): string {
  return path.split("/").pop() ?? path;
}

function parentOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

type Draft = { mode: "file" | "folder" | "rename"; dir: string; path?: string; value: string };

export function FileTree({
  sessionKey,
  rootEntries,
  changes,
  changesReady = true,
  active,
  refresh,
  expanded,
  onExpandedChange,
  onOpen,
  onOpenChange,
  onRenamed,
  onDeleted,
  onError,
}: {
  sessionKey: string;
  rootEntries?: WbEntry[];
  changes: WbChange[];
  changesReady?: boolean;
  active: string | null;
  refresh: { nonce: number; paths: string[] };
  expanded: string[];
  onExpandedChange: (dirs: string[]) => void;
  onOpen: (path: string) => void;
  onOpenChange: (change: WbChange) => void;
  onRenamed: (from: string, to: string) => void;
  onDeleted: (path: string) => void;
  onError: (message: string) => void;
}) {
  const [dirs, setDirs] = useState<Record<string, WbEntry[]>>((): Record<string, WbEntry[]> => (rootEntries === undefined ? {} : { "": rootEntries }));
  const [showChanges, setShowChanges] = useState(true);
  const [showFiles, setShowFiles] = useState(true);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [selectedDir, setSelectedDir] = useState("");
  const loaded = useRef(new Set<string>(rootEntries === undefined ? [] : [""]));
  const open = useMemo(() => new Set(expanded), [expanded]);

  const load = useCallback(
    async (dir: string) => {
      try {
        const list = await wb.list(sessionKey, dir);
        loaded.current.add(dir);
        setDirs((prev) => ({ ...prev, [dir]: list }));
      } catch (error) {
        loaded.current.delete(dir);
        setDirs((prev) => {
          const next = { ...prev };
          delete next[dir];
          return next;
        });
        if (dir === "") onError(error instanceof Error ? error.message : "Could not list files.");
      }
    },
    [sessionKey, onError],
  );

  useEffect(() => {
    const seeded = rootEntries !== undefined;
    loaded.current = seeded ? new Set([""]) : new Set();
    setDirs(seeded ? { "": rootEntries } : {});
    if (!seeded) void load("");
  }, [load, rootEntries]);

  useEffect(() => {
    for (const dir of expanded) if (!loaded.current.has(dir)) void load(dir);
  }, [expanded, load]);

  useEffect(() => {
    if (!refresh.nonce) return;
    const touched = new Set<string>();
    for (const path of refresh.paths) {
      touched.add(parentOf(path));
      touched.add(path);
    }
    for (const dir of touched) if (loaded.current.has(dir)) void load(dir);
    if (!refresh.paths.length) for (const dir of loaded.current) void load(dir);
  }, [refresh, load]);

  const status = useMemo(() => {
    const files = new Map<string, string>();
    const folders = new Set<string>();
    for (const change of changes) {
      files.set(change.path, change.status);
      let dir = parentOf(change.path);
      while (dir) {
        folders.add(dir);
        dir = parentOf(dir);
      }
    }
    return { files, folders };
  }, [changes]);

  const toggle = (dir: string) => {
    setSelectedDir(dir);
    onExpandedChange(open.has(dir) ? expanded.filter((d) => d !== dir) : [...expanded, dir]);
  };

  const submitDraft = async () => {
    if (!draft) return;
    const name = draft.value.trim();
    setDraft(null);
    if (!name || name.includes("/") && draft.mode === "rename") return;
    const target = draft.dir ? `${draft.dir}/${name}` : name;
    try {
      if (draft.mode === "rename" && draft.path) {
        if (target === draft.path) return;
        await wb.rename(sessionKey, draft.path, target);
        onRenamed(draft.path, target);
      } else {
        await wb.create(sessionKey, target, draft.mode === "folder");
        if (draft.dir && !open.has(draft.dir)) onExpandedChange([...expanded, draft.dir]);
        if (draft.mode === "file") onOpen(target);
      }
      await load(draft.dir);
    } catch (error) {
      onError(error instanceof Error ? error.message : "That did not work.");
    }
  };

  const remove = async (entry: WbEntry) => {
    if (!(await confirmAction(`Delete ${entry.path}${entry.is_dir ? " and everything in it" : ""}? This cannot be undone.`, { action: "Delete", danger: true }))) return;
    try {
      await wb.remove(sessionKey, entry.path);
      onDeleted(entry.path);
      await load(parentOf(entry.path));
    } catch (error) {
      onError(error instanceof Error ? error.message : "Could not delete it.");
    }
  };

  const draftRow = (dir: string, depth: number) =>
    draft && draft.mode !== "rename" && draft.dir === dir ? (
      <li style={{ paddingLeft: 8 + depth * 12 }} className="py-0.5 pr-2">
        <input
          autoFocus
          value={draft.value}
          onChange={(e) => setDraft({ ...draft, value: e.target.value })}
          onKeyDown={(e) => {
            if (e.key === "Enter") void submitDraft();
            if (e.key === "Escape") {
              e.stopPropagation();
              setDraft(null);
            }
          }}
          onBlur={() => void submitDraft()}
          placeholder={draft.mode === "file" ? "new-file.ts" : "new-folder"}
          className="w-full rounded-md border border-w-term-focus bg-w-term-bg px-1.5 py-0.5 font-mono text-w-xs text-w-term-text outline-hidden"
        />
      </li>
    ) : null;

  const renderDir = (dir: string, depth: number): React.ReactNode => {
    const entries = dirs[dir];
    if (!entries) return depth === 0 ? <li className="px-3 py-2 text-w-xs text-w-term-dim">Loading files...</li> : null;
    return (
      <>
        {draftRow(dir, depth)}
        {entries.map((entry) => {
          const isOpen = entry.is_dir && open.has(entry.path);
          const letter = status.files.get(entry.path);
          const changed = entry.is_dir && status.folders.has(entry.path);
          const renaming = draft?.mode === "rename" && draft.path === entry.path;
          return (
            <li key={entry.path}>
              {renaming ? (
                <div style={{ paddingLeft: 8 + depth * 12 }} className="py-0.5 pr-2">
                  <input
                    autoFocus
                    value={draft.value}
                    onChange={(e) => setDraft({ ...draft, value: e.target.value })}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void submitDraft();
                      if (e.key === "Escape") {
                        e.stopPropagation();
                        setDraft(null);
                      }
                    }}
                    onBlur={() => void submitDraft()}
                    className="w-full rounded-md border border-w-term-focus bg-w-term-bg px-1.5 py-0.5 font-mono text-w-xs text-w-term-text outline-hidden"
                  />
                </div>
              ) : (
                <div
                  role="treeitem"
                  aria-expanded={entry.is_dir ? isOpen : undefined}
                  aria-selected={active === entry.path}
                  tabIndex={0}
                  onClick={() => (entry.is_dir ? toggle(entry.path) : (setSelectedDir(parentOf(entry.path)), onOpen(entry.path)))}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") entry.is_dir ? toggle(entry.path) : onOpen(entry.path);
                  }}
                  style={{ paddingLeft: 6 + depth * 12 }}
                  className={cn(
                    "group mx-1 flex h-7 cursor-pointer items-center gap-1 rounded-md pr-2 text-w-xs outline-hidden hover:bg-w-term-raise focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-w-term-cursor/70",
                    active === entry.path && "bg-w-term-line text-w-term-text ring-1 ring-inset ring-w-term-dim/40",
                  )}
                >
                  <span className="w-3 shrink-0 text-w-term-dim">
                    {entry.is_dir && <CaretRight size={11} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", isOpen && "rotate-90")} />}
                  </span>
                  <span className={cn("min-w-0 flex-1 truncate", letter ? STATUS_COLOR[letter] : changed ? "text-w-term-cursor" : "text-w-term-text", entry.is_symlink && "italic")}>{entry.name}</span>
                  <span className="hidden shrink-0 items-center gap-1 group-hover:flex [@media(hover:none)]:flex">
                    <button type="button" aria-label={`Rename ${entry.name}`} onClick={(e) => (e.stopPropagation(), setDraft({ mode: "rename", dir: parentOf(entry.path), path: entry.path, value: entry.name }))} className="text-w-term-dim hover:text-w-term-text">
                      <PencilSimple size={12} />
                    </button>
                    <button type="button" aria-label={`Delete ${entry.name}`} onClick={(e) => (e.stopPropagation(), void remove(entry))} className="text-w-term-dim hover:text-w-term-red">
                      <Trash size={12} />
                    </button>
                  </span>
                  {letter ? (
                    <span className={cn("w-3 shrink-0 text-center font-mono text-w-2xs font-bold", STATUS_COLOR[letter])}>{letter}</span>
                  ) : changed ? (
                    <span className="w-3 shrink-0 text-center font-mono text-w-3xs font-bold text-w-term-cursor">M</span>
                  ) : null}
                </div>
              )}
              <CollapsibleContent open={isOpen}>
                <ul role="group">{renderDir(entry.path, depth + 1)}</ul>
              </CollapsibleContent>
            </li>
          );
        })}
      </>
    );
  };

  const section = "flex h-8 w-full items-center gap-1.5 border-y border-transparent px-3 text-left text-w-2xs font-semibold tracking-[0.04em] text-w-term-dim hover:border-w-term-line hover:bg-w-term-bg/30 hover:text-w-term-text";

  return (
    <div className="flex h-full min-h-0 flex-col bg-w-term-bar">
      <div className="flex h-9 items-center justify-between border-b border-w-term-line px-3">
        <span className={cn(PIXEL, "text-w-xs text-w-term-text")}>Explorer</span>
        <span className="flex items-center gap-0.5 text-w-term-dim">
          <button type="button" aria-label="New file" title="New file" onClick={() => setDraft({ mode: "file", dir: selectedDir, value: "" })} className="grid h-7 w-7 place-items-center rounded-md hover:bg-w-term-raise hover:text-w-term-text focus-visible:outline-1 focus-visible:outline-w-term-cursor touch:h-9 touch:w-9">
            <FilePlus size={14} />
          </button>
          <button type="button" aria-label="New folder" title="New folder" onClick={() => setDraft({ mode: "folder", dir: selectedDir, value: "" })} className="grid h-7 w-7 place-items-center rounded-md hover:bg-w-term-raise hover:text-w-term-text focus-visible:outline-1 focus-visible:outline-w-term-cursor touch:h-9 touch:w-9">
            <FolderPlus size={14} />
          </button>
          <button
            type="button"
            aria-label="Refresh"
            title="Refresh"
            onClick={() => {
              for (const dir of loaded.current) void load(dir);
            }}
            className="grid h-7 w-7 place-items-center rounded-md hover:bg-w-term-raise hover:text-w-term-text focus-visible:outline-1 focus-visible:outline-w-term-cursor touch:h-9 touch:w-9"
          >
            <ArrowsClockwise size={14} />
          </button>
        </span>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto pb-4">
        <button type="button" className={section} aria-expanded={showChanges} onClick={() => setShowChanges((v) => !v)}>
          <CaretRight size={10} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", showChanges && "rotate-90")} />
          Changes
          <span className="ml-auto rounded-md bg-w-term-line px-1.5 text-w-3xs text-w-term-text">{changes.length}</span>
        </button>
        <CollapsibleContent open={showChanges}>
          <ul className="mb-1">
            {changesReady && changes.length === 0 && <li className="px-4 py-1 text-w-xs text-w-term-dim">No changes against the base branch.</li>}
            {changes.map((change) => (
              <li key={change.path}>
                <button
                  type="button"
                  onClick={() => onOpenChange(change)}
                  title={`${STATUS_WORD[change.status] ?? change.status}${change.old_path ? ` from ${change.old_path}` : ""}`}
                  className={cn("mx-1 flex h-7 w-[calc(100%-0.5rem)] items-center gap-1.5 rounded-md pl-3 pr-2 text-left text-w-xs hover:bg-w-term-raise focus-visible:outline-1 focus-visible:outline-w-term-cursor", active === change.path && "bg-w-term-line ring-1 ring-inset ring-w-term-dim/40")}
                >
                  <span className={cn("min-w-0 truncate", STATUS_COLOR[change.status], change.status === "D" && "line-through")}>{baseName(change.path)}</span>
                  <span className="min-w-0 flex-1 truncate text-w-2xs text-w-term-dim">{parentOf(change.path)}</span>
                  <span className={cn("w-3 shrink-0 text-center font-mono text-w-2xs font-bold", STATUS_COLOR[change.status])}>{change.status}</span>
                </button>
              </li>
            ))}
          </ul>
        </CollapsibleContent>
        <button
          type="button"
          aria-expanded={showFiles}
          className={section}
          onClick={() => {
            setShowFiles((v) => !v);
            setSelectedDir("");
          }}
        >
          <CaretRight size={10} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", showFiles && "rotate-90")} />
          Files
        </button>
        <CollapsibleContent open={showFiles}>
          <ul role="tree">{renderDir("", 0)}</ul>
        </CollapsibleContent>
      </div>
    </div>
  );
}
