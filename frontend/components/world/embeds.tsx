"use client";

import { useEffect, useRef, useState, type DragEvent, type ReactNode } from "react";
import { ArrowSquareOut, ArrowUpRight, Play, Books, Buildings, CalendarDots, CheckSquare, Clock, Devices, FileText, Hash, Heartbeat, ListChecks, MapTrifold, Square, SquaresFour, Storefront, Student, Terminal, Timer, UserCircle, UsersThree, VideoCamera } from "@phosphor-icons/react";
import { latestOnly } from "@/lib/latest";
import { LruCache } from "@/lib/lru-cache";
import { externalFeatureHref, featureLinkFromHref } from "@/lib/feature-links";
import { cn, safeDecode } from "@/lib/utils";
import { messageTime, dayLabel, prActionState, worldApi, type ChannelSummary, type RunnerView, type TaskBrief, type Todo, type WorldAgent, type WorldEvent } from "@/lib/world";
import { AgentFace } from "./channel-ui";
import { MessageLink, messageRefFromHref, openWorldLink, peekList, worldRefFromHref } from "./message-links";
import { requestSetup, SetupCard } from "./setup-hint";
import { ConnectCard } from "./connections-ui";
import { CatalogCard } from "./kit-catalog";
import { KitChatCard } from "./kits-ui";
import { requestView } from "@/lib/view-tabs";
import { GoogleMeetMark, LinearMark, NotionMark, SlackMark, TeamsMark, YouTubeMark, ZoomMark } from "../brand-marks";
export { LinearMark, NotionMark, YouTubeMark } from "../brand-marks";
import { StatusIcon } from "./quest-ui";
import { countdown, focusTodo, isTimerTodo } from "./todos-ui";
import { canvasItemKind, canvasItemLabel, openReport, REPORTS_STALE, reportsApi, type CanvasItem, type ReportBrief } from "@/lib/reports";
import { ATTEMPT_ID, ATTEMPT_ID_SOURCE, checkOf, openPractice, practiceApi, subjectLabel, type AttemptCard } from "@/lib/practice";
import { teamsApi, type Team } from "@/lib/teams";
import type { WorldItem } from "@/lib/world";
import { openAcademy, type AdventureCard, type ChallengeDetail, type RegionDetail } from "@/lib/loka";
import { lokaApi } from "./loka-client";
import { EMBED_DRAG, embedDragData } from "@/lib/canvas-embeds";
import { QUEST_STAGE_LABEL, questStage } from "@/lib/quest-status";
import { summaryText } from "@/lib/quest-board";
import { useLiveQuests } from "./live-quests";
import { Shimmer } from "./shimmer";
import { OPEN_WORKSPACE } from "@/lib/workspace-layout";
import { OpenWorkshop } from "./workbench/open-workshop";
import { OPEN_TERMINAL_EVENT } from "./run-command";
import { ExternalLink } from "./external-link";
import { EMBED_ARROW_CLASS, EMBED_CARD_CLASS, plainReportExcerpt, ReportEmbedContent } from "./report-embed-content";
import { milestoneProgress } from "./milestones-ui";
import { companionSourceProps, companionWebSource, type CompanionSource } from "./companion-source";
import { BTN_SECONDARY_SM, MEDIA_FRAME_INTERACTIVE, PILL_DANGER, PILL_INFO, PILL_NEUTRAL, PILL_OK, PILL_WARN } from "./styles";
import { parseLinkSite, PlainSiteCard, PREVIEW_CARD_SURFACE, RichLinkCard, type LinkDetail } from "./link-preview-card";
import { ConnectionMark, deviceConnection } from "./connection-mark";
import { quoteProps } from "./quote";
import { DEVICES_STALE_EVENT, openDeviceSettings, t3DeviceSummary } from "@/lib/t3-devices";
const REF_SOURCE = "ch\\d{1,18}|[0-9a-fA-F][0-9a-fA-F-]{5,35}";
const ID_SOURCE = "[0-9a-fA-F][0-9a-fA-F-]{5,35}";
const ID = new RegExp(`^(?:${ID_SOURCE})$`);
const EXACT_ID_SOURCE = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
const EXACT_ID = new RegExp(`^(?:${EXACT_ID_SOURCE})$`);
const ITEM_SOURCE = "#[A-Za-z0-9_-]{1,40}";

function matchesId(id: string, ref: string): boolean {
  return id.replace(/-/g, "").startsWith(ref.replace(/-/g, ""));
}

export type Embed =
  | { kind: "msg"; ref: string }
  | { kind: "todo"; ref: string }
  | { kind: "quest"; ref: string }
  | { kind: "report"; ref: string; item?: string }
  | { kind: "workspace"; ref: string; item?: string }
  | { kind: "workbench"; sessionId: string }
  | { kind: "open"; target: "terminal" | "devices" | "marketplace" }
  | { kind: "practice"; ref: string }
  | { kind: "team" | "list" | "place" | "region"; ref: string }
  | { kind: "challenge" | "course"; ref: string }
  | { kind: "schedule"; ref: string }
  | { kind: "agent"; ref: string }
  | { kind: "device"; ref: string }
  | { kind: "setup"; key: string }
  | { kind: "connect"; provider: string }
  | { kind: "catalog"; slug: string }
  | { kind: "kit"; token: string }
  | { kind: "channel"; id: string }
  | { kind: "slack"; url: string; workspace: string; thread: boolean }
  | { kind: "linear"; url: string; key: string; title: string }
  | { kind: "youtube"; url: string; id: string; start: number }
  | { kind: "notion"; url: string; title: string; workspace: string; page: string; published: boolean }
  | { kind: "meeting"; provider: "meet" | "zoom" | "teams"; url: string; code: string | null };

