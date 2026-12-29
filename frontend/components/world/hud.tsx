"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { Bell, Globe, BellRinging, BookOpenText, CaretDown, ChatsTeardrop, ClockCounterClockwise, CrownSimple, FolderOpen, Keyboard, Lightning, Microphone, Newspaper, Notepad, Palette, Scroll, SquaresFour, Storefront, TerminalWindow, Tray, UsersThree, X, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import type { Progress } from "@/lib/loka";
import { PlayerAvatar, usePortrait, type Portrait } from "./channel-ui";
import { PLAYER_LOOK } from "./engine";
import { BADGE, BAR_ICON, FOCUS, PIXEL } from "./styles";
import { GlyphTile, eventGlyph } from "./event-glyphs";
import { TOAST_CARD, TOAST_INNER, TOAST_SLEEK, TOAST_SLEEK_CARD, TOAST_SLEEK_INNER, TOAST_TOP, TOAST_WIDTH, ToastDismissButton, ToastTimedBar, useToastHold } from "./toast-kit";
import { MENU, ProgressBar } from "./controls";
import Glide from "./glide";
import { Keycap } from "./keycap";

export type Role = "view" | "read" | "write" | "admin";

export interface UserProgress {
  tried: string[];
  untried: string[];
  teach_me_dismissed: boolean;
  offers_seen: string[];
}

export interface Me {
  id: string;
  name: string | null;
  email: string | null;
  handle: string;
  role: Role;
  main_agent_id: string | null;
  status_emoji?: string | null;
  status_text?: string | null;
  mention_wakes_main?: boolean;
  before_big_work?: BeforeBigWork;
  new_art?: boolean;
  onboarding?: boolean;
  avatar?: string | null;
  progress?: UserProgress;
  org?: { id: string; name: string; slug: string; icon?: string | null; role: "owner" | "admin" | "member" | "guest"; plan?: "free" | "pro" } | null;
}

export type BeforeBigWork = "ask_when_unclear" | "just_build" | "always_show_plan";

const RANK: Record<Role, number> = { view: 0, read: 1, write: 2, admin: 3 };

export function atLeast(me: Me | null, role: Role): boolean {
  return RANK[me?.role ?? "view"] >= RANK[role];
}

export const OPEN_ADMIN = "world:open-admin";

export type ProfileAction = "status" | "settings" | "progress" | "appearance" | "shortcuts" | "changelog";

export interface ProfileQuickItem {
  id: string;
  label: string;
  icon: Icon;
  iconClass?: string;
  keys?: string;
  onSelect: () => void;
}

export const PROFILE_ITEM = cn(
  "relative z-1 flex w-full cursor-pointer select-none items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-w-sm font-medium text-w-text2 outline-hidden transition-colors duration-100 hover:text-w-strong focus-visible:bg-w-sand focus-visible:text-w-strong",
);

