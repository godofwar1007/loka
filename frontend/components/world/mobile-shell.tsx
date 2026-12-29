"use client";

import { startTransition, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, LayoutGroup, motion, useDragControls, useMotionValue, useReducedMotion, animate, type PanInfo, type Transition } from "motion/react";
import { DotsThreeOutline, MapTrifold, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { portraitRendering } from "./channel-ui";
import type { Slot } from "./hud";
import { EASE_SMOOTH } from "./motion";
import { FOCUS, PIXEL } from "./styles";

export function useMediaQuery(query: string, server = false): boolean {
  return useSyncExternalStore(
    (notify) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", notify);
      return () => list.removeEventListener("change", notify);
    },
    () => window.matchMedia(query).matches,
    () => server,
  );
}

export const TAB_BAR_H = "calc(4.25rem + env(safe-area-inset-bottom))";

const SHEET_SPRING = { type: "spring", bounce: 0, visualDuration: 0.34 } as const;
const CLOSE_AT = 96;
const FLING = 520;

export function useSheetDismiss(open: boolean, onClose: () => void) {
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      e.preventDefault();
      close.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);
}

export function Sheet({
  open,
  onClose,
  label,
  title,
  children,
  className,
  bodyClassName,
  full = false,
}: {
  open: boolean;
  onClose: () => void;
  label: string;
  title?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
  full?: boolean;
}) {
  const [mounted, setMounted] = useState(false);
  useEffect(() => setMounted(true), []);
  useSheetDismiss(open, onClose);
  if (!mounted) return null;
  return createPortal(
    <AnimatePresence>
      {open && (
        <SheetBody key="sheet" onClose={onClose} label={label} title={title} className={className} bodyClassName={bodyClassName} full={full}>
          {children}
        </SheetBody>
      )}
    </AnimatePresence>,
    document.body,
  );
}

function SheetBody({ onClose, label, title, children, className, bodyClassName, full }: { onClose: () => void; label: string; title?: ReactNode; children: ReactNode; className?: string; bodyClassName?: string; full: boolean }) {
  const controls = useDragControls();
  const y = useMotionValue(0);
  const scroller = useRef<HTMLDivElement>(null);
  const end = (_: unknown, info: PanInfo) => {
    const projected = info.offset.y + (info.velocity.y / 1000) * (0.998 / (1 - 0.998));
    if (projected > CLOSE_AT * 2 || info.offset.y > CLOSE_AT * 1.5) onClose();
    else animate(y, 0, { ...SHEET_SPRING, velocity: info.velocity.y });
  };
  const startFromBody = (e: React.PointerEvent) => {
    const box = scroller.current;
    if (e.pointerType === "mouse" || !box || box.scrollTop > 0) return;
    const target = e.target as HTMLElement;
    if (target.closest("input, textarea, [contenteditable=true], [data-no-sheet-drag]")) return;
    controls.start(e);
  };
  return (
    <div data-world-sheet className="fixed inset-0 z-150 flex flex-col justify-end">
      <motion.button
        type="button"
        aria-label="Close"
        tabIndex={-1}
        onClick={onClose}
        initial={{ opacity: 0 }}
        animate={{ opacity: 1, transition: { duration: 0.2, ease: EASE_SMOOTH } }}
        exit={{ opacity: 0, transition: { duration: 0.18, ease: EASE_SMOOTH } }}
        className="absolute inset-0 cursor-default bg-w-scrim/45 backdrop-blur-[1px]"
      />
      <motion.div
        role="dialog"
        aria-modal="true"
        aria-label={label}
        drag="y"
        dragControls={controls}
        dragListener={false}
        dragConstraints={{ top: 0, bottom: 0 }}
        dragElastic={{ top: 0.04, bottom: 0.9 }}
        onDragEnd={end}
        style={{ y }}
        initial={{ y: "100%" }}
        animate={{ y: 0, transition: SHEET_SPRING }}
        exit={{ y: "100%", transition: { type: "spring", bounce: 0, visualDuration: 0.26 } }}
        className={cn(
          "relative flex w-full flex-col overflow-hidden rounded-t-[1.25rem] border-2 border-b-0 border-w-ink bg-w-paper text-w-text shadow-[0_-12px_40px_-12px_rgb(0_0_0/0.45)] motion-reduce:transition-none",
          full ? "h-[calc(100svh-2.5rem)]" : "max-h-[calc(100svh-2.5rem)]",
          className,
        )}
      >
        <div onPointerDown={(e) => controls.start(e)} className="shrink-0 cursor-grab touch-none select-none pb-1 pt-2 active:cursor-grabbing">
          <span aria-hidden className="mx-auto block h-1.5 w-10 rounded-full bg-w-line2" />
          {title && <div className="px-4 pb-1 pt-2">{title}</div>}
        </div>
        <div ref={scroller} onPointerDown={startFromBody} className={cn("min-h-0 flex-1 overflow-y-auto overscroll-contain pb-[max(1rem,env(safe-area-inset-bottom))]", bodyClassName)}>
          {children}
        </div>
      </motion.div>
    </div>
  );
}