const SLACK = /^https:\/\/([a-z0-9-]+)\.slack\.com\/archives\/[A-Z0-9]+\/p\d{10,}/i;
const NOTION = /^https:\/\/(?:www\.)?(?:([a-z0-9-]+)\.notion\.site|notion\.so)\/(?:([^/?#\s]+)\/)?([^/?#\s]*?)-?([0-9a-f]{32})(?:[/?#]|$)/i;
const YOUTUBE = /^https:\/\/(?:www\.|m\.)?(?:youtube\.com\/(?:watch\?(?:[^#\s]*&)?v=|shorts\/|embed\/|live\/)|youtu\.be\/)([A-Za-z0-9_-]{11})(?![A-Za-z0-9_-])/i;
const MEET = /^https:\/\/meet\.google\.com\/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:[/?#]|$)/i;
const ZOOM = /^https:\/\/(?:[a-z0-9-]+\.)?zoom\.us\/[jw]\/(\d{9,11})(?:[/?#]|$)/i;
const TEAMS_MEET = /^https:\/\/teams\.(?:microsoft|live)\.com\/l\/meetup-join\//i;

function youtubeStart(href: string): number {
  const raw = href.match(/[?&#](?:t|start)=([0-9hms]+)/i)?.[1];
  if (!raw) return 0;
  if (/^\d+$/.test(raw)) return Number(raw);
  const part = (unit: string) => Number(raw.match(new RegExp(`(\\d+)${unit}`))?.[1] ?? 0);
  return part("h") * 3600 + part("m") * 60 + part("s");
}

const LINEAR = /^https:\/\/linear\.app\/[^/\s]+\/issue\/([A-Z][A-Z0-9]*-\d+)(?:\/([^/?#\s]+))?/i;

function titleFromSlug(slug?: string): string {
  if (!slug) return "";
  const words = safeDecode(slug).split("-").filter(Boolean);
  const text = words.join(" ");
  return text ? text[0].toUpperCase() + text.slice(1) : "";
}

export function embedFromHref(href?: string | null): Embed | null {
  if (!href) return null;
  if (typeof window !== "undefined") {
    const feature = featureLinkFromHref(href, window.location.origin);
    if (feature?.kind === "workbench") return feature;
    if (feature?.kind === "workspace") return { kind: "workspace", ref: feature.reportId, item: feature.item };
    if (externalFeatureHref(href)) return null;
  }
  const msg = messageRefFromHref(href);
  if (msg) return { kind: "msg", ref: msg };
  const linked = worldRefFromHref(href);
  if (linked) return linked;
  const setup = href.match(SETUP);
  if (setup) return { kind: "setup", key: setup[1].toLowerCase().replace(/-/g, "_") };
  const connect = href.match(CONNECT);
  if (connect) return { kind: "connect", provider: connect[1].toLowerCase().replace(/-/g, "_") };
  const catalog = href.match(CATALOG);
  if (catalog) return { kind: "catalog", slug: catalog[1].toLowerCase().replace(/_/g, "-") };
  const kitRef = href.match(KIT_REF);
  if (kitRef) return { kind: "kit", token: kitRef[1].toLowerCase() };
  const open = href.match(/^open:(terminal|devices|marketplace)$/i);
  if (open) return { kind: "open", target: open[1].toLowerCase() as "terminal" | "devices" | "marketplace" };
  const item = href.match(new RegExp(`^report:(${ID_SOURCE})(${ITEM_SOURCE})$`, "i"));
  if (item) return { kind: "report", ref: item[1].toLowerCase(), item: item[2].slice(1) };
  const agent = href.match(/^agent:([A-Za-z0-9][A-Za-z0-9_-]{0,63})$/i);
  if (agent) return { kind: "agent", ref: agent[1].toLowerCase() };
  const scheme = href.match(/^(todo|quest|report|practice|team|list|place|region|challenge|course|schedule|device):(.+)$/i);
  if (scheme) {
    const kind = scheme[1].toLowerCase() as "todo" | "quest" | "report" | "practice" | "team" | "list" | "place" | "region" | "challenge" | "course" | "schedule" | "device";
    const valid = kind === "practice" ? ATTEMPT_ID : ["team", "list", "place", "region", "challenge", "course", "schedule"].includes(kind) ? EXACT_ID : ID;
    return valid.test(scheme[2]) ? { kind, ref: scheme[2].toLowerCase() } : null;
  }
  if (href.startsWith("#channel-")) return { kind: "channel", id: href.slice(9) };
  const slack = href.match(SLACK);
  if (slack) return { kind: "slack", url: href, workspace: slack[1], thread: /[?&]thread_ts=/.test(href) };
  const notion = href.match(NOTION);
  if (notion) return { kind: "notion", url: href, workspace: notion[1] ?? notion[2] ?? "", title: titleFromSlug(notion[3]), page: notion[4].toLowerCase(), published: Boolean(notion[1]) };
  const youtube = href.match(YOUTUBE);
  if (youtube) return { kind: "youtube", url: href, id: youtube[1], start: youtubeStart(href) };
  const linear = href.match(LINEAR);
  if (linear) return { kind: "linear", url: href, key: linear[1].toUpperCase(), title: titleFromSlug(linear[2]) };
  const meet = href.match(MEET);
  if (meet) return { kind: "meeting", provider: "meet", url: href, code: meet[1].toLowerCase() };
  const zoom = href.match(ZOOM);
  if (zoom) return { kind: "meeting", provider: "zoom", url: href, code: zoom[1] };
  if (TEAMS_MEET.test(href)) return { kind: "meeting", provider: "teams", url: href, code: null };
  return null;
}

export function allowedEmbedUrl(url: string): boolean {
  return /^(msg|todo|quest|report|practice|team|list|place|region|challenge|course|schedule|device):/i.test(url) || /^open:(terminal|devices|marketplace)$/i.test(url) || SETUP.test(url) || CONNECT.test(url) || CATALOG.test(url) || KIT_REF.test(url) || url.startsWith("#channel-");
}

const SETUP = /^setup:([a-z][a-z0-9_-]{1,31})$/i;
const CONNECT = /^connect:([a-z][a-z0-9_-]{1,31})$/i;
const CATALOG = /^catalog:([a-z0-9][a-z0-9_-]{0,63})$/i;
const KIT_REF = /^kit:([a-f0-9]{16,64})$/i;
const CARD_LINE = new RegExp(`^([ \\t]*)((?:msg|todo|quest|report|device):(?:${REF_SOURCE})(?:${ITEM_SOURCE})?|(?:team|list|place|region|challenge|course|schedule):(?:${EXACT_ID_SOURCE})|practice:(?:${ATTEMPT_ID_SOURCE})|setup:[A-Za-z][A-Za-z0-9_-]{1,31}|connect:[A-Za-z][A-Za-z0-9_-]{1,31}|catalog:[A-Za-z0-9][A-Za-z0-9_-]{0,63}|kit:[a-fA-F0-9]{16,64}|open:(?:terminal|devices|marketplace)|https?:\\/\\/\\S+)[ \\t\\r]*$`, "gim");
const BARE = new RegExp(`(^|[\\s(])(msg|todo|quest|report|device):(${REF_SOURCE})(${ITEM_SOURCE})?`, "gi");
const WORLD_BARE = new RegExp(`(^|[\\s(])(team|list|place|region|challenge|course|schedule):(${EXACT_ID_SOURCE})(?![0-9a-fA-F-])`, "gi");
const PRACTICE_BARE = new RegExp(`(^|[\\s(])practice:(${ATTEMPT_ID_SOURCE})(?![0-9a-fA-F-])`, "gi");
const CATALOG_BARE = /(^|[\s(])catalog:([A-Za-z0-9][A-Za-z0-9_-]{0,63})(?![A-Za-z0-9_-])/gi;
const KIT_BARE = /(^|[\s(])kit:([a-fA-F0-9]{16,64})(?![a-fA-F0-9])/gi;
const OPEN_BARE = /(^|[\s(])open:(terminal|devices|marketplace)(?![A-Za-z0-9_-])/gi;
const CHANNEL = /(^|[\s(])#([A-Za-z][\w-]{0,79})/g;
export function linkEmbeds(text: string, channels: Map<string, string>): string {
  return text
    .replace(CARD_LINE, (whole, lead: string, target: string) => {
      const href = target.replace(/[.,;:!?)]+$/, "");
      if (embedFromHref(href)) return `${lead}[](${href} "card")`;
      return /^https?:\/\//i.test(href) ? `${lead}[${href}](${href} "card")` : whole;
    })
    .replace(BARE, (whole, lead: string, scheme: string, ref: string, item: string | undefined, offset: number, all: string) => {
      if (lead === "(" && all[offset - 1] === "]") return whole;
      const tail = item && scheme.toLowerCase() === "report" ? item : "";
      return `${lead}[${scheme}:${ref}${tail}](${scheme.toLowerCase()}:${ref}${tail})${item && !tail ? item : ""}`;
    })
    .replace(WORLD_BARE, (whole, lead: string, scheme: string, ref: string, offset: number, all: string) =>
      lead === "(" && all[offset - 1] === "]" ? whole : `${lead}[${scheme}:${ref}](${scheme.toLowerCase()}:${ref})`,
    )
    .replace(PRACTICE_BARE, (whole, lead: string, ref: string, offset: number, all: string) => (lead === "(" && all[offset - 1] === "]" ? whole : `${lead}[practice:${ref}](practice:${ref})`))
    .replace(CATALOG_BARE, (whole, lead: string, slug: string, offset: number, all: string) => (lead === "(" && all[offset - 1] === "]" ? whole : `${lead}[catalog:${slug}](catalog:${slug.toLowerCase()})`))
    .replace(KIT_BARE, (whole, lead: string, token: string, offset: number, all: string) => (lead === "(" && all[offset - 1] === "]" ? whole : `${lead}[kit:${token}](kit:${token.toLowerCase()})`))
    .replace(OPEN_BARE, (whole, lead: string, target: string, offset: number, all: string) => (lead === "(" && all[offset - 1] === "]" ? whole : `${lead}[open:${target}](open:${target.toLowerCase()})`))
    .replace(CHANNEL, (whole, lead: string, name: string) => {
      const id = channels.get(name.toLowerCase());
      return id ? `${lead}[#${name}](#channel-${id})` : whole;
    });
}

type Cached<T> = (() => Promise<T>) & {
  peek: () => T | undefined;
  clear: () => void;
  subscribe: (fn: () => void) => () => void;
};

function cached<T>(load: () => Promise<T>, ttl: number, stale?: string, eventMatch?: (ev: WorldEvent) => boolean): Cached<T> {
  let at = 0;
  let value: Promise<T> | null = null;
  let last: T | undefined;
  const listeners = new Set<() => void>();
  const invalidate = () => {
    at = 0;
    value = null;
    for (const fn of listeners) fn();
  };
  if (typeof window !== "undefined") {
    if (stale) window.addEventListener(stale, invalidate);
    if (eventMatch) {
      window.addEventListener("world-event", (event: Event) => {
        const ev = (event as CustomEvent<WorldEvent>).detail;
        if (ev && eventMatch(ev)) invalidate();
      });
    }
    if (stale || eventMatch) window.addEventListener("world-reconnected", invalidate);
  }
  const get = () => {
    if (!value || Date.now() - at > ttl) {
      at = Date.now();
      value = load()
        .then((v) => {
          last = v;
          return v;
        })
        .catch(() => {
          value = null;
          return last ?? ([] as unknown as T);
        });
    }
    return value;
  };
  const clear = () => {
    at = 0;
    value = null;
    last = undefined;
  };
  const subscribe = (fn: () => void) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  };
  return Object.assign(get, { peek: () => last, clear, subscribe });
}

const todosOnce = cached<Todo[]>(
  () => worldApi.todos(),
  15_000,
  "world:todos-stale",
  (ev) => ev.type.startsWith("todo.") || ev.type.startsWith("timer."),
);
const channelsOnce = cached<ChannelSummary[]>(() => worldApi.channels(), 60_000);
const agentsOnce = cached<WorldAgent[]>(
  () => worldApi.agents(),
  60_000,
  undefined,
  (ev) => ev.type === "agent.updated" || ev.type === "agent.created" || ev.type === "agent.archived",
);
const devicesOnce = cached<RunnerView[]>(
  () => worldApi.runners(),
  30_000,
  DEVICES_STALE_EVENT,
  (ev) => ev.type.startsWith("runner.") || ev.type === "org.switched",
);
const slackCache = new LruCache<string, Promise<SlackDetail | null>>(512);
const slackSeen = new LruCache<string, SlackDetail | null>(512);
type SlackDetail = { author: string | null; channel_name: string | null; team: string | null; kind: string | null; text: string | null; created_at: string };

function useLoaded<T>(load: Cached<T>, key: string): T | undefined {
  const [state, setState] = useState<{ key: string; value: T } | null>(() => {
    const seen = load.peek();
    return seen === undefined ? null : { key, value: seen };
  });
  useEffect(() => {
    let live = true;
    const refresh = () => {
      void load().then((value) => live && setState({ key, value }));
    };
    refresh();
    const unsub = load.subscribe(refresh);
    return () => {
      live = false;
      unsub();
    };
  }, [key, load]);
  return state?.key === key ? state.value : undefined;
}

export function useChannelNames(): Map<string, string> {
  const toMap = (list: ChannelSummary[]) => new Map(list.filter((c) => c.kind === "channel").map((c) => [c.name.toLowerCase(), c.id]));
  const [names, setNames] = useState<Map<string, string>>(() => toMap(channelsOnce.peek() ?? []));
  useEffect(() => {
    let live = true;
    void channelsOnce().then((list) => {
      if (!live) return;
      setNames((cur) => {
        const next = toMap(list);
        return next.size === cur.size && [...next].every(([k, v]) => cur.get(k) === v) ? cur : next;
      });
    });
    return () => {
      live = false;
    };
  }, []);
  return names;
}

const CHIP =
  "inline-flex max-w-[min(22rem,80vw)] items-center gap-1 rounded-[0.3125rem] border border-w-line2 bg-w-sand/75 px-1.5 py-0.5 align-middle text-w-xs font-medium text-w-strong no-underline transition-[border-color,background-color] duration-150 hover:border-w-ink/60 hover:bg-w-card";
const CARD = EMBED_CARD_CLASS;

function Shell({
  card,
  icon,
  label,
  byline,
  body,
  footer,
  onClick,
  href,
  muted,
  drag,
  source,
  loading = false,
  lines = 1,
}: {
  card: boolean;
  loading?: boolean;
  lines?: 1 | 3;
  icon: ReactNode;
  label: string;
  byline?: ReactNode;
  body?: ReactNode;
  footer?: ReactNode;
  onClick?: () => void;
  href?: string;
  muted?: boolean;
  drag?: string;
  source?: CompanionSource;
}) {
  const inner = card ? (
    <>
      <span className="flex w-full min-w-0 items-center gap-1.5 text-w-xs font-medium text-w-muted">
        <span className="shrink-0 text-w-text2">{icon}</span>
        <span className="min-w-0 flex-1 truncate">{byline ?? label}</span>
        {(onClick || href) && !loading && (
          <ArrowUpRight
            size={12}
            weight="bold"
            aria-hidden
            className={EMBED_ARROW_CLASS}
          />
        )}
      </span>
      {loading ? (
        <span className={cn("block text-w-sm leading-snug", lines === 3 && "min-h-[4.125em]")}>
          <Shimmer>Loading</Shimmer>
        </span>
      ) : (
        <>
          {body && <span className={cn("line-clamp-3 text-w-sm font-medium leading-snug text-w-strong motion-safe:animate-w-fade", muted && "font-normal text-w-muted line-through")}>{body}</span>}
          {footer && <span className="truncate text-w-xs text-w-muted">{footer}</span>}
        </>
      )}
    </>
  ) : (
    <>
      <span className="shrink-0">{icon}</span>
      <span className={cn("truncate", muted && "line-through opacity-70")}>{label}</span>
    </>
  );
  const cls = card ? CARD : CHIP;
  const companion = source ?? companionWebSource(href, label);
  const dragEmbed = drag
    ? (event: DragEvent<HTMLElement>) => {
        event.dataTransfer.effectAllowed = "copy";
        event.dataTransfer.setData(EMBED_DRAG, drag);
      }
    : undefined;
  const sourceProps = companion ? companionSourceProps(companion, dragEmbed) : null;
  const dragProps = sourceProps ?? (drag
    ? {
        draggable: true,
        onDragStart: dragEmbed,
      }
    : {});
  if (href) {
    return (
      <a {...dragProps} href={href} target="_blank" rel="noopener noreferrer" className={cls} onClick={(e) => e.stopPropagation()}>
        {inner}
      </a>
    );
  }
  return (
    <button
      type="button"
      {...dragProps}
      className={cls}
      onClick={(e) => {
        e.stopPropagation();
        onClick?.();
      }}
    >
      {inner}
    </button>
  );
}

function Missing({ label }: { label: string }) {
  return <span className="rounded-md border border-dashed border-w-line2 px-1.5 text-w-xs text-w-muted">{label}</span>;
}

function TodoEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const todos = useLoaded(todosOnce, "todos");
  const listed = todos?.find((todo) => matchesId(todo.id, refId));
  const [exact, setExact] = useState<{ id: string; todo: Todo | null } | null>(null);
  const exactRequests = useRef(latestOnly()).current;
  useEffect(() => {
    if (!todos || listed || !EXACT_ID.test(refId)) {
      exactRequests.begin();
      return;
    }
    let live = true;
    const load = () => {
      const current = exactRequests.begin();
      void worldApi.todo(refId)
        .then((todo) => live && current() && setExact({ id: refId, todo }))
        .catch(() => live && current() && setExact({ id: refId, todo: null }));
    };
    load();
    window.addEventListener("world:todos-stale", load);
    return () => {
      live = false;
      window.removeEventListener("world:todos-stale", load);
    };
  }, [exactRequests, listed, refId, todos]);
  const pendingExact = Boolean(todos && !listed && EXACT_ID.test(refId) && exact?.id !== refId);
  if (!todos || pendingExact) return <Shell card={card} loading icon={<Square size={12} weight="bold" />} label={label || "to-do"} />;
  const todo = listed ?? (exact?.id === refId ? exact.todo : null);
  if (!todo) return <Missing label={label || "a to-do you cannot open"} />;
  const timer = isTimerTodo(todo);
  const closed = todo.status !== "open";
  const inProgress = !closed && Boolean(todo.started_at);
  const icon = timer ? (
    <Timer size={12} weight="bold" className={closed ? "text-w-muted" : undefined} />
  ) : todo.status === "done" ? (
    <CheckSquare size={12} weight="bold" className="text-w-ok" />
  ) : closed ? (
    <CheckSquare size={12} weight="bold" className="text-w-muted" />
  ) : inProgress ? (
    <Clock size={12} weight="bold" className="text-w-link" />
  ) : (
    <Square size={12} weight="bold" />
  );
  const left = todo.nudge_at ? Date.parse(todo.nudge_at) - Date.now() : null;
  const when = timer && left !== null ? (left > 0 ? `goes off in ${countdown(left)}` : "went off") : todo.due_at ? `due ${dayLabel(todo.due_at)} ${messageTime(todo.due_at)}` : null;
  const state = todo.status === "done" ? "Done" : todo.status === "dismissed" ? "Cancelled" : inProgress ? "In progress" : "To do";
  const stateColor = todo.status === "done" ? "text-w-ok" : inProgress ? "text-w-link" : undefined;
  return (
    <Shell
      card={card}
      icon={icon}
      label={label || todo.text}
      muted={closed}
      byline={
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <span className="shrink-0">{timer ? "Timer" : "To-do"}</span>
          <span aria-hidden className="text-w-faint">·</span>
          <span className={cn("shrink-0", stateColor)}>{state}</span>
          {when && (
            <>
              <span aria-hidden className="text-w-faint">·</span>
              <span className="min-w-0 truncate">{when}</span>
            </>
          )}
        </span>
      }
      body={todo.text}
      onClick={() => focusTodo(todo.id)}
    />
  );
}

function QuestBadge({ quest, progress }: { quest: TaskBrief; progress?: string | null }) {
  const stage = questStage(quest);
  const text = QUEST_STAGE_LABEL[stage];
  const pill =
    stage === "needs_you" || stage === "in_review"
      ? PILL_WARN
      : stage === "stuck"
        ? PILL_DANGER
        : stage === "done"
          ? PILL_OK
          : stage === "working"
            ? PILL_INFO
            : PILL_NEUTRAL;
  return (
    <span className="flex min-w-0 flex-1 items-center gap-1.5">
      <span className="shrink-0">Task</span>
      <span className={cn(pill, "shrink-0")}>
        {stage === "working" ? <Shimmer>{text}</Shimmer> : text}
      </span>
      {quest.repo && (
        <>
          <span aria-hidden className="text-w-faint">·</span>
          <span className="min-w-0 truncate font-mono text-w-2xs font-medium">{quest.repo}</span>
        </>
      )}
      {progress && <span className="ml-auto shrink-0 font-mono text-w-2xs font-semibold tabular-nums text-w-text2">{progress}</span>}
    </span>
  );
}

function QuestEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const quests = useLiveQuests();
  const agents = useLoaded(agentsOnce, "agents");
  if (!quests) return <Shell card={card} loading icon={<StatusIcon status="todo" size={12} />} label={label || "task"} />;
  const quest = quests.find((q) => matchesId(q.id, refId));
  if (!quest) return <Missing label={label || "a task you cannot open"} />;
  const lead = agents?.find((a) => a.id === quest.assigned_agent_id)?.name;
  const stage = questStage(quest);
  const summary = summaryText(stage === "needs_you" && quest.decisions ? { ...quest.decisions, passed_up: 0 } : quest.decisions, lead);
  const progress = milestoneProgress(quest.milestones);
  const counted = quest.milestones?.filter((m) => m.status !== "skipped") ?? [];
  const doneCount = counted.filter((m) => m.status === "done").length;
  const pct = counted.length > 0 ? Math.min(100, Math.round((doneCount / counted.length) * 100)) : null;
  const barColor = stage === "needs_you" ? "bg-w-alert" : stage === "done" ? "bg-w-ok" : stage === "stuck" ? "bg-w-danger" : stage === "in_review" ? "bg-w-gold" : "bg-w-teal";
  const active = quest.milestones?.find((milestone) => milestone.status === "active")?.title;
  return (
    <Shell
      card={card}
      icon={<StatusIcon status={stage === "needs_you" ? "failed" : quest.status} size={13} />}
      label={label || quest.title}
      byline={<QuestBadge quest={quest} progress={card ? progress : null} />}
      body={
        <>
          <span className="block font-semibold text-w-strong">{quest.title}</span>
          {summary && <span className="mt-0.5 block text-w-xs font-normal text-w-muted">{summary}</span>}
          {card && pct !== null && (
            <span className="mt-1.5 block h-1 w-full overflow-hidden rounded-full bg-w-sand" aria-hidden>
              <span style={{ width: `${pct}%` }} className={cn("block h-full rounded-full transition-[width] duration-300 ease-w-out", barColor)} />
            </span>
          )}
        </>
      }
      footer={card && active ? `Now: ${active}` : undefined}
      drag={embedDragData({ kind: "quest", target: quest.id }, quest.title)}
      source={{ kind: "quest", id: quest.id, title: quest.title }}
      onClick={() =>
        window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: quest.id, agentId: quest.assigned_agent_id } }))
      }
    />
  );
}

type WorldTarget = Team | WorldItem | RegionDetail;

function WorldTargetEmbed({ kind, refId, label, card }: { kind: "team" | "list" | "place" | "region"; refId: string; label?: string; card: boolean }) {
  const [state, setState] = useState<{ key: string; target: WorldTarget | null } | null>(null);
  const key = `${kind}:${refId}`;
  useEffect(() => {
    const reads = latestOnly();
    const load = () => {
      const isLatest = reads.begin();
      const request = kind === "team" ? teamsApi.get(refId) : kind === "region" ? lokaApi.region(refId) : worldApi.item(refId);
      void request
        .then((target) => {
          const valid =
            kind === "team" ||
            (kind === "region" && "region" in target) ||
            (kind === "list" && "kind" in target && (target.kind === "list" || target.kind === "timer")) ||
            (kind === "place" && "kind" in target && (target.kind === "building" || target.kind === "npc"));
          if (isLatest()) setState({ key, target: valid ? target : null });
        })
        .catch(() => {
          if (isLatest()) setState({ key, target: null });
        });
    };
    const refreshTeam = () => {
      setState(null);
      load();
    };
    const onEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (!ev) return;
      if (kind === "team" && (ev.type === "team.updated" || ev.type === "team.deleted") && ev.payload.team_id === refId.toLowerCase()) {
        refreshTeam();
      } else if ((kind === "list" || kind === "place") && (ev.type === "item.updated" || ev.type === "item.removed")) {
        const targetId = typeof ev.payload.item_id === "string" ? ev.payload.item_id.toLowerCase() : null;
        if (!targetId || targetId === refId.toLowerCase()) load();
      } else if (kind === "region" && ev.type.startsWith("region.")) {
        load();
      }
    };
    const onStale = () => load();
    load();
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", kind === "team" ? refreshTeam : load);
    if (kind === "list" || kind === "place") window.addEventListener("world:items-stale", onStale);
    return () => {
      reads.begin();
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", kind === "team" ? refreshTeam : load);
      if (kind === "list" || kind === "place") window.removeEventListener("world:items-stale", onStale);
    };
  }, [key, kind, refId]);
  const target = state?.key === key ? state.target : undefined;
  const icon =
    kind === "team" ? <UsersThree size={12} weight="bold" /> : kind === "list" ? <ListChecks size={12} weight="bold" /> : kind === "place" ? <Buildings size={12} weight="bold" /> : <MapTrifold size={12} weight="bold" />;
  if (target === undefined) return <Shell card={card} loading icon={icon} label={label || kind} />;
  if (!target) return <Missing label={label || `a ${kind} you cannot open`} />;
  const name = "region" in target ? target.region.name : target.name;
  const listRows = kind === "list" && "data" in target && Array.isArray(target.data.items) ? (target.data.items as { done?: boolean }[]) : null;
  const listDone = listRows ? listRows.filter((entry) => entry && typeof entry === "object" && Boolean(entry.done)).length : 0;
  const listDetail =
    listRows === null
      ? "Timer"
      : listRows.length > 0 && listDone === listRows.length
        ? `${listDone}/${listRows.length} done`
        : listDone > 0
          ? `${listDone}/${listRows.length} done`
          : `${listRows.length} ${listRows.length === 1 ? "item" : "items"}`;
  const detail =
    kind === "team"
      ? (target as Team).purpose || `${(target as Team).members.length} members`
      : kind === "region"
        ? `${(target as RegionDetail).region.visibility === "public" ? "Shared" : "Private"} ${(target as RegionDetail).region.theme} region`
        : kind === "place"
          ? (target as WorldItem).kind === "npc"
            ? "Character in Loka"
            : "Building in Loka"
          : (target as WorldItem).kind === "timer"
            ? "Timer"
            : listDetail;
  return <Shell card={card} icon={icon} label={label || name} byline={`${kind[0].toUpperCase()}${kind.slice(1)} · ${detail}`} body={name} onClick={() => (kind === "list" && "kind" in target && target.kind === "list" ? peekList(refId) : openWorldLink(kind, refId))} />;
}

function ScheduleEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const [state, setState] = useState<{ key: string; found: Awaited<ReturnType<typeof worldApi.schedule>> | null } | null>(null);
  useEffect(() => {
    const reads = latestOnly();
    const load = () => {
      const isLatest = reads.begin();
      void worldApi
        .schedule(refId)
        .then((found) => isLatest() && setState({ key: refId, found }))
        .catch(() => isLatest() && setState({ key: refId, found: null }));
    };
    const onEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if ((ev.type.startsWith("action.") || ev.type === "schedule.updated") && ev.payload.schedule_id === refId.toLowerCase()) load();
    };
    load();
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", load);
    return () => {
      reads.begin();
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", load);
    };
  }, [refId]);
  const found = state?.key === refId ? state.found : undefined;
  const loadingIcon = <CalendarDots size={12} weight="bold" />;
  if (found === undefined) return <Shell card={card} loading icon={loadingIcon} label={label || "schedule"} />;
  if (!found) return <Missing label={label || "a schedule you cannot open"} />;
  const { schedule, agent } = found;
  const action = schedule.kind === "action";
  const icon = schedule.kind === "heartbeat" ? <Heartbeat size={12} weight="bold" /> : loadingIcon;
  const kindLabel = action ? "Pull request action" : schedule.kind === "heartbeat" ? "Heartbeat" : "Schedule";
  const detail = action ? prActionState(schedule).text : schedule.enabled ? "On" : "Paused";
  return (
    <Shell
      card={card}
      icon={icon}
      label={label || schedule.name}
      byline={`${kindLabel} · ${agent.name} · ${detail}`}
      body={schedule.name}
      onClick={() => window.dispatchEvent(new CustomEvent("world:open-schedule", { detail: { agentId: agent.id, id: schedule.id } }))}
    />
  );
}

type AcademyRef = { title: string; byline: string; body: string };

function lessonRef(d: ChallengeDetail): AcademyRef {
  const c = d.card;
  const kind = c.type === "canvas" ? "Practice workspace lesson" : c.type === "reading" ? "Reading lesson" : "Lesson";
  const state = c.state === "passed" ? "passed" : c.attempts > 0 ? `${c.attempts} ${c.attempts === 1 ? "attempt" : "attempts"}` : `${c.xp} xp`;
  return { title: c.title, byline: `${kind} · ${subjectLabel(c.skill)} · ${state}`, body: c.title };
}

function courseRef(a: AdventureCard): AcademyRef {
  const state = a.completed ? "finished" : `${a.passed} of ${a.total} lessons passed`;
  return { title: a.title, byline: `Course${a.skill ? ` · ${subjectLabel(a.skill)}` : ""} · ${state}`, body: a.story ? `${a.title}: ${a.story}` : a.title };
}

const ACADEMY_EVENTS = new Set(["challenge.graded", "challenge.created", "adventure.created", "adventure.completed", "item.updated", "item.removed", "practice.checked", "report.updated"]);

function AcademyEmbed({ kind, refId, label, card }: { kind: "challenge" | "course"; refId: string; label?: string; card: boolean }) {
  const key = `${kind}:${refId}`;
  const [state, setState] = useState<{ key: string; ref: AcademyRef | null } | null>(null);
  useEffect(() => {
    const reads = latestOnly();
    const load = () => {
      const isLatest = reads.begin();
      const request: Promise<AcademyRef | null> =
        kind === "challenge" ? lokaApi.challenge(refId).then(lessonRef) : lokaApi.adventures().then((list) => {
          const found = list.find((a) => a.id === refId);
          return found ? courseRef(found) : null;
        });
      void request
        .then((ref) => {
          if (isLatest()) setState({ key, ref });
        })
        .catch(() => {
          if (isLatest()) setState({ key, ref: null });
        });
    };
    const onEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (ev && ACADEMY_EVENTS.has(ev.type)) load();
    };
    load();
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", load);
    return () => {
      reads.begin();
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", load);
    };
  }, [key, kind, refId]);
  const icon = kind === "course" ? <Books size={12} weight="bold" /> : <Student size={12} weight="bold" />;
  const ref = state?.key === key ? state.ref : undefined;
  if (ref === undefined) return <Shell card={card} loading icon={icon} label={label || (kind === "course" ? "course" : "lesson")} />;
  if (!ref) return <Missing label={label || `a ${kind === "course" ? "course" : "lesson"} you cannot open`} />;
  return <Shell card={card} icon={icon} label={label || ref.title} byline={ref.byline} body={ref.body} onClick={() => openAcademy(kind === "course" ? { courseId: refId } : { challengeId: refId })} />;
}

function AgentEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const agents = useLoaded(agentsOnce, "agents");
  const icon = <UserCircle size={12} weight="bold" />;
  if (!agents) return <Shell card={card} loading icon={icon} label={label || "agent"} />;
  const agent = agents.find((a) => a.slug.toLowerCase() === refId || matchesId(a.id, refId));
  if (!agent) return <Missing label={label || "an agent you cannot open"} />;
  return (
    <Shell
      card={card}
      icon={<AgentFace agent={agent} size={14} />}
      label={label || agent.name}
      byline={["Agent", `@${agent.slug}`, agent.is_main ? "main" : null].filter(Boolean).join(" · ")}
      body={
        <>
          <span className="block font-semibold">{agent.name}</span>
          {agent.expertise && <span className="block text-w-text2">{agent.expertise}</span>}
        </>
      }
      source={{ kind: "agent", id: agent.id, title: agent.name }}
      onClick={() => window.dispatchEvent(new CustomEvent("world:open-agent", { detail: { id: agent.id } }))}
    />
  );
}

function DeviceEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const devices = useLoaded(devicesOnce, refId);
  const icon = <Devices size={13} weight="bold" />;
  if (!devices) return <Shell card={card} loading icon={icon} label={label || "device"} />;
  const runner = devices.find((entry) => matchesId(entry.id, refId));
  if (!runner) return <Missing label={label || "a device you cannot access"} />;
  const isT3 = runner.platform === "t3code";
  const summary = isT3 ? t3DeviceSummary(runner, devices) : null;
  const platformText = isT3
    ? summary?.bridgeName
      ? `T3 Code · via ${summary.bridgeName}`
      : "T3 Code"
    : runner.platform === "macos"
      ? "Mac"
      : runner.platform;
  const providers = summary
    ? summary.providers
    : Object.entries((runner.capabilities?.backends ?? {}) as Record<string, unknown>)
        .filter(([, enabled]) => enabled === true)
        .map(([key]) => key);
  const detailParts = [
    platformText,
    providers.length > 0 ? providers.join(", ") : null,
    summary ? (summary.projectsCount === 1 ? "1 project" : `${summary.projectsCount} projects`) : null,
  ].filter(Boolean);
  const statusState = isT3 && summary?.status === "connected" ? "ok" : deviceConnection(runner.status);
  return (
    <span {...quoteProps(`device:${runner.id}`, runner.name)} className="inline-block max-w-full align-middle select-text">
      <Shell
        card={card}
        icon={<ConnectionMark state={statusState} />}
        label={label || runner.name}
        byline={isT3 ? "T3 Code" : platformText}
        body={
          <>
            <span className="font-semibold text-w-strong">{runner.name}</span>
            {detailParts.length > 0 && <span className="text-w-text2"> · {detailParts.join(" · ")}</span>}
          </>
        }
        onClick={() => openDeviceSettings(runner.id)}
      />
    </span>
  );
}
const reportCache = new LruCache<string, Promise<ReportBrief | null>>(512);
const reportSeen = new LruCache<string, ReportBrief | null>(512);
if (typeof window !== "undefined")
  window.addEventListener(REPORTS_STALE, () => {
    reportCache.clear();
  });

function reportBrief(ref: string): Promise<ReportBrief | null> {
  const hit = reportCache.get(ref);
  if (hit) return hit;
  const pending = reportsApi
    .find(ref)
    .catch(() => null)
    .then((r) => {
      reportSeen.set(ref, r);
      return r;
    });
  reportCache.set(ref, pending);
  return pending;
}

const itemCache = new LruCache<string, Promise<CanvasItem | null>>(512);
const itemLoads = new LruCache<string, Promise<CanvasItem[]>>(256);
if (typeof window !== "undefined")
  window.addEventListener(REPORTS_STALE, () => {
    itemCache.clear();
    itemLoads.clear();
  });
export function clearEmbedCaches() {
  todosOnce.clear();
  channelsOnce.clear();
  agentsOnce.clear();
  devicesOnce.clear();
  slackCache.clear();
  slackSeen.clear();
  reportCache.clear();
  reportSeen.clear();
  itemCache.clear();
  itemLoads.clear();
  attemptCache.clear();
  attemptSeen.clear();
  linkCache.clear();
  linkSeen.clear();
  linkPictures.clear();
  linkPictureRatios.clear();
}

function canvasItem(report: string, item: string): Promise<CanvasItem | null> {
  const key = `${report}#${item}`;
  const hit = itemCache.get(key);
  if (hit) return hit;
  let load = itemLoads.get(report);
  if (!load) {
    const request = reportsApi.get(report).then((d) => d.report.canvas?.items ?? []);
    load = request.finally(() => {
      if (itemLoads.get(report) === load) itemLoads.delete(report);
    });
    itemLoads.set(report, load);
  }
  const pending = load.then((items) => items.find((candidate) => candidate.id === item) ?? null).catch(() => null);
  itemCache.set(key, pending);
  return pending;
}

function CanvasItemEmbed({ report, itemId, label, card }: { report: ReportBrief; itemId: string; label?: string; card: boolean }) {
  const [state, setState] = useState<{ key: string; item: CanvasItem | null } | null>(null);
  const key = `${report.id}#${itemId}`;
  useEffect(() => {
    let live = true;
    void canvasItem(report.id, itemId).then((item) => live && setState({ key, item }));
    return () => {
      live = false;
    };
  }, [report.id, itemId, key]);
  const item = state?.key === key ? state.item : undefined;
  const target = item?.kind === "ref" ? embedFromHref(item.target) : null;
  if (target && card)
    return (
      <span className="my-1 flex w-full max-w-lg flex-col">
        <EmbedView embed={target} card />
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            openReport(report.id, itemId);
          }}
          className="inline-flex items-center gap-1 self-start rounded-md px-1 text-w-xs font-semibold text-w-link hover:bg-w-sand"
        >
          <SquaresFour size={11} weight="bold" />
          In workspace {report.title}
        </button>
      </span>
    );
  const what = item ? canvasItemKind(item) : "Item";
  const text = item ? canvasItemLabel(item) || what : item === null ? "This item is no longer in the workspace" : "";
  return (
    <Shell
      card={card}
      icon={<SquaresFour size={12} weight="bold" />}
      label={label || `${what} on ${report.title}`}
      muted={item === null}
      byline={[`${what} in workspace`, report.title].join(" · ")}
      body={text || undefined}
      onClick={() => openReport(report.id, itemId)}
    />
  );
}

function ReportEmbed({ refId, item, workspace = false, label, card }: { refId: string; item?: string; workspace?: boolean; label?: string; card: boolean }) {
  const [state, setState] = useState<{ ref: string; report: ReportBrief | null } | null>(() => (reportSeen.has(refId) ? { ref: refId, report: reportSeen.get(refId) ?? null } : null));
  useEffect(() => {
    let live = true;
    const load = () => {
      void reportBrief(refId).then((report) => live && setState({ ref: refId, report }));
    };
    const refresh = () => {
      reportCache.delete(refId);
      load();
    };
    const onEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (!ev || (ev.type !== "report.updated" && ev.type !== "report.deleted")) return;
      const reportId = typeof ev.payload.report_id === "string" ? ev.payload.report_id.toLowerCase() : null;
      if (!reportId || matchesId(reportId, refId)) refresh();
    };
    load();
    window.addEventListener(REPORTS_STALE, refresh);
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", refresh);
    return () => {
      live = false;
      window.removeEventListener(REPORTS_STALE, refresh);
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", refresh);
    };
  }, [refId]);
  const icon = workspace ? <SquaresFour size={12} weight="bold" /> : <FileText size={12} weight="bold" />;
  if (!state || state.ref !== refId) return <Shell card={card} loading lines={3} icon={icon} label={label || (workspace ? "workspace" : "page")} />;
  const report = state.report;
  if (!report) return <Missing label={label || `a ${workspace ? "workspace" : "page"} you cannot open`} />;
  const canvas = report.kind === "canvas";
  if (report.practice) return <PracticeReportEmbed report={report} label={label} card={card} />;
  if (canvas && workspace) {
    return (
      <Shell
        card={card}
        icon={<SquaresFour size={12} weight="bold" />}
        label={label || "Open workspace"}
        byline={`Workspace · ${report.item_count} ${report.item_count === 1 ? "item" : "items"}`}
        body={report.title}
        onClick={() => window.dispatchEvent(new CustomEvent(OPEN_WORKSPACE, { detail: { id: report.id, item } }))}
      />
    );
  }
  if (canvas && item) return <CanvasItemEmbed report={report} itemId={item} label={label} card={card} />;
  const time = `${dayLabel(report.updated_at)} ${messageTime(report.updated_at)}`;
  if (!canvas && card) {
    return <span {...companionSourceProps({ kind: "report", id: report.id, title: report.title })} className="block"><ReportEmbedContent title={report.title} excerpt={report.excerpt} folder={report.folder} time={time} onOpen={() => openReport(report.id)} /></span>;
  }
  const what = canvas
    ? [`Workspace · ${report.item_count} ${report.item_count === 1 ? "item" : "items"}`, report.open_marks ? `${report.open_marks} open ${report.open_marks === 1 ? "mark" : "marks"}` : null]
    : [report.format === "html" ? "HTML page" : "Page", report.link_shared ? "public link" : null];
  return (
    <Shell
      card={card}
      icon={canvas ? <SquaresFour size={12} weight="bold" /> : icon}
      label={label || report.title}
      byline={[...what, report.folder || null, time].filter(Boolean).join(" · ")}
      body={
        <>
          <span className="block font-semibold">{report.title}</span>
          <span className="block text-w-text2">{plainReportExcerpt(report.excerpt)}</span>
        </>
      }
      source={{ kind: "report", id: report.id, title: report.title }}
      onClick={() => openReport(report.id)}
    />
  );
}

function WorkbenchEmbed({ sessionId, label }: { sessionId: string; label?: string }) {
  return <OpenWorkshop detail={{ sessionId, diff: true }} label={label || "View changes"} />;
}

function OpenEmbed({ target, label, card }: { target: "terminal" | "devices" | "marketplace"; label?: string; card: boolean }) {
  const terminal = target === "terminal";
  const marketplace = target === "marketplace";
  return (
    <Shell
      card={card}
      icon={marketplace ? <Storefront size={12} weight="bold" /> : terminal ? <Terminal size={12} weight="bold" /> : <Devices size={12} weight="bold" />}
      label={label || (marketplace ? "Open Marketplace" : terminal ? "Open terminal" : "Open devices")}
      byline={marketplace ? "Marketplace" : terminal ? "Terminal" : "Devices"}
      body={marketplace ? "Browse official and community skills, tools, and kits" : terminal ? "Open a terminal on your Mac" : "Open your connected devices"}
      onClick={() =>
        marketplace
          ? requestView("marketplace")
          : terminal
            ? window.dispatchEvent(new CustomEvent(OPEN_TERMINAL_EVENT))
            : requestSetup("devices")
      }
    />
  );
}

function PracticeReportEmbed({ report, label, card }: { report: ReportBrief; label?: string; card: boolean }) {
  const agents = useLoaded(agentsOnce, "agents");
  const practice = report.practice;
  const coach = practice?.coach_agent_id ? agents?.find((a) => a.id === practice.coach_agent_id) : undefined;
  const subject = practice ? subjectLabel(practice.subject) : "";
  return (
    <Shell
      card={card}
      icon={<Student size={12} weight="bold" />}
      label={label || report.title}
      byline={["Practice", subject, coach ? `coach ${coach.name}` : null, `${dayLabel(report.updated_at)} ${messageTime(report.updated_at)}`].filter(Boolean).join(" · ")}
      body={
        <>
          <span className="block font-semibold">{report.title}</span>
          <span className="flex items-center gap-1.5 text-w-text2">
            {coach && <AgentFace agent={coach} size={16} />}
            {coach ? `${coach.name} checks each attempt` : "Pick a coach to get each attempt checked"}
          </span>
        </>
      }
      onClick={() => openPractice(report.id)}
    />
  );
}

const attemptCache = new LruCache<string, Promise<AttemptCard | null>>(256);
const attemptSeen = new LruCache<string, AttemptCard | null>(256);
if (typeof window !== "undefined")
  window.addEventListener("world-event", (e) => {
    const type = (e as CustomEvent<{ type?: string; payload?: { attempt_id?: unknown } }>).detail?.type;
    if (type === "practice.checked" || type === "practice.ready") attemptCache.clear();
  });

function attemptCard(ref: string): Promise<AttemptCard | null> {
  const hit = attemptCache.get(ref);
  if (hit) return hit;
  const pending = practiceApi
    .attempt(ref)
    .catch(() => null)
    .then((a) => {
      attemptSeen.set(ref, a);
      return a;
    });
  attemptCache.set(ref, pending);
  return pending;
}

function PracticeEmbed({ refId, label, card }: { refId: string; label?: string; card: boolean }) {
  const [state, setState] = useState<{ ref: string; attempt: AttemptCard | null } | null>(() => (attemptSeen.has(refId) ? { ref: refId, attempt: attemptSeen.get(refId) ?? null } : null));
  const [stamp, setStamp] = useState(0);
  useEffect(() => {
    const on = (e: Event) => {
      const ev = (e as CustomEvent<{ type?: string; payload?: { attempt_id?: unknown } }>).detail;
      if (ev?.type?.startsWith("practice.") && typeof ev.payload?.attempt_id === "string" && ev.payload.attempt_id.startsWith(refId)) setStamp(Date.now());
    };
    window.addEventListener("world-event", on);
    return () => window.removeEventListener("world-event", on);
  }, [refId]);
  useEffect(() => {
    let live = true;
    void attemptCard(refId).then((attempt) => live && setState({ ref: refId, attempt }));
    return () => {
      live = false;
    };
  }, [refId, stamp]);
  const icon = <Student size={12} weight="bold" />;
  if (!state || state.ref !== refId) return <Shell card={card} loading icon={icon} label={label || "practice attempt"} />;
  const attempt = state.attempt;
  if (!attempt) return <Missing label="Attempt not found" />;
  const check = checkOf(attempt.check);
  const open = () => openPractice(attempt.report_id, attempt.id);
  if (!card) return <Shell card={false} icon={icon} label={label || `Attempt ${attempt.n} of ${attempt.title}`} onClick={open} />;
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        open();
      }}
      className={cn(CARD, "flex-row! items-start gap-3")}
    >
      {attempt.image_upload_id ? (
        <img src={`/api/world/uploads/${attempt.image_upload_id}`} alt="" loading="lazy" className="h-14 w-14 shrink-0 rounded-md border border-w-line2 bg-w-field object-contain" />
      ) : (
        <span className="grid h-14 w-14 shrink-0 place-items-center rounded-md border border-dashed border-w-line2 text-w-muted">{icon}</span>
      )}
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="flex min-w-0 items-center gap-1.5 text-w-xs font-semibold text-w-muted">
          {icon}
          <span className="min-w-0 truncate">{[`Attempt ${attempt.n}`, subjectLabel(attempt.subject), check ? (typeof check.score === "number" ? `${check.score}/100` : "checked") : "waiting for the coach"].join(" · ")}</span>
        </span>
        <span className="truncate text-w-sm font-semibold text-w-text">{label || attempt.title}</span>
        {check ? (
          <span className="line-clamp-2 text-w-sm leading-snug text-w-text2">Fix: {check.fix}</span>
        ) : (
          <span className="text-w-sm text-w-muted">Not checked yet</span>
        )}
      </span>
    </button>
  );
}

