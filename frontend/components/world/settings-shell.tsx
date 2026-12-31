"use client";

import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import Glide from "./glide";
import { AnimatePresence, LayoutGroup, motion } from "motion/react";
import { ArrowSquareOut, BookOpenText, CaretLeft, CaretRight, Info, MagnifyingGlass, Tray, X, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { SOLO } from "@/lib/edition";
import { useTabTitle } from "./tab-title";
import { APP_HIDE, BTN_SECONDARY, BTN_SECONDARY_SM, EASE, FOCUS, PIXEL, VIEW_BAR, WINDOW, SIDEBAR_BAR } from "./styles";
import { CollapsibleContent } from "./controls";
import { SEGMENT_SPRING, SPRING_SNAPPY, SWAP_MOTION } from "./motion";
import { FilterField } from "./filter-field";
import { scrollWithin } from "@/lib/scroll";
import { LoadingState, StateReveal } from "./skeleton";
import { ErrorState } from "./error-ui";

export const SEARCH_ROW_FOCUS = {
  "aria-current": true as const,
  tabIndex: -1,
  ref(node: HTMLElement | null) {
    if (!node) return;
    const frame = window.requestAnimationFrame(() => {
      node.focus({ preventScroll: true });
      scrollWithin(node, { block: "center" });
    });
    return () => window.cancelAnimationFrame(frame);
  },
};
export const SEARCH_ROW_RING = "aria-current:ring-2 aria-current:ring-inset aria-current:ring-w-teal";

export interface SettingsControlRef {
  label: string;
  description?: string;
  keywords?: string;
  target?: string;
}

export interface SettingsNavItem {
  id: string;
  label: string;
  group: string;
  icon: Icon;
  keywords?: string;
  badge?: React.ReactNode;
  controls?: SettingsControlRef[];
}

interface SettingsControlHit {
  key: string;
  item: SettingsNavItem;
  control: SettingsControlRef;
  score: number;
}

function highlightMatch(text: string, query: string): React.ReactNode {
  const terms = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((t) => t.length > 0);
  if (terms.length === 0) return text;
  const escaped = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const rx = new RegExp(`(${escaped.join("|")})`, "gi");
  const parts = text.split(rx);
  return parts.map((part, idx) =>
    terms.some((t) => part.toLowerCase() === t) ? (
      <mark key={idx} className="rounded-xs bg-w-gold/25 px-0.5 text-w-strong">
        {part}
      </mark>
    ) : (
      part
    ),
  );
}

function matchSettingScore(terms: string[], primary: string, secondary: string): number {
  const p = primary.toLowerCase();
  const full = `${p} ${secondary.toLowerCase()}`;
  for (const term of terms) {
    if (!full.includes(term)) return 0;
  }
  let score = 10;
  const joined = terms.join(" ");
  if (p === joined) score += 100;
  else if (p.startsWith(joined)) score += 60;
  else if (p.includes(joined)) score += 40;
  for (const term of terms) {
    if (p.includes(term)) score += 15;
  }
  return score;
}

function findSettingNode(root: HTMLElement, needle: string): HTMLElement | null {
  const q = needle.trim().toLowerCase();
  if (!q) return null;
  const rows = [...root.querySelectorAll<HTMLElement>("[data-setting-row]")];
  const exactRow = rows.find((el) => (el.dataset.settingRow ?? "").trim().toLowerCase() === q);
  if (exactRow) return exactRow;
  const subRow = rows.find((el) => (el.dataset.settingRow ?? "").toLowerCase().includes(q));
  if (subRow) return subRow;
  const groups = [...root.querySelectorAll<HTMLElement>("[data-setting-group]")];
  const exactGroup = groups.find((el) => (el.dataset.settingGroup ?? "").trim().toLowerCase() === q);
  if (exactGroup) return exactGroup;
  const subGroup = groups.find((el) => (el.dataset.settingGroup ?? "").toLowerCase().includes(q));
  if (subGroup) return subGroup;
  const headings = [...root.querySelectorAll<HTMLElement>("h2, h3, label, legend, button")];
  const exactHeading = headings.find((el) => (el.textContent ?? "").trim().toLowerCase() === q);
  const subHeading = exactHeading ?? headings.find((el) => (el.textContent ?? "").toLowerCase().includes(q));
  if (!subHeading) return null;
  return subHeading.closest<HTMLElement>("[data-setting-row]") ?? subHeading.closest<HTMLElement>("[data-setting-group]") ?? subHeading.closest<HTMLElement>("section") ?? subHeading;
}

export const CLOSE_BTN = `grid h-8 w-8 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-card text-w-text shadow-[0_2px_0_rgb(var(--w-ink))] transition-[transform,translate,scale,rotate,box-shadow,background-color] ${EASE} hover:bg-w-sand active:translate-y-[2px] active:shadow-none disabled:pointer-events-none disabled:opacity-50 motion-reduce:transform-none touch:h-10 touch:w-10 ${FOCUS}`;
export const GHOST_ICON_BTN = `grid h-8 w-8 shrink-0 place-items-center rounded-lg text-w-muted transition-colors ${EASE} hover:bg-w-sand hover:text-w-strong disabled:opacity-50 touch:h-10 touch:w-10 ${FOCUS} focus-visible:ring-offset-0`;

export function CloseButton({ onClose, label = "Close", title, className }: { onClose: () => void; label?: string; title?: string; className?: string }) {
  return (
    <button type="button" onClick={onClose} aria-label={label} title={title} className={cn(CLOSE_BTN, className)}>
      <X size={16} weight="bold" />
    </button>
  );
}

export function SidebarEdgeToggle({
  open,
  onToggle,
  showLabel,
  hideLabel,
  disabled,
  disabledTitle,
  className,
}: {
  open: boolean;
  onToggle: () => void;
  showLabel: string;
  hideLabel: string;
  disabled?: boolean;
  disabledTitle?: string;
  className?: string;
}) {
  const label = open ? hideLabel : showLabel;
  return (
    <button
      type="button"
      onClick={onToggle}
      disabled={disabled}
      aria-pressed={open}
      aria-label={label}
      title={disabled && disabledTitle ? disabledTitle : label}
      className={cn(
        "group/edge-toggle absolute left-full top-1/2 z-20 grid h-11 -translate-y-1/2 place-items-center border-2 border-w-ink bg-w-paper text-w-text2 shadow-[0_2px_0_rgb(var(--w-ink))] transition-[transform,translate,scale,rotate,background-color,color,box-shadow,border-radius,border-color,width,opacity] duration-300 ease-w-drawer hover:bg-w-sand hover:text-w-strong active:translate-y-[calc(-50%+1px)] active:shadow-none disabled:pointer-events-none disabled:opacity-40 motion-reduce:transition-none",
        open ? "w-6 -translate-x-1/2 rounded-lg" : "w-5 translate-x-0 rounded-l-none rounded-r-lg border-l-0 hover:w-6",
        FOCUS,
        "focus-visible:ring-offset-0",
        className,
      )}
    >
      {open ? (
        <CaretLeft size={12} weight="bold" className="transition-transform duration-150 group-hover/edge-toggle:-translate-x-px" />
      ) : (
        <CaretRight size={12} weight="bold" className="transition-transform duration-150 group-hover/edge-toggle:translate-x-px" />
      )}
    </button>
  );
}

export function ModalHeader({
  section,
  icon: SectionIcon,
  title,
  actions,
  onClose,
}: {
  section: React.ReactNode;
  icon?: Icon;
  title?: React.ReactNode;
  actions?: React.ReactNode;
  onClose?: () => void;
}) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-1 border-b border-w-line pl-4 pr-2">
      <nav aria-label="Breadcrumb" className="flex min-w-0 flex-1 items-center gap-2 text-w-sm">
        <span className={cn("flex shrink-0 items-center gap-1.5", title ? "text-w-muted" : "font-semibold text-w-strong")}>
          {SectionIcon && <SectionIcon size={16} weight="duotone" />}
          {section}
        </span>
        {title && (
          <>
            <CaretRight size={12} weight="bold" aria-hidden className="shrink-0 text-w-faint" />
            <span className="min-w-0 truncate font-semibold text-w-strong">{title}</span>
          </>
        )}
      </nav>
      {actions}
      {onClose && (
        <>
          {actions && <span aria-hidden className="mx-1 h-5 w-px bg-w-line" />}
          <button type="button" onClick={onClose} aria-label="Close" title="Close (Esc)" className={GHOST_ICON_BTN}>
            <X size={16} weight="bold" />
          </button>
        </>
      )}
    </div>
  );
}