export type TabSlot = Pick<Slot, "key" | "label" | "icon" | "image" | "badge" | "badgeLabel" | "onClick" | "hint">;

const TAB_ORDER = ["N", "C", "Q"];
const DESK_ONLY = new Set(["O", "I"]);

export function splitTabs(slots: TabSlot[]): { tabs: TabSlot[]; rest: TabSlot[] } {
  const tabs = TAB_ORDER.map((key) => slots.find((s) => s.key === key)).filter((s): s is TabSlot => Boolean(s));
  for (const s of slots) {
    if (tabs.length >= 3) break;
    if (!tabs.includes(s)) tabs.push(s);
  }
  return { tabs, rest: slots.filter((s) => !tabs.includes(s) && !DESK_ONLY.has(s.key)) };
}

const BAR_SPRING: Transition = { type: "spring", stiffness: 300, damping: 35, restDelta: 0.01 };
const MARK_SPRING: Transition = { type: "spring", stiffness: 300, damping: 30 };
const FOLD_AFTER = 24;
const FOLD_STEP = 8;
const PAGE_SHARE = 0.45;

const SCROLLERS = ".overflow-y-auto, .overflow-auto, .overflow-y-scroll";
const PHONE = "(max-width: 47.99rem)";

function scroller(el: Element): boolean {
  return el.matches(SCROLLERS) && /(auto|scroll)/.test(getComputedStyle(el).overflowY);
}

function pageScroller(el: HTMLElement): boolean {
  if (!el.closest("[data-world]") || el.closest("nav, [data-drag-sheet], [data-world-sheet]")) return false;
  if (!scroller(el) || el.clientHeight < window.innerHeight * PAGE_SHARE) return false;
  for (let up = el.parentElement; up && up !== document.body; up = up.parentElement) if (scroller(up)) return false;
  return true;
}

function useTabEdges(reset: unknown, bar: React.RefObject<HTMLElement | null>) {
  useEffect(() => {
    const phone = window.matchMedia(PHONE);
    let timer = 0;
    const marked = new Set<HTMLElement>();
    let rejected = new WeakSet<HTMLElement>();
    const scan = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        for (const el of marked) {
          if (!el.isConnected || !phone.matches || !pageScroller(el)) {
            el.removeAttribute("data-tab-page");
            el.removeAttribute("data-tab-edge");
            marked.delete(el);
          }
        }
        if (!phone.matches) return;
        for (const el of document.querySelectorAll<HTMLElement>(SCROLLERS)) {
          if (marked.has(el) || rejected.has(el)) continue;
          if (!pageScroller(el)) {
            rejected.add(el);
            continue;
          }
          el.setAttribute("data-tab-page", "");
          marked.add(el);
        }
        const top = bar.current?.getBoundingClientRect().top ?? window.innerHeight;
        for (const el of marked) el.toggleAttribute("data-tab-edge", el.getBoundingClientRect().bottom >= top - 2);
      }, 120);
    };
    scan();
    const root = document.querySelector("[data-world]") ?? document.body;
    const watch = new MutationObserver(scan);
    watch.observe(root, { childList: true, subtree: true });
    const fresh = () => {
      rejected = new WeakSet();
      scan();
    };
    phone.addEventListener("change", fresh);
    window.addEventListener("resize", fresh);
    return () => {
      window.clearTimeout(timer);
      watch.disconnect();
      phone.removeEventListener("change", fresh);
      window.removeEventListener("resize", fresh);
      for (const el of marked) {
        el.removeAttribute("data-tab-page");
        el.removeAttribute("data-tab-edge");
      }
    };
  }, [reset, bar]);
}

