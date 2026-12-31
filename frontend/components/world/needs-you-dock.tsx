"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { AnimatePresence, motion, useAnimate, useReducedMotion, type Variants } from "motion/react";
import { ArrowBendDownRight, ArrowDown, ArrowUp, CaretDown, CaretLeft, CaretRight, Check, ClockCounterClockwise, ListBullets, Quotes, SlidersHorizontal, X } from "@phosphor-icons/react";
import { anchorRelativeTime, INPUT_TAG_TONE_STYLES, resolveInputTag, STALE_ANCHOR_AGE_MS } from "@/lib/chat-input-anchors";
import type { NeedsYouItem } from "@/lib/needs-you";
import { comboKeys, DEFAULT_BINDINGS } from "@/lib/shortcuts";
import { cn } from "@/lib/utils";
import type { InputTag } from "@/lib/world";
import { CollapsibleContent } from "./controls";
import { ChoiceRow } from "./choice-row";
import { isMac } from "./keycap";
import { EASE_SMOOTH, STEP_ENTER, STEP_EXIT, STEP_FADE, STEP_HEIGHT, STEP_SHIFT } from "./motion";
import { RollingNumber } from "./rolling-number";
import { useShortcutBindings } from "./shortcuts";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS } from "./styles";

type Dir = 1 | -1;

export interface NeedsYouCursor {
  active: NeedsYouItem | null;
  index: number;
  dir: Dir;
  go: (id: string) => void;
  step: (delta: Dir) => NeedsYouItem | null;
}

export function useNeedsYouCursor(items: readonly NeedsYouItem[]): NeedsYouCursor {
  const [picked, setPicked] = useState<{ id: string | null; dir: Dir }>({ id: null, dir: 1 });
  const lastIndex = useRef(0);
  const found = picked.id ? items.findIndex((item) => item.id === picked.id) : -1;
  const index = items.length === 0 ? -1 : found >= 0 ? found : Math.min(lastIndex.current, items.length - 1);
  useEffect(() => {
    if (index >= 0) lastIndex.current = index;
  }, [index]);
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const indexRef = useRef(index);
  indexRef.current = index;
  const go = useCallback((id: string) => {
    const to = itemsRef.current.findIndex((item) => item.id === id);
    if (to < 0) return;
    setPicked({ id, dir: to >= indexRef.current ? 1 : -1 });
  }, []);
  const step = useCallback((delta: Dir) => {
    const list = itemsRef.current;
    if (!list.length) return null;
    const from = Math.max(0, indexRef.current);
    const next = list[(from + delta + list.length) % list.length];
    setPicked({ id: next.id, dir: delta });
    return next;
  }, []);
  return { active: index >= 0 ? items[index] : null, index, dir: picked.dir, go, step };
}

function StepSwap({ activeKey, dir, children }: { activeKey: string; dir: Dir; children: ReactNode }) {
  const reduced = useReducedMotion();
  const [scope, animate] = useAnimate<HTMLDivElement>();
  const innerRef = useRef<HTMLDivElement>(null);
  const lastHeight = useRef<number | null>(null);
  const prevKey = useRef(activeKey);
  const gliding = useRef(false);

  useLayoutEffect(() => {
    const outer = scope.current;
    const inner = innerRef.current;
    if (!outer || !inner) return;
    const toH = inner.getBoundingClientRect().height;
    if (prevKey.current === activeKey) {
      if (!gliding.current) lastHeight.current = toH;
      return;
    }
    prevKey.current = activeKey;
    const fromH = gliding.current ? outer.getBoundingClientRect().height : lastHeight.current ?? toH;
    lastHeight.current = toH;
    if (reduced || Math.abs(toH - fromH) < 1) {
      outer.style.height = "";
      return;
    }
    gliding.current = true;
    const controls = animate(outer, { height: [fromH, toH] }, STEP_HEIGHT);
    let live = true;
    void controls.then(() => {
      if (!live || !scope.current) return;
      gliding.current = false;
      scope.current.style.height = "";
      if (innerRef.current) lastHeight.current = innerRef.current.getBoundingClientRect().height;
    });
    return () => {
      live = false;
      controls.stop();
    };
  }, [activeKey, animate, reduced, scope]);

  useEffect(() => {
    const inner = innerRef.current;
    if (!inner || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (!gliding.current) lastHeight.current = inner.getBoundingClientRect().height;
    });
    observer.observe(inner);
    return () => observer.disconnect();
  }, []);

  const variants: Variants = {
    enter: (d: Dir) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * STEP_SHIFT, filter: "blur(2px)" }),
    center: { opacity: 1, x: 0, filter: "blur(0px)", transition: reduced ? STEP_FADE : STEP_ENTER },
    exit: (d: Dir) =>
      reduced
        ? { opacity: 0, transition: STEP_FADE }
        : { opacity: 0, x: -d * STEP_SHIFT, filter: "blur(2px)", transition: STEP_EXIT },
  };

  return (
    <div ref={scope} className="overflow-hidden">
      <div ref={innerRef} className="relative flow-root">
        <AnimatePresence mode="popLayout" initial={false} custom={dir}>
          <motion.div key={activeKey} custom={dir} variants={variants} initial="enter" animate="center" exit="exit">
            {children}
          </motion.div>
        </AnimatePresence>
      </div>
    </div>
  );
}

