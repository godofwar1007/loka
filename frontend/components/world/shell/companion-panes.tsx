"use client";

import { Activity, memo, type ReactNode } from "react";
import { Plus, SquareSplitHorizontal, SquareSplitVertical, X } from "@phosphor-icons/react";
import { AnimatePresence, LayoutGroup, motion } from "motion/react";
import { browserTarget, EMBED_DRAG, embedDragData, parseWebTarget, pinToWorkspace, type EmbedDrop } from "@/lib/canvas-embeds";
import {
  allTabs,
  canGroup,
  centerColumns,
  collapsePanes,
  focusPane,
  groupWith,
  MAIN_TAB,
  MAX_PANES,
  moveTab,
  paneOf,
  rehomeHiddenMain,
  renamePane,
  resizePanes,
  restoreSplit,
  showTab,
  splitLabel,
  splitTab,
  tabLabel,
  type Companion,
  type CompanionPane,
  type CompanionTab,
  type TabGroup,
} from "@/lib/companion";
import { cn } from "@/lib/utils";
import { AgentFace } from "../channel-ui";
import { COMPANION_SOURCE_DRAG } from "../companion-source";
import { GROUP_BAR, GROUP_CHIP, GroupMenu } from "../dock-menu";
import { FlexPanes } from "../flex-panes";
import { SEGMENT_SPRING } from "../motion";
import { SplitHandle } from "../split-handle";
import { FOCUS, PANE_TAB_STRIP } from "../styles";
import { keepsAlive } from "./helpers";
import { TabLabel, TabStripScroll } from "./tab-strip";
import { DOCK_HINT, INACTIVE_KEEP_ALIVE, KEEP_ALIVE, PANE_SEP, TAB_DRAG, TAB_ENTER, TAB_LEAVE, TAB_POP_HOLD_MS, TAB_SHOWN } from "./types";
import { useSurfaceRenderers } from "./surface-renderers";
import {
  useWorldChromeSlice,
  useWorldCompanionSlice,
  useWorldDataSlice,
  useWorldNavSlice,
  useWorldSurfaceSlice,
} from "./world-shell-provider";

