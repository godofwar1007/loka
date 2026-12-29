"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { CaretLeft, CaretRight } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import Glide from "../glide";
import { slideAfterNewTabs } from "./helpers";
import { TAB_PILL } from "./types";

export function TabPill() {
  return <span aria-hidden className={cn(TAB_PILL, "bg-w-paper! motion-safe:animate-w-tab-pill")} />;
}

export function TabLabel({ label }: { label: string; still?: boolean }) {
  return (
    <span className="relative min-w-0 max-w-full flex-1 overflow-hidden text-left">
      <span className="block truncate text-left">{label}</span>
    </span>
  );
}

export function TabStripScroll({
  focused = true,
  children,
}: {
  focused?: boolean;
  children: ReactNode;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const outer = useRef<HTMLDivElement>(null);
  const scrollerWidth = useRef<number | null>(null);
  const popped = useRef(new WeakSet<Element>());
  useLayoutEffect(() => {
    const track = inner.current;
    if (!track) return;
    const width = slideAfterNewTabs(track, popped.current, outer.current, scrollerWidth.current);
    if (width !== null) scrollerWidth.current = width;
  });
  const [edges, setEdges] = useState<{ can: boolean; left: boolean; right: boolean }>({ can: false, left: false, right: false });
  const sync = useCallback(() => {
    const el = scroller.current;
    const track = inner.current;
    if (!el || !track) return;
    let flowWidth = 0;
    let visibleCount = 0;
    const childrenList = track.children;
    for (let i = 0; i < childrenList.length; i++) {
      const node = childrenList[i] as HTMLElement;
      if (window.getComputedStyle(node).position === "absolute") continue;
      flowWidth += node.getBoundingClientRect().width;
      visibleCount++;
    }
    if (visibleCount > 1) {
      const gap = parseFloat(window.getComputedStyle(track).columnGap || "0") || 0;
      flowWidth += (visibleCount - 1) * gap;
    }
    const viewWidth = el.getBoundingClientRect().width;
    const canScroll = flowWidth > viewWidth + 6 && el.scrollWidth > el.clientWidth + 6;
    const left = canScroll && el.scrollLeft > 4;
    const right = canScroll && el.scrollLeft + viewWidth < flowWidth - 6;
    setEdges((cur) => (cur.can === canScroll && cur.left === left && cur.right === right ? cur : { can: canScroll, left, right }));
  }, []);
  useEffect(() => {
    const el = scroller.current;
    const track = inner.current;
    if (!el || !track) return;
    let frame = 0;
    let settleTimer = 0;
    const schedule = () => {
      window.cancelAnimationFrame(frame);
      frame = window.requestAnimationFrame(() => {
        sync();
        window.clearTimeout(settleTimer);
        settleTimer = window.setTimeout(sync, 180);
      });
    };
    sync();
    scrollerWidth.current = el.getBoundingClientRect().width;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.target === el) scrollerWidth.current = entry.borderBoxSize?.[0]?.inlineSize ?? el.getBoundingClientRect().width;
      }
      schedule();
    });
    ro.observe(el);
    ro.observe(track);
    const mo = new MutationObserver(schedule);
    mo.observe(track, { childList: true, subtree: true, characterData: true });
    window.addEventListener("resize", schedule);
    return () => {
      window.cancelAnimationFrame(frame);
      window.clearTimeout(settleTimer);
      ro.disconnect();
      mo.disconnect();
      window.removeEventListener("resize", schedule);
    };
  }, [sync]);
  const nudge = (dir: -1 | 1) => {
    scroller.current?.scrollBy({ left: dir * 180, behavior: "smooth" });
  };
  const edgeMask = edges.left || edges.right
    ? `linear-gradient(to right, ${edges.left ? "transparent 0px, transparent 16px, black 44px" : "black 0px"}, ${edges.right ? "black calc(100% - 44px), transparent calc(100% - 16px), transparent 100%" : "black 100%"})`
    : undefined;
  return (
    <div ref={outer} className="relative flex min-w-0 max-w-full items-center gap-0.5">
      {edges.left && (
        <button
          type="button"
          onClick={() => nudge(-1)}
          disabled={!edges.left}
          tabIndex={edges.left ? 0 : -1}
          aria-label="Scroll tabs left"
          className={cn(
            "absolute left-0 z-10 grid h-7 w-5 place-items-center rounded-md bg-w-sand text-w-text2 shadow-[4px_0_8px_rgb(var(--w-sand))] transition-opacity duration-150 ease-w-out hover:bg-w-card hover:text-w-strong disabled:pointer-events-none disabled:opacity-30!",
            !focused && "opacity-75",
          )}
        >
          <CaretLeft size={11} weight="bold" />
        </button>
      )}
      <div
        ref={scroller}
        data-tab-scroller=""
        onScroll={sync}
        style={edgeMask ? { maskImage: edgeMask, WebkitMaskImage: edgeMask } : undefined}
        className="flex min-w-0 items-center overflow-x-auto px-0.5 py-1 scrollbar-none [&::-webkit-scrollbar]:hidden"
      >
        <div ref={inner} className="relative flex items-center gap-1">
          <Glide target='[data-tab-pill-host][data-selected="true"]' className="z-0 rounded-lg border-2 border-w-ink bg-w-paper shadow-[0_2px_0_rgb(var(--w-ink))] duration-200 ease-w-out" />
          {children}
        </div>
      </div>
      {edges.right && (
        <button
          type="button"
          onClick={() => nudge(1)}
          disabled={!edges.right}
          tabIndex={edges.right ? 0 : -1}
          aria-label="Scroll tabs right"
          className={cn(
            "absolute right-0 z-10 grid h-7 w-5 place-items-center rounded-md bg-w-sand text-w-text2 shadow-[-4px_0_8px_rgb(var(--w-sand))] transition-opacity duration-150 ease-w-out hover:bg-w-card hover:text-w-strong disabled:pointer-events-none disabled:opacity-30!",
            !focused && "opacity-75",
          )}
        >
          <CaretRight size={11} weight="bold" />
        </button>
      )}
    </div>
  );
}