export function WindowHeader({
  title,
  subtitle,
  icon: HeadIcon,
  leading,
  actions,
  onClose,
  closeTitle,
  className,
}: {
  title: React.ReactNode;
  subtitle?: React.ReactNode;
  leading?: React.ReactNode;
  icon?: Icon;
  actions?: React.ReactNode;
  onClose?: () => void;
  closeTitle?: string;
  className?: string;
}) {
  const bare = !actions && !leading;
  return (
    <header
      className={cn(
        "flex shrink-0 items-center gap-3 border-b border-w-line px-4 py-3.5 sm:px-5 group-data-app/app:h-15 group-data-app/app:gap-2.5 group-data-app/app:px-4 group-data-app/app:py-0 sm:group-data-app/app:px-5 max-md:h-14! max-md:gap-2.5! max-md:border-solid! max-md:border-w-line! max-md:bg-w-paper max-md:py-0! max-md:pl-4! max-md:pr-3!",
        bare ? "group-data-tabs/app:sr-only" : "group-data-tabs/app:h-auto group-data-tabs/app:border-b-0 group-data-tabs/app:pt-3 group-data-tabs/app:pb-2",
        className,
      )}
    >
      {leading}
      {HeadIcon && (
        <span className="grid h-10 w-10 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))] group-data-app/app:h-8 group-data-app/app:w-8 group-data-app/app:shadow-none group-data-tabs/app:hidden max-md:hidden!">
          <HeadIcon size={18} weight="duotone" />
        </span>
      )}
      <div className="min-w-0 flex-1">
        <h2 title={typeof subtitle === "string" ? subtitle : undefined} className={cn(PIXEL, "truncate text-w-xl leading-tight text-w-strong group-data-app/app:text-w-lg group-data-tabs/app:sr-only max-md:text-w-xl!")}>{title}</h2>
        {subtitle && <p className="mt-0.5 line-clamp-2 text-w-sm text-w-text2 sm:line-clamp-1 group-data-app/app:hidden">{subtitle}</p>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
      {onClose && <CloseButton onClose={onClose} title={closeTitle} className={APP_HIDE} />}
    </header>
  );
}

export function SettingsShell({
  title,
  items,
  active,
  onSelect,
  onClose,
  footer,
  wide = false,
  flow = false,
  startOnPage = false,
  children,
}: {
  title: string;
  footer?: React.ReactNode;
  wide?: boolean;
  flow?: boolean;
  startOnPage?: boolean;
  items: SettingsNavItem[];
  active: string;
  onSelect: (id: string) => void;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const current = items.find((i) => i.id === active) ?? items[0];
  useTabTitle(title);
  const [level, setLevel] = useState<"menu" | "page">(startOnPage ? "page" : "menu");
  const [moved, setMoved] = useState(false);
  useEffect(() => {
    if (startOnPage) setLevel("page");
  }, [startOnPage]);
  const openPage = (id: string) => {
    setMoved(true);
    setLevel("page");
    onSelect(id);
  };
  const backToMenu = () => {
    setMoved(true);
    setLevel("menu");
  };
  const [query, setQuery] = useState("");
  const [cursor, setCursor] = useState(0);
  const searchRef = useRef<HTMLInputElement>(null);
  const trimmedQuery = query.trim();
  const queryTerms = useMemo(
    () =>
      trimmedQuery
        .toLowerCase()
        .split(/\s+/)
        .filter((t) => t.length > 0),
    [trimmedQuery],
  );
  const controlHits = useMemo<SettingsControlHit[]>(() => {
    if (queryTerms.length === 0) return [];
    const hits: SettingsControlHit[] = [];
    for (const item of items) {
      for (const control of item.controls ?? []) {
        const score = matchSettingScore(
          queryTerms,
          control.label,
          `${control.description ?? ""} ${control.keywords ?? ""} ${item.label} ${item.group}`,
        );
        if (score > 0) {
          hits.push({ key: `${item.id}::${control.label}`, item, control, score });
        }
      }
    }
    hits.sort((a, b) => b.score - a.score || a.control.label.localeCompare(b.control.label));
    return hits.slice(0, 24);
  }, [items, queryTerms]);
  const shown = useMemo(() => {
    if (queryTerms.length === 0) return items;
    return items.filter((item) => {
      const hay = `${item.label} ${item.group} ${item.keywords ?? ""} ${(item.controls ?? []).map((c) => `${c.label} ${c.description ?? ""} ${c.keywords ?? ""}`).join(" ")}`.toLowerCase();
      return queryTerms.every((t) => hay.includes(t));
    });
  }, [items, queryTerms]);
  const searchEntries = useMemo(() => {
    if (!trimmedQuery) return [] as Array<{ kind: "control"; hit: SettingsControlHit } | { kind: "section"; item: SettingsNavItem }>;
    const list: Array<{ kind: "control"; hit: SettingsControlHit } | { kind: "section"; item: SettingsNavItem }> = [];
    for (const hit of controlHits) list.push({ kind: "control", hit });
    for (const item of shown) list.push({ kind: "section", item });
    return list;
  }, [trimmedQuery, controlHits, shown]);
  const safeCursor = searchEntries.length > 0 ? Math.min(cursor, searchEntries.length - 1) : 0;
  const groups = shown.reduce<{ name: string; items: SettingsNavItem[] }[]>((acc, item) => {
    const group = acc.find((g) => g.name === item.group);
    if (group) group.items.push(item);
    else acc.push({ name: item.group, items: [item] });
    return acc;
  }, []);
  const scroller = useRef<HTMLDivElement>(null);
  const strip = useRef<HTMLDivElement>(null);
  const navList = useRef<HTMLDivElement>(null);
  const navLayoutId = useId();
  const mounted = useRef(false);
  const flashCleanupRef = useRef<(() => void) | null>(null);
  const [pendingTarget, setPendingTarget] = useState<{ id: string; needle: string; seq: number } | null>(null);
  const jumpSeqRef = useRef(0);

  const jumpToSetting = (id: string, needle?: string, narrow = false) => {
    if (narrow) openPage(id);
    else onSelect(id);
    setQuery("");
    setCursor(0);
    if (needle) {
      jumpSeqRef.current += 1;
      setPendingTarget({ id, needle, seq: jumpSeqRef.current });
    } else {
      setPendingTarget(null);
    }
  };

  const activateSearchEntry = (index: number, narrow = false) => {
    const entry = searchEntries[index];
    if (!entry) return;
    if (entry.kind === "control") {
      jumpToSetting(entry.hit.item.id, entry.hit.control.target ?? entry.hit.control.label, narrow);
    } else {
      jumpToSetting(entry.item.id, undefined, narrow);
    }
  };

  useLayoutEffect(() => {
    const smooth = mounted.current;
    mounted.current = true;
    if (!pendingTarget || pendingTarget.id !== active) {
      scroller.current?.scrollTo({ top: 0 });
    }
    scrollWithin(navList.current?.querySelector(`[data-side="${CSS.escape(active)}"]`), { block: "nearest", smooth });
    const chip = strip.current?.querySelector<HTMLElement>(`[data-nav="${CSS.escape(active)}"]`);
    if (chip && strip.current) strip.current.scrollTo({ left: chip.offsetLeft - 16 });
  }, [active, pendingTarget]);

  useEffect(() => {
    if (!pendingTarget || pendingTarget.id !== active) return;
    let cancelled = false;
    let tries = 0;
    let timer = 0;
    let frame = 0;
    const applyFlash = (el: HTMLElement) => {
      flashCleanupRef.current?.();
      scrollWithin(el, { block: "center", smooth: true });
      const classes = ["rounded-lg", "motion-safe:animate-w-flash"];
      el.classList.remove(...classes);
      void el.offsetWidth;
      el.classList.add(...classes);
      const clearTimer = window.setTimeout(() => {
        el.classList.remove(...classes);
      }, 2800);
      flashCleanupRef.current = () => {
        window.clearTimeout(clearTimer);
        el.classList.remove(...classes);
      };
    };
    const probe = () => {
      if (cancelled) return;
      const root = scroller.current;
      const found = root ? findSettingNode(root, pendingTarget.needle) : null;
      if (found) {
        applyFlash(found);
        setPendingTarget(null);
        return;
      }
      tries += 1;
      if (tries < 16) {
        timer = window.setTimeout(() => {
          frame = window.requestAnimationFrame(probe);
        }, 75);
      } else {
        setPendingTarget(null);
      }
    };
    frame = window.requestAnimationFrame(probe);
    return () => {
      cancelled = true;
      window.cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [active, pendingTarget]);

  useEffect(() => () => flashCleanupRef.current?.(), []);

  return (
    <div role="dialog" aria-modal="true" aria-label={title} className={cn(WINDOW, "@container pointer-events-auto mx-auto flex h-full w-full overflow-hidden")}>
      <nav aria-label={`${title} sections`} className="hidden w-52 shrink-0 flex-col border-r border-w-line bg-w-sand/50 @2xl:flex @5xl:w-64">
        <div className={SIDEBAR_BAR}>
          <FilterField
            inputRef={searchRef}
            value={query}
            onChange={(next) => {
              setQuery(next);
              setCursor(0);
            }}
            placeholder={`Search ${title.toLowerCase()}`}
            onEnter={() => activateSearchEntry(safeCursor, false)}
            onArrowDown={() => setCursor((c) => (searchEntries.length > 0 ? (c + 1) % searchEntries.length : 0))}
            onArrowUp={() => setCursor((c) => (searchEntries.length > 0 ? (c - 1 + searchEntries.length) % searchEntries.length : 0))}
            className="min-w-0 flex-1"
          />
        </div>
        <div ref={navList} className="scrollbar-hover relative min-h-0 flex-1 space-y-4 overflow-y-auto scrollbar-gutter-stable px-3 pb-4 pt-1 [&_button]:scroll-my-3">
          <AnimatePresence mode="wait" initial={false}>
          {trimmedQuery ? (
            <motion.div key="search-results" {...SWAP_MOTION} className="space-y-4">
              {searchEntries.length === 0 ? (
                <div className="space-y-2.5 pt-1">
                  <ListEmpty search>No settings match “{trimmedQuery}”.</ListEmpty>
                  <button
                    type="button"
                    onClick={() => {
                      setQuery("");
                      searchRef.current?.focus();
                    }}
                    className={cn(BTN_SECONDARY_SM, "w-full justify-center")}
                  >
                    Clear search
                  </button>
                </div>
              ) : (
                <LayoutGroup id={`${navLayoutId}-search`}>
                  {controlHits.length > 0 && (
                    <div>
                      <p className="mb-1.5 flex items-center justify-between px-2.5 text-w-2xs font-semibold tracking-[0.03em] text-w-muted/90">
                        <span>Settings</span>
                        <span className="tabular-nums text-w-faint">{controlHits.length}</span>
                      </p>
                      <ul className="space-y-0.5">
                        {controlHits.map((hit, idx) => {
                          const selected = idx === safeCursor;
                          return (
                            <li key={hit.key}>
                              <button
                                type="button"
                                onMouseEnter={() => setCursor(idx)}
                                onClick={() => jumpToSetting(hit.item.id, hit.control.target ?? hit.control.label, false)}
                                className={cn(
                                  "relative isolate flex w-full items-start gap-2.5 rounded-lg px-2.5 py-2 text-left transition-colors",
                                  EASE,
                                  FOCUS,
                                  "focus-visible:ring-offset-0",
                                  selected ? "text-w-strong" : "text-w-text2 hover:text-w-strong",
                                )}
                              >
                                {selected && (
                                  <motion.span
                                    layoutId="settings-search-cursor"
                                    transition={SPRING_SNAPPY}
                                    aria-hidden
                                    className="pointer-events-none absolute inset-0 -z-10 rounded-lg bg-w-paper ring-1 ring-inset ring-w-line2"
                                  />
                                )}
                                <hit.item.icon size={15} weight="duotone" className={cn("mt-0.5 shrink-0", selected ? "text-w-link" : "text-w-muted")} />
                                <span className="min-w-0 flex-1">
                                  <span className="block truncate text-w-sm font-medium leading-snug text-w-strong">
                                    {highlightMatch(hit.control.label, trimmedQuery)}
                                  </span>
                                  <span className="mt-0.5 flex items-center gap-1 truncate text-w-2xs text-w-muted">
                                    <span className="truncate">{hit.item.group}</span>
                                    <CaretRight size={9} weight="bold" aria-hidden className="shrink-0 text-w-faint" />
                                    <span className="truncate font-medium text-w-text2">{hit.item.label}</span>
                                  </span>
                                  {hit.control.description && (
                                    <span className="mt-0.5 block truncate text-w-2xs text-w-faint">
                                      {highlightMatch(hit.control.description, trimmedQuery)}
                                    </span>
                                  )}
                                </span>
                              </button>
                            </li>
                          );
                        })}
                      </ul>
                    </div>
                  )}
                  {shown.length > 0 && (
                    <div>
                      <p className="mb-1.5 flex items-center justify-between px-2.5 text-w-2xs font-semibold tracking-[0.03em] text-w-muted/90">
                        <span>Sections</span>
                        <span className="tabular-nums text-w-faint">{shown.length}</span>
                      </p>
                      <ul className="space-y-0.5">
                        {shown.map((item, idx) => {
                          const entryIndex = controlHits.length + idx;
                          const selected = entryIndex === safeCursor;
                          return (
                            <li key={item.id}>
                              <button
                                type="button"
                                onMouseEnter={() => setCursor(entryIndex)}
                                onClick={() => jumpToSetting(item.id, undefined, false)}
                                data-side={item.id}
                                className={cn(
                                  "relative isolate flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-w-sm transition-colors",
                                  EASE,
                                  FOCUS,
                                  "focus-visible:ring-offset-0",
                                  selected ? "font-semibold text-w-strong" : "font-medium text-w-text2 hover:text-w-strong",
                                )}
                              >
                                {selected && (
                                  <motion.span
                                    layoutId="settings-search-cursor"
                                    transition={SPRING_SNAPPY}
                                    aria-hidden
                                    className="pointer-events-none absolute inset-0 -z-10 rounded-lg bg-w-paper ring-1 ring-inset ring-w-line2"
                                  />
                                )}
                                <item.icon size={16} weight={selected ? "duotone" : "bold"} className={cn("shrink-0", selected ? "text-w-link" : "text-w-muted")} />
                                <span className="min-w-0 flex-1 truncate">{highlightMatch(item.label, trimmedQuery)}</span>
                                <span className="shrink-0 text-w-2xs text-w-faint">{item.group}</span>
                              </button>
                            </li>
                          );
                        })}
                      </ul>
                    </div>
                  )}
                </LayoutGroup>
              )}
            </motion.div>
          ) : (
            <motion.div key="section-tree" {...SWAP_MOTION} className="space-y-4">
              <Glide hover=".nav-off" className="rounded-lg bg-w-paper/70" />
              <LayoutGroup id={navLayoutId}>
              {groups.map((group) => (
                <div key={group.name}>
                  {group.name ? <p className="mb-1.5 px-2.5 text-w-2xs font-semibold tracking-[0.03em] text-w-muted/90">{group.name}</p> : null}
                  <ul className="space-y-0.5">
                    {group.items.map((item) => {
                      const on = item.id === current.id;
                      return (
                        <li key={item.id}>
                          <button
                            type="button"
                            onClick={() => jumpToSetting(item.id, undefined, false)}
                            data-side={item.id}
                            aria-current={on ? "page" : undefined}
                            className={cn(
                              "relative isolate flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-w-sm transition-colors",
                              EASE,
                              FOCUS,
                              "focus-visible:ring-offset-0",
                              on ? "font-semibold text-w-strong" : "nav-off font-medium text-w-text2 hover:text-w-text",
                            )}
                          >
                            {on && <motion.span layoutId="settings-nav-pill" layoutDependency={item.id} transition={SEGMENT_SPRING} aria-hidden className="pointer-events-none absolute inset-0 -z-10 rounded-lg bg-w-paper ring-1 ring-inset ring-w-line2" />}
                            <item.icon size={16} weight={on ? "duotone" : "bold"} className={cn("shrink-0", on ? "text-w-link" : "text-w-muted")} />
                            <span className="min-w-0 flex-1 truncate">{item.label}</span>
                            {item.badge}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ))}
              </LayoutGroup>
            </motion.div>
          )}
          </AnimatePresence>
        </div>
        {footer && <div className="border-t-2 border-w-line p-3">{footer}</div>}
      </nav>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className={cn(VIEW_BAR, "gap-2.5 bg-w-paper pl-4 pr-3 @2xl:pl-8", level === "menu" && "group-data-tabs/app:@max-2xl:hidden")}>
          {level === "page" && (
            <button type="button" onClick={backToMenu} aria-label={`Back to ${title}`} className={cn("-ml-2 grid h-10 w-10 shrink-0 place-items-center rounded-lg text-w-text transition-colors hover:bg-w-sand active:bg-w-sand @2xl:hidden", FOCUS, "focus-visible:ring-offset-0")}>
              <CaretLeft size={18} weight="bold" />
            </button>
          )}
          <nav aria-label="Breadcrumb" className="min-w-0 flex-1">
            <ol className={cn(PIXEL, "flex min-w-0 items-center gap-2 text-w-xl leading-tight @2xl:font-sans @2xl:text-w-base @2xl:font-normal @2xl:tracking-normal")}>
              <li className={cn("shrink-0", level === "page" && "hidden @2xl:block")}>
                <button type="button" onClick={() => onSelect(items[0].id)} className={cn("rounded transition-colors hover:text-w-text", level === "menu" ? "font-semibold text-w-strong @2xl:font-normal @2xl:text-w-muted" : "text-w-muted", FOCUS, "focus-visible:ring-offset-0")}>
                  {title}
                </button>
              </li>
              <li aria-hidden className={cn("shrink-0 text-w-faint", level === "page" ? "hidden @2xl:block" : "hidden @2xl:block")}>
                <CaretRight size={12} weight="bold" />
              </li>
              <li aria-current="page" className={cn("truncate font-semibold text-w-strong", level === "menu" && "hidden @2xl:block")}>
                {current.label}
              </li>
            </ol>
          </nav>
          <CloseButton onClose={onClose} className="group-data-app-rail/app:hidden" />
        </header>

        {level === "menu" && (
          <div key="menu" className={cn("flex min-h-0 flex-1 flex-col overflow-y-auto scrollbar-gutter-stable @2xl:hidden", moved && "motion-safe:animate-w-pop-in")} aria-label={`${title} sections`}>
            <div className="sticky top-0 z-10 mx-auto w-full max-w-2xl bg-w-paper px-4 pb-1 pt-4">
              <FilterField
                value={query}
                onChange={(next) => {
                  setQuery(next);
                  setCursor(0);
                }}
                placeholder={`Search ${title.toLowerCase()}`}
                onEnter={() => activateSearchEntry(safeCursor, true)}
                onArrowDown={() => setCursor((c) => (searchEntries.length > 0 ? (c + 1) % searchEntries.length : 0))}
                onArrowUp={() => setCursor((c) => (searchEntries.length > 0 ? (c - 1 + searchEntries.length) % searchEntries.length : 0))}
                className="w-full"
              />
            </div>
            <div className="mx-auto w-full max-w-2xl space-y-5 px-4 pb-8 pt-3">
              {trimmedQuery ? (
                searchEntries.length === 0 ? (
                  <div className="space-y-3 motion-safe:animate-w-view-in">
                    <ListEmpty search>No settings match “{trimmedQuery}”.</ListEmpty>
                    <button type="button" onClick={() => setQuery("")} className={BTN_SECONDARY_SM}>
                      Clear search
                    </button>
                  </div>
                ) : (
                  <div className="space-y-5 motion-safe:animate-w-view-in">
                    {controlHits.length > 0 && (
                      <section>
                        <p className="mb-1.5 px-3 text-w-xs font-semibold text-w-muted">Settings</p>
                        <ul className="divide-y-2 divide-w-line overflow-hidden rounded-xl border-2 border-w-line bg-w-card/70">
                          {controlHits.map((hit) => (
                            <li key={hit.key}>
                              <button
                                type="button"
                                onClick={() => jumpToSetting(hit.item.id, hit.control.target ?? hit.control.label, true)}
                                className={cn("flex min-h-12 w-full items-center gap-3 px-3 py-2 text-left transition-colors duration-100 hover:bg-w-sand/60 active:bg-w-sand touch:min-h-14", FOCUS, "focus-visible:ring-inset focus-visible:ring-offset-0")}
                              >
                                <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-w-sand text-w-link">
                                  <hit.item.icon size={17} weight="duotone" />
                                </span>
                                <span className="min-w-0 flex-1">
                                  <span className="block truncate text-w-sm font-medium text-w-strong">
                                    {highlightMatch(hit.control.label, trimmedQuery)}
                                  </span>
                                  <span className="mt-0.5 flex items-center gap-1 truncate text-w-xs text-w-muted">
                                    <span className="truncate">{hit.item.group}</span>
                                    <CaretRight size={10} weight="bold" aria-hidden className="shrink-0 text-w-faint" />
                                    <span className="truncate font-medium text-w-text2">{hit.item.label}</span>
                                  </span>
                                </span>
                                <CaretRight size={14} weight="bold" className="shrink-0 text-w-faint" />
                              </button>
                            </li>
                          ))}
                        </ul>
                      </section>
                    )}
                    {shown.length > 0 && (
                      <section>
                        <p className="mb-1.5 px-3 text-w-xs font-semibold text-w-muted">Sections</p>
                        <ul className="divide-y-2 divide-w-line overflow-hidden rounded-xl border-2 border-w-line bg-w-card/70">
                          {shown.map((item) => (
                            <li key={item.id}>
                              <button
                                type="button"
                                onClick={() => jumpToSetting(item.id, undefined, true)}
                                className={cn("flex min-h-11 w-full items-center gap-3 px-3 py-1.5 text-left transition-colors duration-100 hover:bg-w-sand/60 active:bg-w-sand touch:min-h-13 touch:py-2", FOCUS, "focus-visible:ring-inset focus-visible:ring-offset-0")}
                              >
                                <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-w-sand text-w-link">
                                  <item.icon size={17} weight="duotone" />
                                </span>
                                <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-text touch:text-w-base">
                                  {highlightMatch(item.label, trimmedQuery)}
                                </span>
                                <span className="shrink-0 text-w-xs text-w-faint">{item.group}</span>
                                <CaretRight size={14} weight="bold" className="shrink-0 text-w-faint" />
                              </button>
                            </li>
                          ))}
                        </ul>
                      </section>
                    )}
                  </div>
                )
              ) : (
                groups.map((group) => (
                  <section key={group.name}>
                    <p className="mb-1.5 px-3 text-w-xs font-semibold text-w-muted">{group.name}</p>
                    <ul className="divide-y-2 divide-w-line overflow-hidden rounded-xl border-2 border-w-line bg-w-card/70">
                      {group.items.map((item) => (
                        <li key={item.id}>
                          <button
                            type="button"
                            onClick={() => jumpToSetting(item.id, undefined, true)}
                            className={cn("flex min-h-11 w-full items-center gap-3 px-3 py-1.5 text-left transition-colors duration-100 hover:bg-w-sand/60 active:bg-w-sand touch:min-h-13 touch:py-2", FOCUS, "focus-visible:ring-inset focus-visible:ring-offset-0")}
                          >
                            <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-w-sand text-w-link">
                              <item.icon size={17} weight="duotone" />
                            </span>
                            <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-text touch:text-w-base">{item.label}</span>
                            {item.badge}
                            <CaretRight size={14} weight="bold" className="shrink-0 text-w-faint" />
                          </button>
                        </li>
                      ))}
                    </ul>
                  </section>
                ))
              )}
            </div>
          </div>
        )}

        <div ref={scroller} className={cn("min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable", level === "menu" ? "hidden @2xl:block" : moved && "motion-safe:animate-w-push-in @2xl:animate-none")}>
            <div
              key={current.id}
              className={cn("motion-safe:animate-w-view-in mx-auto w-full space-y-8 px-4 pb-10 pt-6 @2xl:px-8 @2xl:pt-8", wide ? "max-w-6xl @7xl:max-w-7xl" : "max-w-3xl @7xl:max-w-5xl", flow && "@5xl:grid @5xl:max-w-6xl @5xl:grid-cols-2 @5xl:items-start @5xl:gap-x-10 @5xl:gap-y-8 @5xl:space-y-0 @5xl:[&>*:has(table)]:col-span-full @5xl:[&>*:has([data-wide])]:col-span-full @5xl:[&>*:only-child]:col-span-full")}
            >
              {children}
            </div>
        </div>
      </div>
    </div>
  );
}

export const COUNT_PILL = "rounded-md bg-w-sand px-1.5 py-0.5 text-w-xs font-semibold tabular-nums text-w-text2";

export function Disclose({ open, children, className }: { open: boolean; children: React.ReactNode; className?: string }) {
  return (
    <CollapsibleContent open={open} contentClassName={className}>
      {children}
    </CollapsibleContent>
  );
}

export function Loaded({
  ready,
  label = "Loading",
  variant = "rows",
  rows = 3,
  children,
  className,
  error,
  onRetry,
}: {
  ready: boolean;
  label?: string;
  variant?: "rows" | "cards" | "inline" | "panel";
  rows?: number;
  children: React.ReactNode;
  className?: string;
  error?: string | null;
  onRetry?: () => unknown;
}) {
  const stateKey = error && !ready ? "error" : !ready ? "loading" : "ready";
  return (
    <StateReveal stateKey={stateKey} className={stateKey === "ready" ? className : undefined}>
      {error && !ready ? (
        <ErrorState size="lg" title={error} description="Check your connection and try again." onRetry={onRetry} className="min-h-72 justify-center" />
      ) : !ready ? (
        <LoadingState label={label} variant={variant} rows={rows} />
      ) : (
        children
      )}
    </StateReveal>
  );
}

export function SettingsGroup({ title, description, action, children, id }: { title?: string; description?: React.ReactNode; action?: React.ReactNode; children: React.ReactNode; id?: string }) {
  return (
    <section id={id} data-setting-group={title} className="space-y-3">
      {(title || description || action) && (
        <div className={cn("flex gap-3 px-1", title ? "items-end" : "items-center")}>
          {(title || description) && (
            <div className="min-w-0 flex-1">
              {title && <h3 className="text-w-base font-semibold tracking-[-0.01em] text-w-strong">{title}</h3>}
              {description && <p className={cn("max-w-prose text-w-sm leading-snug text-w-muted", title && "mt-0.5")}>{description}</p>}
            </div>
          )}
          {action}
        </div>
      )}
      {children}
    </section>
  );
}

export function SettingsCard({ children, className, rows = false }: { children: React.ReactNode; className?: string; rows?: boolean }) {
  return <div className={cn("overflow-hidden rounded-xl border border-w-line2/70 bg-w-card/75 shadow-[0_1px_2px_rgb(var(--w-ink)/0.04)]", rows ? "divide-y divide-w-line/80" : "p-4", className)}>{children}</div>;
}

export function SettingsRow({ title, description, control, children, htmlFor }: { title: React.ReactNode; description?: React.ReactNode; control?: React.ReactNode; children?: React.ReactNode; htmlFor?: string }) {
  const Label = htmlFor ? "label" : "div";
  return (
    <div data-setting-row={typeof title === "string" ? title : undefined} className="px-4 py-3">
      <div className="flex flex-col gap-2.5 @lg:flex-row @lg:flex-wrap @lg:items-center @lg:justify-between @lg:gap-x-6 @lg:gap-y-2.5">
        <Label htmlFor={htmlFor} className="min-w-0 flex-1 @lg:flex-[1_1_14rem]">
          <span className="block text-w-sm font-medium text-w-strong">{title}</span>
          {description && <span className="mt-0.5 block max-w-prose text-w-xs leading-snug text-w-muted">{description}</span>}
        </Label>
        {control && <div className="flex max-w-full shrink-0 flex-wrap items-center gap-2">{control}</div>}
      </div>
      {children && <div className="mt-3 empty:hidden">{children}</div>}
    </div>
  );
}

const DARK_SWITCH_TRACK = "in-data-[theme=dark]:border-w-line2 in-data-[theme=dark]:shadow-none";

export function switchTrack(checked: boolean) {
  return cn(
    "relative inline-flex shrink-0 items-center rounded-md border-2 border-w-ink transition-[background-color,border-color] duration-200 ease-w-out motion-reduce:transition-none",
    DARK_SWITCH_TRACK,
    checked ? "bg-w-teal in-data-[theme=dark]:border-w-teal2 in-data-[theme=dark]:bg-w-teal2" : "bg-w-field shadow-[inset_0_2px_0_rgb(var(--w-ink)/0.12)] in-data-[theme=dark]:bg-w-sand",
  );
}

export function switchKnob(checked: boolean) {
  return cn(
    "rounded-[0.25rem] border-2 border-w-ink bg-w-paper shadow-[0_2px_0_rgb(var(--w-ink))] transition-[transform,translate,scale,rotate,width,background-color] duration-200 ease-w-out motion-reduce:transition-none in-data-[theme=dark]:border-transparent in-data-[theme=dark]:shadow-[0_1px_2px_rgb(0_0_0/0.4)]",
    checked ? "in-data-[theme=dark]:bg-w-strong" : "in-data-[theme=dark]:bg-w-muted",
  );
}

export function SwitchMark({ checked, className }: { checked: boolean; className?: string }) {
  return (
    <span aria-hidden className={cn(switchTrack(checked), "h-4 w-7 p-px", className)}>
      <span className={cn(switchKnob(checked), "h-2.5 w-2.5 border-0 shadow-none in-data-[theme=dark]:shadow-none", checked ? "translate-x-3" : "translate-x-0")} />
    </span>
  );
}

export function Switch({ checked, onChange, label, disabled, id }: { checked: boolean; onChange: (next: boolean) => void; label: string; disabled?: boolean; id?: string }) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn("group/switch h-6 w-11 disabled:cursor-not-allowed disabled:opacity-50", switchTrack(checked), FOCUS)}
    >
      <span
        className={cn(
          "h-4 w-4 group-active/switch:w-5",
          switchKnob(checked),
          checked ? "translate-x-[1.3rem] group-active/switch:translate-x-[1.05rem]" : "translate-x-0.5",
        )}
      />
    </button>
  );
}

export function ListEmpty({ children, search = false, as: Tag = "p", className }: { children: React.ReactNode; search?: boolean; as?: "p" | "li" | "div"; className?: string }) {
  const Glyph = search ? MagnifyingGlass : Tray;
  const inline = !!className && /\b(p-0|px-0|px-1)\b/.test(className);
  return (
    <Tag
      className={cn(
        inline
          ? "flex items-start gap-2 py-2 text-w-xs font-medium leading-relaxed tracking-[0.01em] text-w-muted motion-safe:animate-w-view-in"
          : "flex items-center gap-2.5 rounded-xl border-2 border-dashed border-w-line2 bg-w-card/55 px-3 py-2.5 text-w-xs font-medium leading-snug tracking-[0.01em] text-w-text2 motion-safe:animate-w-view-in",
        className,
      )}
    >
      {inline ? (
        <Glyph size={14} weight="duotone" aria-hidden className="mt-0.5 shrink-0 text-w-faint" />
      ) : (
        <span aria-hidden className="grid size-6 shrink-0 place-items-center rounded-lg border border-w-line2 bg-w-paper/85 text-w-muted">
          <Glyph size={13} weight="duotone" />
        </span>
      )}
      <span className="min-w-0">{children}</span>
    </Tag>
  );
}

export type DocsRef = { slug: string; label?: string };

function docsHref(slug: string): string {
  return `/docs/${encodeURIComponent(slug)}`;
}

export function DocsButton({ docs, size = "md" }: { docs: DocsRef; size?: "sm" | "md" }) {
  return (
    <a href={docsHref(docs.slug)} target="_blank" rel="noopener noreferrer" className={size === "md" ? BTN_SECONDARY : BTN_SECONDARY_SM}>
      <BookOpenText size={size === "md" ? 15 : 13} weight="bold" />
      {docs.label ?? "Read the guide"}
    </a>
  );
}

function DocsLink({ docs }: { docs: DocsRef }) {
  return (
    <a
      href={docsHref(docs.slug)}
      target="_blank"
      rel="noopener noreferrer"
      className={cn("mt-1 inline-flex items-center gap-1 whitespace-nowrap rounded-sm text-w-xs font-semibold text-w-link underline decoration-w-link/30 underline-offset-3 transition-[text-decoration-color] duration-150 hover:decoration-w-link", FOCUS, "focus-visible:ring-offset-0")}
    >
      {docs.label ?? "Read the guide"}
      <ArrowSquareOut size={11} weight="bold" />
    </a>
  );
}

function LargeEmptyState({ icon: StateIcon, title, description, action, docs, className }: { icon: Icon; title: string; description?: React.ReactNode; action?: React.ReactNode; docs?: DocsRef; className?: string }) {
  return (
    <div className={cn("flex flex-col items-center px-4 py-6 text-center motion-safe:animate-w-view-in sm:px-6 sm:py-8", className)}>
      <span aria-hidden className="relative h-21 w-30">
        <span className="absolute bottom-1 left-2 h-14 w-16 rounded-xl border-2 border-w-line2 bg-w-sand/70 rotate-[-9deg]" />
        <span className="absolute bottom-1 right-2 h-14 w-16 rounded-xl border-2 border-dashed border-w-line2 bg-w-paper rotate-[8deg]" />
        <span className="absolute left-1/2 top-0 -ml-8 grid h-16 w-16 place-items-center rounded-xl border-2 border-w-ink bg-w-card text-w-text2 shadow-[0_3px_0_rgb(var(--w-ink))] -rotate-2 motion-safe:animate-[w-pop_260ms_cubic-bezier(0.22,1,0.36,1)_40ms_both]">
          <StateIcon size={28} weight="duotone" />
        </span>
      </span>
      <p className="mt-5 text-balance text-w-base font-semibold text-w-strong">{title}</p>
      {description && <p className="mt-1.5 max-w-sm text-pretty text-w-sm leading-relaxed text-w-muted">{description}</p>}
      {(action || (docs && !SOLO)) && (
        <div className="mt-5 flex flex-wrap items-center justify-center gap-2">
          {action}
          {docs && !SOLO && <DocsButton docs={docs} />}
        </div>
      )}
    </div>
  );
}

export function EmptyState({
  icon: StateIcon,
  title,
  description,
  action,
  docs,
  className,
  size = "md",
}: {
  icon: Icon;
  title: string;
  description?: React.ReactNode;
  action?: React.ReactNode;
  docs?: DocsRef;
  className?: string;
  size?: "md" | "lg";
}) {
  if (size === "lg") return <LargeEmptyState icon={StateIcon} title={title} description={description} action={action} docs={docs} className={className} />;
  return (
    <div className={cn("flex flex-wrap items-center gap-3.5 rounded-xl border-2 border-dashed border-w-line2 bg-w-card/55 px-4 py-4 motion-safe:animate-w-view-in", className)}>
      <span className="grid h-10 w-10 shrink-0 -rotate-2 place-items-center rounded-xl border-2 border-w-ink bg-w-paper text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
        <StateIcon size={20} weight="duotone" />
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-pretty text-w-sm font-semibold text-w-strong">{title}</p>
        {description && <p className="mt-0.5 text-pretty text-w-xs leading-relaxed text-w-muted">{description}</p>}
        {docs && !SOLO && <DocsLink docs={docs} />}
      </div>
      {action && <div className="shrink-0 max-sm:basis-full max-sm:pl-13">{action}</div>}
    </div>
  );
}

const EMPTY_TOP = 0.24;
const EMPTY_EDGE = 24;
const EMPTY_FRAME = "[data-companion-body],[role=dialog],[role=region]";

export function EmptyStage({ children, className }: { children: React.ReactNode; className?: string }) {
  const stageRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const stage = stageRef.current;
    const body = bodyRef.current;
    if (!stage || !body) return;
    const frame = stage.parentElement?.closest<HTMLElement>(EMPTY_FRAME) ?? stage;
    let last = -1;
    const place = () => {
      const f = frame.getBoundingClientRect();
      const s = stage.getBoundingClientRect();
      if (!s.height) return;
      const wanted = f.top + f.height * EMPTY_TOP - s.top;
      const room = s.height - body.offsetHeight - EMPTY_EDGE;
      const top = Math.round(Math.max(EMPTY_EDGE, Math.min(wanted, room)));
      if (top === last) return;
      last = top;
      stage.style.setProperty("--empty-top", `${top}px`);
    };
    const observer = new ResizeObserver(place);
    observer.observe(stage, { box: "border-box" });
    observer.observe(body);
    if (frame !== stage) observer.observe(frame);
    place();
    return () => observer.disconnect();
  }, []);
  return (
    <div ref={stageRef} className={cn("flex min-h-0 flex-1 flex-col overflow-y-auto px-5 pb-6 pt-(--empty-top,2rem)", className)}>
      <div ref={bodyRef} className="flex w-full flex-col items-center">
        {children}
      </div>
    </div>
  );
}

export function InfoNote({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <p className={cn("flex items-start gap-2 rounded-lg border border-w-line/80 bg-w-sand/35 px-3 py-2 text-w-xs leading-relaxed text-w-text2", className)}>
      <Info size={14} weight="bold" className="mt-0.5 shrink-0 text-w-muted" />
      <span>{children}</span>
    </p>
  );
}