function useFoldOnScroll(reset: unknown): [boolean, (next: boolean) => void] {
  const [folded, setFolded] = useState(false);
  useEffect(() => {
    setFolded(false);
  }, [reset]);
  useEffect(() => {
    const last = new WeakMap<EventTarget, number>();
    const travel = new WeakMap<EventTarget, number>();
    const onScroll = (e: Event) => {
      const el = e.target === document ? document.scrollingElement : e.target;
      if (!(el instanceof HTMLElement) || !el.hasAttribute("data-tab-page") || el.scrollHeight - el.clientHeight < FOLD_AFTER * 2) return;
      const top = el.scrollTop;
      const prev = last.get(el);
      last.set(el, top);
      if (prev === undefined) return;
      if (top <= FOLD_STEP) {
        travel.set(el, 0);
        setFolded(false);
        return;
      }
      const delta = top - prev;
      const run = (travel.get(el) ?? 0) * Math.sign(delta) >= 0 ? (travel.get(el) ?? 0) + delta : delta;
      travel.set(el, run);
      if (run > FOLD_STEP && top > FOLD_AFTER) setFolded(true);
      else if (run < -FOLD_STEP) setFolded(false);
    };
    document.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => document.removeEventListener("scroll", onScroll, { capture: true });
  }, []);
  return [folded, setFolded];
}

function TabButton({ label, icon: Glyph, image, badge, active, folded, still, onClick }: { label: string; icon: Icon; image?: TabSlot["image"]; badge?: number; active: boolean; folded: boolean; still: boolean; onClick: () => void }) {
  const instant: Transition = { duration: 0 };
  return (
    <motion.button
      layout
      type="button"
      onClick={onClick}
      whileTap={still ? undefined : { scale: 0.97 }}
      transition={still ? instant : BAR_SPRING}
      style={{ borderRadius: "1rem" }}
      aria-current={active ? "page" : undefined}
      aria-label={badge ? `${label}, ${badge} new` : label}
      className={cn(
        "relative flex shrink-0 flex-col items-center justify-center outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-w-teal",
        folded ? "size-10" : "h-12 w-17 gap-0.5",
      )}
    >
      {active && <motion.span layoutId="tab-mark" transition={still ? instant : MARK_SPRING} style={{ borderRadius: "1rem" }} aria-hidden className="absolute inset-0 bg-w-sand shadow-[inset_0_0_0_1px_rgb(var(--w-ink)/0.06)]" />}
      <motion.span layout="position" transition={still ? instant : BAR_SPRING} className="relative grid h-6 w-8 place-items-center">
        <span className={cn("transition-colors duration-150", active ? "text-w-strong" : "text-w-muted")}>
          {image?.url ? <img src={image.url} alt="" className={cn("h-5 w-auto", portraitRendering(image))} /> : <Glyph size={20} weight={active ? "fill" : "regular"} />}
        </span>
        {badge ? (
          <span className="absolute -right-1 -top-1 grid h-4 min-w-4 place-items-center rounded-md bg-w-alert px-1 text-w-3xs font-bold leading-none tabular-nums text-w-onalert shadow-[0_0_0_2px_rgb(var(--w-card))]">
            {badge > 99 ? "99+" : badge}
          </span>
        ) : null}
      </motion.span>
      <AnimatePresence initial={false} mode="popLayout">
        {!folded && (
          <motion.span
            key="label"
            layout="position"
            initial={still ? false : { opacity: 0, scale: 0.85 }}
            animate={{ opacity: 1, scale: 1, transition: still ? instant : { opacity: { duration: 0.2, delay: 0.06 }, scale: BAR_SPRING } }}
            exit={{ opacity: 0, scale: 0.85, transition: still ? instant : { duration: 0.1 } }}
            className={cn("relative max-w-full truncate px-0.5 text-w-2xs leading-tight", active ? "font-semibold text-w-strong" : "font-medium text-w-muted")}
          >
            {label}
          </motion.span>
        )}
      </AnimatePresence>
    </motion.button>
  );
}