export function ProfileMenuBody({ me, progress, onAction, onDone, quick }: { me: Me | null; progress: Progress | null; onAction: (action: ProfileAction) => void; onDone: () => void; quick?: readonly ProfileQuickItem[] }) {
  const [leaving, setLeaving] = useState(false);
  const portrait = usePortrait(PLAYER_LOOK, 4);
  const name = me?.name || me?.email?.split("@")[0] || "You";
  const status = Boolean(me?.status_emoji || me?.status_text);
  const pick = (action: ProfileAction) => {
    onDone();
    onAction(action);
  };
  const items: { action: ProfileAction; label: string; icon: Icon; keys?: string }[] = [
    { action: "appearance", label: "Appearance", icon: Palette },
    { action: "shortcuts", label: "Keyboard shortcuts", icon: Keyboard },
    { action: "changelog", label: "What's new", icon: Newspaper },
  ];
  return (
    <div className="relative">
      <Glide hover="button[data-glide-item]" className="rounded-lg bg-w-sand" />
      <button type="button" data-glide-item onClick={() => pick("status")} className="relative z-1 flex w-full cursor-pointer items-center gap-3 rounded-lg p-2 text-left transition-colors duration-100">
        <PlayerAvatar userId={me?.id} name={name} portrait={portrait} size="2.25rem" tall />
        <span className="min-w-0 flex-1">
          <span className="block truncate text-w-sm font-semibold leading-tight text-w-strong">{name}</span>
          <span className="mt-0.5 block truncate text-w-xs text-w-muted">
            {status ? (
              <>
                {me?.status_emoji ? <span className="mr-1">{me.status_emoji}</span> : null}
                {me?.status_text}
              </>
            ) : (
              "Set a status"
            )}
          </span>
        </span>
      </button>
      {progress && (
        <div className="mt-1 overflow-hidden rounded-lg border border-w-line [&>button]:border-t-0">
          <XpRow progress={progress} onClick={() => pick("progress")} />
        </div>
      )}
      {quick && quick.length > 0 && (
        <>
          <div aria-hidden className="mx-1 my-1 h-px bg-w-line" />
          {quick.map((item) => (
            <button
              key={item.id}
              type="button"
              data-glide-item
              onClick={() => {
                onDone();
                item.onSelect();
              }}
              className={PROFILE_ITEM}
            >
              <item.icon size={16} weight="bold" className={cn("shrink-0", item.iconClass ?? "text-w-muted")} />
              <span className="min-w-0 flex-1 truncate">{item.label}</span>
              {item.keys && <Keycap size="sm">{item.keys}</Keycap>}
            </button>
          ))}
        </>
      )}
      <div aria-hidden className="mx-1 my-1 h-px bg-w-line" />
      {items.map((item) => (
        <button key={item.action} type="button" data-glide-item onClick={() => pick(item.action)} className={PROFILE_ITEM}>
          <item.icon size={16} weight="bold" className="shrink-0 text-w-muted" />
          <span className="min-w-0 flex-1 truncate">{item.label}</span>
          {item.keys && <Keycap size="sm">{item.keys}</Keycap>}
        </button>
      ))}
    </div>
  );
}

