"use client";

import { useEffect, useRef } from "react";
import { cn } from "@/lib/utils";

const WATCHED = ["data-selected", "data-highlighted", "aria-selected", "aria-current", "data-state"];

function boxLayoutRect(el: HTMLElement, box: HTMLElement): { x: number; y: number; width: number; height: number } | null {
  let x = el.offsetLeft;
  let y = el.offsetTop;
  let parent = el.offsetParent as HTMLElement | null;
  while (parent && parent !== box) {
    x += parent.offsetLeft + parent.clientLeft;
    y += parent.offsetTop + parent.clientTop;
    parent = parent.offsetParent as HTMLElement | null;
  }
  if (parent !== box) return null;
  for (let cur = el.parentElement; cur && cur !== box; cur = cur.parentElement) {
    x -= cur.scrollLeft;
    y -= cur.scrollTop;
  }
  return { x, y, width: el.offsetWidth, height: el.offsetHeight };
}

export default function Glide({ target, hover, className, marker }: { target?: string; hover?: string; className?: string; marker?: string }) {
  const ref = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const pill = ref.current;
    const box = pill?.parentElement;
    if (!pill || !box) return;
    let shown = false;
    let hovered: HTMLElement | null = null;
    let observed: HTMLElement | null = null;
    let raf = 0;

    const place = () => {
      raf = 0;
      const el = hovered ?? (target ? box.querySelector<HTMLElement>(target) : null);
      if (el !== observed) {
        if (observed) resize.unobserve(observed);
        observed = el;
        if (observed) resize.observe(observed);
      }
      if (!el || !el.isConnected || el.offsetParent === null) {
        pill.style.opacity = "0";
        shown = false;
        return;
      }
      const layout = boxLayoutRect(el, box);
      let x: number;
      let y: number;
      let width: number;
      let height: number;
      if (layout) {
        x = layout.x;
        y = layout.y;
        width = layout.width;
        height = layout.height;
      } else {
        const b = box.getBoundingClientRect();
        const r = el.getBoundingClientRect();
        const sx = box.offsetWidth ? b.width / box.offsetWidth : 1;
        const sy = box.offsetHeight ? b.height / box.offsetHeight : 1;
        x = (r.left - b.left) / (sx || 1) + box.scrollLeft - box.clientLeft;
        y = (r.top - b.top) / (sy || 1) + box.scrollTop - box.clientTop;
        width = r.width / (sx || 1);
        height = r.height / (sy || 1);
      }
      if (!shown) pill.style.transition = "opacity 150ms ease";
      pill.style.transform = `translate3d(${x}px, ${y}px, 0)`;
      pill.style.width = `${width}px`;
      pill.style.height = `${height}px`;
      if (!shown) {
        void pill.offsetWidth;
        pill.style.transition = "";
      }
      pill.style.opacity = "1";
      shown = true;
    };
    const schedule = () => {
      if (!raf) raf = requestAnimationFrame(place);
    };

    const observer = new MutationObserver(schedule);
    if (target) observer.observe(box, { subtree: true, childList: true, attributes: true, attributeFilter: WATCHED });

    const over = (e: PointerEvent) => {
      if (!hover || e.pointerType === "touch") return;
      const el = (e.target as Element | null)?.closest?.(hover) as HTMLElement | null;
      const next = el && box.contains(el) ? el : null;
      if (next !== hovered) {
        hovered = next;
        schedule();
      }
    };
    const leave = () => {
      if (!hovered) return;
      hovered = null;
      schedule();
    };
    if (hover) {
      box.addEventListener("pointerover", over);
      box.addEventListener("pointerleave", leave);
    }
    const resize = new ResizeObserver(schedule);
    resize.observe(box);
    schedule();

    return () => {
      cancelAnimationFrame(raf);
      observer.disconnect();
      resize.disconnect();
      box.removeEventListener("pointerover", over);
      box.removeEventListener("pointerleave", leave);
    };
  }, [target, hover]);

  return (
    <span
      ref={ref}
      aria-hidden
      data-glide={marker}
      className={cn(
        "pointer-events-none absolute left-0 top-0 z-0 opacity-0 transition-[transform,translate,scale,rotate,width,height,opacity] duration-100 ease-w-out motion-reduce:transition-opacity!",
        className,
      )}
    />
  );
}

export function TabUnderline() {
  return <Glide marker="tabs" target='[role="tab"][aria-selected="true"]' className="z-1 duration-200 after:absolute after:inset-x-2 after:bottom-0 after:h-[2.5px] after:rounded-t-sm after:bg-w-teal" />;
}