function ChannelEmbed({ id, label }: { id: string; label?: string }) {
  return (
    <button
      type="button"
      {...companionSourceProps({ kind: "channel", id, title: label })}
      onClick={(e) => {
        e.stopPropagation();
        window.dispatchEvent(new CustomEvent("world:open-channel", { detail: { id } }));
      }}
      className="inline-flex items-center rounded-md bg-w-teal/20 px-0.5 font-medium text-w-link hover:bg-w-teal/35"
    >
      <Hash size={12} weight="bold" className="shrink-0" />
      {(label ?? "").replace(/^#/, "") || "channel"}
    </button>
  );
}

const linkCache = new LruCache<string, Promise<LinkDetail | null>>(512);
const linkSeen = new LruCache<string, LinkDetail | null>(512);
function linkDetail(url: string): Promise<LinkDetail | null> {
  const hit = linkCache.get(url);
  if (hit) return hit;
  let cacheable = false;
  const pending = fetch(`/api/world/embeds/link?url=${encodeURIComponent(url)}`)
    .then((r) => {
      if (r.ok) {
        cacheable = true;
        return r.json() as Promise<LinkDetail>;
      }
      if (r.status === 404) cacheable = true;
      return null;
    })
    .catch(() => null)
    .then((d) => {
      if (cacheable) linkSeen.set(url, d);
      else if (linkCache.get(url) === pending) linkCache.delete(url);
      return d;
    });
  linkCache.set(url, pending);
  return pending;
}

const linkPictures = new LruCache<string, "shown" | "failed">(512);
const linkPictureRatios = new LruCache<string, number>(512);
export function LinkPreview({ url, children }: { url: string; children: ReactNode }) {
  const known = linkSeen.has(url);
  const [detail, setDetail] = useState<LinkDetail | null>(() => linkSeen.get(url) ?? null);
  const [settled, setSettled] = useState(known);
  const [instant] = useState(known);
  const [pictured, setPictureState] = useState<"wait" | "shown" | "failed">(() => {
    const image = linkSeen.get(url)?.image;
    return (image && linkPictures.get(image)) || "wait";
  });
  const [imageRatio, setImageRatio] = useState<number | null>(() => {
    const image = linkSeen.get(url)?.image;
    return image ? linkPictureRatios.get(image) ?? null : null;
  });
  const setPictured = (state: "shown" | "failed", ratio?: number) => {
    if (detail?.image) {
      linkPictures.set(detail.image, state);
      if (ratio && Number.isFinite(ratio) && ratio > 0) linkPictureRatios.set(detail.image, ratio);
    }
    if (ratio && Number.isFinite(ratio) && ratio > 0) setImageRatio(ratio);
    setPictureState(state);
  };
  useEffect(() => {
    const syncImage = (d: LinkDetail | null) => {
      const image = d?.image;
      setPictureState((image && linkPictures.get(image)) || "wait");
      setImageRatio(image ? linkPictureRatios.get(image) ?? null : null);
    };
    if (linkSeen.has(url)) {
      const cachedDetail = linkSeen.get(url) ?? null;
      setDetail(cachedDetail);
      syncImage(cachedDetail);
      setSettled(true);
      return;
    }
    let live = true;
    void linkDetail(url).then((d) => {
      if (!live) return;
      setDetail(d);
      syncImage(d);
      setSettled(true);
    });
    return () => {
      live = false;
    };
  }, [url]);
  const site = parseLinkSite(url);
  const hasRich = Boolean(detail?.title || detail?.description || detail?.image || detail?.kind);
  const plain = settled && !hasRich && Boolean(site?.branded);
  const open = hasRich || plain;
  return (
    <span className="block min-w-0">
      <ExternalLink href={url} className="wrap-break-word text-w-link underline decoration-w-teal/50 hover:decoration-w-link">
        {children}
      </ExternalLink>
      <span
        aria-hidden={!open}
        className={cn("grid", !instant && "transition-[grid-template-rows,opacity] duration-300 ease-w-out motion-reduce:transition-none", open ? "grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0")}
      >
        <span className="min-h-0 overflow-hidden px-3 -mx-3">
          <span className="block pt-1.5 pb-4 -mb-2.5">
            {plain && site && <PlainSiteCard url={url} site={site} open={open} />}
            {hasRich && detail && (
              <RichLinkCard
                url={url}
                detail={detail}
                site={site}
                open={open}
                instant={instant}
                pictured={pictured}
                imageRatio={imageRatio}
                onPictureState={setPictured}
              />
            )}
          </span>
        </span>
      </span>
    </span>
  );
}

function slackDetail(url: string): Promise<SlackDetail | null> {
  const hit = slackCache.get(url);
  if (hit) return hit;
  const pending = fetch(`/api/world/embeds/slack?url=${encodeURIComponent(url)}`)
    .then((r) => (r.ok ? (r.json() as Promise<SlackDetail>) : null))
    .catch(() => null)
    .then((d) => {
      slackSeen.set(url, d);
      return d;
    });
  slackCache.set(url, pending);
  return pending;
}

function SlackEmbed({ url, workspace, thread, label, card }: { url: string; workspace: string; thread: boolean; label?: string; card: boolean }) {
  const [detail, setDetail] = useState<SlackDetail | null>(() => slackSeen.get(url) ?? null);
  useEffect(() => {
    let live = true;
    void slackDetail(url).then((d) => live && setDetail(d));
    return () => {
      live = false;
    };
  }, [url]);
  const where = detail?.channel_name ? `#${detail.channel_name}` : thread ? "thread" : "message";
  const team = detail?.team || workspace;
  const fallback = `${team} · ${where}`;
  const chip = label || (detail?.author ? `${detail.author} in ${where}${detail.text ? `: ${detail.text}` : ""}` : `Slack ${fallback}`);
  if (!card) {
    return <Shell card={false} href={url} icon={<SlackMark size={12} />} label={chip} />;
  }
  const source = companionWebSource(url, chip);
  const when = detail ? `${dayLabel(detail.created_at)}, ${messageTime(detail.created_at)}` : null;
  return (
    <a
      {...(source ? companionSourceProps(source) : {})}
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(e) => e.stopPropagation()}
      className={cn(PREVIEW_CARD_SURFACE, "relative my-1 flex flex-col gap-1.5 py-3 pr-3.5 pl-4")}
    >
      <span aria-hidden className="absolute inset-y-2.5 left-1.5 w-[0.1875rem] rounded-xs bg-w-teal" />
      <span className="flex min-w-0 items-center gap-1.5 text-w-xs text-w-muted">
        <SlackMark size={14} className="shrink-0" />
        <span className="min-w-0 flex-1 truncate">
          <span className="font-semibold text-w-strong">{detail?.author || team}</span>
          <span>{` in ${where}`}</span>
          {when && <span className="text-w-faint">{` · ${when}`}</span>}
        </span>
        <ArrowUpRight size={12} weight="bold" aria-hidden className={EMBED_ARROW_CLASS} />
      </span>
      {detail?.text ? (
        <span className="line-clamp-4 whitespace-pre-line text-w-sm leading-[1.45] text-w-text">{detail.text}</span>
      ) : (
        <span className="text-w-sm font-medium text-w-text2">
          {thread ? "Open thread in Slack" : "Open message in Slack"}
        </span>
      )}
      <span className="flex items-center gap-1.5 text-w-2xs font-medium text-w-muted">
        <span>Slack</span>
        <span aria-hidden className="text-w-faint">·</span>
        <span className="truncate">{team}</span>
      </span>
    </a>
  );
}

function NotionEmbed({ url, title, workspace, page, published, label, card }: { url: string; title: string; workspace: string; page: string; published: boolean; label?: string; card: boolean }) {
  const [open, setOpen] = useState(false);
  if (!card) {
    return <Shell card={false} href={url} icon={<NotionMark size={12} />} label={label || title || "Notion page"} />;
  }
  const source = companionWebSource(url, label || title || "Notion page");
  return (
    <span className="my-1 flex w-full max-w-[min(100%,28rem)] flex-col gap-1.5">
      <span className={cn(PREVIEW_CARD_SURFACE, "flex flex-col")}>
        <a
          {...(source ? companionSourceProps(source) : {})}
          href={url}
          target="_blank"
          rel="noopener noreferrer"
          onClick={(e) => e.stopPropagation()}
          className="flex items-center gap-3 px-3.5 py-3 no-underline"
        >
          <span className="grid h-10 w-10 shrink-0 place-items-center rounded-lg border border-w-line bg-w-paper/90">
            <NotionMark size={20} />
          </span>
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="truncate text-w-sm font-semibold leading-snug text-w-strong group-hover/embed:text-w-link">
              {title || "Notion page"}
            </span>
            <span className="truncate text-w-xs text-w-muted">
              Notion{workspace ? ` · ${workspace}` : ""}
            </span>
          </span>
          <ArrowUpRight size={12} weight="bold" aria-hidden className={EMBED_ARROW_CLASS} />
        </a>
        {published && (
          <span className="flex items-center justify-between border-t border-w-line/60 bg-w-sand/35 px-3.5 py-1.5">
            <span className="text-w-2xs text-w-muted">Published page</span>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setOpen((v) => !v);
              }}
              className={BTN_SECONDARY_SM}
            >
              {open ? "Hide preview" : "Preview page"}
            </button>
          </span>
        )}
      </span>
      {published && open && (
        <iframe
          title={title || "Notion page"}
          src={`https://${workspace}.notion.site/ebd/${page}`}
          loading="lazy"
          referrerPolicy="no-referrer"
          sandbox="allow-scripts allow-same-origin allow-popups allow-popups-to-escape-sandbox"
          className="h-112 w-full rounded-xl border-[1.5px] border-w-line2 bg-w-card shadow-[0_2px_0_rgb(var(--w-line2)/0.85)]"
          {...{ credentialless: "" }}
        />
      )}
    </span>
  );
}