export function ProfileMenu({ me, progress, onAction, popAvatar = false, side = "bottom", align = "end", quick }: { me: Me | null; progress: Progress | null; onAction: (action: ProfileAction) => void; popAvatar?: boolean; side?: "bottom" | "right"; align?: "start" | "end"; quick?: readonly ProfileQuickItem[] }) {
  const [open, setOpen] = useState(false);
  const portrait = usePortrait(PLAYER_LOOK, 4);
  const name = me?.name || me?.email?.split("@")[0] || "You";
  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button type="button" aria-label={`${name}, your profile`} className={cn(BAR_ICON, "pointer-events-auto relative overflow-hidden p-0", popAvatar && "motion-safe:animate-w-pop")}>
          <PlayerAvatar userId={me?.id} name={name} portrait={portrait} size="1.75rem" tall />
          {me?.status_emoji && <span aria-hidden className="absolute -bottom-0.5 -right-0.5 grid h-4 w-4 place-items-center rounded-[0.3rem] border-[1.5px] border-w-ink bg-w-paper text-[0.6rem] leading-none">{me.status_emoji}</span>}
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          side={side}
          align={align}
          sideOffset={8}
          collisionPadding={12}
          tabIndex={-1}
          onOpenAutoFocus={(e) => {
            e.preventDefault();
            (e.currentTarget as HTMLElement).focus();
          }}
          className={cn(MENU, "w-72 p-1.5 outline-hidden")}
        >
          <ProfileMenuBody me={me} progress={progress} onAction={onAction} onDone={() => setOpen(false)} quick={quick} />
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

function XpRow({ progress, onClick }: { progress: Progress; onClick: () => void }) {
  const span = Math.max(1, progress.next_level_xp - progress.level_xp);
  const into = Math.max(0, Math.min(span, progress.xp - progress.level_xp));
  const pct = Math.round((into / span) * 100);
  return (
    <button
      type="button"
      onClick={onClick}
      title={`${progress.next_level_xp - progress.xp} xp to level ${progress.level + 1}`}
      className={cn("flex w-full items-center gap-2 border-t-2 border-w-line px-3 py-1.5 text-left transition-colors duration-200 hover:bg-w-sand/70", FOCUS, "focus-visible:ring-inset focus-visible:ring-offset-0")}
    >
      <span className={cn(PIXEL, "shrink-0 text-w-sm leading-none text-w-text")}>Lv {progress.level}</span>
      <ProgressBar value={pct} max={100} label="Progress to the next level" valueText={`${pct}%`} className="min-w-16 flex-1" />
      <span className={cn(PIXEL, "shrink-0 text-w-xs leading-none tabular-nums text-w-muted")}>{progress.xp} xp</span>
      {progress.streak_alive && progress.streak > 1 && <span className={cn(PIXEL, "shrink-0 text-w-xs leading-none text-w-warn")} title={`${progress.streak} day streak`}>{progress.streak}d</span>}
    </button>
  );
}

export interface Slot {
  key: string;
  label: string;
  hint?: string;
  icon: Icon;
  image?: Portrait | null;
  group?: number;
  badge?: number;
  badgeLabel?: string;
  tone?: "gold" | "teal" | "plain" | "live";
  onClick?: () => void;
  onPress?: () => void;
  onRelease?: () => void;
  onCancel?: () => void;
}

export function BellButton({ unread, open = false, onClick }: { unread: number; open?: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={open ? undefined : "Needs your attention (N)"}
      aria-label={`Notifications, ${unread} unread`}
      className={cn(BAR_ICON, "relative", unread > 0 && "bg-w-rose! ring-w-danger/35! hover:bg-w-rose!")}
    >
      {unread ? <BellRinging key={unread} size={21} weight="duotone" className="origin-top text-w-alert motion-safe:animate-w-ring" /> : <Bell size={21} weight="duotone" className="text-w-text" />}
      {unread > 0 && (
        <span className={BADGE}>
          {unread > 99 ? "99+" : unread}
        </span>
      )}
    </button>
  );
}

export interface Toast {
  id: number;
  text: string;
  detail?: string;
  action?: string;
  compact?: boolean;
  kind?: string;
  onClick?: () => void;
  target?: string;
  card?: string;
  linkedOnly?: boolean;
  bell?: boolean;
  at?: number;
}

const TOAST_MS = { info: 5000, action: 7000, urgent: 10000 };
const DECK_PEEK = 9;
const DECK_GAP = 8;
const DECK_DEFAULT_HEIGHT = 60;
const DECK_SPRING = { type: "spring" as const, stiffness: 400, damping: 34, mass: 0.9 };

function toastLife(toast: Toast): number {
  if (toast.kind === "attention.requested") return TOAST_MS.urgent;
  return toast.onClick ? TOAST_MS.action : TOAST_MS.info;
}

function ToastCard({
  toast,
  dismiss,
  deckPaused,
  behind,
  onMeasure,
  stackCount,
  expanded,
  onToggleExpand,
}: {
  toast: Toast;
  dismiss: (id: number) => void;
  deckPaused: boolean;
  behind: boolean;
  onMeasure: (id: number, height: number) => void;
  stackCount: number;
  expanded: boolean;
  onToggleExpand?: () => void;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const total = toastLife(toast);
  const { paused, bind } = useToastHold(deckPaused || behind);

  useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const report = () => {
      const h = el.offsetHeight;
      if (h > 0) onMeasure(toast.id, h);
    };
    report();
    const ro = new ResizeObserver(report);
    ro.observe(el);
    return () => ro.disconnect();
  }, [toast.id, toast.text, toast.detail, onMeasure]);

  const clickable = !!toast.onClick;
  const sleek = Boolean(toast.compact) || toast.kind === "split.combined";
  return (
    <div
      ref={rootRef}
      {...bind}
      className={cn(
        sleek ? cn(TOAST_SLEEK_CARD, TOAST_SLEEK, "mx-auto lg:min-w-88") : TOAST_CARD,
        behind && "select-none",
      )}
    >
      <ToastDismissButton onClick={() => dismiss(toast.id)} behind={behind} />

      <div className={sleek ? TOAST_SLEEK_INNER : TOAST_INNER}>
        <div className={cn("flex items-center gap-2 transition-opacity duration-150", sleek ? "px-2 py-1.5" : "p-2", behind && "opacity-0")}>
          <button
            type="button"
            tabIndex={behind ? -1 : 0}
            onClick={() => {
              if (behind) return;
              toast.onClick?.();
              dismiss(toast.id);
            }}
            className={cn(
              "flex min-w-0 flex-1 items-center text-left",
              sleek ? "gap-2 rounded-lg px-0.5" : "gap-2.5 rounded-xl px-1 py-0.5",
              clickable ? "cursor-pointer" : "cursor-default",
              FOCUS,
            )}
          >
            <GlyphTile glyph={eventGlyph(toast.kind ?? "")} size={sleek ? 24 : 32} className={sleek ? "rounded-lg" : "rounded-xl"} />
            <span className="min-w-0 flex-1">
              {toast.detail ? (
                <>
                  <span className={cn("block truncate font-semibold leading-snug text-w-strong", sleek ? "text-w-xs" : "text-w-sm")}>{toast.text}</span>
                  <span className={cn("block truncate leading-snug text-w-muted", sleek ? "text-w-2xs" : "text-w-xs")}>{toast.detail}</span>
                </>
              ) : (
                <span className={cn("block truncate font-medium leading-snug text-w-strong", sleek ? "text-w-xs" : "text-w-sm")}>{toast.text}</span>
              )}
            </span>
            {clickable && (
              <span className="shrink-0 whitespace-nowrap rounded-lg border border-w-line2 bg-w-sand/90 px-2 py-0.5 text-w-2xs font-semibold text-w-strong">
                {toast.action ?? "Open"}
              </span>
            )}
          </button>
          {stackCount > 1 && onToggleExpand && (
            <button
              type="button"
              tabIndex={behind ? -1 : 0}
              onClick={(e) => {
                e.stopPropagation();
                onToggleExpand();
              }}
              aria-expanded={expanded}
              aria-label={expanded ? "Collapse notifications" : `Show ${stackCount - 1} more notifications`}
              className={cn(
                "flex shrink-0 items-center gap-1 rounded-lg border border-w-line2 bg-w-card px-2 py-1 text-w-2xs font-semibold text-w-text2 transition-colors hover:bg-w-sand hover:text-w-strong sm:hidden [@media(hover:none)]:flex",
                FOCUS,
              )}
            >
              <span>{expanded ? "Hide" : `+${stackCount - 1}`}</span>
              <CaretDown size={10} weight="bold" className={cn("transition-transform duration-200", expanded && "rotate-180")} />
            </button>
          )}
        </div>
        <ToastTimedBar
          durationMs={total}
          paused={paused}
          resetKey={toast.id}
          onExpire={() => dismiss(toast.id)}
          hidden={behind}
        />
      </div>
    </div>
  );
}