export const CompanionPanes = memo(function CompanionPanes({ panel }: { panel: ReactNode }) {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const companionStore = useWorldCompanionSlice();
  const { tabbed, phoneScreen } = useWorldChromeSlice();
  const { showMainTab } = useWorldSurfaceSlice();
  const {
    tabIconOf,
    visiblePaneTabs,
    openDockMenu,
    dockKeys,
    companionKeys,
    setGroupCollapsed,
    closeGroup,
    renderCompanionTab,
  } = useSurfaceRenderers();

  const { allAgents, pushToast } = data;
  const {
    companion,
    companionRef,
    changeCompanion,
    paneKeys,
    colKeys,
    liveTitles,
    settledCenter,
    keptTabs,
    dyingOf,
    savedSplits,
    writeSplits,
    draggingTab,
    setDraggingTab,
    dropHint,
    setDropHint,
    reorderHint,
    setReorderHint,
    groupHint,
    setGroupHint,
    renamingGroup,
    setRenamingGroup,
    paneHint,
    setNewTabAt,
    setTabGroupMenu,
    webStarts,
    webUrlsRef,
    sourceDrag,
    placePreparedSource,
    canCloseTab,
    canCloseAllTabs,
    shutTab,
    noteStrip,
    swappedIn,
    tabEntering,
  } = companionStore;

  const mainTitle = nav.questRoomInMain || nav.windowKey === "history" ? "Task" : "Main";

  const allowTabDrop = (e: React.DragEvent) => {
    const tab = e.dataTransfer.types.includes(TAB_DRAG);
    const source = sourceDrag.current !== null && (e.dataTransfer.types.includes(COMPANION_SOURCE_DRAG) || !tab);
    if (!tab && !source) return false;
    e.preventDefault();
    e.dataTransfer.dropEffect = source ? "copy" : "move";
    return true;
  };

  const completeTabDrop = (e: React.DragEvent, move: (state: Companion, key: string) => Companion | null) => {
    const key = e.dataTransfer.getData(TAB_DRAG);
    const prepared = e.dataTransfer.types.includes(COMPANION_SOURCE_DRAG) || !key ? sourceDrag.current : null;
    setGroupHint(null);
    setDraggingTab(null);
    setDropHint(null);
    setReorderHint(null);
    sourceDrag.current = null;
    if (!key && !prepared) return;
    e.preventDefault();
    e.stopPropagation();
    if (prepared) {
      placePreparedSource(prepared, move);
      return;
    }
    changeCompanion((current) => {
      const next = move(current, key);
      if (!next) return current;
      return showMainTab ? next : rehomeHiddenMain(next);
    });
  };

  const dropTab = (e: React.DragEvent, pane: number, position?: number) => {
    completeTabDrop(e, (current, key) => moveTab(current, key, pane, position));
  };

  const companionTabButton = (tab: CompanionTab, pane: number, on: boolean, rawIndex = -1, rawCount = 0, groupKey: string | number = pane, visibleCount = rawCount) => {
    const Icon = tabIconOf(tab);
    const threadAgentId = tab.kind === "thread" && tab.target?.startsWith("agent:") ? tab.target.slice("agent:".length) : null;
    const tabAgent =
      tab.kind === "agent" && tab.id
        ? allAgents.find((a) => a.id === tab.id)
        : threadAgentId
          ? allAgents.find((a) => a.id === threadAgentId)
          : tab.kind === "main" && !nav.questRoomInMain && nav.windowKey.startsWith("agent:")
            ? nav.dialogAgent ?? undefined
            : undefined;
    const label = tab.kind === "main" ? liveTitles[MAIN_TAB] ?? mainTitle : tab.kind === "terminal" && nav.terminalCount > 1 ? `${nav.terminalCount} terminals` : liveTitles[tab.key] ?? tabLabel(tab);
    const swapped = swappedIn(groupKey);
    const entering = tabEntering(groupKey, tab.key);
    const tabGroup = tab.group ? companion.panes[pane]?.groups?.find((g) => g.id === tab.group) ?? null : null;
    const groupsTab = (e: React.DragEvent) => {
      if (!draggingTab || draggingTab === tab.key || tab.key === MAIN_TAB || draggingTab === MAIN_TAB) return false;
      if (paneOf(companion, draggingTab) >= 0 && !canGroup(companion, draggingTab, tab.key)) return false;
      const box = e.currentTarget.getBoundingClientRect();
      const x = (e.clientX - box.left) / Math.max(box.width, 1);
      return x > 0.3 && x < 0.7;
    };
    const showBefore = rawIndex >= 0 && reorderHint?.pane === pane && reorderHint.position === rawIndex;
    const showAfter = rawIndex >= 0 && rawIndex === rawCount - 1 && reorderHint?.pane === pane && reorderHint.position === rawCount;
    const reorderTarget = (e: React.DragEvent) => {
      if (rawIndex < 0) return rawCount;
      const box = e.currentTarget.getBoundingClientRect();
      return e.clientX >= box.left + box.width / 2 ? rawIndex + 1 : rawIndex;
    };
    const singleOnly = visibleCount <= 1;
    const canClose = canCloseTab(companion, tab.key);
    const widthCap = singleOnly
      ? "w-32 min-w-24 shrink max-w-full @[34rem]/strip:w-36"
      : "w-32 min-w-28 shrink-0 @[34rem]/strip:w-36";
    const popping = swapped !== tab.key && tabEntering(groupKey, tab.key, TAB_POP_HOLD_MS);
    return (
      <span key={tab.key} data-tab-shell="" data-entering={popping ? "" : undefined} className={cn("relative z-1 inline-grid grid-cols-[1fr]", singleOnly ? "min-w-0 shrink" : "shrink-0")}>
        <span className={cn("-mx-0.5 -mb-1 min-w-0 overflow-hidden px-0.5 pb-1", popping && "motion-safe:animate-w-tab-in")}>
          <span
            draggable
            onDragStart={(e) => {
              const event = e as unknown as React.DragEvent;
              event.dataTransfer?.setData(TAB_DRAG, tab.key);
              const webUrl = tab.kind === "web" ? parseWebTarget(webUrlsRef.current[tab.key] ?? webStarts[tab.key] ?? "") : null;
              if (webUrl) {
                event.dataTransfer?.setData(EMBED_DRAG, embedDragData({ kind: "web", target: webUrl.url }, liveTitles[tab.key] ?? tab.title ?? webUrl.host));
              } else if (tab.kind === "agentbrowser" && tab.id) {
                event.dataTransfer?.setData(EMBED_DRAG, embedDragData({ kind: "browser", target: browserTarget(tab.id) }, liveTitles[tab.key] ?? tab.title ?? undefined));
              }
              if (event.dataTransfer) event.dataTransfer.effectAllowed = "copyMove";
              window.requestAnimationFrame(() => {
                setDraggingTab(tab.key);
                setDropHint(null);
                setReorderHint(null);
              });
            }}
            onDragEnd={() => {
              setDraggingTab(null);
              setDropHint(null);
              setReorderHint(null);
              setGroupHint(null);
            }}
            onDragOver={(e) => {
              if (!allowTabDrop(e) || rawIndex < 0) return;
              e.stopPropagation();
              if (dropHint !== null) setDropHint(null);
              if (groupsTab(e)) {
                if (groupHint !== tab.key) setGroupHint(tab.key);
                if (reorderHint !== null) setReorderHint(null);
                return;
              }
              if (groupHint !== null) setGroupHint(null);
              const pos = reorderTarget(e);
              if (reorderHint?.pane !== pane || reorderHint.position !== pos) setReorderHint({ pane, position: pos });
            }}
            onDragLeave={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null) && groupHint === tab.key) setGroupHint(null);
            }}
            onDrop={(e) => {
              if (rawIndex < 0) return;
              e.stopPropagation();
              if (groupsTab(e)) {
                completeTabDrop(e, (current, key) => groupWith(current, key, tab.key));
                return;
              }
              dropTab(e, pane, reorderTarget(e));
            }}
            onContextMenu={(e) => {
              e.preventDefault();
              openDockMenu(tab.key, e.clientX, e.clientY);
            }}
            onAuxClick={(e) => {
              if (e.button !== 1 || !canClose) return;
              e.preventDefault();
              shutTab(e.currentTarget, tab.key);
            }}
            data-tab-pill-host=""
            data-selected={on ? "true" : undefined}
            className={cn("group/tab relative flex h-7 cursor-grab touch:h-9 items-center rounded-md [-webkit-user-drag:element] active:cursor-grabbing", widthCap, !on && "hover:bg-w-card/60", groupHint === tab.key && "bg-w-card/80 ring-1 ring-inset ring-w-teal")}
          >
            {tabGroup && <span aria-hidden className={cn("pointer-events-none absolute -inset-x-0.5 -bottom-0.5 z-10 h-0.5", GROUP_BAR[tabGroup.color])} />}
            {showBefore && <motion.span initial={{ opacity: 0, scaleY: 0.5 }} animate={{ opacity: 1, scaleY: 1 }} transition={{ duration: 0.12 }} aria-hidden className="pointer-events-none absolute -left-0.5 inset-y-1 z-20 w-0.75 rounded-full bg-w-teal shadow-[0_0_8px_rgb(var(--w-teal)/0.65)]" />}
            {showAfter && <motion.span initial={{ opacity: 0, scaleY: 0.5 }} animate={{ opacity: 1, scaleY: 1 }} transition={{ duration: 0.12 }} aria-hidden className="pointer-events-none absolute -right-0.5 inset-y-1 z-20 w-0.75 rounded-full bg-w-teal shadow-[0_0_8px_rgb(var(--w-teal)/0.65)]" />}
            {on && paneHint?.pane === pane && (
              <span
                key={`tab-hint:${paneHint.seq}`}
                aria-hidden
                className="pointer-events-none absolute inset-0 z-10 rounded-[inherit] bg-w-link/18 ring-2 ring-inset ring-w-link shadow-[inset_0_0_10px_rgb(var(--w-link)/0.24)] animate-w-pane-hint motion-reduce:animate-none"
              />
            )}
            <span className="flex h-full min-w-0 flex-1 items-center overflow-hidden rounded-[inherit]">
              <button type="button" role="tab" data-companion-tab={tab.key} aria-selected={on} title={label} onClick={() => changeCompanion((c) => showTab(c, pane, tab.key))} className={cn("inline-flex h-full min-w-0 flex-1 items-center gap-1.5 overflow-hidden pl-2.5 text-w-xs font-medium", canClose ? "pr-1" : "pr-2.5", on ? "font-semibold text-w-strong" : "text-w-text2")}>
                {tabAgent ? <AgentFace agent={tabAgent} size={14} /> : <Icon size={12} weight={on ? "fill" : "bold"} className="shrink-0" />}
                <TabLabel label={label} still={entering} />
              </button>
              <button
                type="button"
                disabled={!canClose}
                tabIndex={canClose ? 0 : -1}
                aria-hidden={!canClose || undefined}
                onClick={(e) => {
                  e.stopPropagation();
                  if (canClose) shutTab(e.currentTarget, tab.key);
                }}
                aria-label={`Close ${label}`}
                title="Close tab"
                className={cn(
                  "grid h-5 shrink-0 place-items-center overflow-hidden rounded text-w-muted touch:h-7 transition-opacity duration-150 ease-w-out hover:bg-w-sand hover:text-w-text",
                  canClose
                    ? cn("mr-1.5 w-5 touch:w-7", on ? "opacity-100" : "pointer-events-none opacity-0 group-hover/tab:pointer-events-auto group-hover/tab:opacity-100 group-focus-within/tab:pointer-events-auto group-focus-within/tab:opacity-100")
                    : "pointer-events-none mr-0 w-0 opacity-0",
                )}
              >
                <X size={10} weight="bold" />
              </button>
            </span>
          </span>
        </span>
      </span>
    );
  };

  const groupChip = (group: TabGroup, pane: number, members: CompanionTab[]) => {
    const firstKey = members[0]?.key;
    const label = group.name ?? (group.collapsed ? String(members.length) : "");
    return (
      <motion.span
        key={`group:${group.id}`}
        initial={TAB_ENTER}
        animate={TAB_SHOWN}
        exit={TAB_LEAVE}
        transition={SEGMENT_SPRING}
        onDragOver={(e) => {
          if (!allowTabDrop(e) || !firstKey || !draggingTab || draggingTab === MAIN_TAB) return;
          e.stopPropagation();
          if (reorderHint !== null) setReorderHint(null);
          if (groupHint !== firstKey) setGroupHint(firstKey);
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null) && groupHint === firstKey) setGroupHint(null);
        }}
        onDrop={(e) => {
          if (!firstKey) return;
          e.stopPropagation();
          completeTabDrop(e, (current, key) => groupWith(current, key, firstKey));
        }}
        className="relative inline-flex shrink-0 motion-safe:animate-w-fade"
      >
        <button
          type="button"
          aria-expanded={!group.collapsed}
          aria-label={`${group.name ?? "Tab group"}, ${members.length} ${members.length === 1 ? "tab" : "tabs"}. ${group.collapsed ? "Expand" : "Collapse"}`}
          title={group.collapsed ? "Show the tabs in this group" : "Collapse this group. Right-click to rename or recolour"}
          onClick={(e) => setGroupCollapsed(group.id, !group.collapsed, e.currentTarget.closest('[role="tablist"]') ?? document)}
          onContextMenu={(e) => {
            e.preventDefault();
            setTabGroupMenu({ x: e.clientX, y: e.clientY, group, count: members.length, canClose: canCloseAllTabs(companion, members.map((m) => m.key)) });
          }}
          onDoubleClick={(e) => {
            const box = e.currentTarget.getBoundingClientRect();
            setTabGroupMenu({ x: box.left, y: box.bottom, group, count: members.length, canClose: canCloseAllTabs(companion, members.map((m) => m.key)) });
          }}
          onKeyDown={(e) => {
            if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
            e.preventDefault();
            const box = e.currentTarget.getBoundingClientRect();
            setTabGroupMenu({ x: box.left, y: box.bottom, group, count: members.length, canClose: canCloseAllTabs(companion, members.map((m) => m.key)) });
          }}
          className={cn(
            "inline-flex h-6 min-w-6 max-w-32 items-center justify-center rounded-md border px-1.5 text-w-2xs font-semibold text-w-strong",
            FOCUS,
            "focus-visible:ring-offset-0",
            GROUP_CHIP[group.color],
            groupHint === firstKey && "ring-1 ring-w-teal",
          )}
        >
          {label ? <span className="truncate">{label}</span> : <span aria-hidden className={cn("size-2 rounded-sm", GROUP_BAR[group.color])} />}
        </button>
      </motion.span>
    );
  };

  const stripTabs = (pane: CompanionPane, index: number, current: string | null, tabs: CompanionTab[]) => {
    const out: ReactNode[] = [];
    const shown = new Set<string>();
    const visibleCount = tabs.length;
    for (const tab of tabs) {
      const group = tab.group ? pane.groups?.find((g) => g.id === tab.group) : undefined;
      if (group && !shown.has(group.id)) {
        shown.add(group.id);
        out.push(groupChip(group, index, tabs.filter((t) => t.group === group.id)));
      }
      if (group?.collapsed && current !== tab.key) continue;
      out.push(companionTabButton(tab, index, current === tab.key, pane.tabs.indexOf(tab), pane.tabs.length, paneKeys[index], visibleCount));
    }
    return out;
  };

  const keptViews = (tabs: CompanionTab[], shown: CompanionTab | null, paneIndex: number, onKeyDown?: React.KeyboardEventHandler<HTMLDivElement>) =>
    tabs
      .filter((tab) => tab.key === "view:chat")
      .map((tab) => (
        <div key={`kept:${tab.key}`} data-companion data-companion-active={tab.key === shown?.key ? "" : undefined} onKeyDown={onKeyDown} aria-hidden={tab.key !== shown?.key || undefined} inert={tab.key !== shown?.key ? true : undefined} className={cn("min-h-0 min-w-0 flex-1 flex-col", tab.key === shown?.key ? "flex motion-safe:animate-w-view-in" : "hidden")}>
          {renderCompanionTab(tab, paneIndex)}
        </div>
      ));

  const draggedFrom = draggingTab ? paneOf(companion, draggingTab) : -1;
  const draggedPane = draggedFrom >= 0 ? companion.panes[draggedFrom] : null;
  const reusesPane = draggedFrom > 0 && !!draggedPane && visiblePaneTabs(draggedPane).length === 1;
  const canCreatePane = companion.panes.length < MAX_PANES || reusesPane;

  const hoverZone = (e: React.DragEvent, index: number, zone: "here" | "left" | "right" | "down") => {
    if (!allowTabDrop(e)) return;
    if (dropHint?.pane !== index || dropHint.zone !== zone) setDropHint({ pane: index, zone });
  };

  const tabEmbedDrop = (key: string | null): EmbedDrop | null => {
    if (!key) return null;
    const tab = allTabs(companion).find((t) => t.key === key);
    if (!tab) return null;
    if (tab.kind === "web") {
      const parsed = parseWebTarget(webUrlsRef.current[tab.key] ?? webStarts[tab.key] ?? "");
      if (!parsed) return null;
      return { embed: { kind: "web", target: parsed.url }, caption: liveTitles[tab.key] ?? tab.title ?? parsed.host };
    }
    if (tab.kind === "agentbrowser" && tab.id) {
      return { embed: { kind: "browser", target: browserTarget(tab.id) }, ...(liveTitles[tab.key] || tab.title ? { caption: liveTitles[tab.key] ?? tab.title ?? undefined } : {}) };
    }
    return null;
  };

  const renderDropOverlay = (
    index: number,
    {
      allowHere,
      allowLeft,
      allowRight,
      allowDown,
      hereLabel,
      onDropZone,
    }: {
      allowHere: boolean;
      allowLeft: boolean;
      allowRight: boolean;
      allowDown: boolean;
      hereLabel?: string;
      onDropZone: (e: React.DragEvent, zone: "here" | "left" | "right" | "down") => void;
    },
  ) => {
    if (!draggingTab || draggingTab === MAIN_TAB) return null;
    if (!allowHere && !allowLeft && !allowRight && !allowDown) return null;
    const hint = dropHint?.pane === index ? dropHint.zone : null;
    const hintAllowed = (hint === "here" && allowHere) || (hint === "left" && allowLeft) || (hint === "right" && allowRight) || (hint === "down" && allowDown);
    const activeHint = hintAllowed ? hint : null;
    const hintLabel =
      activeHint === "here"
        ? hereLabel ?? "Release to open here"
        : activeHint === "left"
          ? "Release to split left"
          : activeHint === "right"
            ? "Release to split right"
            : "Release to split below";
    return (
      <div
        className="absolute inset-0 z-30 hidden lg:block"
        onDragLeave={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setDropHint((cur) => (cur?.pane === index ? null : cur))}
      >
        {allowHere && <div onDragEnter={(e) => hoverZone(e, index, "here")} onDragOver={(e) => hoverZone(e, index, "here")} onDrop={(e) => onDropZone(e, "here")} className="absolute inset-0" />}
        {allowLeft && <div onDragEnter={(e) => hoverZone(e, index, "left")} onDragOver={(e) => hoverZone(e, index, "left")} onDrop={(e) => onDropZone(e, "left")} className="absolute inset-y-0 left-0 w-1/4" />}
        {allowRight && <div onDragEnter={(e) => hoverZone(e, index, "right")} onDragOver={(e) => hoverZone(e, index, "right")} onDrop={(e) => onDropZone(e, "right")} className={cn("absolute inset-y-0 right-0", allowLeft ? "w-1/4" : "w-1/3")} />}
        {allowDown && <div onDragEnter={(e) => hoverZone(e, index, "down")} onDragOver={(e) => hoverZone(e, index, "down")} onDrop={(e) => onDropZone(e, "down")} className={cn("absolute bottom-0 h-1/3", allowLeft ? "left-1/4 right-1/4" : "inset-x-0")} />}
        <AnimatePresence>
          {activeHint && (
            <motion.div key="dim" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.14 }} className="pointer-events-none absolute inset-0 bg-w-ink/6" />
          )}
          {activeHint && (
            <motion.div
              key="dock-hint"
              initial={{ opacity: 0, scale: 0.96, ...DOCK_HINT[activeHint] }}
              animate={{ opacity: 1, scale: 1, ...DOCK_HINT[activeHint] }}
              exit={{ opacity: 0, scale: 0.97, transition: { duration: 0.12 } }}
              transition={{ type: "spring", bounce: 0, visualDuration: 0.24, opacity: { duration: 0.12 } }}
              className="pointer-events-none absolute grid place-items-center rounded-xl border-2 border-dashed border-w-ink bg-w-teal/16 text-w-xs font-semibold text-w-strong shadow-[0_8px_24px_-12px_rgb(0_0_0/0.4)]"
            >
              <span className="rounded-md bg-w-paper/95 px-2.5 py-1 shadow-xs">{hintLabel}</span>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    );
  };

  const renderGroupBadge = (pane: CompanionPane, index: number) =>
    renamingGroup === index ? (
      <input
        autoFocus
        defaultValue={pane.name ?? ""}
        placeholder="Group name"
        aria-label="Group name"
        maxLength={40}
        onFocus={(e) => e.currentTarget.select()}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            setRenamingGroup(null);
          }
        }}
        onBlur={(e) => {
          const value = e.currentTarget.value;
          changeCompanion((c) => renamePane(c, index, value));
          setRenamingGroup(null);
        }}
        className="h-7 w-28 shrink-0 rounded-md border border-w-line2 bg-w-field px-2 text-w-xs font-semibold text-w-strong outline-hidden motion-safe:animate-w-pop @[26rem]/strip:w-32"
      />
    ) : pane.name ? (
      <button type="button" onClick={() => setRenamingGroup(index)} title="Rename this group" className="mr-0.5 inline-flex h-7 max-w-21 shrink-0 items-center rounded-md border border-w-line2 bg-w-paper px-2 text-w-2xs font-semibold text-w-text2 hover:border-w-ink/30 hover:text-w-strong @[26rem]/strip:max-w-36">
        <span className="truncate">{pane.name}</span>
      </button>
    ) : null;

  const regionKeys = (e: React.KeyboardEvent) => dockKeys(e) || companionKeys(e);
  const dropInCenter = (e: React.DragEvent, index: number, zone: "here" | "left" | "right" | "down") => {
    completeTabDrop(e, (currentState, key) => {
      const target = currentState.panes[index];
      if (!target) return null;
      if (zone === "here") return moveTab(currentState, key, index);
      const from = paneOf(currentState, key);
      const stacked = currentState.panes.some((p, i) => i !== index && p.region === "center" && p.column === target.column);
      if (from === index && currentState.panes[index].region === "center" && visiblePaneTabs(currentState.panes[index]).length < 2 && !(stacked && (zone === "left" || zone === "right"))) return null;
      const col = zone === "left" ? target.column - 0.5 : zone === "right" ? target.column + 0.5 : target.column;
      return moveTab(currentState, key, currentState.panes.length, undefined, "center", col);
    });
  };

  const renderCenterPane = (index: number, main: ReactNode, plain: boolean, edges: { top: boolean; left: boolean }) => {
    const pane = companion.panes[index];
    const visibleTabs = visiblePaneTabs(pane);
    const hasMain = showMainTab && pane.tabs.some((t) => t.key === MAIN_TAB);
    const current = visibleTabs.some((t) => t.key === pane.active) ? pane.active : (visibleTabs[0]?.key ?? MAIN_TAB);
    const shownTab = visibleTabs.find((t) => t.key === current) ?? null;
    const splitBtn = "grid h-7 w-7 shrink-0 place-items-center touch:h-9 touch:w-9 rounded-md text-w-text2 transition-opacity duration-150 hover:bg-w-card disabled:opacity-40";
    const lone = visibleTabs.length < 2;
    const draggedColumnCount = draggedPane?.region === "center" ? centerColumns(companion).find((col) => col.includes(draggedFrom))?.length ?? 1 : 1;
    const canSplitSide = canCreatePane && !(draggedFrom === index && lone && draggedColumnCount < 2);
    const canSplitHere = canCreatePane && !(draggedFrom === index && lone);
    const workspaceTargetId = shownTab?.kind === "report" && shownTab.target === "canvas" ? shownTab.id : null;
    const draggedEmbed = workspaceTargetId ? tabEmbedDrop(draggingTab) : null;
    const allowHere = draggedFrom !== index || Boolean(draggedEmbed);
    return (
      <>
        {!plain && (
          <div
            role="tablist"
            aria-label="Tabs"
            onDragEnter={allowTabDrop}
            onDragOver={(e) => {
              if (!allowTabDrop(e)) return;
              if (dropHint !== null) setDropHint(null);
              const end = pane.tabs.length;
              if (reorderHint?.pane !== index || reorderHint.position !== end) setReorderHint({ pane: index, position: end });
            }}
            onDragLeave={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setReorderHint((cur) => (cur?.pane === index ? null : cur))}
            onDrop={(e) => dropTab(e, index, pane.tabs.length)}
            onKeyDown={regionKeys}
            className={cn(PANE_TAB_STRIP, companion.focus === index ? "bg-w-sand/70" : "bg-w-sand/40")}
          >
            {renderGroupBadge(pane, index)}
            <div className="flex min-w-0 flex-1 items-center gap-1">
              {centerColumns(companion).flat().length === 1 && savedSplits.length > 0 && (
                <div className="flex shrink-0 items-center gap-1 pl-1">
                  <AnimatePresence initial={false}>
                    {savedSplits.map((split) => {
                      const label = splitLabel(split);
                      return (
                        <motion.span
                          key={split.id}
                          initial={TAB_ENTER}
                          animate={TAB_SHOWN}
                          exit={TAB_LEAVE}
                          className="group/split inline-flex h-7 max-w-52 shrink-0 items-center overflow-hidden rounded-md border border-w-line2 bg-w-paper/70 text-w-xs font-semibold text-w-text2 hover:border-w-ink/30 hover:text-w-strong motion-safe:animate-w-fade"
                        >
                          <button
                            type="button"
                            onClick={() => {
                              writeSplits((list) => list.filter((s) => s.id !== split.id));
                              changeCompanion((c) => rehomeHiddenMain(restoreSplit(c, split)));
                            }}
                            aria-label={`Open the split view ${label}`}
                            className={cn("flex h-full min-w-0 flex-1 items-center gap-1.5 pl-2 pr-1", FOCUS, "focus-visible:ring-offset-0")}
                          >
                            <SquareSplitHorizontal size={13} weight="bold" className="shrink-0" />
                            <span className="truncate">{label}</span>
                          </button>
                          <button type="button" onClick={() => writeSplits((list) => list.filter((s) => s.id !== split.id))} aria-label={`Close the split view ${label}`} className={cn("mr-1 grid size-5 shrink-0 place-items-center rounded opacity-60 transition-opacity hover:bg-w-sand hover:opacity-100", FOCUS)}>
                            <X size={11} weight="bold" />
                          </button>
                        </motion.span>
                      );
                    })}
                  </AnimatePresence>
                  <span aria-hidden className="mx-0.5 h-4 w-0.5 rounded-sm bg-w-line2" />
                </div>
              )}
              <TabStripScroll focused={companion.focus === index}>
                <LayoutGroup id={`tabs-${paneKeys[index]}`}>
                  {(() => {
                    noteStrip(paneKeys[index], visibleTabs.map((t) => t.key));
                    return stripTabs(pane, index, current, visibleTabs);
                  })()}
                </LayoutGroup>
              </TabStripScroll>
              <button
                type="button"
                onClick={(e) => {
                  const box = e.currentTarget.getBoundingClientRect();
                  setNewTabAt({ x: box.left, y: box.bottom + 2, pane: index });
                }}
                aria-label="Open a new tab"
                title="New tab: a browser, a chat, a terminal"
                className={splitBtn}
              >
                <Plus size={13} weight="bold" />
              </button>
            </div>
            <button type="button" disabled={lone || companion.panes.length >= MAX_PANES} onClick={() => shownTab && changeCompanion((c) => rehomeHiddenMain(splitTab(c, shownTab.key, "right")))} data-inline-split="" aria-label="Split right" title={lone ? "Open a second tab here to split" : "Split right"} className={cn(splitBtn, "hidden @[22rem]/strip:grid")}>
              <SquareSplitHorizontal size={14} weight="bold" />
            </button>
            <button type="button" disabled={lone || companion.panes.length >= MAX_PANES} onClick={() => shownTab && changeCompanion((c) => rehomeHiddenMain(splitTab(c, shownTab.key, "down")))} aria-label="Split down" title={lone ? "Open a second tab here to split" : "Split down"} className={cn(splitBtn, "hidden @[22rem]/strip:grid")}>
              <SquareSplitVertical size={14} weight="bold" />
            </button>
            <GroupMenu
              named={!!pane.name}
              canClose={canCloseAllTabs(companion, visibleTabs.map((t) => t.key))}
              canSplit={!lone && companion.panes.length < MAX_PANES}
              splitDirs={["right", "down"]}
              onSplit={(dir) => shownTab && changeCompanion((c) => rehomeHiddenMain(splitTab(c, shownTab.key, dir)))}
              onCombine={
                companion.panes.filter((p) => p.region === "center").length > 1
                  ? () =>
                      changeCompanion((c) => {
                        const others = c.panes.flatMap((p, i) => (i !== index && p.region === "center" ? [i] : []));
                        return rehomeHiddenMain(collapsePanes(c, others, index));
                      })
                  : undefined
              }
              onRename={() => setRenamingGroup(index)}
              onClose={() => closeGroup(index)}
            />
          </div>
        )}
        <div
          data-companion-pane={index}
          data-companion-body=""
          data-find-scope={companion.focus === index ? "" : undefined}
          className="relative flex min-h-0 min-w-0 flex-1"
          onPointerDownCapture={() => companion.focus !== index && changeCompanion((c) => focusPane(c, index))}
          onFocusCapture={() => companion.focus !== index && changeCompanion((c) => focusPane(c, index))}
        >
          {hasMain && <div data-companion-active={current === MAIN_TAB ? "" : undefined} className={cn("min-h-0 min-w-0 flex-1", current === MAIN_TAB ? "flex motion-safe:animate-w-view-in" : "hidden")}>{main}</div>}
          {(() => {
            const keepsCurrent = current !== MAIN_TAB && !!shownTab && keepsAlive(shownTab);
            const activeVisibleKeys = new Set<string>();
            for (const p of companion.panes) {
              if (p.region !== "center") continue;
              const vis = visiblePaneTabs(p);
              const activeKey = vis.some((t) => t.key === p.active) ? p.active : (vis[0]?.key ?? MAIN_TAB);
              const activeTab = vis.find((t) => t.key === activeKey);
              if (activeTab && activeKey !== MAIN_TAB && keepsAlive(activeTab)) activeVisibleKeys.add(activeKey);
            }
            const kept = keptTabs.current;
            const ready = !keepsCurrent || kept.includes(current) || settledCenter.split(PANE_SEP)[index] === current;
            if (keepsCurrent && ready) {
              const ordered = [current, ...kept.filter((k) => k !== current)];
              const pinnedVisible = ordered.filter((k) => activeVisibleKeys.has(k));
              for (const k of activeVisibleKeys) if (!pinnedVisible.includes(k)) pinnedVisible.push(k);
              const inactiveBudget = Math.max(0, Math.min(INACTIVE_KEEP_ALIVE, KEEP_ALIVE - pinnedVisible.length));
              const retainedInactive = ordered.filter((k) => !activeVisibleKeys.has(k)).slice(0, inactiveBudget);
              keptTabs.current = [...pinnedVisible, ...retainedInactive];
            }
            const alive = [...pane.tabs.filter((t) => keepsAlive(t) && (keptTabs.current.includes(t.key) || (keepsCurrent && ready && t.key === current))), ...dyingOf(index)];
            return (
              <>
                {!ready && <div aria-hidden className="flex min-h-0 min-w-0 flex-1 bg-w-paper" />}
                {alive.map((tab) => {
                  const visible = keepsCurrent && ready && tab.key === current;
                  return (
                    <Activity key={`alive:${tab.key}`} mode={visible ? "visible" : "hidden"}>
                      <div data-companion data-companion-active={visible ? "" : undefined} onKeyDown={regionKeys} className="flex min-h-0 min-w-0 flex-1 flex-col motion-safe:animate-w-view-in">
                        {renderCompanionTab(tab, index)}
                      </div>
                    </Activity>
                  );
                })}
              </>
            );
          })()}
          {current !== MAIN_TAB && shownTab && shownTab.key !== "view:chat" && !keepsAlive(shownTab) && (
            <div key={`shown:${shownTab.key}`} data-companion data-companion-active="" onKeyDown={regionKeys} className="flex min-h-0 min-w-0 flex-1 flex-col motion-safe:animate-w-view-in">
              {renderCompanionTab(shownTab, index)}
            </div>
          )}
          {keptViews(pane.tabs, current === MAIN_TAB ? null : shownTab, index, regionKeys)}
          {renderDropOverlay(index, {
            allowHere,
            allowLeft: canSplitSide,
            allowRight: canSplitSide,
            allowDown: canSplitHere,
            hereLabel: draggedEmbed ? "Release to embed on workspace" : undefined,
            onDropZone: (e, zone) => {
              if (zone === "here" && workspaceTargetId && draggedEmbed && pinToWorkspace(draggedEmbed, workspaceTargetId)) {
                e.preventDefault();
                setGroupHint(null);
                setDraggingTab(null);
                setDropHint(null);
                setReorderHint(null);
                return;
              }
              dropInCenter(e, index, zone);
            },
          })}
          {paneHint?.pane === index && (
            <div
              key={`hint:${paneHint.seq}`}
              aria-hidden
              className={cn(
                "pointer-events-none absolute bottom-0 right-0 top-0 z-30 border-[3px] border-w-link bg-w-link/[0.045] shadow-[inset_0_0_0_2px_rgb(var(--w-link)/0.38),inset_0_0_36px_rgb(var(--w-link)/0.22)] animate-w-pane-hint motion-reduce:animate-none max-md:inset-0",
                edges.left ? "left-0.5" : "left-0",
                plain && edges.top && "top-0.5",
                plain && edges.top && edges.left && "rounded-tl-[0.875rem] max-md:rounded-none",
              )}
            />
          )}
        </div>
      </>
    );
  };

  const renderCenter = (main: ReactNode) => {
    const splitColumns = centerColumns(companion);
    const columns = phoneScreen && splitColumns.length > 1 ? [splitColumns.flat()] : splitColumns;
    const centerTabs = columns.flat().reduce((n, i) => n + companion.panes[i].tabs.length, 0);
    const plain = !tabbed && centerTabs <= 1 && columns.length === 1 && columns[0].length === 1;
    const paneKey = (i: number) => paneKeys[i] ?? companion.panes[i].tabs[0]?.key ?? `pane-${i}`;
    return (
      <FlexPanes
        className="flex min-h-0 min-w-0 flex-1"
        panes={columns.map((col, ci) => ({
          key: `col:${colKeys[ci] ?? paneKey(col[0])}`,
          grow: companion.panes[col[0]].w,
          className: cn("flex min-h-0 min-w-0 flex-col", ci > 0 && "group-data-app/app:border-l-2 group-data-app/app:border-w-line"),
          before:
            ci > 0 ? (
              <SplitHandle
                dir="col"
                before={companion.panes[columns[ci - 1][0]].w}
                after={companion.panes[col[0]].w}
                label="Resize the columns"
                onDone={(a, b) => changeCompanion((c) => resizePanes(c, [...columns[ci - 1].map((i) => ({ index: i, w: a })), ...col.map((i) => ({ index: i, w: b }))]))}
                onCollapse={(side) => {
                  const prevCol = columns[ci - 1];
                  const prevSplit = companionRef.current;
                  changeCompanion((c) => rehomeHiddenMain(side === "before" ? collapsePanes(c, prevCol, col[0]) : collapsePanes(c, col, prevCol[0])));
                  pushToast({ id: Date.now(), kind: "split.combined", text: "Split combined", action: "Undo", onClick: () => changeCompanion(() => prevSplit) });
                }}
              />
            ) : null,
          node: (
            <FlexPanes
              className="flex min-h-0 min-w-0 flex-1 flex-col"
              panes={col.map((index, ri) => ({
                key: `pane:${paneKey(index)}`,
                grow: companion.panes[index].h,
                className: cn("relative flex min-h-0 min-w-0 flex-col", !plain && "overflow-hidden", ri > 0 && "group-data-app/app:border-t-2 group-data-app/app:border-w-line"),
                before:
                  ri > 0 ? (
                    <SplitHandle
                      dir="row"
                      before={companion.panes[col[ri - 1]].h}
                      after={companion.panes[index].h}
                      label="Resize the panes"
                      onDone={(a, b) => changeCompanion((c) => resizePanes(c, [{ index: col[ri - 1], h: a }, { index, h: b }]))}
                      onCollapse={(side) => {
                        const prevSplit = companionRef.current;
                        changeCompanion((c) => rehomeHiddenMain(side === "before" ? collapsePanes(c, [col[ri - 1]], index) : collapsePanes(c, [index], col[ri - 1])));
                        pushToast({ id: Date.now(), kind: "split.combined", text: "Split combined", action: "Undo", onClick: () => changeCompanion(() => prevSplit) });
                      }}
                    />
                  ) : null,
                node: renderCenterPane(index, main, plain, { top: ri === 0, left: ci === 0 }),
              }))}
            />
          ),
        }))}
      />
    );
  };

  return <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">{tabbed ? renderCenter(panel) : panel}</div>;
});