export function AppTabBar({
  slots,
  active,
  home,
  onHome,
  extra,
  head,
  foot,
  hidden = false,
  homeLabel = "Loka",
  homeIcon = MapTrifold,
}: {
  slots: TabSlot[];
  active: string | null;
  home: boolean;
  onHome: () => void;
  extra?: { key: string; label: string; icon: Icon; onClick: () => void; active?: boolean; badge?: number }[];
  head?: (close: () => void) => ReactNode;
  foot?: (close: () => void) => ReactNode;
  hidden?: boolean;
  homeLabel?: string;
  homeIcon?: Icon;
}) {
  const [more, setMore] = useState(false);
  const still = !!useReducedMotion();
  const [folded, setFolded] = useFoldOnScroll(home ? "home" : active);
  const barRef = useRef<HTMLElement>(null);
  useTabEdges(home ? "home" : active, barRef);
  const { tabs, rest } = splitTabs(slots);
  const moreActive = (!home && active !== null && !tabs.some((t) => t.key === active)) || Boolean(extra?.some((e) => e.active));
  const moreBadge = rest.reduce((sum, s) => sum + (s.badge ?? 0), 0) + (extra ?? []).reduce((sum, e) => sum + (e.badge ?? 0), 0);
  const close = () => setMore(false);
  const pick = (fn?: () => void) => {
    setMore(false);
    fn?.();
  };
  const tap = (fn?: () => void) => () => {
    setFolded(false);
    if (fn) startTransition(fn);
  };
  return (
    <>
      <nav
        ref={barRef}
        aria-label="Loka"
        inert={hidden}
        style={{ height: TAB_BAR_H }}
        className={cn(
          "pointer-events-none absolute inset-x-0 bottom-0 z-3 flex items-end justify-center bg-w-paper before:absolute before:inset-x-0 before:-top-1 before:h-1 before:bg-w-paper pb-[max(0.5rem,env(safe-area-inset-bottom))] pl-[max(0.75rem,env(safe-area-inset-left))] pr-[max(0.75rem,env(safe-area-inset-right))] transition-transform duration-300 ease-w-drawer motion-reduce:transition-none md:hidden",
          hidden && "translate-y-full",
        )}
      >
        <LayoutGroup id="app-tab-bar">
          <motion.div
            layout
            transition={still ? { duration: 0 } : BAR_SPRING}
            style={{ borderRadius: "1.375rem" }}
            data-folded={folded || undefined}
            className="pointer-events-auto flex items-center gap-0.5 bg-w-card p-1 shadow-[0_0_0_1px_rgb(var(--w-line2)),0_1px_2px_rgb(var(--w-ink)/0.1),0_12px_28px_-14px_rgb(var(--w-ink)/0.5)]"
          >
            <TabButton label={homeLabel} icon={homeIcon} active={home} folded={folded} still={still} onClick={tap(onHome)} />
            {tabs.map((t) => (
              <TabButton key={t.key} label={t.label} icon={t.icon} image={t.image} badge={t.badge} active={active === t.key && !home} folded={folded} still={still} onClick={tap(t.onClick)} />
            ))}
            <TabButton label="More" icon={DotsThreeOutline} badge={moreBadge} active={moreActive || more} folded={folded} still={still} onClick={tap(() => setMore(true))} />
          </motion.div>
        </LayoutGroup>
      </nav>
      <Sheet open={more} onClose={close} label="More" title={<p className={cn(PIXEL, "text-w-xl leading-tight text-w-strong")}>More</p>}>
        {head && <div className="px-3 pb-2 pt-1">{head(close)}</div>}
        <div className="grid grid-cols-3 gap-2 px-3 pb-2 pt-1 min-[420px]:grid-cols-4">
          {rest.map((s) => (
            <MoreTile key={s.key} label={s.label} icon={s.icon} image={s.image} badge={s.badge} active={active === s.key && !home} onClick={() => pick(s.onClick)} />
          ))}
          {extra?.map((e) => (
            <MoreTile key={e.key} label={e.label} icon={e.icon} badge={e.badge} active={Boolean(e.active)} onClick={() => pick(e.onClick)} />
          ))}
        </div>
        {foot && <div className="mx-3 mt-2 border-t-2 border-w-line pt-2">{foot(close)}</div>}
      </Sheet>
    </>
  );
}

function MoreTile({ label, icon: Glyph, image, badge, active, onClick }: { label: string; icon: Icon; image?: TabSlot["image"]; badge?: number; active: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-current={active ? "page" : undefined}
      className={cn(
        "relative flex min-h-21 flex-col items-center justify-center gap-1.5 rounded-xl border-2 px-1.5 py-2.5 text-center transition-[transform,translate,scale,rotate,background-color,border-color] duration-150 ease-w-press active:scale-[0.96] motion-reduce:transform-none",
        FOCUS,
        active ? "border-w-ink bg-w-card shadow-[0_2px_0_rgb(var(--w-ink))]" : "border-w-line bg-w-card/60",
      )}
    >
      <span className="grid h-9 w-9 place-items-center rounded-lg bg-w-sand text-w-strong">
        {image?.url ? <img src={image.url} alt="" className={cn("h-6 w-auto", portraitRendering(image))} /> : <Glyph size={20} weight="duotone" />}
      </span>
      <span className="line-clamp-2 text-w-xs font-semibold leading-tight text-w-text">{label}</span>
      {badge ? <span className="absolute right-1.5 top-1.5 grid h-4.25 min-w-4.25 place-items-center rounded-md border-2 border-w-ink bg-w-alert px-0.5 text-w-3xs font-bold leading-none tabular-nums text-w-onalert">{badge}</span> : null}
    </button>
  );
}