function LinearEmbed({ url, issue, title, label, card }: { url: string; issue: string; title: string; label?: string; card: boolean }) {
  if (!card) {
    return <Shell card={false} href={url} icon={<LinearMark size={12} />} label={label || (title ? `${issue} ${title}` : issue)} />;
  }
  const source = companionWebSource(url, label || (title ? `${issue} ${title}` : issue));
  return (
    <a
      {...(source ? companionSourceProps(source) : {})}
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(e) => e.stopPropagation()}
      className={cn(PREVIEW_CARD_SURFACE, "my-1 flex flex-col gap-1.5 px-3.5 py-3")}
    >
      <span className="flex min-w-0 items-center gap-1.5">
        <LinearMark size={14} className="shrink-0" />
        <span className={cn(PILL_NEUTRAL, "font-mono")}>{issue}</span>
        <span className="min-w-0 flex-1 truncate text-w-xs text-w-muted">Linear issue</span>
        <ArrowUpRight size={12} weight="bold" aria-hidden className={EMBED_ARROW_CLASS} />
      </span>
      <span className="line-clamp-2 text-w-sm font-semibold leading-snug text-w-strong group-hover/embed:text-w-link">
        {title || `Open ${issue} in Linear`}
      </span>
    </a>
  );
}

function YouTubeEmbed({ url, id, start, label, card }: { url: string; id: string; start: number; label?: string; card: boolean }) {
  const [playing, setPlaying] = useState(false);
  const [shown, setShown] = useState(false);
  const name = label || "YouTube video";
  if (!card) return <Shell card={false} href={url} icon={<YouTubeMark />} label={name} />;
  return (
    <span className={cn("my-1.5 block w-full max-w-[min(100%,28rem)] bg-w-card/95", MEDIA_FRAME_INTERACTIVE)} onClick={(e) => e.stopPropagation()}>
      <span className="relative block aspect-video w-full overflow-hidden bg-w-ink">
        {playing ? (
          <iframe
            {...{ credentialless: "" }}
            src={`https://www.youtube-nocookie.com/embed/${id}?autoplay=1&rel=0&playsinline=1${start ? `&start=${start}` : ""}`}
            title={name}
            allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
            allowFullScreen
            referrerPolicy="strict-origin-when-cross-origin"
            className="absolute inset-0 h-full w-full motion-safe:animate-w-fade"
          />
        ) : (
          <button type="button" onClick={() => setPlaying(true)} aria-label={`Play ${name}`} className="group absolute inset-0 grid place-items-center outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-w-teal">
            <img
              src={`https://i.ytimg.com/vi/${id}/hqdefault.jpg`}
              alt=""
              loading="lazy"
              decoding="async"
              onLoad={() => setShown(true)}
              ref={(el) => {
                if (el?.complete && el.naturalWidth) setShown(true);
              }}
              className={cn("absolute inset-0 h-full w-full object-cover", shown ? "animate-w-fade" : "opacity-0")}
            />
            <span className="relative grid h-11 w-15 place-items-center rounded-xl bg-[rgb(var(--w-scrim)/0.65)] text-w-onscrim shadow-[0_2px_10px_rgb(0_0_0/0.35)] ring-1 ring-inset ring-w-onscrim/25 backdrop-blur-xs transition-[background-color,color,transform] duration-150 ease-w-press group-hover:scale-105 group-hover:bg-w-teal group-hover:text-w-strong motion-reduce:transform-none">
              <Play size={19} weight="fill" className="translate-x-px" />
            </span>
          </button>
        )}
      </span>
      <a href={url} target="_blank" rel="noopener noreferrer" className="group/yt flex min-w-0 items-center gap-1.5 border-t border-w-line/60 px-3.5 py-2.5 text-w-xs font-semibold text-w-muted transition-colors hover:text-w-text">
        <YouTubeMark size={13} />
        <span className="min-w-0 truncate leading-none">{label || "Watch on YouTube"}</span>
        <ArrowSquareOut size={11} weight="bold" className="ml-auto shrink-0 transition-[transform,translate,color] duration-200 ease-w-out group-hover/yt:translate-x-0.5 group-hover/yt:-translate-y-0.5 group-hover/yt:text-w-strong motion-reduce:transition-colors motion-reduce:translate-none" />
      </a>
    </span>
  );
}