const ICON_BTN = cn(
  "grid size-7 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong disabled:pointer-events-none disabled:opacity-40 motion-reduce:transition-none",
  FOCUS,
);

function shortcutHint(keys: string[] | null): string {
  return keys ? ` (${keys.join(" ")})` : "";
}

export function NeedsYouDock({
  items,
  cursor,
  tags,
  open,
  onOpenChange,
  onAnswer,
  onReply,
  onJump,
  onDismiss,
  onDismissAll,
  onDismissOlder,
  onManageTags,
}: {
  items: readonly NeedsYouItem[];
  cursor: NeedsYouCursor;
  tags: readonly InputTag[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onAnswer: (item: NeedsYouItem, text: string) => void;
  onReply: (item: NeedsYouItem) => void;
  onJump: (item: NeedsYouItem) => void;
  onDismiss: (item: NeedsYouItem) => void;
  onDismissAll: () => void;
  onDismissOlder: (ids: string[]) => void;
  onManageTags: () => void;
}) {
  const [listing, setListing] = useState(false);
  const reduced = useReducedMotion();
  const grow = reduced ? { duration: 0 } : STEP_HEIGHT;
  const shrink = reduced ? { duration: 0 } : { ...STEP_HEIGHT, duration: 0.32 };
  const bindings = useShortcutBindings();
  const mac = isMac();
  const prevKeys = comboKeys(bindings?.prevNeedsYou ?? DEFAULT_BINDINGS.prevNeedsYou, mac);
  const nextKeys = comboKeys(bindings?.nextNeedsYou ?? DEFAULT_BINDINGS.nextNeedsYou, mac);
  const { active, index, dir } = cursor;
  const many = items.length > 1;
  const batch = many && items.some((item) => item.choices.length > 0 && !item.review);
  const [staged, setStaged] = useState<Record<string, { choice: string; text: string }>>({});
  const stagedCount = items.filter((item) => staged[item.id]).length;
  const advance = useRef(0);
  const sendRef = useRef<HTMLButtonElement>(null);
  const liveIds = items.map((item) => item.id).join("|");

  useEffect(() => {
    if (!many) setListing(false);
  }, [many]);

  useEffect(() => {
    setStaged((current) => {
      const live = new Set(liveIds.split("|"));
      const kept = Object.entries(current).filter(([id]) => live.has(id));
      return kept.length === Object.keys(current).length ? current : Object.fromEntries(kept);
    });
  }, [liveIds]);

  useEffect(() => () => window.clearTimeout(advance.current), []);

  const pick = (item: NeedsYouItem, choice: string) => {
    const text = item.replies[choice] ?? choice;
    if (!batch) {
      onAnswer(item, text);
      return;
    }
    window.clearTimeout(advance.current);
    if (staged[item.id]?.choice === choice) {
      setStaged((current) => {
        const next = { ...current };
        delete next[item.id];
        return next;
      });
      return;
    }
    const next = { ...staged, [item.id]: { choice, text } };
    setStaged(next);
    const from = items.findIndex((entry) => entry.id === item.id);
    let following: NeedsYouItem | null = null;
    for (let k = 1; k < items.length; k += 1) {
      const entry = items[(from + k) % items.length];
      if (!next[entry.id]) {
        following = entry;
        break;
      }
    }
    advance.current = window.setTimeout(() => {
      if (following) cursor.go(following.id);
      else sendRef.current?.focus({ preventScroll: true });
    }, 220);
  };

  const sendAll = () => {
    window.clearTimeout(advance.current);
    for (const item of items) {
      const answer = staged[item.id];
      if (answer) onAnswer(item, answer.text);
    }
    setStaged({});
  };

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    const target = event.target as HTMLElement;
    if (target.closest("input, textarea, [contenteditable=true]")) return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "Escape") {
      event.stopPropagation();
      if (listing) setListing(false);
      else onOpenChange(false);
      return;
    }
    if (!open || !active || listing) return;
    if (event.key === "ArrowRight" && many) {
      event.preventDefault();
      cursor.step(1);
      return;
    }
    if (event.key === "ArrowLeft" && many) {
      event.preventDefault();
      cursor.step(-1);
      return;
    }
    const n = Number(event.key);
    if (Number.isInteger(n) && n >= 1 && n <= Math.min(9, active.choices.length)) {
      event.preventDefault();
      pick(active, active.choices[n - 1]);
      return;
    }
    if (event.key === "Enter" && batch && stagedCount > 0 && !target.closest("button")) {
      event.preventDefault();
      sendAll();
    }
  };

  const tag = active ? resolveInputTag(active.tag, tags) : null;
  const tone = tag ? INPUT_TAG_TONE_STYLES[tag.tone] : INPUT_TAG_TONE_STYLES.amber;

  return (
    <AnimatePresence initial={false}>
      {active && (
        <motion.section
          key="needs-you"
          data-needs-you=""
          aria-label="Questions waiting for you"
          initial={{ opacity: 0, height: 0, marginBottom: 0 }}
          animate={{ opacity: 1, height: "auto", marginBottom: "0.5rem", transition: { height: grow, marginBottom: grow, opacity: STEP_ENTER } }}
          exit={{ opacity: 0, height: 0, marginBottom: 0, transition: { height: shrink, marginBottom: shrink, opacity: { duration: 0.14, ease: EASE_SMOOTH } } }}
          onKeyDown={onKeyDown}
          className="@container/needs mx-3 shrink-0 overflow-hidden rounded-xl border border-w-line2 bg-w-card shadow-[0_1px_0_rgb(var(--w-ink)/0.06)] @lg:mx-5"
        >
          <div className="flex h-9 min-w-0 items-center gap-0.5 pl-3 pr-1 @lg/needs:h-10 @lg/needs:gap-1 @lg/needs:pl-4 @lg/needs:pr-1.5">
            <span className="inline-flex shrink-0 items-baseline gap-1.5 text-w-2xs font-semibold">
              <span className={tone.text}>{tag ? tag.label : "Needs you"}</span>
              {many && (
                <span className="font-medium tabular-nums text-w-muted">
                  <RollingNumber value={String(index + 1)} /> of {items.length}
                </span>
              )}
            </span>
            {many && items.length <= 12 && (
              <span aria-hidden className="ml-2 hidden shrink-0 items-center gap-0.5 @sm/needs:flex">
                {items.map((item, i) => (
                  <span
                    key={item.id}
                    className={cn(
                      "h-1 w-2.5 rounded-sm transition-colors duration-200 ease-w-out motion-reduce:transition-none",
                      staged[item.id] ? "bg-w-teal" : i === index ? "bg-w-text2" : "bg-w-line2",
                    )}
                  />
                ))}
              </span>
            )}
            {open ? (
              <span className="min-w-0 flex-1" />
            ) : (
              <button
                type="button"
                onClick={() => onOpenChange(true)}
                className={cn("ml-1 min-w-0 flex-1 truncate rounded-md px-1 py-0.5 text-left text-w-xs font-medium text-w-strong hover:bg-w-sand/60", FOCUS)}
              >
                {active.label}
              </button>
            )}
            {many && open && (
              <button
                type="button"
                aria-pressed={listing}
                aria-label="All questions"
                title="All questions"
                onClick={() => setListing((on) => !on)}
                className={cn(ICON_BTN, listing && "bg-w-sand text-w-strong")}
              >
                <ListBullets size={14} weight="bold" />
              </button>
            )}
            {many && (
              <>
                <button
                  type="button"
                  aria-label="Previous question"
                  title={`Previous question${shortcutHint(prevKeys)}`}
                  onClick={() => {
                    setListing(false);
                    cursor.step(-1);
                  }}
                  className={ICON_BTN}
                >
                  <CaretLeft size={14} weight="bold" />
                </button>
                <button
                  type="button"
                  aria-label="Next question"
                  title={`Next question${shortcutHint(nextKeys)}`}
                  onClick={() => {
                    setListing(false);
                    cursor.step(1);
                  }}
                  className={ICON_BTN}
                >
                  <CaretRight size={14} weight="bold" />
                </button>
              </>
            )}
            <button
              type="button"
              aria-expanded={open}
              aria-label={open ? "Minimize questions" : "Show questions"}
              title={open ? "Minimize" : "Show"}
              onClick={() => onOpenChange(!open)}
              className={ICON_BTN}
            >
              <CaretDown
                size={14}
                weight="bold"
                className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", !open && "rotate-180")}
              />
            </button>
          </div>
          <CollapsibleContent open={open}>
            <StepSwap activeKey={listing ? "\u0000list" : active.id} dir={listing ? 1 : dir}>
              {listing ? (
                <div>
                  <ol aria-label="All questions" className="max-h-[min(18rem,calc(var(--chat-h,100vh)*0.38))] overflow-y-auto px-1.5 pb-1.5">
                  {items.map((item, i) => {
                    const itemTag = resolveInputTag(item.tag, tags);
                    const itemTone = itemTag ? INPUT_TAG_TONE_STYLES[itemTag.tone] : null;
                    return (
                      <li key={item.id}>
                        <button
                          type="button"
                          onClick={() => {
                            cursor.go(item.id);
                            setListing(false);
                          }}
                          className={cn(
                            "flex w-full min-w-0 items-baseline gap-2 rounded-lg px-2 py-1.5 text-left transition-colors duration-150 ease-w-out hover:bg-w-sand/60 motion-reduce:transition-none",
                            i === index && "bg-w-sand/45",
                            FOCUS,
                          )}
                        >
                          <span className="w-4 shrink-0 text-right text-w-2xs text-w-faint tabular-nums">{i + 1}</span>
                          {itemTag && itemTone && <span className={cn("shrink-0 text-w-2xs font-semibold", itemTone.text)}>{itemTag.label}</span>}
                          <span className="min-w-0 flex-1 truncate text-w-xs font-medium text-w-strong">{item.label}</span>
                          {staged[item.id] && (
                            <span className="inline-flex min-w-0 max-w-[40%] shrink items-center gap-1 text-w-2xs font-semibold text-w-teal">
                              <Check size={10} weight="bold" className="shrink-0" />
                              <span className="truncate">{staged[item.id].choice}</span>
                            </span>
                          )}
                          <span className="shrink-0 text-w-2xs text-w-muted">{anchorRelativeTime(item.createdAt)}</span>
                        </button>
                      </li>
                    );
                  })}
                  </ol>
                  <ListFooter items={items} onDismissAll={onDismissAll} onDismissOlder={onDismissOlder} onManageTags={onManageTags} onDone={() => setListing(false)} />
                </div>
              ) : (
                <div className="max-h-[min(28rem,calc(var(--chat-h,100vh)*0.42))] overflow-y-auto overscroll-contain px-3 pb-2 @lg/needs:px-4 @lg/needs:pb-3">
                  <div className="flex min-w-0 items-baseline gap-2">
                    <h3 className="min-w-0 flex-1 text-w-xs font-semibold leading-snug text-w-strong wrap-break-word @sm/needs:text-w-sm">
                      <button
                        type="button"
                        onClick={() => onJump(active)}
                        title="Show in chat"
                        className={cn("rounded-sm text-left decoration-w-line2 underline-offset-[0.2em] hover:underline", FOCUS)}
                      >
                        {active.label}
                      </button>
                    </h3>
                    <span className="shrink-0 text-w-2xs text-w-muted">{anchorRelativeTime(active.createdAt)}</span>
                  </div>
                  {active.context && (
                    <p className="mt-1 line-clamp-1 text-w-xs @lg/needs:line-clamp-2 leading-relaxed text-w-text2 wrap-break-word in-data-chat-short:hidden">{active.context}</p>
                  )}
                  {active.choices.length > 0 && (
                    <div role="group" aria-label="Choices" className="-mx-1 mt-1.5 flex flex-col">
                      {active.choices.map((choice, i) => (
                        <ChoiceRow
                          key={choice}
                          n={i + 1}
                          label={choice}
                          hint={active.replies[choice]}
                          recommended={choice === active.recommended}
                          selected={staged[active.id]?.choice === choice}
                          onPick={() => pick(active, choice)}
                        />
                      ))}
                    </div>
                  )}
                  {active.review && (
                    <p className="mt-2 text-w-xs leading-snug text-w-text2">This one has more to check, like drafts or access details. Open it in the chat to finish it.</p>
                  )}
                  <div className="mt-1.5 flex flex-wrap items-center gap-1.5 @lg/needs:mt-2">
                    <button
                      type="button"
                      onClick={() => onDismiss(active)}
                      className={cn(
                        "inline-flex h-7 items-center gap-1 rounded-md px-2 text-w-xs font-medium text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none",
                        FOCUS,
                      )}
                    >
                      <X size={12} weight="bold" />
                      Dismiss
                    </button>
                    <span className="min-w-0 flex-1 truncate text-w-2xs text-w-muted">
                      {active.ask && !active.review && (
                        <span className="hidden items-center gap-1.5 @md/needs:inline-flex">
                          <ArrowDown size={12} weight="bold" className="shrink-0" />
                          {active.choices.length ? "Or type your own answer below" : "Type your answer below"}
                        </span>
                      )}
                    </span>
                    {!active.ask && (
                      <button type="button" onClick={() => onReply(active)} className={BTN_SECONDARY_SM}>
                        <Quotes size={12} weight="bold" />
                        Reply
                      </button>
                    )}
                    {active.approval && (active.review || !active.choices.length) && (
                      <button type="button" onClick={() => onAnswer(active, active.approval!.answer)} className={BTN_PRIMARY_SM}>
                        <Check size={12} weight="bold" />
                        {active.approval.label}
                      </button>
                    )}
                    {many && (
                      <button
                        type="button"
                        onClick={() => cursor.step(1)}
                        title={`${staged[active.id] ? "Next question" : "Skip for now"}${shortcutHint(nextKeys)}`}
                        className={cn(
                          "inline-flex h-7 items-center gap-1 rounded-md px-2 text-w-xs font-medium text-w-text2 transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none",
                          FOCUS,
                        )}
                      >
                        {staged[active.id] ? "Next" : "Skip"}
                      </button>
                    )}
                    {batch && (
                      <button ref={sendRef} type="button" disabled={stagedCount === 0} onClick={sendAll} className={cn(BTN_PRIMARY_SM, "disabled:opacity-50")}>
                        <ArrowUp size={12} weight="bold" />
                        {stagedCount > 1 ? `Send ${stagedCount} answers` : "Send answer"}
                      </button>
                    )}
                  </div>
                </div>
              )}
            </StepSwap>
          </CollapsibleContent>
        </motion.section>
      )}
    </AnimatePresence>
  );
}