export function Toasts({
  toasts,
  dismiss,
  bannerHeight = 0,
  avoidBottom = false,
}: {
  toasts: Toast[];
  dismiss: (id: number) => void;
  bannerHeight?: number;
  overlay?: boolean;
  avoidBottom?: boolean;
}) {
  const ordered = [...toasts].reverse().slice(0, 3);
  const count = ordered.length;
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [heights, setHeights] = useState<Record<number, number>>({});
  const deckRef = useRef<HTMLDivElement>(null);
  const hasBanner = bannerHeight > 0;
  const totalDeck = count + (hasBanner ? 1 : 0);

  const openDeck = totalDeck > 1 && (hovered || pinned);

  useEffect(() => {
    if (totalDeck <= 1) {
      setHovered(false);
      setPinned(false);
    }
  }, [totalDeck]);

  useEffect(() => {
    if (!pinned) return;
    const onDown = (e: PointerEvent) => {
      if (deckRef.current && !deckRef.current.contains(e.target as Node)) setPinned(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [pinned]);

  const measure = useCallback((id: number, height: number) => {
    setHeights((prev) => (prev[id] === height ? prev : { ...prev, [id]: height }));
  }, []);

  const frontH = hasBanner ? bannerHeight : count > 0 ? (heights[ordered[0].id] ?? DECK_DEFAULT_HEIGHT) : 0;
  let expandedH = hasBanner ? bannerHeight + (count > 0 ? DECK_GAP : 0) : 0;
  const expandedYs: number[] = [];
  for (let i = 0; i < count; i++) {
    expandedYs.push(expandedH);
    expandedH += (heights[ordered[i].id] ?? DECK_DEFAULT_HEIGHT) + (i < count - 1 ? DECK_GAP : 0);
  }
  const collapsedH = totalDeck > 0 ? frontH + (totalDeck - 1) * DECK_PEEK : 0;
  const targetH = count === 0 ? 0 : openDeck || totalDeck === 1 ? expandedH : collapsedH;

  const frontSleek = count > 0 && (Boolean(ordered[0].compact) || ordered[0].kind === "split.combined") && totalDeck === 1;
  return (
    <MotionConfig reducedMotion="user">
      <div
        role="status"
        aria-live="polite"
        data-over-search={count > 0 ? "" : undefined}
        className={cn(
          "pointer-events-none fixed inset-x-0 z-98 flex justify-center px-3 sm:px-4",
          frontSleek && !avoidBottom ? "bottom-[calc(5rem+env(safe-area-inset-bottom))] md:bottom-5 lg:bottom-auto lg:top-3" : TOAST_TOP,
        )}
      >
        <motion.div
          ref={deckRef}
          onPointerEnter={(e) => {
            if (e.pointerType !== "touch" && totalDeck > 1) setHovered(true);
          }}
          onPointerLeave={(e) => {
            if (e.pointerType !== "touch") setHovered(false);
          }}
          onFocus={() => {
            if (totalDeck > 1) setHovered(true);
          }}
          onBlur={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHovered(false);
          }}
          animate={{ height: targetH }}
          transition={DECK_SPRING}
          className={cn(
            "relative",
            TOAST_WIDTH,
            count === 0 ? "pointer-events-none" : "pointer-events-auto",
          )}
        >
          <AnimatePresence>
            {ordered.map((t, index) => {
              const slot = hasBanner ? index + 1 : index;
              const itemH = heights[t.id] ?? DECK_DEFAULT_HEIGHT;
              const collapsedY = slot === 0 ? 0 : frontH + slot * DECK_PEEK - itemH;
              const y = openDeck ? expandedYs[index] : collapsedY;
              const scale = openDeck ? 1 : 1 - slot * 0.045;
              const behind = slot > 0 && !openDeck;
              return (
                <motion.div
                  key={t.id}
                  initial={{ opacity: 0, y: -18, scale: 0.94 }}
                  animate={{
                    opacity: openDeck ? 1 : Math.max(0.86, 1 - slot * 0.05),
                    y,
                    scale,
                    zIndex: count - index,
                  }}
                  exit={{ opacity: 0, y: -14, scale: 0.94, transition: { duration: 0.18, ease: [0.22, 1, 0.36, 1] } }}
                  transition={DECK_SPRING}
                  style={{ transformOrigin: openDeck ? "top center" : "bottom center" }}
                  onClick={behind ? () => setPinned(true) : undefined}
                  className="pointer-events-none absolute inset-x-0 top-0 flex justify-center"
                >
                  <ToastCard
                    toast={t}
                    dismiss={dismiss}
                    deckPaused={openDeck}
                    behind={behind}
                    onMeasure={measure}
                    stackCount={!hasBanner && index === 0 ? count : 0}
                    expanded={openDeck}
                    onToggleExpand={!hasBanner && index === 0 ? () => setPinned((p) => !p) : undefined}
                  />
                </motion.div>
              );
            })}
          </AnimatePresence>
        </motion.div>
      </div>
    </MotionConfig>
  );
}

export const SLOT_ICONS = { Inbox: Tray, Marketplace: Storefront, Quick: Lightning, Quests: Scroll, Agents: UsersThree, Chat: ChatsTeardrop, History: ClockCounterClockwise, Workshop: FolderOpen, Main: CrownSimple, Talk: Microphone, Lists: Notepad, Reports: BookOpenText, Terminal: TerminalWindow, Workspace: SquaresFour, Browser: Globe };