function formatZoomCode(code: string): string {
  return code.length === 11 ? `${code.slice(0, 3)} ${code.slice(3, 7)} ${code.slice(7)}` : code.length === 10 ? `${code.slice(0, 3)} ${code.slice(3, 6)} ${code.slice(6)}` : code;
}

function MeetingEmbed({ provider, url, code, label, card }: { provider: "meet" | "zoom" | "teams"; url: string; code: string | null; label?: string; card: boolean }) {
  const name = provider === "meet" ? "Google Meet" : provider === "zoom" ? "Zoom" : "Microsoft Teams";
  const displayCode = code ? (provider === "zoom" ? formatZoomCode(code) : code) : null;
  const smallIcon = provider === "meet" ? <GoogleMeetMark size={13} /> : provider === "zoom" ? <ZoomMark size={13} /> : <TeamsMark size={13} />;
  const tileIcon = provider === "meet" ? <GoogleMeetMark size={22} /> : provider === "zoom" ? <ZoomMark size={22} /> : <TeamsMark size={22} />;
  const source = companionWebSource(url, label || name);
  if (!card) {
    return (
      <a
        {...(source ? companionSourceProps(source) : {})}
        href={url}
        target="_blank"
        rel="noopener noreferrer"
        onClick={(e) => e.stopPropagation()}
        className="inline-flex h-7 max-w-full items-center gap-1.5 rounded-[0.375rem] border border-w-line2 bg-w-card/85 px-2 align-middle text-w-2xs font-medium text-w-strong no-underline transition-colors hover:border-w-ink/60 hover:bg-w-sand/75"
      >
        {smallIcon}
        <span className="truncate">{label || (displayCode ? `${name} · ${displayCode}` : name)}</span>
      </a>
    );
  }
  return (
    <a
      {...(source ? companionSourceProps(source) : {})}
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(e) => e.stopPropagation()}
      className={cn(PREVIEW_CARD_SURFACE, "my-1 flex items-center gap-3 px-3.5 py-3")}
    >
      <span className="grid h-10 w-10 shrink-0 place-items-center rounded-lg border border-w-line bg-w-paper/90">
        {tileIcon}
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="truncate text-w-sm font-semibold leading-snug text-w-strong group-hover/embed:text-w-link">
          {label || name}
        </span>
        <span className="flex min-w-0 items-center gap-1.5 text-w-xs text-w-muted">
          <span className="shrink-0">Video meeting</span>
          {displayCode && (
            <>
              <span aria-hidden className="text-w-faint">·</span>
              <span className="min-w-0 truncate font-mono text-w-2xs font-medium">{displayCode}</span>
            </>
          )}
        </span>
      </span>
      <span className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-w-ink bg-w-teal px-2.5 text-w-xs font-semibold text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))] transition-colors group-hover/embed:bg-w-teal2">
        <VideoCamera size={13} weight="bold" />
        Join
      </span>
    </a>
  );
}