const LINK_BTN = cn(
  "inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-w-2xs font-medium text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none",
  FOCUS,
);

function ListFooter({
  items,
  onDismissAll,
  onDismissOlder,
  onManageTags,
  onDone,
}: {
  items: readonly NeedsYouItem[];
  onDismissAll: () => void;
  onDismissOlder: (ids: string[]) => void;
  onManageTags: () => void;
  onDone: () => void;
}) {
  const [now] = useState(() => Date.now());
  const stale = items.filter((item) => {
    const at = Date.parse(item.createdAt);
    return Number.isFinite(at) && now - at >= STALE_ANCHOR_AGE_MS;
  });
  return (
    <div className="flex flex-wrap items-center gap-1 border-t border-w-line/60 px-1.5 py-1">
      {stale.length > 0 && stale.length < items.length && (
        <button type="button" onClick={() => onDismissOlder(stale.map((item) => item.id))} className={LINK_BTN}>
          <ClockCounterClockwise size={12} weight="bold" />
          Clear older than a week ({stale.length})
        </button>
      )}
      <button
        type="button"
        onClick={() => {
          onDone();
          onDismissAll();
        }}
        className={LINK_BTN}
      >
        <X size={12} weight="bold" />
        Dismiss all
      </button>
      <span className="min-w-0 flex-1" />
      <button type="button" onClick={onManageTags} className={LINK_BTN}>
        <SlidersHorizontal size={12} weight="bold" />
        Manage tags
      </button>
    </div>
  );
}