export function DragHandle({ onClose, className, panel: panelSelector = "[data-drag-sheet]" }: { onClose: () => void; className?: string; panel?: string }) {
  const start = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.pointerType === "mouse") return;
    const panel = e.currentTarget.closest<HTMLElement>(panelSelector);
    if (!panel) return;
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const y0 = e.clientY;
    const t0 = performance.now();
    let dy = 0;
    panel.style.transition = "none";
    const move = (ev: PointerEvent) => {
      dy = Math.max(0, ev.clientY - y0);
      panel.style.transform = `translateY(${dy}px)`;
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      const speed = dy / Math.max(1, performance.now() - t0);
      panel.style.transition = "transform 260ms cubic-bezier(0.32, 0.72, 0, 1)";
      if (dy > CLOSE_AT || speed > FLING / 1000) {
        panel.style.transform = "translateY(100%)";
        window.setTimeout(onClose, 200);
      } else panel.style.transform = "";
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };
  return (
    <div onPointerDown={start} className={cn("shrink-0 cursor-grab touch-none select-none py-2 md:hidden", className)}>
      <span aria-hidden className="mx-auto block h-1.5 w-10 rounded-full bg-w-line2" />
    </div>
  );
}

export const SHEET_ON_PHONE =
  "max-md:inset-x-0 max-md:bottom-0 max-md:top-auto max-md:mx-0 max-md:flex max-md:w-full max-md:max-w-none max-md:flex-col max-md:rounded-b-none max-md:rounded-t-[1.25rem] max-md:border-x-2 max-md:border-b-0 max-md:border-t-2 max-md:shadow-[0_-12px_40px_-12px_rgb(0_0_0/0.45)] max-md:pb-safe max-md:data-[state=open]:animate-w-sheet-in max-md:data-[state=closed]:animate-w-sheet-out";

export function SheetDragLayer() {
  useEffect(() => {
    const phone = window.matchMedia("(max-width: 767px)");
    const onStart = (e: TouchEvent) => {
      if (!phone.matches || e.touches.length !== 1) return;
      const target = e.target as HTMLElement | null;
      const sheet = target?.closest<HTMLElement>(".w-sheet");
      if (!sheet || target?.closest("input, textarea, select, [contenteditable=true], .cm-editor, .xterm")) return;
      const touch = e.touches[0];
      const nearTop = touch.clientY - sheet.getBoundingClientRect().top < 48;
      if (!nearTop && sheet.scrollTop > 0) return;
      const y0 = touch.clientY;
      const x0 = touch.clientX;
      const t0 = performance.now();
      let dy = 0;
      let state: "wait" | "drag" | "off" = "wait";
      const move = (ev: TouchEvent) => {
        const t = ev.touches[0];
        if (!t) return;
        dy = t.clientY - y0;
        if (state === "wait") {
          if (Math.abs(t.clientX - x0) > Math.abs(dy) || dy < -4 || (!nearTop && sheet.scrollTop > 0)) {
            state = "off";
            return;
          }
          if (dy < 8) return;
          state = "drag";
          sheet.style.transition = "none";
        }
        if (state !== "drag") return;
        ev.preventDefault();
        sheet.style.translate = `0 ${Math.max(0, dy)}px`;
      };
      const end = () => {
        window.removeEventListener("touchmove", move);
        window.removeEventListener("touchend", end);
        window.removeEventListener("touchcancel", end);
        if (state !== "drag") return;
        const speed = dy / Math.max(1, performance.now() - t0);
        sheet.style.transition = "translate 240ms cubic-bezier(0.32, 0.72, 0, 1)";
        if (dy > CLOSE_AT || speed > FLING / 1000) {
          sheet.style.translate = "0 100%";
          window.setTimeout(() => {
            sheet.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
            window.setTimeout(() => {
              if (sheet.isConnected) sheet.style.translate = "";
            }, 400);
          }, 180);
        } else sheet.style.translate = "";
      };
      window.addEventListener("touchmove", move, { passive: false });
      window.addEventListener("touchend", end);
      window.addEventListener("touchcancel", end);
    };
    document.addEventListener("touchstart", onStart, { passive: true });
    return () => document.removeEventListener("touchstart", onStart);
  }, []);
  return null;
}