export function EmbedView({ embed, label, card }: { embed: Embed; label?: string; card: boolean }) {
  switch (embed.kind) {
    case "msg":
      return <MessageLink reference={embed.ref} label={label} card={card} />;
    case "todo":
      return <TodoEmbed refId={embed.ref} label={label} card={card} />;
    case "quest":
      return <QuestEmbed refId={embed.ref} label={label} card={card} />;
    case "agent":
      return <AgentEmbed refId={embed.ref} label={label} card={card} />;
    case "device":
      return <DeviceEmbed refId={embed.ref} label={label} card={card} />;
    case "report":
      return <ReportEmbed refId={embed.ref} item={embed.item} label={label} card={card} />;
    case "workspace":
      return <ReportEmbed refId={embed.ref} item={embed.item} workspace label={label} card={card} />;
    case "workbench":
      return <WorkbenchEmbed sessionId={embed.sessionId} label={label} />;
    case "open":
      return <OpenEmbed target={embed.target} label={label} card={card} />;
    case "practice":
      return <PracticeEmbed refId={embed.ref} label={label} card={card} />;
    case "team":
    case "list":
    case "place":
    case "region":
      return <WorldTargetEmbed kind={embed.kind} refId={embed.ref} label={label} card={card} />;
    case "challenge":
    case "course":
      return <AcademyEmbed kind={embed.kind} refId={embed.ref} label={label} card={card} />;
    case "schedule":
      return <ScheduleEmbed refId={embed.ref} label={label} card={card} />;
    case "setup":
      return <SetupCard featureKey={embed.key} />;
    case "connect":
      return <ConnectCard provider={embed.provider} />;
    case "catalog":
      return <CatalogCard slug={embed.slug} />;
    case "kit":
      return <KitChatCard token={embed.token} />;
    case "channel":
      return <ChannelEmbed id={embed.id} label={label} />;
    case "slack":
      return <SlackEmbed url={embed.url} workspace={embed.workspace} thread={embed.thread} label={label} card={card} />;
    case "notion":
      return <NotionEmbed url={embed.url} title={embed.title} workspace={embed.workspace} page={embed.page} published={embed.published} label={label} card={card} />;
    case "linear":
      return <LinearEmbed url={embed.url} issue={embed.key} title={embed.title} label={label} card={card} />;
    case "youtube":
      return <YouTubeEmbed url={embed.url} id={embed.id} start={embed.start} label={label} card={card} />;
    case "meeting":
      return <MeetingEmbed provider={embed.provider} url={embed.url} code={embed.code} label={label} card={card} />;
  }
}