export function NextStepChips({
  options,
  disabled,
  onPick,
  onHide,
}: {
  options: readonly string[];
  disabled: boolean;
  onPick: (option: string) => void;
  onHide: () => void;
}) {
  const reduced = useReducedMotion();
  const track = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ start: false, end: false });
  const key = options.join("\u0000");
  useLayoutEffect(() => {
    const el = track.current;
    if (!el) return;
    el.scrollLeft = 0;
    const measure = () => {
      const start = el.scrollLeft > 1;
      const end = el.scrollWidth - el.clientWidth - el.scrollLeft > 1;
      setEdges((prev) => (prev.start === start && prev.end === end ? prev : { start, end }));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    el.addEventListener("scroll", measure, { passive: true });
    return () => {
      observer.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, [key]);
  return (
    <motion.div
      role="group"
      aria-label="Suggested next steps"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1, transition: STEP_FADE }}
      exit={{ opacity: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
      className="mx-3 mb-2 flex min-w-0 shrink-0 items-center gap-1.5 @lg:mx-5"
    >
      <div
        ref={track}
        className={cn(
          "-m-1 flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto p-1 scrollbar-none",
          edges.start && "mask-l-from-[calc(100%-2rem)]",
          edges.end && "mask-r-from-[calc(100%-2rem)]",
        )}
      >
      {options.map((option, i) => (
        <motion.button
          key={option}
          type="button"
          disabled={disabled}
          title={option}
          initial={reduced ? { opacity: 0 } : { opacity: 0, y: 4 }}
          animate={{ opacity: 1, y: 0, transition: { ...STEP_ENTER, delay: reduced ? 0 : i * 0.04 } }}
          whileTap={{ scale: 0.985 }}
          onClick={() => onPick(option)}
          className={cn(
            "inline-flex h-7 max-w-64 shrink-0 items-center gap-1.5 rounded-md border border-w-line bg-w-card px-2.5 text-w-xs font-medium text-w-text2 transition-colors duration-150 ease-w-out hover:border-w-line2 hover:bg-w-sand hover:text-w-strong disabled:pointer-events-none disabled:opacity-50 motion-reduce:transition-none",
            FOCUS,
          )}
        >
          <ArrowBendDownRight size={12} weight="bold" className="shrink-0 text-w-faint" />
          <span className="truncate">{option}</span>
        </motion.button>
      ))}
      </div>
      <button type="button" aria-label="Hide suggestions" title="Hide suggestions" onClick={onHide} className={cn(ICON_BTN, "size-7 shrink-0")}>
        <X size={12} weight="bold" />
      </button>
    </motion.div>
  );
}

export function ChosenMark({ answer }: { answer: string }) {
  return (
    <p className="mt-2 inline-flex max-w-full items-center gap-1.5 rounded-lg border border-w-line bg-w-paper/70 px-2 py-1 text-w-xs text-w-text2 motion-safe:animate-w-fade">
      <Check size={12} weight="bold" className="shrink-0 text-w-ok" />
      <span className="min-w-0 truncate">
        You chose <span className="font-semibold text-w-strong">{answer}</span>
      </span>
    </p>
  );
}
