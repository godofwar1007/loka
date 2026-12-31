"use client";

import Glide from "./glide";
import { memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { AnimatePresence, motion, useAnimate, useReducedMotion } from "motion/react";
import { chipMotion, COLLAPSIBLE_CLOSE, COLLAPSIBLE_OPEN, EASE_SNAP, MODAL_MOTION, SCRIM_MOTION, SLOT_ICON_MOTION, SWAP_MOTION } from "./motion";
import { createPortal } from "react-dom";
import { ArrowClockwise, ArrowCounterClockwise, ArrowDown, ArrowUDownLeft, ArrowUp, ArrowUpRight, ArrowsOut, CaretDown, CaretRight, Check, Copy, File as FileIcon, FileArrowUp, GitPullRequest, ImageSquare, ListPlus, PencilSimple, Play, Plus, Scroll, Stop, Terminal, TerminalWindow, Trash, UploadSimple, X } from "@phosphor-icons/react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { Keycap } from "./keycap";
import { codeLabel, codeLanguage, highlightCode, type CodeSegment } from "./code-highlight";
import { formatDuration } from "@/lib/duration";
import { cn, safeDecode } from "@/lib/utils";
import { EMBED_ARROW_CLASS } from "./report-embed-content";
import { useCopy } from "@/lib/copy";
import { SCROLL_JUMP, glideScroll, isGliding, scrollWithin } from "@/lib/scroll";
import { useNow } from "@/lib/clock";
import { codeLocalPaths, LocalPathContext, parseLocalPath, PathLink } from "./local-path";
import { causeLabel, dayLabel, draftDecision, formatDateTime, messageStamp, sameDay, worldApi, WorldApiError, type Attachment, type CardState, type Draft, type MessageMeta, type PersistentSummary, type Person, type TurnOptions, type WorldAgent } from "@/lib/world";
import { ChoiceList, ChoiceRow } from "./choice-row";
import { BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY_SM, CHUNKY, FIELD, FIELD_FOCUS_WITHIN, FOCUS, MODAL, SCRIM, INPUT } from "./styles";
import { CollapsibleContent, MENU, ProgressBar, WSelect, TextArea } from "./controls";
import { CliPicker, EffortControl, FastToggle, ModelPicker, ResetOverridesButton, cliModelsFor, useAgentEfforts, useBackendCatalog, useOmpAgentModels } from "./runtime-controls";
import { ExternalLink } from "./external-link";
import { GitHubMark } from "../brand-marks";
import { OpenWorkshop } from "./workbench/open-workshop";
import { textOf } from "./message-links";
import { LinkedText, ReviewDiff } from "./review-draft";
import { allowedEmbedUrl, embedFromHref, EmbedView, LinkPreview, linkEmbeds, useChannelNames } from "./embeds";
import { headingSlug } from "@/lib/reports";
import { dropLocalMedia, isLocalMedia, isMedia, keepLocalMedia, Lightbox, MediaGrid, mediaUrl, UploadMedia, ZoomImage } from "./media-view";
import { PreviewVideo } from "./video-player";
import { modelName } from "@/lib/model-names";
import { RunCommandContext, TerminalTargetContext, openInTerminal, terminalShown, useAppRunner, useOwnDevices } from "./run-command";
import { defaultDevice, devicePickerShown, devicesLoading, runnableFence, type RunnableCommand } from "@/lib/run-device";
import { Shimmer } from "./shimmer";
import { useLiveQuests } from "./live-quests";
import { buildQuestStageRail, cardReceiptSummary, deriveCardState, isHighRiskChoice, questReceiptLabel, shouldCollapseQuestCard } from "@/lib/agent-chat";
import { HoldConfirmButton, LiveActionCard, QuestStageRail } from "./live-action-card";
import { QUEST_STAGE_LABEL, questStage } from "@/lib/quest-status";
import { persistentSummaryText } from "@/lib/persistent-reasoning";
import { summaryText } from "@/lib/quest-board";
import { StatusBadge, StatusIcon } from "./quest-ui";
import { milestoneProgress } from "./milestones-ui";
import { companionSourceProps, companionWebSource } from "./companion-source";
import { AuthorProfilePopover } from "./profile-card";
import { ComposerEditor, type ComposerDictationHandle } from "./composer-editor";
import { useMentionPicker, type MentionCandidate } from "./mention-picker";

function handleOf(name: string): string {
  return name.replace(/[^A-Za-z0-9]/g, "").toLowerCase();
}

export function useAgentHandles(agents: WorldAgent[]): Map<string, WorldAgent> {
  const signature = agents.map((a) => `${a.id}\u0000${a.slug}\u0000${a.name}`).join("\u0001");
  const latest = useRef(agents);
  latest.current = agents;
  return useMemo(() => {
    const agents = latest.current;
    const seen = new Map<string, WorldAgent | null>();
    for (const agent of agents) {
      for (const value of [agent.slug, agent.name]) {
        const key = handleOf(value);
        if (!key) continue;
        const existing = seen.get(key);
        seen.set(key, !seen.has(key) || existing?.id === agent.id ? agent : null);
      }
    }
    const out = new Map<string, WorldAgent>();
    for (const [k, v] of seen) if (v) out.set(k, v);
    return out;
  }, [signature]);
}

export function usePersonHandles(people: Person[]): Map<string, Person> {
  const signature = people.map((p) => `${p.id}\u0000${p.name ?? ""}\u0000${p.email ?? ""}`).join("\u0001");
  const latest = useRef(people);
  latest.current = people;
  return useMemo(() => {
    const list = latest.current;
    const seen = new Map<string, Person | null>();
    for (const person of list) {
      for (const value of [person.name ?? "", person.email?.split("@")[0] ?? ""]) {
        const key = handleOf(value);
        if (!key) continue;
        const existing = seen.get(key);
        seen.set(key, !seen.has(key) || existing?.id === person.id ? person : null);
      }
    }
    const out = new Map<string, Person>();
    for (const [k, v] of seen) if (v) out.set(k, v);
    return out;
  }, [signature]);
}

function linkMentions(text: string, handles: Map<string, WorldAgent>, channels: Map<string, string>, people?: Map<string, Person>, prose = false, paths = false): string {
  return text
    .split(/(```[\s\S]*?```|`[^`\n]*`)/g)
    .map((part, i) =>
      i % 2
        ? part
        : linkEmbeds(paths ? codeLocalPaths(part) : part, channels)
            .replace(/(^|[\s(])@([A-Za-z0-9_.-]+)/g, (whole, lead: string, name: string) => {
              const key = handleOf(name);
              if (key === "here" || key === "channel") return `${lead}[@${key}](#everyone)`;
              const agent = handles.get(key);
              if (agent) {
                const agentLabel = (agent.name || name).replace(/[\\[\]]/g, "");
                return `${lead}[@${agentLabel}](#agent-${agent.id})`;
              }
              const person = people?.get(handleOf(name));
              const label = (person?.name || person?.email?.split("@")[0] || name).replace(/[\\[\]]/g, "");
              return person ? `${lead}[@${label}](#person-${person.id})` : whole;
            })
            .replace(/([^\n])\n(?!\n|\s*([-*+] |\d+\. |#|>|\|))/g, prose ? "$1\n" : "$1  \n"),
    )
    .join("");
}

type HastNode = { type: string; value?: string; tagName?: string; properties?: Record<string, unknown>; children?: HastNode[] };

function hastText(node: HastNode): string {
  return node.type === "text" ? (node.value ?? "") : (node.children ?? []).map(hastText).join("");
}

function uiSource(node: unknown): string | null {
  const code = (node as HastNode | undefined)?.children?.find((c) => c.type === "element");
  const cls = code?.tagName === "code" ? code.properties?.className : undefined;
  return Array.isArray(cls) && cls.includes("language-ui") && code ? hastText(code) : null;
}

const UI_FENCE = /^ {0,3}(?:`{3,}|~{3,})[ \t]*ui(?:[ \t].*)?$/gm;

function uiIndex(markdown: string, node: unknown): number {
  const offset = (node as { position?: { start?: { offset?: number } } } | undefined)?.position?.start?.offset;
  return offset === undefined ? 0 : [...markdown.slice(0, offset).matchAll(UI_FENCE)].length;
}

export { RunCommandContext, type RunCommand } from "./run-command";

export function fenceSource(node: unknown): { lang: string | null; text: string } | null {
  const code = (node as HastNode | undefined)?.children?.find((c) => c.type === "element");
  if (!code || code.tagName !== "code") return null;
  const cls = code.properties?.className;
  const lang = Array.isArray(cls) ? cls.map(String).find((c) => c.startsWith("language-"))?.slice(9) ?? null : null;
  return { lang, text: hastText(code).replace(/\n$/, "") };
}

export function runnableCommand(node: unknown): RunnableCommand | null {
  const code = (node as HastNode | undefined)?.children?.find((c) => c.type === "element");
  const cls = code?.tagName === "code" ? code.properties?.className : undefined;
  if (!code || !Array.isArray(cls)) return null;
  const lang = cls.map(String).find((c) => c.startsWith("language-"))?.slice(9).toLowerCase();
  return runnableFence(lang, hastText(code));
}

const PR = /github\.com\/([^/\s]+\/[^/\s]+)\/pull\/(\d+)/;
const GH_ISSUE = /github\.com\/([^/\s]+\/[^/\s]+)\/issues\/(\d+)/;

export function PrChip({ url }: { url: string }) {
  const m = url.match(PR);
  const title = m ? `${m[1]}#${m[2]}` : "Pull request";
  const source = companionWebSource(url, title);
  return (
    <a
      {...(source ? companionSourceProps(source) : {})}
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      className="inline-flex h-7 max-w-full items-center gap-1.5 rounded-[0.375rem] border border-w-teal/40 bg-w-aqua/55 px-2 align-middle font-mono text-w-2xs font-medium text-w-link no-underline transition-colors hover:border-w-teal hover:bg-w-aqua/85"
    >
      <GitHubMark size={13} className="shrink-0 text-w-strong/85" />
      <GitPullRequest size={12} weight="bold" className="shrink-0" />
      <span className="truncate">{title}</span>
    </a>
  );
}

function IssueChip({ url }: { url: string }) {
  const m = url.match(GH_ISSUE);
  const title = m ? `${m[1]}#${m[2]}` : "Issue";
  const source = companionWebSource(url, title);
  return (
    <a
      {...(source ? companionSourceProps(source) : {})}
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      className="inline-flex h-7 max-w-full items-center gap-1.5 rounded-[0.375rem] border border-w-line2 bg-w-card/85 px-2 align-middle font-mono text-w-2xs font-medium text-w-strong no-underline transition-colors hover:border-w-ink/60 hover:bg-w-sand/75"
    >
      <GitHubMark size={13} className="shrink-0" />
      <span className="truncate">{title}</span>
    </a>
  );
}

const MIN_COLUMN_REM = 4;

function tableKey(table: HTMLTableElement): string | null {
  const head = table.tHead?.rows[0] ?? table.rows[0];
  if (!head) return null;
  const text = Array.from(head.cells, (cell) => cell.textContent?.trim() ?? "").join("\u0001");
  let hash = 5381;
  for (let i = 0; i < text.length; i++) hash = ((hash << 5) + hash + text.charCodeAt(i)) | 0;
  return `world.table.${head.cells.length}.${(hash >>> 0).toString(36)}`;
}

function rootRem(): number {
  return parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
}

function savedWidths(key: string, columns: number): number[] | null {
  try {
    const value = JSON.parse(localStorage.getItem(key) ?? "null");
    return Array.isArray(value) && value.length === columns && value.every((w) => typeof w === "number" && w >= MIN_COLUMN_REM) ? value : null;
  } catch {
    return null;
  }
}

function ResizableTable({ children, prose }: { children: ReactNode; prose: boolean }) {
  const ref = useRef<HTMLTableElement>(null);
  const keyRef = useRef<string | null>(null);
  const [widths, setWidths] = useState<number[] | null>(null);
  const [edges, setEdges] = useState<number[]>([]);
  const [dragging, setDragging] = useState<number | null>(null);
  const [expanded, setExpanded] = useState(false);

  useLayoutEffect(() => {
    const table = ref.current;
    if (!prose || !table) return;
    const key = tableKey(table);
    keyRef.current = key;
    const columns = (table.tHead?.rows[0] ?? table.rows[0])?.cells.length ?? 0;
    if (key && columns) setWidths(savedWidths(key, columns));
  }, [prose]);

  useLayoutEffect(() => {
    const table = ref.current;
    if (!prose || !table) return;
    const measure = () => {
      const head = table.tHead?.rows[0] ?? table.rows[0];
      if (!head) return;
      const cells = Array.from(head.cells);
      setEdges(cells.slice(0, -1).map((cell) => cell.offsetLeft + cell.offsetWidth));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(table);
    return () => observer.disconnect();
  }, [prose, widths]);

  const start = (index: number, event: React.PointerEvent<HTMLDivElement>) => {
    const table = ref.current;
    const head = table && (table.tHead?.rows[0] ?? table.rows[0]);
    if (!head) return;
    event.preventDefault();
    const rem = rootRem();
    const begin = Array.from(head.cells, (cell) => cell.getBoundingClientRect().width / rem);
    const x = event.clientX;
    let next = begin;
    setDragging(index);
    const move = (e: PointerEvent) => {
      next = begin.map((w, i) => (i === index ? Math.max(MIN_COLUMN_REM, w + (e.clientX - x) / rem) : w));
      setWidths(next);
    };
    const end = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      setDragging(null);
      const key = keyRef.current;
      if (!key) return;
      try {
        localStorage.setItem(key, JSON.stringify(next.map((w) => Math.round(w * 100) / 100)));
      } catch {}
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };

  const reset = () => {
    setWidths(null);
    const key = keyRef.current;
    if (!key) return;
    try {
      localStorage.removeItem(key);
    } catch {}
  };

  const fixed = prose && widths;
  return (
    <div className={cn("group/table relative", prose ? "my-5" : "my-2")}>
    <button
      type="button"
      onClick={() => setExpanded(true)}
      aria-label="Open table full screen"
      title="Open full screen"
      className={cn(CHUNKY, "absolute -top-3 right-2 z-20 grid h-7 w-7 place-items-center bg-w-card text-w-text2 opacity-0 hover:bg-w-sand hover:text-w-strong focus-visible:opacity-100 group-hover/table:opacity-100! pointer-coarse:opacity-100")}
    >
      <ArrowsOut size={13} weight="bold" />
    </button>
    <TableSheet open={expanded} onClose={() => setExpanded(false)}>{children}</TableSheet>
    <div className="overflow-x-auto rounded-lg border border-w-line2">
      <div className="relative w-fit min-w-full">
        <table
          ref={ref}
          style={fixed ? { tableLayout: "fixed", width: `${widths.reduce((a, b) => a + b, 0)}rem` } : undefined}
          className={cn("border-collapse [&_tr:last-child>td]:border-b-0 [&_tr>*:last-child]:border-r-0", !fixed && "w-full", prose ? "text-w-base" : "text-w-sm")}
        >
          {fixed && (
            <colgroup>
              {widths.map((w, i) => (
                <col key={i} style={{ width: `${w}rem` }} />
              ))}
            </colgroup>
          )}
          {children}
        </table>
        {prose &&
          edges.map((left, i) => (
            <div
              key={i}
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize column"
              title="Drag to resize the column. Double-click to reset."
              onPointerDown={(e) => start(i, e)}
              onDoubleClick={reset}
              style={{ left }}
              className={cn(
                "group/col absolute inset-y-0 z-10 -ml-1.5 w-3 cursor-col-resize touch-none select-none",
                "after:absolute after:inset-y-0 after:left-1/2 after:w-0.5 after:-translate-x-1/2 after:transition-colors",
                dragging === i ? "after:bg-w-teal" : "hover:after:bg-w-teal/60",
              )}
            />
          ))}
      </div>
    </div>
    </div>
  );
}

function TableSheet({ open, onClose, children }: { open: boolean; onClose: () => void; children: ReactNode }) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [open, onClose]);
  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div key="table" {...SCRIM_MOTION} className={cn(SCRIM, "z-150")} onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
          <motion.div role="dialog" aria-modal="true" aria-label="Table" {...MODAL_MOTION} className={cn(MODAL, "flex max-h-[min(90dvh,60rem)] w-[min(96vw,96rem)] max-w-none flex-col overflow-hidden")}>
            <div className="flex shrink-0 items-center justify-end border-b border-w-line px-3 py-2">
              <button type="button" onClick={onClose} aria-label="Close" title="Close (Esc)" className="grid h-9 w-9 place-items-center rounded-lg text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong">
                <X size={16} weight="bold" />
              </button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-4">
              <table className="w-full border-collapse text-w-sm [&_tr:last-child>td]:border-b-0 [&_tr>*:last-child]:border-r-0">{children}</table>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

function matchesQuestId(id: string, ref: string): boolean {
  const a = id.replace(/-/g, "").toLowerCase();
  const b = ref.replace(/-/g, "").toLowerCase();
  return a === b || a.startsWith(b) || b.startsWith(a);
}

function sameStringList(a?: readonly string[], b?: readonly string[]): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export interface RichTextProps {
  text: string;
  handles: Map<string, WorldAgent>;
  people?: Map<string, Person>;
  onOpenAgent: (id: string) => void;
  onOpenPerson?: (id: string) => void;
  onWiki?: (title: string) => void;
  renderUi?: (source: string, index: number) => ReactNode;
  suppressQuestIds?: readonly string[];
  prose?: boolean;
  className?: string;
}

function RichTextInner({
  text,
  handles,
  people,
  onOpenAgent,
  onOpenPerson,
  onWiki,
  renderUi,
  suppressQuestIds,
  prose = false,
  className,
}: RichTextProps) {
  const channels = useChannelNames();
  const openAgentRef = useRef(onOpenAgent);
  openAgentRef.current = onOpenAgent;
  const openPersonRef = useRef(onOpenPerson);
  openPersonRef.current = onOpenPerson;
  const agentsById = useMemo(() => {
    const out = new Map<string, WorldAgent>();
    for (const a of handles.values()) out.set(a.id, a);
    return out;
  }, [handles]);
  const agentsByIdRef = useRef(agentsById);
  agentsByIdRef.current = agentsById;
  const peopleById = useMemo(() => {
    const out = new Map<string, Person>();
    if (people) for (const p of people.values()) out.set(p.id, p);
    return out;
  }, [people]);
  const peopleByIdRef = useRef(peopleById);
  peopleByIdRef.current = peopleById;
  const wikiRef = useRef(onWiki);
  wikiRef.current = onWiki;
  const uiRef = useRef(renderUi);
  uiRef.current = renderUi;
  const pathAgent = useContext(LocalPathContext);
  const pathRef = useRef(pathAgent);
  pathRef.current = pathAgent;
  const hasPaths = !!pathAgent;
  const suppressKey = suppressQuestIds?.join(",") ?? "";
  const suppressRef = useRef(suppressQuestIds);
  suppressRef.current = suppressQuestIds;
  const markdown = useMemo(() => linkMentions(text, handles, channels, people, prose, hasPaths), [text, handles, channels, people, prose, hasPaths]);
  const markdownRef = useRef(markdown);
  markdownRef.current = markdown;
  const components: Components = useMemo(
    () => ({
      p: ({ children, node }) => {
        const Block = node?.children.some((child) => child.type === "element" && child.tagName === "img") ? "div" : "p";
        return <Block className={cn("first:mt-0 last:mb-0", prose ? "my-1.5" : "my-1")}>{children}</Block>;
      },
      a: ({ href, title, children }) => {
        const embed = embedFromHref(href);
        if (embed) {
          const demoteQuestCard =
            embed.kind === "quest" &&
            title === "card" &&
            Boolean(suppressRef.current?.some((id) => matchesQuestId(id, embed.ref)));
          const label = textOf(children).trim();
          const bare = !label || label === href || /^(msg|todo|quest|report|practice):/i.test(label) || /^https?:\/\//i.test(label);
          return <EmbedView embed={embed} label={bare ? undefined : label} card={title === "card" && !demoteQuestCard} />;
        }
        const pathOwner = pathRef.current;
        const pathTarget = pathOwner && href ? parseLocalPath(safeDecode(href)) : null;
        if (pathOwner && pathTarget) {
          const label = textOf(children).trim();
          return (
            <PathLink agent={pathOwner} target={pathTarget}>
              {label && label !== href ? children : undefined}
            </PathLink>
          );
        }
        if (href?.startsWith("#agent-")) {
          const id = href.slice(7);
          const mentionedAgent = agentsByIdRef.current.get(id);
          const trigger = (
            <button
              type="button"
              onClick={mentionedAgent ? undefined : () => openAgentRef.current(id)}
              className="rounded-md bg-w-teal/20 px-0.5 font-medium text-w-link transition-colors hover:bg-w-teal/35"
            >
              {children}
            </button>
          );
          return mentionedAgent ? (
            <AuthorProfilePopover subject={{ kind: "agent", agent: mentionedAgent, onOpen: () => openAgentRef.current(id) }}>
              {trigger}
            </AuthorProfilePopover>
          ) : (
            trigger
          );
        }
        if (href === "#everyone") {
          return <span className="rounded-md bg-w-gold/25 px-0.5 font-semibold text-w-warn">{children}</span>;
        }
        if (href?.startsWith("#wiki-")) {
          const missing = href.startsWith("#wiki-~");
          const target = safeDecode(href.slice(missing ? 7 : 6));
          return (
            <button
              type="button"
              onClick={() => wikiRef.current?.(target)}
              title={missing ? `No page called "${target}" yet` : undefined}
              className={cn(
                "rounded-md px-0.5 font-medium underline decoration-dotted underline-offset-2",
                missing ? "text-w-muted decoration-w-line2 hover:bg-w-sand" : "bg-w-gold/20 text-w-link decoration-w-gold/60 hover:bg-w-gold/35",
              )}
            >
              {children}
            </button>
          );
        }
        if (href?.startsWith("#person-")) {
          const id = href.slice(8);
          const mentionedPerson = peopleByIdRef.current.get(id) ?? null;
          const labelName = mentionedPerson?.name || mentionedPerson?.email?.split("@")[0] || textOf(children).replace(/^@/, "").trim() || "Someone";
          return (
            <AuthorProfilePopover
              subject={{
                kind: "person",
                person: mentionedPerson,
                userId: id,
                name: labelName,
                onMessage: openPersonRef.current ? () => openPersonRef.current?.(id) : undefined,
              }}
            >
              <button type="button" className="rounded-md bg-w-teal/20 px-0.5 font-medium text-w-link transition-colors hover:bg-w-teal/35">
                {children}
              </button>
            </AuthorProfilePopover>
          );
        }
        if (href && title !== "card" && PR.test(href)) return <PrChip url={href} />;
        if (href && title !== "card" && GH_ISSUE.test(href)) return <IssueChip url={href} />;
        if (href && title === "card" && /^https?:\/\//i.test(href)) return <LinkPreview url={href}>{children}</LinkPreview>;
        return (
          <ExternalLink href={href} className="wrap-break-word text-w-link underline decoration-w-teal/50 hover:decoration-w-link">
            {children}
          </ExternalLink>
        );
      },
      ul: ({ children }) => <ul className="my-1.5 ml-5 list-disc space-y-0.5">{children}</ul>,
      ol: ({ children }) => <ol className="my-1.5 ml-5 list-decimal space-y-0.5">{children}</ol>,
      h1: ({ children }) =>
        prose ? (
          <h2 id={headingSlug(textOf(children))} className="mb-2 mt-9 scroll-mt-4 text-[1.6rem] font-bold leading-tight tracking-[-0.01em] text-w-strong first:mt-0">{children}</h2>
        ) : (
          <p className="mb-1 mt-2 text-w-lg font-semibold tracking-[-0.01em] text-w-strong">{children}</p>
        ),
      h2: ({ children }) =>
        prose ? (
          <h3 id={headingSlug(textOf(children))} className="mb-1.5 mt-8 scroll-mt-4 text-[1.3rem] font-semibold leading-snug tracking-[-0.01em] text-w-strong first:mt-0">{children}</h3>
        ) : (
          <p className="mb-1 mt-2 text-w-md font-semibold tracking-[-0.01em] text-w-strong">{children}</p>
        ),
      h3: ({ children }) =>
        prose ? (
          <h4 id={headingSlug(textOf(children))} className="mb-1 mt-6 scroll-mt-4 text-w-lg font-semibold text-w-strong first:mt-0">{children}</h4>
        ) : (
          <p className="mb-1 mt-2 font-semibold text-w-strong">{children}</p>
        ),
      h4: ({ children }) =>
        prose ? (
          <h5 id={headingSlug(textOf(children))} className="mb-1 mt-5 scroll-mt-4 font-semibold text-w-text2">{children}</h5>
        ) : (
          <p className="mb-1 mt-2 font-semibold text-w-strong">{children}</p>
        ),
      blockquote: ({ children }) => <blockquote className="my-1.5 border-l-4 border-w-line2 pl-3 text-w-text2">{children}</blockquote>,
      code: ({ className: cls, children }) => {
        if (cls) return <code className={cls}>{children}</code>;
        const agent = pathRef.current;
        const target = agent ? parseLocalPath(textOf(children)) : null;
        if (agent && target) return <PathLink agent={agent} target={target} />;
        return <code className="rounded-[0.25rem] border border-w-line/70 bg-w-sand/75 px-1 py-px font-mono text-[0.82em] text-w-text2">{children}</code>;
      },
      pre: ({ children, node }) => {
        const source = uiRef.current ? uiSource(node) : null;
        return source !== null && uiRef.current ? uiRef.current(source, uiIndex(markdownRef.current, node)) : <CodeBlock runnable={runnableCommand(node)} source={fenceSource(node)}>{children}</CodeBlock>;
      },
      table: ({ children }) => <ResizableTable prose={prose}>{children}</ResizableTable>,
      th: ({ children }) => <th className="min-w-18 border-b-2 border-r border-w-line bg-w-sand/60 px-3 py-2 text-left text-w-sm font-semibold text-w-text2 wrap-break-word">{children}</th>,
      td: ({ children }) => <td className="min-w-18 border-b border-r border-w-line px-3 py-2 align-top wrap-break-word">{children}</td>,
      img: ({ src, alt }) =>
        typeof src !== "string" ? null : localImage(src) ? (
          <span className="my-1.5 inline-block max-w-full">
            {src.startsWith("/api/world/uploads/") ? (
              <UploadMedia src={src} alt={alt ?? ""} className="max-h-80 max-w-full" deferProbe={prose} />
            ) : (
              <ZoomImage src={src} alt={alt ?? ""} className="max-h-80" />
            )}
          </span>
        ) : (
          <a href={src} target="_blank" rel="noopener noreferrer" className="underline">
            {alt || "Image"} ({hostOf(src)})
          </a>
        ),
      hr: () => <hr className="my-3 border-w-line" />,
    }),
    [prose, suppressKey],
  );
  const rendered = useMemo(
    () => (
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} components={components} urlTransform={keepWorldUrls}>
        {markdown}
      </ReactMarkdown>
    ),
    [markdown, components],
  );
  return (
    <div className={cn("font-normal wrap-anywhere", prose ? "tracking-[-0.005em]" : "leading-snug tracking-[-0.01em]", className)}>
      {rendered}
    </div>
  );
}

export const RichText = memo(RichTextInner, (prev, next) =>
  prev.text === next.text &&
  prev.handles === next.handles &&
  prev.people === next.people &&
  prev.onOpenAgent === next.onOpenAgent &&
  prev.onOpenPerson === next.onOpenPerson &&
  prev.onWiki === next.onWiki &&
  prev.renderUi === next.renderUi &&
  prev.prose === next.prose &&
  prev.className === next.className &&
  sameStringList(prev.suppressQuestIds, next.suppressQuestIds),
);
const REMARK_PLUGINS = [remarkGfm];

function keepWorldUrls(url: string): string {
  return url === "#everyone" || url.startsWith("#agent-") || url.startsWith("#person-") || url.startsWith("#wiki-") || allowedEmbedUrl(url) ? url : defaultUrlTransform(url);
}

function localImage(src: string) {
  return src.startsWith("/") && !src.startsWith("//") && !src.includes("\\");
}

function hostOf(src: string) {
  try {
    return new URL(src).host || src;
  } catch {
    return src;
  }
}

type RunState = "idle" | "run" | "open" | "sending" | "sent" | "opened";

const CODE_FOLD_LINES = 18;

function useHighlighted(source: { lang: string | null; text: string } | null): CodeSegment[] | null {
  const [segments, setSegments] = useState<{ key: string; value: CodeSegment[] | null } | null>(null);
  const key = source ? `${source.lang ?? ""}\u0000${source.text}` : "";
  useEffect(() => {
    if (!source || !codeLanguage(source.lang)) return;
    let live = true;
    void highlightCode(source.text, source.lang).then((value) => {
      if (live) setSegments({ key, value });
    });
    return () => {
      live = false;
    };
  }, [key]);
  return segments && segments.key === key ? segments.value : null;
}

const CODE_ICON = cn(
  "grid size-6 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong disabled:pointer-events-none disabled:opacity-50 motion-reduce:transition-none",
  FOCUS,
  "focus-visible:ring-offset-0",
);

export function CodeCopy({ text, label = "Copy" }: { text: () => string; label?: string }) {
  const [copied, copy] = useCopy();
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        void copy(text());
      }}
      aria-label={copied ? "Copied" : label}
      title={copied ? "Copied" : label}
      className={cn(CODE_ICON, copied && "text-w-ok hover:text-w-ok")}
    >
      {copied ? <Check size={13} weight="bold" /> : <Copy size={13} weight="bold" />}
    </button>
  );
}

function CodeBlock({ children, runnable: spec = null, source = null }: { children: React.ReactNode; runnable?: RunnableCommand | null; source?: { lang: string | null; text: string } | null }) {
  const ref = useRef<HTMLPreElement>(null);
  const segments = useHighlighted(source);
  const lineCount = source ? source.text.split("\n").length : 0;
  const longest = source ? Math.max(0, ...source.text.split("\n").map((line) => line.length)) : 0;
  const foldable = lineCount > CODE_FOLD_LINES + 4;
  const [expanded, setExpanded] = useState(false);
  const [wrap, setWrap] = useState(false);
  const label = codeLabel(source?.lang) ?? (spec ? "Command" : "Code");
  const runner = useContext(RunCommandContext);
  const workshop = useContext(TerminalTargetContext);
  const [state, setState] = useState<RunState>("idle");
  const [problem, setProblem] = useState<string | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const command = spec?.command ?? null;
  const shell = spec?.shell ?? null;
  const runnable = !!runner && !!command;
  const openable = !!command && (!!workshop || !!runner);
  const armed = state === "run" || state === "open";
  const devices = useOwnDevices(runner?.ownerId ?? null, armed && !workshop);
  const app = useAppRunner();
  const ids = useMemo(() => (devices ?? []).map((d) => d.id), [devices]);
  const chosen = picked && ids.includes(picked) ? picked : defaultDevice({ devices: ids, home: runner?.home ?? null, appRunner: app?.id ?? null });
  const nameOf = (id: string | null) => (id === app?.id ? "this Mac" : devices?.find((d) => d.id === id)?.name ?? "the agent's device");
  const picker = !!runner && devices !== null && devicePickerShown({ devices: ids, chosen, home: runner.home });
  const loading = devicesLoading({ needed: !!runner && !workshop, devices, appRunner: app });
  useEffect(() => {
    if (state !== "sent" && state !== "opened") return;
    const id = window.setTimeout(() => setState("idle"), 2400);
    return () => window.clearTimeout(id);
  }, [state]);
  const arm = (next: "run" | "open") => (e: React.MouseEvent) => {
    e.stopPropagation();
    setProblem(null);
    if (next === "open" && workshop && command) {
      workshop.type(command, shell);
      setState("opened");
      return;
    }
    if (next === "open" && command && terminalShown()) {
      const source = ref.current?.closest("[data-quote]")?.getAttribute("data-quote") ?? undefined;
      openInTerminal({ command, shell, runnerId: null, agentId: runner?.agentId, quote: runner ? { text: command, label: `Command from ${runner.who}`, source } : undefined });
      setState("opened");
      return;
    }
    setState(next);
  };
  const run = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (!runner || !command || state === "sending" || loading) return;
    setState("sending");
    setProblem(null);
    try {
      await runner.run(command, chosen ?? undefined, shell);
      setState("sent");
    } catch (err) {
      setProblem(err instanceof Error && err.message ? err.message : "That did not start. Try again.");
      setState("idle");
    }
  };
  const open = (e?: React.MouseEvent) => {
    e?.stopPropagation();
    if (!command || loading) return;
    const source = ref.current?.closest("[data-quote]")?.getAttribute("data-quote") ?? undefined;
    openInTerminal({
      command,
      shell,
      runnerId: chosen,
      agentId: runner?.agentId,
      quote: runner
        ? { text: command, label: `Command from ${runner.who}`, source }
        : undefined,
    });
    setState("opened");
  };
  useEffect(() => {
    if (state === "open" && !loading && devices !== null && !picker) open();
  });
  const folded = foldable && !expanded;
  return (
    <div className="group/code my-2 overflow-hidden rounded-lg border border-w-line2 bg-w-field">
      <div className="flex h-8 min-w-0 items-center gap-0.5 border-b border-w-line2 bg-w-sand/55 pl-3 pr-1">
        <span className="min-w-0 flex-1 truncate font-mono text-w-2xs text-w-muted">{label}</span>
        {openable && !armed && (
          <button
            type="button"
            onClick={arm("open")}
            aria-label={state === "opened" ? "Typed in the terminal" : "Open in terminal"}
            title={state === "opened" ? "Typed in the terminal" : workshop ? `Type it in ${workshop.where}` : "Open in terminal"}
            className={cn(CODE_ICON, state === "opened" && "text-w-ok hover:text-w-ok")}
          >
            {state === "opened" ? <Check size={13} weight="bold" /> : <TerminalWindow size={13} weight="bold" />}
          </button>
        )}
        {runnable && !armed && (
          <button
            type="button"
            onClick={arm("run")}
            disabled={state === "sending"}
            aria-label={state === "sent" ? "Started" : "Run this command"}
            title={state === "sent" ? "Started" : `Run ${runner.where}`}
            className={cn(CODE_ICON, state === "sent" ? "text-w-ok hover:text-w-ok" : "text-w-ok/90")}
          >
            {state === "sent" ? <Check size={13} weight="bold" /> : <Play size={12} weight="fill" />}
          </button>
        )}
        {longest > 72 && (
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              setWrap((on) => !on);
            }}
            aria-pressed={wrap}
            aria-label={wrap ? "Do not wrap lines" : "Wrap lines"}
            title={wrap ? "Do not wrap lines" : "Wrap lines"}
            className={cn(CODE_ICON, wrap && "bg-w-sand text-w-strong")}
          >
            <ArrowUDownLeft size={13} weight="bold" />
          </button>
        )}
        <CodeCopy text={() => command ?? source?.text ?? ref.current?.innerText ?? ""} />
      </div>
      <div className="relative">
        <pre
          ref={ref}
          className={cn(
            "overflow-x-auto px-3 py-2.5 font-mono text-w-xs leading-relaxed text-w-strong",
            wrap && "whitespace-pre-wrap wrap-break-word",
            folded && "max-h-96 overflow-y-hidden",
          )}
        >
          {segments ? (
            <code>
              {segments.map((segment, i) => (segment.cls ? <span key={i} className={segment.cls}>{segment.text}</span> : segment.text))}
            </code>
          ) : (
            children
          )}
        </pre>
        {foldable && (
          <div className={cn("flex justify-center", folded ? "absolute inset-x-0 bottom-0 bg-linear-to-t from-w-field from-40% to-transparent pb-1.5 pt-8" : "border-t border-w-line2/70 py-1")}>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setExpanded((on) => !on);
              }}
              aria-expanded={expanded}
              className={cn("inline-flex h-6 items-center gap-1 rounded-md px-2 text-w-xs font-medium text-w-text2 transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none", FOCUS)}
            >
              <CaretDown size={12} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", expanded && "rotate-180")} />
              {expanded ? "Show less" : `Show all ${lineCount} lines`}
            </button>
          </div>
        )}
      </div>
      {armed && (
        <div role="group" aria-label={state === "run" ? "Run this command" : "Open in terminal"} className="flex flex-wrap items-center gap-2 border-t border-w-line2 bg-w-card px-3 py-2 text-w-xs">
          <Terminal size={14} weight="bold" className="shrink-0 text-w-muted" />
          <span className="min-w-0 flex-1 text-w-text2">
            {loading ? (
              <Shimmer>Finding your devices</Shimmer>
            ) : state === "run"
              ? picker
                ? `Run this${shell ? ` in ${shell}` : ""} on ${nameOf(chosen)}? The output shows here and goes back to ${runner?.who ?? "the agent"}.`
                : `Run this${shell ? ` in ${shell}` : ""} ${runner?.where ?? ""}? The output shows here and goes back to ${runner?.who ?? "the agent"}.`
              : `Type this at the prompt in the terminal on ${nameOf(chosen)}. Nothing runs until you press Enter.`}
          </span>
          {picker && (
            <WSelect
              size="sm"
              ariaLabel="Device"
              value={chosen ?? ""}
              onChange={setPicked}
              className="max-w-48"
              options={(devices ?? []).map((d) => ({ value: d.id, label: d.name, hint: d.id === app?.id ? "this Mac" : d.id === runner?.home ? "agent's device" : undefined }))}
            />
          )}
          <button type="button" autoFocus disabled={loading} aria-busy={loading} onClick={(e) => void (state === "run" ? run(e) : open(e))} className={BTN_PRIMARY_SM}>
            {state === "run" ? "Run" : "Open in terminal"}
          </button>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              setState("idle");
            }}
            className={BTN_SECONDARY_SM}
          >
            Cancel
          </button>
        </div>
      )}
      {problem && <p role="alert" className="border-t border-w-line2 px-3 py-1.5 text-w-xs text-w-danger">{problem}</p>}
    </div>
  );
}
function scrollBox(el: HTMLElement | null): HTMLElement | null {
  for (let node = el?.parentElement; node; node = node.parentElement) {
    if (/(auto|scroll)/.test(getComputedStyle(node).overflowY)) return node;
  }
  return null;
}

const TEXT_ENTRY = "textarea, input:not([type]), input[type=text], input[type=search], input[type=url], input[type=email], input[type=number], input[type=tel], input[type=password]";

function editingIn(box: HTMLElement): boolean {
  const active = document.activeElement;
  return active instanceof HTMLElement && box.contains(active) && (active.matches(TEXT_ENTRY) || active.isContentEditable);
}

export function useRefetchOnResume(refetch: () => void) {
  const latest = useRef(refetch);
  latest.current = refetch;
  useEffect(() => {
    let timer: number | undefined;
    const schedule = () => {
      if (document.visibilityState !== "visible") return;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => latest.current(), 300);
    };
    window.addEventListener("world-reconnected", schedule);
    window.addEventListener("focus", schedule);
    document.addEventListener("visibilitychange", schedule);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("world-reconnected", schedule);
      window.removeEventListener("focus", schedule);
      document.removeEventListener("visibilitychange", schedule);
    };
  }, []);
}

const STICK_GAP = 48;
const INTENT_MS = 1000;
const PIN_GAP = 8;
const UP_KEYS = new Set(["ArrowUp", "PageUp", "Home"]);

function gapOf(box: HTMLElement): number {
  return box.scrollHeight - box.clientHeight - box.scrollTop;
}

function directChild(scope: Element, descendant: Element | null): Element | null {
  let child = descendant;
  while (child?.parentElement && child.parentElement !== scope) child = child.parentElement;
  return child?.parentElement === scope ? child : null;
}

function visibleChild(scope: Element, top: number, near: Element | null): Element | null {
  let candidate = directChild(scope, near);
  if (!candidate) {
    return Array.from(scope.children).find((el) => {
      const rect = el.getBoundingClientRect();
      return rect.height > 0 && rect.bottom > top;
    }) ?? null;
  }
  let rect = candidate.getBoundingClientRect();
  if (rect.height <= 0) return visibleChild(scope, top, null);
  if (rect.bottom <= top) {
    for (candidate = candidate.nextElementSibling; candidate; candidate = candidate.nextElementSibling) {
      rect = candidate.getBoundingClientRect();
      if (rect.height > 0 && rect.bottom > top) return candidate;
    }
    return null;
  }
  for (let previous = candidate.previousElementSibling; previous; previous = previous.previousElementSibling) {
    rect = previous.getBoundingClientRect();
    if (rect.height <= 0) continue;
    if (rect.bottom <= top) break;
    candidate = previous;
  }
  return candidate;
}

function firstVisible(box: HTMLElement, previous?: Element | null): { el: Element; top: number } | null {
  const boxRect = box.getBoundingClientRect();
  const top = boxRect.top;
  let near = previous ?? null;
  if (!near && boxRect.width > 0 && boxRect.height > 0) {
    const hit = document.elementFromPoint(boxRect.left + boxRect.width / 2, Math.min(boxRect.bottom - 1, top + 1));
    if (hit && box.contains(hit)) near = hit;
  }
  let found: { el: Element; top: number } | null = null;
  let scope: Element = box;
  for (let depth = 0; depth < 4; depth++) {
    const next = visibleChild(scope, top, near);
    if (!next) break;
    const rect = next.getBoundingClientRect();
    found = { el: next, top: rect.top - top };
    if (rect.top >= top || next.children.length === 0) break;
    if (!next.contains(near)) near = null;
    scope = next;
  }
  return found;
}

export function useConversationReveal(key: string | null | undefined, ready: boolean, ...targets: RefObject<HTMLElement | null>[]) {
  const shown = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!ready || !key || shown.current === key) return;
    if (!targets.some((t) => t.current)) return;
    shown.current = key;
  });
}

const AWAY_SHOW = 1.5;
const AWAY_HIDE = 0.75;

const SCROLLING_MS = 150;

export function useFollowBottom(endRef: RefObject<HTMLElement | null>, last: unknown, reset?: unknown) {
  const pinned = useRef(true);
  const anchor = useRef<{ el: Element; top: number } | null>(null);
  const shownReset = useRef<unknown>(Symbol());
  const [unseen, setUnseen] = useState(false);
  const [away, setAway] = useState(false);

  const toBottom = useCallback((box: HTMLElement) => {
    box.scrollTop = box.scrollHeight;
    anchor.current = null;
  }, []);

  const attached = useRef<{ box: HTMLElement; end: HTMLElement | null; detach: () => void } | null>(null);
  useEffect(
    () => () => {
      attached.current?.detach();
      attached.current = null;
    },
    [],
  );
  useLayoutEffect(() => {
    const end = endRef.current;
    if (attached.current && attached.current.end === end && attached.current.box.isConnected) return;
    const box = scrollBox(end);
    if (attached.current?.box === box) {
      if (attached.current) attached.current.end = end;
      return;
    }
    attached.current?.detach();
    attached.current = null;
    if (!box) return;
    let live = true;
    box.style.overflowAnchor = "none";
    box.style.overscrollBehaviorY = "none";
    shownReset.current = reset;
    pinned.current = true;
    setAway(false);
    setUnseen(false);
    toBottom(box);
    let lastTop = box.scrollTop;
    let dragging = false;
    let touchY: number | null = null;
    let intentAt = 0;
    const intent = () => {
      intentAt = performance.now();
    };
    const release = () => {
      intent();
      if (box.scrollTop <= 0) return;
      if (!pinned.current && anchor.current && box.contains(anchor.current.el)) return;
      pinned.current = false;
      anchor.current = firstVisible(box, anchor.current?.el);
    };
    const onWheel = (e: WheelEvent) => {
      intent();
      if (e.deltaY < 0 && !e.ctrlKey) release();
    };
    const onTouchStart = (e: TouchEvent) => {
      intent();
      touchY = e.touches[0]?.clientY ?? null;
    };
    const onTouchMove = (e: TouchEvent) => {
      intent();
      const y = e.touches[0]?.clientY;
      if (touchY !== null && y !== undefined && y > touchY + 2) release();
      if (y !== undefined) touchY = y;
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLElement && (e.target.matches(TEXT_ENTRY) || e.target.isContentEditable)) return;
      intent();
      if (UP_KEYS.has(e.key) || (e.key === " " && e.shiftKey)) release();
    };
    const onPointerDown = (e: PointerEvent) => {
      intent();
      if (e.target === box) dragging = true;
    };
    const onPointerUp = () => {
      dragging = false;
    };
    let scrollingTimer = 0;
    const markScrolling = () => {
      if (!("scrolling" in box.dataset)) box.dataset.scrolling = "";
      window.clearTimeout(scrollingTimer);
      scrollingTimer = window.setTimeout(() => delete box.dataset.scrolling, SCROLLING_MS);
    };
    let scrollFrame = 0;
    const flushScroll = () => {
      scrollFrame = 0;
      const gap = gapOf(box);
      const moved = box.scrollTop - lastTop;
      lastTop = box.scrollTop;
      const meant = dragging || isGliding(box) || performance.now() - intentAt < INTENT_MS;
      if (gap <= PIN_GAP || (moved > 0 && gap <= STICK_GAP && !dragging)) pinned.current = true;
      else if (moved < -1 && (dragging || (meant && gap > STICK_GAP))) pinned.current = false;
      else if (pinned.current && !meant && !editingIn(box)) {
        toBottom(box);
        lastTop = box.scrollTop;
        return;
      }
      anchor.current = pinned.current ? null : firstVisible(box, anchor.current?.el);
      setAway((shown) => !pinned.current && gap > box.clientHeight * (shown ? AWAY_HIDE : AWAY_SHOW));
      if (pinned.current) setUnseen(false);
    };
    const onScroll = () => {
      markScrolling();
      if (!scrollFrame) scrollFrame = requestAnimationFrame(flushScroll);
    };
    const settle = () => {
      if (isGliding(box)) {
        lastTop = box.scrollTop;
        return;
      }
      if (pinned.current) {
        if (!editingIn(box)) toBottom(box);
      } else if (anchor.current && box.contains(anchor.current.el)) {
        const top = box.getBoundingClientRect().top;
        const now = anchor.current.el.getBoundingClientRect().top - top;
        const shift = now - anchor.current.top;
        if (Math.abs(shift) >= 1) box.scrollTop += shift;
      } else {
        anchor.current = firstVisible(box);
      }
      lastTop = box.scrollTop;
    };
    let settleFrame = 0;
    const scheduleSettle = () => {
      if (settleFrame) return;
      settleFrame = requestAnimationFrame(() => {
        settleFrame = 0;
        settle();
      });
    };
    const settleResize = () => {
      cancelAnimationFrame(settleFrame);
      settleFrame = 0;
      settle();
    };
    const resized = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(settleResize);
    const watch = (node: Node) => {
      if (node instanceof Element) resized?.observe(node, { box: "border-box" });
    };
    const unwatch = (node: Node) => {
      if (node instanceof Element) resized?.unobserve(node);
    };
    resized?.observe(box);
    Array.from(box.children).forEach(watch);
    const mutated = new MutationObserver((records) => {
      for (const r of records) {
        r.addedNodes.forEach(watch);
        r.removedNodes.forEach(unwatch);
      }
      scheduleSettle();
    });
    mutated.observe(box, { childList: true });
    box.addEventListener("scroll", onScroll, { passive: true });
    box.addEventListener("wheel", onWheel, { passive: true });
    box.addEventListener("touchstart", onTouchStart, { passive: true });
    box.addEventListener("touchmove", onTouchMove, { passive: true });
    box.addEventListener("keydown", onKey);
    box.addEventListener("pointerdown", onPointerDown);
    box.addEventListener(SCROLL_JUMP, intent);
    box.addEventListener("animationend", scheduleSettle);
    box.addEventListener("transitionend", scheduleSettle);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerUp);
    scheduleSettle();
    void document.fonts?.ready?.then(() => {
      if (!live || !pinned.current || editingIn(box)) return;
      toBottom(box);
      lastTop = box.scrollTop;
    });
    attached.current = {
      box,
      end,
      detach: () => {
        live = false;
        box.removeEventListener("scroll", onScroll);
        box.removeEventListener("wheel", onWheel);
        box.removeEventListener("touchstart", onTouchStart);
        box.removeEventListener("touchmove", onTouchMove);
        box.removeEventListener("keydown", onKey);
        box.removeEventListener("pointerdown", onPointerDown);
        box.removeEventListener(SCROLL_JUMP, intent);
        box.removeEventListener("animationend", scheduleSettle);
        box.removeEventListener("transitionend", scheduleSettle);
        window.removeEventListener("pointerup", onPointerUp);
        window.removeEventListener("pointercancel", onPointerUp);
        cancelAnimationFrame(scrollFrame);
        cancelAnimationFrame(settleFrame);
        window.clearTimeout(scrollingTimer);
        delete box.dataset.scrolling;
        mutated.disconnect();
        resized?.disconnect();
      },
    };
  });

  useLayoutEffect(() => {
    const box = scrollBox(endRef.current);
    if (!box) return;
    if (shownReset.current !== reset) {
      shownReset.current = reset;
      pinned.current = true;
      setAway(false);
      setUnseen(false);
      toBottom(box);
      const frame = requestAnimationFrame(() => {
        if (pinned.current && scrollBox(endRef.current) === box && !editingIn(box)) toBottom(box);
      });
      return () => cancelAnimationFrame(frame);
    }
    if (pinned.current) {
      if (!editingIn(box)) toBottom(box);
      setUnseen(false);
    } else if (last !== undefined) {
      setUnseen(true);
    }
  }, [endRef, last, reset, toBottom]);

  const jump = useCallback(() => {
    const box = scrollBox(endRef.current);
    pinned.current = true;
    setUnseen(false);
    setAway(false);
    if (!box) return;
    anchor.current = null;
    glideScroll(box, () => box.scrollHeight - box.clientHeight, {
      onDone: () => {
        if (pinned.current && !editingIn(box)) toBottom(box);
      },
    });
  }, [endRef, toBottom]);
  const stick = useCallback(() => {
    const box = scrollBox(endRef.current);
    pinned.current = true;
    setUnseen(false);
    setAway(false);
    if (!box) return;
    toBottom(box);
    requestAnimationFrame(() => {
      if (pinned.current && scrollBox(endRef.current) === box) toBottom(box);
    });
  }, [endRef, toBottom]);
  const unpin = useCallback(() => {
    pinned.current = false;
  }, []);
  return useMemo(() => ({ unseen, away, jump, stick, unpin }), [unseen, away, jump, stick, unpin]);
}

const PILL_MOTION = chipMotion("bottom");

const PILL_SETTLE_MS = 150;

const TOP_PILL = chipMotion("top");

export function NewMessagesPill({ show, away = false, onClick }: { show: boolean; away?: boolean; onClick: () => void }) {
  const wanted = show || away;
  const [visible, setVisible] = useState(wanted);
  useEffect(() => {
    if (!wanted) {
      setVisible(false);
      return;
    }
    const id = window.setTimeout(() => setVisible(true), PILL_SETTLE_MS);
    return () => window.clearTimeout(id);
  }, [wanted]);
  return (
    <div className="pointer-events-none absolute inset-x-0 bottom-3 z-10 flex justify-center">
      <AnimatePresence>
        {visible && (
          <motion.div key="pill" {...PILL_MOTION} className="pointer-events-auto origin-bottom">
            <button
              type="button"
              onClick={onClick}
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-lg border border-w-line2 bg-w-card/95 px-3 text-w-xs font-semibold text-w-strong shadow-[0_10px_24px_-12px_rgb(var(--w-ink)/0.5)] backdrop-blur-sm transition-colors duration-150 ease-w-out hover:bg-w-sand motion-reduce:transition-none",
                FOCUS,
              )}
            >
              <ArrowDown size={13} weight="bold" />
              <span className="grid">
                <span className={cn("[grid-area:1/1] transition-opacity duration-150", show ? "opacity-100" : "opacity-0")}>New messages</span>
                <span aria-hidden={show} className={cn("[grid-area:1/1] transition-opacity duration-150", show ? "opacity-0" : "opacity-100")}>Jump to latest</span>
              </span>
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export function UnreadLine({ count }: { count: number }) {
  return (
    <div data-unread-line role="separator" aria-label={`${count} new messages`} className="flex items-center gap-2 px-4 py-1 motion-safe:animate-w-fade sm:px-5">
      <span className="h-0.5 flex-1 rounded-full bg-w-alert/55" />
      <span className="shrink-0 rounded-md bg-w-alert px-1.5 py-0.5 text-w-3xs font-bold text-w-onalert">New</span>
    </div>
  );
}

export function UnreadPill({ endRef, count }: { endRef: RefObject<HTMLElement | null>; count: number }) {
  const [above, setAbove] = useState(false);
  const [done, setDone] = useState(false);
  const boxRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    let frame = 0;
    let retry = 0;
    let box: HTMLElement | null = null;
    const read = () => {
      frame = 0;
      const line = box?.querySelector<HTMLElement>("[data-unread-line]");
      if (!box || !line) return setAbove(false);
      const offset = line.getBoundingClientRect().top - box.getBoundingClientRect().top;
      if (offset >= 0) setDone(true);
      setAbove(offset < 0);
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(read);
    };
    const attach = () => {
      box = scrollBox(endRef.current);
      boxRef.current = box;
      if (!box) {
        retry = window.setTimeout(attach, 250);
        return;
      }
      box.addEventListener("scroll", onScroll, { passive: true });
      window.setTimeout(read, 400);
    };
    attach();
    return () => {
      box?.removeEventListener("scroll", onScroll);
      cancelAnimationFrame(frame);
      window.clearTimeout(retry);
    };
  }, [endRef]);
  const open = above && !done && count > 0;
  useEffect(() => {
    const host = boxRef.current?.parentElement;
    host?.toggleAttribute("data-unread-pill", open);
    return () => host?.removeAttribute("data-unread-pill");
  }, [open]);
  const jump = () => {
    const box = boxRef.current;
    const line = box?.querySelector<HTMLElement>("[data-unread-line]");
    if (!box || !line) return;
    const calm = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const top = box.scrollTop + line.getBoundingClientRect().top - box.getBoundingClientRect().top - Math.min(box.clientHeight * 0.3, 160);
    box.scrollTo({ top, behavior: calm ? "auto" : "smooth" });
    setDone(true);
  };
  return (
    <div className="pointer-events-none absolute inset-x-0 top-2 z-20 flex justify-center">
      <AnimatePresence>
        {open && (
          <motion.div key="unread" {...TOP_PILL} className="pointer-events-auto origin-top">
            <button
              type="button"
              onClick={jump}
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-lg border border-w-line2 bg-w-card/95 px-3 text-w-xs font-semibold text-w-strong shadow-[0_10px_24px_-12px_rgb(var(--w-ink)/0.5)] backdrop-blur-sm transition-colors duration-150 ease-w-out hover:bg-w-sand motion-reduce:transition-none",
                FOCUS,
              )}
            >
              <ArrowUp size={13} weight="bold" />
              {count === 1 ? "1 new message" : `${count} new messages`}
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export function DayPill({ endRef }: { endRef: RefObject<HTMLElement | null> }) {
  const [label, setLabel] = useState<string | null>(null);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    let box: HTMLElement | null = null;
    let frame = 0;
    let hide = 0;
    let retry = 0;
    const read = () => {
      frame = 0;
      if (!box) return;
      const top = box.getBoundingClientRect().top;
      let current: string | null = null;
      let near = false;
      for (const mark of box.querySelectorAll<HTMLElement>("[data-day]")) {
        const y = mark.getBoundingClientRect().top - top;
        if (y <= 14) current = mark.dataset.day ?? null;
        else {
          near = y < 44;
          break;
        }
      }
      if (!current || near || box.scrollTop < 4) {
        setShown(false);
        return;
      }
      setLabel(current);
      setShown(true);
      window.clearTimeout(hide);
      hide = window.setTimeout(() => setShown(false), 1400);
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(read);
    };
    const attach = () => {
      box = scrollBox(endRef.current);
      if (!box) {
        retry = window.setTimeout(attach, 250);
        return;
      }
      box.addEventListener("scroll", onScroll, { passive: true });
    };
    attach();
    return () => {
      box?.removeEventListener("scroll", onScroll);
      cancelAnimationFrame(frame);
      window.clearTimeout(hide);
      window.clearTimeout(retry);
    };
  }, [endRef]);
  return (
    <div aria-hidden className="pointer-events-none absolute inset-x-0 top-2 z-10 flex justify-center transition-opacity duration-150 ease-w-out in-data-unread-pill:opacity-0">
      <AnimatePresence>
        {shown && label && (
          <motion.span
            key="day"
            initial={{ opacity: 0, transform: "translateY(-6px)" }}
            animate={{ opacity: 1, transform: "translateY(0px)", transition: { type: "spring", bounce: 0, visualDuration: 0.22, opacity: { duration: 0.12, ease: "linear" } } }}
            exit={{ opacity: 0, transform: "translateY(-4px)", transition: { duration: 0.18, ease: EASE_SNAP } }}
            className="rounded-md border border-w-line2 bg-w-paper px-2.5 py-0.5 text-w-xs font-semibold text-w-text2 shadow-[0_6px_16px_-10px_rgb(var(--w-ink)/0.45)]"
          >
            {label}
          </motion.span>
        )}
      </AnimatePresence>
    </div>
  );
}

export const MessageStamp = memo(function MessageStamp({ createdAt, editedAt, className }: { createdAt: string; editedAt?: string | null; className?: string }) {
  const title = useMemo(
    () => `${formatDateTime(createdAt)}${editedAt ? `, edited ${formatDateTime(editedAt)}` : ""}`,
    [createdAt, editedAt],
  );
  const label = useMemo(() => messageStamp(createdAt), [createdAt]);
  return (
    <time
      dateTime={createdAt}
      title={title}
      className={cn("whitespace-nowrap text-w-2xs text-w-muted", className)}
    >
      {label}
      {editedAt && " (edited)"}
    </time>
  );
});

export function DayDivider({ at, previous }: { at: string; previous?: string }) {
  if (previous && sameDay(previous, at)) return null;
  return (
    <div role="separator" aria-label={dayLabel(at)} data-day={dayLabel(at)} className="flex items-center gap-3 py-1 text-w-xs font-semibold text-w-muted">
      <span className="h-px flex-1 bg-w-line" />
      <span>{dayLabel(at)}</span>
      <span className="h-px flex-1 bg-w-line" />
    </div>
  );
}

export function CornerCopy({ text, label, className }: { text: string | (() => string); label: string; className?: string }) {
  const [copied, copy] = useCopy();
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        void copy(typeof text === "function" ? text() : text);
      }}
      aria-label={copied ? "Copied" : label}
      title={copied ? "Copied" : label}
      className={cn(
        "grid h-7 w-7 place-items-center rounded-md border border-w-line2 bg-w-card text-w-muted transition-opacity hover:text-w-strong focus-visible:opacity-100 group-hover/code:opacity-100 [@media(hover:none)]:opacity-100",
        copied ? "text-w-ok opacity-100" : "opacity-0",
        className,
      )}
    >
      {copied ? <Check size={14} weight="bold" /> : <Copy size={14} weight="bold" />}
    </button>
  );
}

export function CopyButton({ text, label = "Copy message", className }: { text: string; label?: string; className?: string }) {
  const [copied, copyText] = useCopy();
  if (!text.trim()) return null;
  const copy = async (e: React.MouseEvent) => {
    e.stopPropagation();
    await copyText(text);
  };
  return (
    <button
      type="button"
      onClick={(e) => void copy(e)}
      aria-label={copied ? "Copied" : label}
      title={copied ? "Copied" : label}
      className={cn(
        "rounded-md p-0.5 text-w-muted transition-opacity hover:bg-w-sand hover:text-w-strong focus-visible:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100",
        copied ? "opacity-100 text-w-ok" : "opacity-0",
        className,
      )}
    >
      {copied ? <Check size={12} weight="bold" /> : <Copy size={12} weight="bold" />}
    </button>
  );
}

export function EditButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label="Edit message"
      title="Edit message"
      className="rounded-md p-0.5 text-w-muted opacity-0 transition-opacity hover:bg-w-sand hover:text-w-strong focus-visible:opacity-100 group-hover:opacity-100"
    >
      <PencilSimple size={12} weight="bold" />
    </button>
  );
}

export function DeleteButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label="Delete message"
      title="Delete message"
      className="rounded-md p-0.5 text-w-muted opacity-0 transition-opacity hover:bg-w-rose hover:text-w-danger focus-visible:opacity-100 group-hover:opacity-100"
    >
      <Trash size={12} weight="bold" />
    </button>
  );
}

export function RewindButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label="Rewind to before this message"
      title="Rewind to before this message"
      className="rounded-md p-0.5 text-w-muted opacity-0 transition-opacity hover:bg-w-sand hover:text-w-strong focus-visible:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100"
    >
      <ArrowCounterClockwise size={12} weight="bold" />
    </button>
  );
}

const NO_MENTIONS: MentionCandidate[] = [];

export function MessageEditor({
  initial,
  onSave,
  onCancel,
  rewind = false,
  candidates = NO_MENTIONS,
}: {
  initial: string;
  onSave: (text: string) => Promise<void>;
  onCancel: () => void;
  rewind?: boolean;
  candidates?: MentionCandidate[];
}) {
  const [text, setText] = useState(initial);
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLElement | null>(null);
  const editorHandle = useRef<ComposerDictationHandle | null>(null);
  useEffect(() => {
    const id = window.setTimeout(() => scrollWithin(rootRef.current, { block: "nearest" }), 180);
    return () => window.clearTimeout(id);
  }, []);
  const picker = useMentionPicker({
    value: text,
    onChange: setText,
    inputRef,
    candidates,
    portal: true,
    anchorRef: boxRef,
  });
  const save = async () => {
    const next = text.trim();
    if (!next || saving) return;
    if (!rewind && next === initial.trim()) return onCancel();
    setSaving(true);
    setFailed(null);
    try {
      await onSave(next);
    } catch (e) {
      setFailed(rewind && e instanceof Error && e.message ? e.message : "Could not save. Try again.");
      setSaving(false);
    }
  };
  return (
    <div ref={rootRef} className="min-w-0 max-w-full space-y-1.5" onKeyDown={(e) => e.stopPropagation()}>
      <div ref={boxRef} className={cn("@container/composer relative", FIELD, FIELD_FOCUS_WITHIN)}>
        {picker.popover}
        <ComposerEditor
          ref={editorHandle}
          value={text}
          onChange={setText}
          inputRef={inputRef}
          onKey={picker.onKey}
          mentionSets={picker.sets}
          onMentionQuery={picker.onQuery}
          onSubmit={() => void save()}
          onEscape={onCancel}
          autoFocus
          ariaLabel="Edit message"
          className="[&_.ProseMirror]:px-2 [&_.ProseMirror]:py-1.5 [&_.ProseMirror]:leading-relaxed"
        />
      </div>
      {rewind && !failed && (
        <p className="text-w-xs text-w-muted">Saving rewinds the chat to here: everything after this message is removed and the agent forgets it.</p>
      )}
      <div className="flex flex-wrap items-center justify-end gap-2 text-w-xs">
        {candidates.length > 0 && (
          <button
            type="button"
            disabled={saving}
            aria-label="Mention someone"
            aria-pressed={picker.open}
            title={picker.open ? "Close mentions" : "Mention agent or teammate (@)"}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => editorHandle.current?.triggerMention("@")}
            className={cn(
              "mr-auto grid size-7 shrink-0 place-items-center rounded-lg outline-hidden transition-colors duration-150 disabled:pointer-events-none disabled:opacity-45",
              picker.open
                ? "bg-w-sand text-w-strong shadow-[inset_0_0_0_1px_rgb(var(--w-line2))]"
                : "text-w-text2 hover:bg-w-sand hover:text-w-strong",
              FOCUS,
            )}
          >
            <svg viewBox="0 0 16 16" width={15} height={15} fill="none" stroke="currentColor" strokeWidth={1.65} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <circle cx="8" cy="8" r="2.65" />
              <path d="M10.65 5.35V8.3a1.75 1.75 0 0 0 3.5 0V8a6.15 6.15 0 1 0-2.65 5.05" />
            </svg>
          </button>
        )}
        {failed && <span role="alert" className={cn(candidates.length === 0 && "mr-auto", "text-w-danger")}>{failed}</span>}
        <button type="button" onClick={onCancel} className="rounded-md px-2 py-0.5 hover:bg-w-sand">
          Cancel
        </button>
        <button type="button" disabled={saving || !text.trim()} onClick={() => void save()} className={BTN_PRIMARY_SM}>
          {saving ? "Saving" : rewind ? "Save and rewind" : "Save"}
        </button>
      </div>
    </div>
  );
}

const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

export function isImageType(mime: string): boolean {
  return IMAGE_TYPES.includes(mime);
}

function FileChip({ name, href, failed, faded }: { name: string; href?: string; failed?: boolean; faded?: boolean }) {
  const body = (
    <>
      <FileIcon size={16} weight="bold" className="shrink-0" />
      <span className="max-w-48 truncate">{name || "file"}</span>
    </>
  );
  const className = cn(
    "flex h-9 items-center gap-2 rounded-lg border border-w-line2 bg-w-card px-2.5 text-w-xs text-w-text shadow-[0_1px_0_rgb(var(--w-line2)/0.75)] transition-[border-color,background-color] duration-150 ease-w-out",
    faded && "opacity-50",
    failed && "border-w-danger opacity-60",
    href && cn("hover:border-w-ink/50 hover:bg-w-sand", FOCUS),
  );
  return href ? (
    <a href={href} download={name || true} className={className} title={name}>
      {body}
    </a>
  ) : (
    <span className={className} title={name}>
      {body}
    </span>
  );
}

export function AttachmentGrid({ items, collapsed }: { items: Attachment[]; collapsed?: boolean }) {
  if (!items.length) return null;
  const media = items.filter((a) => isMedia(a.mime));
  const files = items.filter((a) => !isMedia(a.mime));
  return (
    <>
      <MediaGrid items={media} collapsed={collapsed} />
      {files.length > 0 && (
        <div className="mt-1.5 flex flex-wrap gap-2">
          {files.map((a) => (
            <FileChip key={a.id} name={a.name} href={mediaUrl(a)} />
          ))}
        </div>
      )}
    </>
  );
}

export function AskChoices({
  choices,
  answered,
  allowReply = false,
  scopes,
  scoped = [],
  divided = true,
  recommended,
  onAnswer,
}: {
  choices: string[];
  answered: boolean;
  allowReply?: boolean;
  scopes?: string[];
  scoped?: string[];
  divided?: boolean;
  recommended?: string | null;
  onAnswer: (choice: string) => void;
}) {
  const [replying, setReplying] = useState(false);
  const [reply, setReply] = useState("");
  const [scope, setScope] = useState(scopes?.[0] ?? "");
  if ((!choices.length && !allowReply) || answered) return null;
  const withScope = (choice: string) => (scoped.includes(choice) && scope && scope !== scopes?.[0] ? `${choice}, ${scope}` : choice);
  return (
    <div className="mt-2 min-w-0 space-y-2">
      {scopes && scopes.length > 1 && (
        <div className="flex flex-wrap items-center gap-2 text-w-xs text-w-muted">
          <span>Always and similar apply</span>
          <WSelect size="sm" className="w-52 max-w-full" ariaLabel="Who it applies to" value={scope} onChange={setScope} options={scopes.map((value) => ({ value, label: value.charAt(0).toUpperCase() + value.slice(1) }))} />
        </div>
      )}
      {choices.length > 0 && (
        <ChoiceList
          choices={choices}
          recommended={recommended}
          onPick={(choice) => onAnswer(withScope(choice))}
          className={cn(divided && "border-t border-w-line/70 pt-2")}
        >
          {allowReply && !replying && choices.length > 0 && (
            <ChoiceRow icon={<PencilSimple size={12} weight="bold" />} label={<span className="text-w-text2">Write my own answer</span>} onPick={() => setReplying(true)} />
          )}
        </ChoiceList>
      )}
      <AnimatePresence initial={false}>
        {allowReply && (replying || !choices.length) && (
          <motion.form
            key="reply-form"
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: "auto" }}
            exit={{ opacity: 0, height: 0 }}
            transition={{ duration: 0.18, ease: EASE_SNAP }}
            className="flex items-end gap-2 overflow-hidden pt-0.5"
            onSubmit={(event) => {
              event.preventDefault();
              const text = reply.trim();
              if (text) onAnswer(text);
            }}
          >
            <TextArea
              minRows={2}
              maxRows={6}
              autoFocus={replying}
              value={reply}
              onChange={(event) => setReply(event.target.value)}
              placeholder="Write your reply..."
              aria-label="Your answer"
              className={cn(INPUT, "min-w-0")}
            />
            <button type="submit" disabled={!reply.trim()} className={BTN_PRIMARY_SM}>Send</button>
          </motion.form>
        )}
      </AnimatePresence>
    </div>
  );
}

function selectionWithin(node: HTMLElement): [number, number] | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0 || !node.contains(sel.anchorNode) || !node.contains(sel.focusNode)) return null;
  const offset = (container: Node, at: number) => {
    const range = document.createRange();
    range.setStart(node, 0);
    range.setEnd(container, at);
    return range.toString().length;
  };
  const a = offset(sel.anchorNode as Node, sel.anchorOffset);
  const b = offset(sel.focusNode as Node, sel.focusOffset);
  return [Math.min(a, b), Math.max(a, b)];
}

const DRAFT_TEXT = "text-w-sm leading-relaxed whitespace-pre-wrap wrap-break-word";

function DraftText({
  value,
  label,
  editing,
  editable,
  clamped,
  onChange,
  onEdit,
  onDone,
}: {
  value: string;
  label: string;
  editing: boolean;
  editable: boolean;
  clamped: boolean;
  onChange: (value: string) => void;
  onEdit: () => void;
  onDone: () => void;
}) {
  const reduced = useReducedMotion();
  const [scope, animate] = useAnimate<HTMLDivElement>();
  const viewRef = useRef<HTMLDivElement>(null);
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const caret = useRef<[number, number] | null>(null);
  const lastHeight = useRef<number | null>(null);
  const shape = `${editing}:${clamped}`;
  const lastShape = useRef(shape);
  useLayoutEffect(() => {
    const field = fieldRef.current;
    if (!editing || !field) return;
    const [from, to] = caret.current ?? [field.value.length, field.value.length];
    caret.current = null;
    field.focus({ preventScroll: true });
    field.setSelectionRange(from, to);
  }, [editing]);
  useLayoutEffect(() => {
    const outer = scope.current;
    if (!outer) return;
    const toH = outer.scrollHeight;
    const fromH = lastHeight.current;
    const changed = lastShape.current !== shape;
    lastShape.current = shape;
    lastHeight.current = toH;
    if (!changed || reduced || fromH === null || Math.abs(fromH - toH) < 1) return;
    outer.style.overflow = "hidden";
    const run = animate(outer, { height: [fromH, toH] }, toH > fromH ? COLLAPSIBLE_OPEN : COLLAPSIBLE_CLOSE);
    void run.then(() => {
      outer.style.height = "";
      outer.style.overflow = "";
    });
    return () => run.stop();
  });
  const begin = () => {
    if (!editable || editing) return;
    const view = viewRef.current;
    const picked = view ? selectionWithin(view) : null;
    caret.current = picked && view?.textContent === value ? picked : null;
    onEdit();
  };
  return (
    <div ref={scope}>
      <div
        ref={viewRef}
        onDoubleClick={editing ? undefined : begin}
        title={editable && !editing ? "Double click to edit" : undefined}
        className={cn(
          "-mx-1.5 rounded-md px-1.5 py-0.5 transition-[background-color,box-shadow] duration-150 ease-w-out motion-reduce:transition-none",
          editing
            ? "bg-w-card shadow-[inset_0_0_0_1px_rgb(var(--w-teal)/0.55),0_0_0_3px_rgb(var(--w-teal)/0.14)]"
            : editable && "cursor-text hover:bg-w-sand/35",
        )}
      >
        {editing ? (
          <div className={cn("grid *:col-start-1 *:row-start-1", DRAFT_TEXT)}>
            <span aria-hidden className="invisible">{`${value} `}</span>
            <textarea
              ref={fieldRef}
              value={value}
              onChange={(e) => onChange(e.target.value)}
              onBlur={onDone}
              onKeyDown={(e) => {
                if (e.key === "Escape" || (e.key === "Enter" && (e.metaKey || e.ctrlKey))) {
                  e.preventDefault();
                  e.stopPropagation();
                  onDone();
                }
              }}
              aria-label={label}
              spellCheck
              className={cn("m-0 block h-full w-full resize-none overflow-hidden border-0 bg-transparent p-0 text-inherit caret-w-teal outline-hidden", DRAFT_TEXT)}
            />
          </div>
        ) : (
          <LinkedText text={value} className={cn("text-w-sm leading-relaxed", clamped && "line-clamp-6")} />
        )}
      </div>
    </div>
  );
}

function draftLong(body: string): boolean {
  return body.length > 420 || body.split("\n").length > 7;
}

export function DraftQueue({
  drafts,
  answered,
  onAnswer,
  cardState,
  title,
  timestamp,
  superseded = false,
  highlighted = false,
  stacked = false,
  answerText,
  canAct = true,
}: {
  drafts: Draft[];
  answered: boolean;
  onAnswer: (text: string) => Promise<boolean>;
  cardState?: CardState | null;
  title?: string | null;
  timestamp?: string | null;
  superseded?: boolean;
  highlighted?: boolean;
  stacked?: boolean;
  answerText?: string | null;
  canAct?: boolean;
}) {
  const [picks, setPicks] = useState(() => drafts.map((d) => ({ approved: true, body: d.body })));
  const [editing, setEditing] = useState<number | null>(null);
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [failed, setFailed] = useState(false);
  const [unfolded, setUnfolded] = useState<number[]>([]);
  const draftsKey = JSON.stringify(drafts.map((d) => [d.to ?? "", d.subject ?? "", d.path ?? "", d.body]));

  useEffect(() => {
    if (answered || sent) return;
    setPicks(drafts.map((d) => ({ approved: true, body: d.body })));
    setEditing(null);
  }, [draftsKey, answered, sent]);

  if (!drafts.length) return null;
  const locked = answered || sent || !canAct;
  const review = drafts.some((d) => d.path);
  const verb = review ? "Post" : "Send";
  const submit = async () => {
    setSending(true);
    setFailed(false);
    setEditing(null);
    const ok = await onAnswer(draftDecision(drafts, picks));
    setSending(false);
    if (ok) setSent(true);
    else setFailed(true);
  };
  const skipAll = async () => {
    const skippedPicks = picks.map((p) => ({ ...p, approved: false }));
    setPicks(skippedPicks);
    setSending(true);
    setFailed(false);
    setEditing(null);
    const ok = await onAnswer(draftDecision(drafts, skippedPicks));
    setSending(false);
    if (ok) setSent(true);
    else setFailed(true);
  };
  const approvedCount = picks.filter((p) => p.approved).length;
  const set = (i: number, patch: Partial<{ approved: boolean; body: string }>) =>
    setPicks((all) => all.map((p, j) => (j === i ? { ...p, ...patch } : p)));
  const ghost = cn(
    "inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-w-xs font-medium transition-colors duration-150 ease-w-out disabled:pointer-events-none disabled:opacity-50 motion-reduce:transition-none",
    FOCUS,
    "focus-visible:ring-offset-0",
  );

  const syntheticMessage = {
    body: title?.trim() ?? "",
    meta: { kind: "ask" as const, drafts, card_state: cardState ?? undefined, draft_title: title ?? undefined },
  };
  const derivedState =
    deriveCardState(
      syntheticMessage,
      answered || sent,
      answerText ?? (sent ? (approvedCount === 0 ? "Skip all" : `${review ? "Posted" : "Sent"} ${approvedCount}`) : null),
    ) ?? { status: "waiting" as const, risk: "high" as const, steps: [] };
  const liveState: CardState = {
    ...derivedState,
    status: sending ? "running" : failed ? "failed" : derivedState.status,
  };
  const cardTitle =
    title?.trim() ||
    (review
      ? drafts.length === 1
        ? "Post review comment"
        : `Post ${drafts.length} review comments`
      : drafts.length === 1
        ? "Send draft"
        : `Send ${drafts.length} drafts`);
  const receiptTitle = cardReceiptSummary(syntheticMessage, liveState);
  const holdActionLabel =
    drafts.length === 1
      ? `Hold to ${verb.toLowerCase()}`
      : approvedCount === drafts.length
        ? `Hold to ${verb.toLowerCase()} all ${drafts.length}`
        : `Hold to ${verb.toLowerCase()} ${approvedCount}`;

  const draftSections = (
    <div className="mt-2 overflow-hidden rounded-lg border border-w-line2 bg-w-field">
      {drafts.map((d, i) => {
        const pick = picks[i] ?? { approved: true, body: d.body };
        const skipped = !pick.approved;
        return (
          <section key={i} aria-label={d.path ? `Review comment ${i + 1}` : `Draft ${i + 1}`} className={cn(i > 0 && "border-t border-w-line2")}>
            <div className="flex min-h-8 min-w-0 items-center gap-1 border-b border-w-line2/70 bg-w-sand/55 py-1 pl-3 pr-1 text-w-xs">
              <span className={cn("min-w-0 flex-1 truncate text-w-muted transition-opacity duration-150", skipped && "opacity-60")}>
                <span className="font-semibold text-w-text2">{d.path ? `Comment ${i + 1}` : `Draft ${i + 1}`}</span>
                {d.to ? <> <span className="text-w-faint">to</span> {d.to}</> : null}
                {d.subject ? <span className="hidden @md:inline"> · {d.subject}</span> : null}
              </span>
              {(sent || answered) && (
                <span className={cn("shrink-0 px-1 text-w-2xs font-semibold", skipped ? "text-w-muted" : "text-w-ok")}>
                  {skipped ? "Skipped" : review ? "Posted" : "Sent"}
                </span>
              )}
              <CopyButton text={pick.body} label={d.path ? "Copy comment" : "Copy draft"} className={cn(CODE_ICON, "p-0! opacity-100!")} />
              {!locked && (
                <>
                  <button
                    type="button"
                    aria-label={editing === i ? `Done editing draft ${i + 1}` : `Edit draft ${i + 1}`}
                    aria-pressed={editing === i}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => setEditing(editing === i ? null : i)}
                    className={cn(ghost, editing === i ? "bg-w-sand text-w-strong" : "text-w-text2 hover:bg-w-sand hover:text-w-strong")}
                  >
                    <span className="grid *:col-start-1 *:row-start-1">
                      <PencilSimple size={12} weight="bold" className={cn("transition-[opacity,scale] duration-150 ease-w-out motion-reduce:transition-none", editing === i && "scale-75 opacity-0")} />
                      <Check size={12} weight="bold" className={cn("transition-[opacity,scale] duration-150 ease-w-out motion-reduce:transition-none", editing !== i && "scale-75 opacity-0")} />
                    </span>
                    <span aria-hidden className="grid text-left *:col-start-1 *:row-start-1">
                      <span className={cn("transition-opacity duration-150", editing === i && "opacity-0")}>Edit</span>
                      <span className={cn("transition-opacity duration-150", editing !== i && "opacity-0")}>Done</span>
                    </span>
                  </button>
                  <button
                    type="button"
                    disabled={sending}
                    aria-pressed={skipped}
                    onClick={() => set(i, { approved: skipped })}
                    className={cn(ghost, "text-w-text2 hover:bg-w-sand hover:text-w-strong")}
                  >
                    {skipped ? "Undo skip" : "Skip"}
                  </button>
                </>
              )}
            </div>
            <div className={cn("space-y-2 px-3 py-2.5 transition-opacity duration-150", skipped && "opacity-50")}>
              {d.path && <ReviewDiff draft={d} />}
              <div>
                {d.path && <p className="mb-1 text-w-2xs font-semibold text-w-muted">Comment</p>}
                <DraftText
                  value={pick.body}
                  label={d.path ? `Comment ${i + 1} text` : `Draft ${i + 1} text`}
                  editing={editing === i && !locked}
                  editable={!locked && !sending}
                  clamped={draftLong(pick.body) && !unfolded.includes(i) && editing !== i}
                  onChange={(body) => set(i, { body })}
                  onEdit={() => setEditing(i)}
                  onDone={() => setEditing((cur) => (cur === i ? null : cur))}
                />
                {draftLong(pick.body) && editing !== i && (
                  <button
                    type="button"
                    aria-expanded={unfolded.includes(i)}
                    onClick={() => setUnfolded((all) => (all.includes(i) ? all.filter((j) => j !== i) : [...all, i]))}
                    className={cn(ghost, "-ml-2 mt-1 text-w-muted hover:bg-w-sand hover:text-w-strong")}
                  >
                    <CaretDown size={12} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", unfolded.includes(i) && "rotate-180")} />
                    {unfolded.includes(i) ? "Show less" : "Show all"}
                  </button>
                )}
              </div>
            </div>
          </section>
        );
      })}
    </div>
  );

  return (
    <LiveActionCard
      state={liveState}
      title={cardTitle}
      runningTitle={review ? "Posting" : "Sending"}
      receiptTitle={receiptTitle}
      timestamp={timestamp}
      superseded={superseded}
      highlighted={highlighted}
      stacked={stacked}
      running={sending}
      error={failed ? "That did not go through, so nothing was sent." : null}
      onRetry={failed ? () => void submit() : undefined}
      collapsedDetail={draftSections}
      footer={
        canAct && !answered && !sent ? (
          <>
            {approvedCount > 0 && (
              <button type="button" disabled={sending} onClick={() => void skipAll()} className={BTN_SECONDARY_SM}>
                Not now
              </button>
            )}
            {approvedCount === 0 ? (
              <button type="button" disabled={sending} onClick={() => void submit()} className={BTN_SECONDARY_SM}>
                Skip all
              </button>
            ) : (
              <HoldConfirmButton
                label={holdActionLabel}
                confirmLabel={`Click again to ${verb.toLowerCase()}`}
                busyLabel={review ? "Posting" : "Sending"}
                busy={sending}
                disabled={sending}
                onConfirm={() => void submit()}
              />
            )}
          </>
        ) : null
      }
    >
      {draftSections}
    </LiveActionCard>
  );
}

function askCardTitle(meta: MessageMeta, body: string): string {
  if (meta.ask_prompt?.trim()) return meta.ask_prompt.trim();
  if (meta.host_access) return "Allow command";
  if (meta.apps) return "Allow Mac apps";
  if (meta.browser_help) return "Browser sign-in";
  if (meta.plan) return "Approve plan";
  if (meta.quest_cap) return "Raise task cap";
  if (meta.t3_runtime_request) {
    return meta.t3_runtime_request.kind === "user_input" ? "Answer device prompt" : "Approve device action";
  }
  const firstLine = body
    .split("\n")
    .map((line) => line.replace(/^[#>*\s-]+/, "").trim())
    .find(Boolean);
  if (!firstLine) return "Needs your answer";
  return firstLine.length > 84 ? `${firstLine.slice(0, 81)}...` : firstLine;
}

export function LiveAskCard({
  meta,
  body,
  answered,
  answerText,
  canAct,
  timestamp,
  superseded = false,
  highlighted = false,
  stacked = false,
  allowReply = false,
  scopes,
  scoped,
  recommended,
  browserHelp,
  promptBody,
  onAnswer,
}: {
  meta: MessageMeta;
  body: string;
  answered: boolean;
  answerText?: string | null;
  canAct: boolean;
  timestamp?: string | null;
  superseded?: boolean;
  highlighted?: boolean;
  stacked?: boolean;
  allowReply?: boolean;
  scopes?: string[];
  scoped?: string[];
  recommended?: string | null;
  browserHelp?: React.ReactNode;
  promptBody?: React.ReactNode;
  onAnswer: (choice: string) => Promise<boolean> | void;
}) {
  const [scope, setScope] = useState(scopes?.[0] ?? "");
  const [replying, setReplying] = useState(false);
  const [reply, setReply] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [failed, setFailed] = useState(false);
  const [lastChoice, setLastChoice] = useState<string | null>(null);

  const choices = meta.choices ?? [];
  const withScope = (choice: string) => (scoped?.includes(choice) && scope && scope !== scopes?.[0] ? `${choice} (${scope})` : choice);
  const syntheticAsk = { meta, body };
  const state = deriveCardState(syntheticAsk, answered, answerText) ?? { status: "waiting" as const, risk: "low" as const, steps: [] };
  const title = askCardTitle(meta, body);
  const bodySaysIt = !!promptBody && (meta.ask_prompt?.trim() === title || body.replace(/^[#>*\s-]+/, "").startsWith(title.replace(/\.\.\.$/, "")));
  const receiptTitle = cardReceiptSummary(syntheticAsk, state);

  const submitChoice = async (choice: string) => {
    setLastChoice(choice);
    setSubmitting(true);
    setFailed(false);
    try {
      const result = await onAnswer(choice);
      if (result === false) setFailed(true);
    } catch {
      setFailed(true);
    } finally {
      setSubmitting(false);
    }
  };

  const hasHighRisk = choices.some((choice) => isHighRiskChoice(choice, state, meta));
  const retryChoice = lastChoice ?? state.approved_choice ?? choices[0] ?? null;
  const serverFailed = state.status === "failed";

  return (
    <LiveActionCard
      state={state}
      title={bodySaysIt ? "" : title}
      runningTitle="Applying"
      receiptTitle={receiptTitle}
      timestamp={timestamp}
      superseded={superseded}
      highlighted={highlighted}
      stacked={stacked}
      running={submitting}
      error={failed ? "That did not go through. Try again." : null}
      onRetry={(failed || serverFailed) && retryChoice ? () => void submitChoice(retryChoice) : undefined}
      collapsedDetail={promptBody}
      footer={
        canAct && !answered && hasHighRisk && choices.length > 0 ? (
          <>
            {choices.map((choice) => {
              const highRisk = isHighRiskChoice(choice, state, meta);
              if (highRisk) {
                return (
                  <HoldConfirmButton
                    key={choice}
                    label={`Hold: ${choice}`}
                    confirmLabel={`Click again: ${choice}`}
                    busy={submitting && lastChoice === withScope(choice)}
                    disabled={submitting}
                    onConfirm={() => void submitChoice(withScope(choice))}
                  />
                );
              }
              return (
                <button
                  key={choice}
                  type="button"
                  disabled={submitting}
                  onClick={() => void submitChoice(withScope(choice))}
                  className={BTN_SECONDARY_SM}
                >
                  {choice}
                </button>
              );
            })}
            {allowReply && !replying && (
              <button type="button" disabled={submitting} onClick={() => setReplying(true)} className={BTN_SECONDARY_SM}>
                Write reply
              </button>
            )}
          </>
        ) : null
      }
    >
      {promptBody && <div className={cn("text-w-sm text-w-text", !bodySaysIt && "mt-1.5")}>{promptBody}</div>}
      {browserHelp && !answered && <div className="mt-2">{browserHelp}</div>}
      {canAct && !answered && (
        <div className="mt-2 min-w-0 space-y-2">
          {scopes && scopes.length > 1 && (
            <div className="flex flex-wrap items-center gap-2 text-w-xs text-w-muted">
              <span>Always and similar apply</span>
              <WSelect
                size="sm"
                className="w-52 max-w-full"
                ariaLabel="Who it applies to"
                value={scope}
                onChange={setScope}
                options={scopes.map((value) => ({ value, label: value.charAt(0).toUpperCase() + value.slice(1) }))}
              />
            </div>
          )}
          {!hasHighRisk && choices.length > 0 && (
            <ChoiceList
              choices={choices}
              recommended={recommended}
              onPick={(choice) => void submitChoice(withScope(choice))}
            >
              {allowReply && !replying && (
                <ChoiceRow
                  icon={<PencilSimple size={12} weight="bold" />}
                  label={<span className="text-w-text2">Write my own answer</span>}
                  onPick={() => setReplying(true)}
                />
              )}
            </ChoiceList>
          )}
          <AnimatePresence initial={false}>
            {allowReply && (replying || !choices.length) && (
              <motion.form
                key="live-reply-form"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: "auto" }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.18, ease: EASE_SNAP }}
                className="flex items-end gap-2 overflow-hidden pt-0.5"
                onSubmit={(event) => {
                  event.preventDefault();
                  const text = reply.trim();
                  if (text) void submitChoice(text);
                }}
              >
                <TextArea
                  minRows={2}
                  maxRows={6}
                  autoFocus={replying}
                  value={reply}
                  onChange={(event) => setReply(event.target.value)}
                  placeholder="Write your reply..."
                  aria-label="Your answer"
                  className={cn(INPUT, "min-w-0")}
                />
                <button type="submit" disabled={!reply.trim() || submitting} className={BTN_PRIMARY_SM}>
                  Send
                </button>
              </motion.form>
            )}
          </AnimatePresence>
        </div>
      )}
    </LiveActionCard>
  );
}

function resultParts(value: string): string[] {
  if (/^https?:\/\//i.test(value)) {
    try {
      const url = new URL(value);
      return [url.hostname, ...url.pathname.split("/").filter(Boolean)];
    } catch {}
  }
  return value.replace(/^file:\/\//, "").split(/[\\/]/).filter(Boolean);
}

function questResults(outputs: string[], prUrl: string | null | undefined): { value: string; label: string }[] {
  const values = [...new Set(outputs.filter((value) => value !== prUrl))];
  const parts = values.map(resultParts);
  const basenames = parts.map((value, index) => value.at(-1) || values[index]);
  const repeats = new Map<string, number>();
  for (const basename of basenames) repeats.set(basename, (repeats.get(basename) ?? 0) + 1);
  return values.map((value, index) => ({
    value,
    label: repeats.get(basenames[index]) === 1
      ? basenames[index]
      : parts[index].slice(-2).join("/") || value,
  }));
}

function QuestResult({ value, label }: { value: string; label: string }) {
  const [copied, copy] = useCopy();
  const embed = embedFromHref(value);
  const className = "group/result flex min-w-0 items-center gap-2 rounded-[0.25rem] px-1.5 py-1 text-left text-w-xs text-w-text2 transition-colors hover:bg-w-sand hover:text-w-strong";
  if (embed) return <span title={value} className="block min-w-0"><EmbedView embed={embed} card={false} /></span>;
  if (/^https?:\/\//i.test(value)) {
    return (
      <ExternalLink href={value} title={value} className={className}>
        <FileIcon size={13} weight="bold" className="shrink-0 text-w-muted" />
        <span className="min-w-0 flex-1 truncate font-mono">{label}</span>
        <ArrowUpRight size={12} weight="bold" className="shrink-0 opacity-0 transition-opacity group-hover/result:opacity-100 group-focus-visible/result:opacity-100" />
      </ExternalLink>
    );
  }
  return (
    <button
      type="button"
      title={value}
      onClick={() => void copy(value)}
      className={className}
    >
      <FileIcon size={13} weight="bold" className="shrink-0 text-w-muted" />
      <span className="min-w-0 flex-1 truncate font-mono">{label}</span>
      {copied ? <Check size={12} weight="bold" className="shrink-0 text-w-ok" /> : <Copy size={12} weight="bold" className="shrink-0 opacity-0 transition-opacity group-hover/result:opacity-100 group-focus-visible/result:opacity-100" />}
    </button>
  );
}

function previewText(markdown: string): string {
  return markdown
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/[*_`~]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

function QuestDecisionSummary({ taskId, handles }: { taskId: string; handles: Map<string, WorldAgent> }) {
  const quests = useLiveQuests();
  const quest = quests?.find((q) => q.id === taskId);
  if (!quest?.decisions) return null;
  const lead = [...handles.values()].find((a) => a.id === quest.assigned_agent_id)?.name;
  const text = summaryText(quest.decisions, lead);
  if (!text) return null;
  return (
    <p className={cn("mt-1 text-w-sm", quest.decisions.passed_up ? "font-semibold text-w-alert" : "text-w-text2")}>
      {text}
    </p>
  );
}

const PersistentQuestProgress = memo(function PersistentQuestProgress({ summary }: { summary: PersistentSummary }) {
  const now = useNow(1000, summary.paused_remaining_secs === null && summary.deadline_at !== null);
  return <>{persistentSummaryText(summary, now)}</>;
});

export function QuestCard({
  meta,
  body,
  handles,
  onOpenAgent,
  onOpenSession,
  live,
  fullWidth = false,
  roomTaskId,
  createdAt,
  highlighted = false,
  stacked = false,
  hasLiveJob = false,
}: {
  meta: MessageMeta;
  body: string;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
  onOpenSession?: (sessionId: string) => void;
  live?: React.ReactNode;
  fullWidth?: boolean;
  roomTaskId?: string;
  createdAt?: string;
  highlighted?: boolean;
  stacked?: boolean;
  hasLiveJob?: boolean;
}) {
  const quests = useLiveQuests();
  const taskId = typeof meta.task_id === "string" ? meta.task_id : null;
  const liveQuest = taskId ? quests?.find((q) => q.id === taskId) : undefined;
  const stage = liveQuest ? questStage(liveQuest) : undefined;
  const liveDone = stage === "done";
  const liveFailed = stage === "stuck" || stage === "cancelled";
  const failed = liveQuest ? liveFailed : meta.status === "failed" || Boolean(meta.error);
  const started = liveQuest ? !liveDone && !liveFailed : meta.status === "started";
  const prUrl = liveQuest?.pr_url ?? meta.pr_url;
  const outputs = (Array.isArray(meta.outputs) ? meta.outputs : []).filter((o): o is string => typeof o === "string" && o.trim() !== "");
  const results = questResults(outputs, prUrl);
  const history = Array.isArray(meta.history) ? meta.history : [];
  const durationSecs = typeof meta.timing?.total_secs === "number" && meta.timing.total_secs >= 0
    ? meta.timing.total_secs
    : typeof meta.duration_ms === "number" && meta.duration_ms >= 0
      ? meta.duration_ms / 1000
      : null;
  const duration = durationSecs === null ? null : formatDuration(Math.round(durationSecs));
  const reviewable = !failed && Boolean(prUrl) && (liveQuest ? liveQuest.status === "review" : !started);
  const progressText = liveQuest ? milestoneProgress(liveQuest.milestones) : null;
  const counted = liveQuest?.milestones?.filter((m) => m.status !== "skipped") ?? [];
  const progress = progressText && counted.length > 0
    ? { done: counted.filter((m) => m.status === "done").length, total: counted.length, label: progressText }
    : null;
  const activeMilestone = liveQuest?.milestones?.find((m) => m.status === "active")?.title ?? null;
  const label = stage
    ? QUEST_STAGE_LABEL[stage]
    : failed
      ? "Needs attention"
      : started
        ? "Started"
        : meta.merged
          ? "Merged and done"
          : meta.status === "review"
            ? meta.watching ? "PR open, watching for reviews" : "Ready for review"
            : "Complete";
  const showStaleStartedBody = Boolean(liveQuest && meta.status === "started" && body && /^.+ started the task\.?$/i.test(body.trim()));
  const rawDisplayBody = showStaleStartedBody ? "" : body;
  const displayBody = prUrl
    ? rawDisplayBody.split("\n").filter((line) => line.trim() !== prUrl).join("\n").trim()
    : rawDisplayBody;
  const preview = displayBody ? previewText(displayBody) : "";
  const showRoomLink = Boolean(taskId && taskId !== roomTaskId);
  const showSessionLink = Boolean(!taskId && meta.session_id && onOpenSession);
  const hasActions = Boolean(prUrl || showRoomLink || showSessionLink || meta.session_id);
  const HeadTag = taskId ? "button" : "div";
  const openTask = () => window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId, agentId: null } }));
  const badgeStatus = stage
    ? { cancelled: "cancelled", stuck: "failed", needs_you: "review", in_review: "review", waiting: "review", working: "in_progress", done: "done" }[stage]
    : failed
      ? "failed"
      : started
        ? "in_progress"
        : meta.status === "review" || meta.status === "waiting"
          ? "review"
          : "done";
  const progressPct = progress ? Math.min(100, Math.round((progress.done / progress.total) * 100)) : null;
  const collapsible = !roomTaskId || (taskId !== null && taskId !== roomTaskId);
  const canAutoCollapse = shouldCollapseQuestCard(meta, liveQuest, Boolean(hasLiveJob || live), collapsible);
  const [expanded, setExpanded] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [retryError, setRetryError] = useState<string | null>(null);
  const showReceipt = canAutoCollapse && !highlighted;
  const receiptOpen = !showReceipt || expanded;
  const titleText = liveQuest?.title ?? meta.title ?? "Task";
  const receiptStatusLabel = questReceiptLabel(meta, liveQuest);
  const showHistory = history.length > 1 || (history.length === 1 && Boolean(meta.merged) && history[0].summary && history[0].summary !== displayBody);
  const stageSteps = buildQuestStageRail(meta, liveQuest, Boolean(hasLiveJob || live));
  const canRetryQuest = Boolean(failed && taskId);
  const retryQuest = async () => {
    if (!taskId || retrying) return;
    setRetrying(true);
    setRetryError(null);
    try {
      await worldApi.resumeQuest(taskId);
      window.dispatchEvent(new Event("world:notes-stale"));
    } catch (err) {
      setRetryError(err instanceof Error ? err.message : "Could not resume the task.");
    } finally {
      setRetrying(false);
    }
  };

  const cardBody = (
    <>
      <div className="px-3.5 py-2.5">
        <HeadTag
          {...(taskId ? { type: "button" as const, onClick: openTask, "aria-label": `Open task room: ${titleText}` } : {})}
          className={cn("group/embed block w-full text-left", taskId && cn("-mx-1.5 -my-1 w-[calc(100%+0.75rem)] rounded-lg px-1.5 py-1 transition-colors duration-150 hover:bg-w-sand/40", FOCUS, "focus-visible:ring-offset-0"))}
        >
        <span className="flex min-w-0 items-center gap-2 text-w-xs">
          <span className="flex min-w-0 flex-1 items-center gap-1.5 font-semibold text-w-muted">
            <span>Task</span>
            <span aria-hidden className="text-w-faint">·</span>
            <StatusBadge status={badgeStatus} label={label} size={12} />
            {liveQuest?.repo && (
              <>
                <span aria-hidden className="text-w-faint">·</span>
                <span className="min-w-0 truncate font-mono text-w-2xs font-medium">{liveQuest.repo}</span>
              </>
            )}
          </span>
          {duration && <span className="shrink-0 text-w-2xs tabular-nums text-w-muted">{duration}</span>}
          {progress && <span className="shrink-0 text-w-2xs font-semibold tabular-nums text-w-text2">{progress.label}</span>}
          {taskId && <ArrowUpRight size={12} weight="bold" aria-hidden className={EMBED_ARROW_CLASS} />}
        </span>
        {(liveQuest?.title ?? meta.title) && <span className="mt-1.5 block text-w-sm font-semibold leading-snug text-w-strong group-hover/embed:text-w-link">{liveQuest?.title ?? meta.title}</span>}
        {preview && <span className="mt-1 line-clamp-2 text-w-xs leading-relaxed text-w-text2">{preview}</span>}
        {progressPct !== null && (
          <ProgressBar value={progress?.done ?? 0} max={progress?.total ?? 100} steps={progress?.total} size="sm" fill="bg-w-ok" label="Task progress" valueText={progress ? `${progress.done} of ${progress.total}` : undefined} className="mt-2" />
        )}
        </HeadTag>
        {stageSteps.length > 0 && <QuestStageRail steps={stageSteps} />}
        {started && !displayBody && !live && !progress && (
          <p className="mt-1 text-w-xs text-w-text2">
            Work started.
          </p>
        )}
        {activeMilestone && !liveDone && (
          <p className="mt-1.5 truncate text-w-xs text-w-text2">
            <span className="text-w-muted">Now:</span> {activeMilestone}
          </p>
        )}
        {liveQuest?.persistent_summary && (
          <button
            type="button"
            onClick={() => window.dispatchEvent(new CustomEvent("world:open-quest", { detail: { taskId: liveQuest.id, agentId: null, focus: "reasoning" } }))}
            className="mt-1.5 block max-w-full truncate rounded-md text-left font-mono text-w-2xs font-semibold text-w-link hover:text-w-strong focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-w-teal"
          >
            <PersistentQuestProgress summary={liveQuest.persistent_summary} />
          </button>
        )}
        {live}
        {results.length > 0 && (
          <details className="group/results mt-2 border-t border-w-line pt-1.5">
            <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-[0.25rem] px-1 py-1 text-w-xs font-semibold text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong [&::-webkit-details-marker]:hidden">
              <CaretDown size={12} weight="bold" className="transition-transform duration-150 group-open/results:rotate-180 motion-reduce:transition-none" />
              Results
              <span className="text-w-2xs font-medium tabular-nums text-w-faint">{results.length}</span>
            </summary>
            <div className="mt-0.5 grid gap-0.5">
              {results.map((result) => <QuestResult key={result.value} {...result} />)}
            </div>
          </details>
        )}
        {showHistory && (
          <details className="group/history mt-2 border-t border-w-line pt-1.5">
            <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-[0.25rem] px-1 py-1 text-w-xs font-semibold text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong [&::-webkit-details-marker]:hidden">
              <CaretDown size={12} weight="bold" className="transition-transform duration-150 group-open/history:rotate-180 motion-reduce:transition-none" />
              Rounds
              <span className="text-w-2xs font-medium tabular-nums text-w-faint">{history.length}</span>
            </summary>
            <ol className="mt-1 space-y-1.5 pl-1">
              {history.map((entry, idx) => (
                <li key={`${entry.at ?? idx}-${idx}`} className="border-l-2 border-w-line2 pl-2.5 text-w-xs">
                  <div className="flex flex-wrap items-center gap-1.5 text-w-2xs text-w-muted">
                    <span className="font-semibold capitalize text-w-text2">{entry.status || "update"}</span>
                    {entry.verdict && <span>· Reviewer: {entry.verdict}</span>}
                    {entry.at && <span className="ml-auto tabular-nums text-w-faint">{messageStamp(entry.at)}</span>}
                  </div>
                  {entry.error ? (
                    <p className="mt-0.5 text-w-danger">{entry.error}</p>
                  ) : entry.summary ? (
                    <p className="mt-0.5 text-w-text2">{previewText(entry.summary)}</p>
                  ) : null}
                </li>
              ))}
            </ol>
          </details>
        )}
        {taskId && <QuestDecisionSummary taskId={taskId} handles={handles} />}
        {meta.watching && !liveDone && <p className="mt-1 text-w-xs text-w-text2">The PR is checked every 30 minutes. Review comments go back to the task, and it finishes once the PR merges.</p>}
        {meta.cause && (
          <p className="mt-1 text-w-xs text-w-danger">
            <span className="font-semibold">{causeLabel(meta.cause)}.</span> {meta.reason}
          </p>
        )}
        {meta.error && meta.error !== meta.reason && <p className="mt-1 text-w-xs text-w-danger">{meta.error}</p>}
        {retryError && <p role="alert" className="mt-1 text-w-xs font-medium text-w-danger">{retryError}</p>}
      </div>
      {(hasActions || canRetryQuest) && (
        <div className="flex flex-wrap items-center gap-1.5 border-t border-w-line bg-w-paper/45 px-3.5 py-2">
          {canRetryQuest && (
            <button type="button" disabled={retrying} onClick={() => void retryQuest()} className={BTN_PRIMARY_SM}>
              <ArrowClockwise size={13} weight="bold" aria-hidden />
              {retrying ? <Shimmer>Resuming</Shimmer> : "Retry"}
            </button>
          )}
          {prUrl && <PrChip url={prUrl} />}
          {showRoomLink && (
            <button type="button" onClick={openTask} className={BTN_SECONDARY_SM}>
              <Scroll size={14} weight="duotone" aria-hidden className="shrink-0 text-w-link" />
              Open task room
            </button>
          )}
          {showSessionLink && (
            <button type="button" onClick={() => onOpenSession?.(meta.session_id as string)} className={BTN_SECONDARY_SM}>
              <TerminalWindow size={14} weight="duotone" aria-hidden className="shrink-0 text-w-text2" />
              {started ? "Open session" : "View session"}
            </button>
          )}
          {meta.session_id && (
            <OpenWorkshop
              detail={{ sessionId: meta.session_id as string, taskId: (meta.task_id as string | undefined) ?? null, diff: reviewable }}
              label={reviewable ? "Review changes" : "Open folder"}
            />
          )}
        </div>
      )}
    </>
  );

  if (showReceipt) {
    return (
      <div
        className={cn(
          "@container/task-card w-full overflow-hidden transition-[border-color,background-color] duration-200 ease-w-out motion-reduce:transition-none",
          stacked
            ? receiptOpen
              ? "bg-w-card"
              : "bg-transparent hover:bg-w-sand/45"
            : cn(
                "rounded-lg border",
                fullWidth ? "max-w-[min(100%,40rem)]" : "max-w-[min(100%,32rem)]",
                receiptOpen ? "rounded-xl border-w-line2 bg-w-card" : "border-w-line/80 bg-w-card/55 hover:border-w-line2 hover:bg-w-sand/45",
              ),
        )}
      >
        <button
          type="button"
          onClick={() => setExpanded((open) => !open)}
          aria-expanded={receiptOpen}
          className={cn(
            "group/receipt flex w-full min-w-0 items-center gap-2 px-2.5 py-1.5 text-left text-w-xs transition-colors",
            FOCUS,
            "focus-visible:ring-offset-0",
          )}
        >
          <StatusIcon status={badgeStatus} size={13} />
          <span className="min-w-0 flex-1 truncate font-medium text-w-strong group-hover/receipt:text-w-link">{titleText}</span>
          <span className="shrink-0 text-w-2xs font-semibold text-w-muted">{receiptStatusLabel}</span>
          {(duration || createdAt) && (
            <span className="hidden shrink-0 text-w-2xs tabular-nums text-w-faint @sm/task-card:inline">
              {duration ?? (createdAt ? messageStamp(createdAt) : "")}
            </span>
          )}
          <CaretRight
            size={11}
            weight="bold"
            aria-hidden
            className={cn(
              "shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover/receipt:text-w-strong motion-reduce:transition-none",
              receiptOpen && "rotate-90 text-w-text2",
            )}
          />
        </button>
        <CollapsibleContent open={receiptOpen} contentClassName="border-t border-w-line">
          {cardBody}
        </CollapsibleContent>
      </div>
    );
  }

  return (
    <div className={cn("@container/task-card w-full overflow-hidden rounded-xl border border-w-line2 bg-w-card", fullWidth ? "max-w-[min(100%,40rem)]" : "max-w-[min(100%,32rem)]")}>
      {cardBody}
    </div>
  );
}

export interface Pending {
  key: string;
  name: string;
  mime: string;
  size: number;
  preview: string | null;
  attachment: Attachment | null;
  progress: number;
  failed: boolean;
  error: string | null;
}

export const ATTACH_LIMIT = 8;
export const ATTACH_MAX_BYTES = 10 * 1024 * 1024;
export const ATTACH_MAX_TOTAL_BYTES = 24 * 1024 * 1024;
export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(bytes < 10 * 1024 * 1024 ? 1 : 0)} MB`;
}

function hasFiles(e: React.DragEvent): boolean {
  return Array.from(e.dataTransfer?.types ?? []).includes("Files");
}

export function useAttachments() {
  const [pending, setPending] = useState<Pending[]>([]);
  const [dragging, setDragging] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const pendingRef = useRef<Pending[]>([]);
  pendingRef.current = pending;
  const sources = useRef(new Map<string, File>());
  const aborts = useRef(new Map<string, AbortController>());
  const depth = useRef(0);
  const patch = (key: string, change: Partial<Pending>) => setPending((p) => p.map((x) => (x.key === key ? { ...x, ...change } : x)));
  const start = (key: string, file: File) => {
    const ctrl = new AbortController();
    aborts.current.set(key, ctrl);
    let shown = 0;
    worldApi
      .uploadWithProgress(
        file,
        file.name || (file.type.startsWith("image/") ? "pasted.png" : "file"),
        (fraction) => {
          if (fraction - shown < 0.02 && fraction < 1) return;
          shown = fraction;
          patch(key, { progress: fraction });
        },
        ctrl.signal,
      )
      .then((attachment) => {
        const preview = pendingRef.current.find((x) => x.key === key)?.preview;
        if (preview) keepLocalMedia(attachment, preview);
        patch(key, { attachment, progress: 1 });
      })
      .catch((e: Error) => {
        if (e.name === "AbortError") return;
        patch(key, { failed: true, error: e.message === "Too large" ? "Over 10 MB" : "Upload failed" });
      })
      .finally(() => aborts.current.delete(key));
  };
  useEffect(() => {
    if (!notice) return;
    const id = window.setTimeout(() => setNotice(null), 4000);
    return () => window.clearTimeout(id);
  }, [notice]);
  useEffect(() => {
    if (!dragging) return;
    const reset = () => {
      depth.current = 0;
      setDragging(false);
    };
    window.addEventListener("dragend", reset);
    window.addEventListener("drop", reset);
    return () => {
      window.removeEventListener("dragend", reset);
      window.removeEventListener("drop", reset);
    };
  }, [dragging]);
  useEffect(
    () => () => {
      aborts.current.forEach((c) => c.abort());
      pendingRef.current.forEach((p) => {
        if (!p.preview) return;
        if (p.attachment && isLocalMedia(p.attachment.id, p.preview)) dropLocalMedia(p.attachment.id);
        else URL.revokeObjectURL(p.preview);
      });
    },
    [],
  );
  const add = (files: Iterable<File>) => {
    const list = Array.from(files);
    const room = ATTACH_LIMIT - pendingRef.current.length;
    if (list.length > room) setNotice(`You can attach up to ${ATTACH_LIMIT} files at once`);
    const taken = list.slice(0, Math.max(0, room));
    let usedBytes = pendingRef.current
      .filter((p) => !p.failed && !isImageType(p.mime))
      .reduce((sum, p) => sum + p.size, 0);
    let hitTotalCap = false;
    const fresh = taken.map((file) => {
      const key = `${Date.now()}-${Math.random()}`;
      const big = file.size > ATTACH_MAX_BYTES;
      const isImage = isImageType(file.type);
      const overTotal = !big && !isImage && usedBytes + file.size > ATTACH_MAX_TOTAL_BYTES;
      if (!big && !isImage && !overTotal) usedBytes += file.size;
      if (overTotal) hitTotalCap = true;
      const failed = big || overTotal;
      const visual = !failed && (isImage || file.type.startsWith("video/"));
      sources.current.set(key, file);
      return {
        key,
        name: file.name || "pasted image",
        mime: file.type,
        size: file.size,
        preview: visual ? URL.createObjectURL(file) : null,
        attachment: null,
        progress: 0,
        failed,
        error: big ? "Over 10 MB" : overTotal ? "Over 24 MB total" : null,
      };
    });
    if (hitTotalCap) setNotice("Non-image attachments are limited to 24 MB total per message");
    if (!fresh.length) return;
    pendingRef.current = [...pendingRef.current, ...fresh];
    setPending(pendingRef.current);
    fresh.forEach((p) => !p.failed && start(p.key, sources.current.get(p.key) as File));
  };
  const retry = (key: string) => {
    const file = sources.current.get(key);
    if (!file || file.size > ATTACH_MAX_BYTES) return;
    if (!isImageType(file.type)) {
      const usedBytes = pendingRef.current
        .filter((p) => p.key !== key && !p.failed && !isImageType(p.mime))
        .reduce((sum, p) => sum + p.size, 0);
      if (usedBytes + file.size > ATTACH_MAX_TOTAL_BYTES) {
        setNotice("Non-image attachments are limited to 24 MB total per message");
        patch(key, { failed: true, error: "Over 24 MB total" });
        return;
      }
    }
    patch(key, { failed: false, error: null, progress: 0 });
    start(key, file);
  };
  const forget = (p: Pending, discard = false) => {
    aborts.current.get(p.key)?.abort();
    aborts.current.delete(p.key);
    sources.current.delete(p.key);
    if (!p.preview) return;
    const preview = p.preview;
    const kept = p.attachment ? isLocalMedia(p.attachment.id, preview) : false;
    if (kept && !discard) return;
    window.setTimeout(() => (kept && p.attachment ? dropLocalMedia(p.attachment.id) : URL.revokeObjectURL(preview)), 400);
  };
  const remove = (key: string) =>
    setPending((p) => {
      const gone = p.find((x) => x.key === key);
      if (gone) forget(gone, true);
      return p.filter((x) => x.key !== key);
    });
  const clear = () =>
    setPending((p) => {
      p.forEach((x) => forget(x));
      return [];
    });
  const ready = pending.filter((p) => p.attachment).map((p) => (p.attachment as Attachment).id);
  const uploading = pending.some((p) => !p.attachment && !p.failed);
  const dropProps = {
    onPaste: (e: React.ClipboardEvent) => {
      const direct = Array.from(e.clipboardData.files);
      const files = direct.length
        ? direct
        : Array.from(e.clipboardData.items ?? [])
            .filter((item) => item.kind === "file")
            .map((item) => item.getAsFile())
            .filter((file): file is File => file !== null);
      if (files.length) {
        e.preventDefault();
        add(files);
      }
    },
    onDragEnter: (e: React.DragEvent) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      depth.current += 1;
      setDragging(true);
    },
    onDragLeave: (e: React.DragEvent) => {
      if (!hasFiles(e)) return;
      depth.current = Math.max(0, depth.current - 1);
      if (!depth.current) setDragging(false);
    },
    onDragOver: (e: React.DragEvent) => {
      if (hasFiles(e)) {
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
      }
    },
    onDrop: (e: React.DragEvent) => {
      depth.current = 0;
      setDragging(false);
      const files = Array.from(e.dataTransfer.files);
      if (files.length) {
        e.preventDefault();
        add(files);
      }
    },
  };
  return { pending, add, remove, retry, clear, ready, uploading, dragging, notice, dropProps };
}

const ATTACH_ROW = "relative z-1 flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left outline-hidden focus-visible:bg-w-sand";

const STOP_ARM_MS = 400;

export function SendButton({
  disabled,
  label = "Send",
  busy,
  empty = false,
  replying = false,
  stopping = false,
  onStop,
}: {
  disabled?: boolean;
  label?: string;
  busy?: boolean;
  empty?: boolean;
  replying?: boolean;
  stopping?: boolean;
  onStop?: () => void;
}) {
  const reduced = useReducedMotion();
  const live = !!onStop && (replying || stopping);
  const mode = live && (stopping || (empty && !busy)) ? "stop" : live ? "queue" : "send";
  const armedAt = useRef(0);
  useEffect(() => {
    if (mode === "stop") armedAt.current = performance.now() + STOP_ARM_MS;
  }, [mode]);
  const stop = mode === "stop";
  const status = label === "Reply" ? "Replying" : label === "Answer" ? "Answering" : label === "Ask" ? "Asking" : "Sending";
  const Icon = stop ? Stop : mode === "queue" ? ListPlus : ArrowUp;
  return (
    <button
      type={stop ? "button" : "submit"}
      disabled={stop ? stopping : disabled}
      onClick={
        stop
          ? (e) => {
              e.preventDefault();
              if (performance.now() >= armedAt.current) onStop?.();
            }
          : undefined
      }
      aria-label={stop ? (stopping ? "Stopping the reply" : "Stop the reply") : busy ? status : mode === "queue" ? "Send after this reply" : label}
      aria-busy={busy || stopping || undefined}
      title={stop ? "Stop the reply (Esc)" : mode === "queue" ? "Send after this reply" : label}
      className={cn(
        CHUNKY,
        "grid size-7 shrink-0 place-items-center overflow-hidden touch:size-9",
        stop ? "bg-w-stop text-w-onstop hover:bg-w-stop-hover" : "bg-w-action text-w-onaction hover:bg-w-action-hover",
      )}
    >
      <AnimatePresence initial={false}>
        <motion.span key={mode} {...(reduced ? SWAP_MOTION : SLOT_ICON_MOTION)} className="[grid-area:1/1]">
          <Icon size={stop ? 13 : 15} weight={stop ? "fill" : "bold"} />
        </motion.span>
      </AnimatePresence>
    </button>
  );
}

export function AttachButton({ onFiles }: { onFiles: (files: File[]) => void }) {
  const files = useRef<HTMLInputElement>(null);
  const media = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const pick = (input: HTMLInputElement | null) => {
    setOpen(false);
    window.setTimeout(() => input?.click(), 0);
  };
  const take = (e: React.ChangeEvent<HTMLInputElement>) => {
    onFiles(Array.from(e.target.files ?? []));
    e.target.value = "";
  };
  return (
    <>
      <input ref={files} type="file" multiple className="hidden" onChange={take} />
      <input ref={media} type="file" multiple accept="image/*,video/*" className="hidden" onChange={take} />
      <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
        <PopoverPrimitive.Trigger asChild>
          <button type="button" aria-label="Add files" title={open ? undefined : "Add images or files"} className={cn("group/attach grid size-7 shrink-0 place-items-center rounded-lg text-w-text2 outline-hidden transition-colors duration-150 hover:bg-w-sand hover:text-w-strong data-[state=open]:bg-w-sand data-[state=open]:text-w-strong touch:size-9", FOCUS)}>
            <Plus size={15} weight="bold" className="transition-transform duration-200 ease-w-out group-data-[state=open]/attach:rotate-45 motion-reduce:transition-none" />
          </button>
        </PopoverPrimitive.Trigger>
        <PopoverPrimitive.Portal>
          <PopoverPrimitive.Content
            side="top"
            align="start"
            sideOffset={8}
            collisionPadding={12}
            role="menu"
            aria-label="Add to message"
            onOpenAutoFocus={(e) => {
              e.preventDefault();
              (e.currentTarget as HTMLElement).querySelector<HTMLElement>("[role=menuitem]")?.focus();
            }}
            onKeyDown={(e) => {
              if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
              e.preventDefault();
              const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("[role=menuitem]"));
              const at = items.indexOf(document.activeElement as HTMLElement);
              items[(at + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
            }}
            className={cn(MENU, "relative w-[min(18rem,calc(100vw-1.5rem))] p-1 outline-hidden")}
          >
            <Glide hover="[role=menuitem]" className="rounded-lg bg-w-sand" />
            <button type="button" role="menuitem" onClick={() => pick(media.current)} className={ATTACH_ROW}>
              <span className="grid size-8 shrink-0 place-items-center rounded-md border border-w-line2 bg-w-mint text-w-strong">
                <ImageSquare size={17} weight="duotone" />
              </span>
              <span className="min-w-0">
                <span className="block text-w-sm font-semibold text-w-strong">Photos and videos</span>
                <span className="block text-w-xs text-w-muted">Pictures, screenshots and clips</span>
              </span>
            </button>
            <button type="button" role="menuitem" onClick={() => pick(files.current)} className={ATTACH_ROW}>
              <span className="grid size-8 shrink-0 place-items-center rounded-md border border-w-line2 bg-w-aqua text-w-strong">
                <FileArrowUp size={17} weight="duotone" />
              </span>
              <span className="min-w-0">
                <span className="block text-w-sm font-semibold text-w-strong">Upload a file</span>
                <span className="block text-w-xs text-w-muted">Docs, logs, PDFs and more</span>
              </span>
            </button>
            <div aria-hidden className="mx-1 my-1 h-px bg-w-line" />
            <p className="flex items-center gap-1 whitespace-nowrap px-2.5 pb-1 text-w-2xs text-w-muted">
              Drop or paste <Keycap size="sm">⌘</Keycap>
              <Keycap size="sm">V</Keycap>
              <span className="ml-auto truncate pl-2 text-w-faint">10 MB each</span>
            </p>
          </PopoverPrimitive.Content>
        </PopoverPrimitive.Portal>
      </PopoverPrimitive.Root>
    </>
  );
}

export function DropHint({ show }: { show: boolean }) {
  return (
    <AnimatePresence>
      {show && (
        <motion.div
          key="drop"
          aria-hidden
          initial={{ opacity: 0, transform: "scale(0.985)" }}
          animate={{ opacity: 1, transform: "scale(1)", transition: { type: "spring", bounce: 0, visualDuration: 0.2 } }}
          exit={{ opacity: 0, transition: { duration: 0.12, ease: EASE_SNAP } }}
          className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center gap-3 rounded-[inherit] border-2 border-dashed border-w-ink bg-w-paper/95 px-4"
        >
          <span className="grid size-10 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-teal text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))] motion-safe:animate-w-rise">
            <UploadSimple size={18} weight="bold" />
          </span>
          <span className="min-w-0">
            <span className="block text-w-sm font-semibold text-w-strong">Drop to attach</span>
            <span className="block text-w-xs text-w-muted">{`Images and files, up to ${ATTACH_LIMIT} (10 MB each, 24 MB total)`}</span>
          </span>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function ProgressRing({ value }: { value: number }) {
  const r = 13;
  const length = 2 * Math.PI * r;
  return (
    <svg viewBox="0 0 32 32" className="size-8 -rotate-90" aria-hidden>
      <circle cx="16" cy="16" r={r} fill="none" strokeWidth="3" className="stroke-white/30" />
      <circle cx="16" cy="16" r={r} fill="none" strokeWidth="3" strokeLinecap="round" strokeDasharray={length} strokeDashoffset={length * (1 - Math.max(0.04, value))} className="stroke-white transition-[stroke-dashoffset] duration-200 ease-w-out" />
    </svg>
  );
}

const TILE_MOTION = {
  initial: { opacity: 0, scale: 0.85 },
  animate: { opacity: 1, scale: 1, transition: { type: "spring" as const, bounce: 0.15, visualDuration: 0.26 } },
  exit: { opacity: 0, scale: 0.85, transition: { duration: 0.14, ease: EASE_SNAP } },
};

function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 && name.length - dot <= 6 ? name.slice(dot + 1).toUpperCase() : "FILE";
}

function PendingTile({ p, onRemove, onRetry, onOpen }: { p: Pending; onRemove: () => void; onRetry?: () => void; onOpen?: () => void }) {
  const busy = !p.attachment && !p.failed;
  const done = !!p.attachment;
  const canRetry = p.failed && p.error !== "Over 10 MB" && p.error !== "Over 24 MB total" && onRetry;
  const label = p.failed ? `${p.name}, ${p.error ?? "upload failed"}` : busy ? `${p.name}, uploading ${Math.round(p.progress * 100)}%` : `${p.name}, ready`;
  const close = (
    <button
      type="button"
      aria-label={busy ? `Cancel upload of ${p.name}` : `Remove ${p.name}`}
      title={busy ? "Cancel upload" : "Remove"}
      onClick={onRemove}
      className="absolute -right-2 -top-2 z-10 grid size-5 place-items-center rounded-full border border-w-line2 bg-w-field text-w-text shadow-[0_1px_2px_rgb(var(--w-ink)/0.18)] transition-[transform,translate,scale,rotate,background-color] duration-150 ease-w-press hover:scale-110 hover:bg-w-sand active:scale-95 motion-reduce:transform-none"
    >
      <X size={10} weight="bold" />
    </button>
  );
  if (p.preview) {
    return (
      <span role="group" aria-label={label} title={p.error ?? p.name} className="relative block">
        <span className={cn("relative flex max-h-16 min-h-8 min-w-10 max-w-56 items-center justify-center overflow-hidden rounded-lg border", p.mime.startsWith("video/") ? "bg-w-ink" : "bg-w-card", p.failed ? "border-w-danger" : "border-w-line2")}>
          {p.mime.startsWith("video/") ? (
            <PreviewVideo src={p.preview} className="block max-h-16 w-auto max-w-full object-contain" />
          ) : (
            <img src={p.preview} alt="" className="block max-h-16 w-auto max-w-full object-contain" />
          )}
          {onOpen && <button type="button" data-media-origin onClick={onOpen} aria-label={`View ${p.name}`} title="View full screen" className="absolute inset-0 cursor-zoom-in rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-w-teal" />}
          <span className={cn("pointer-events-none absolute inset-0 grid place-items-center bg-w-ink/45 transition-opacity duration-300 ease-w-out", busy ? "opacity-100" : "opacity-0")}>
            <ProgressRing value={p.progress} />
          </span>
          {p.failed && (
            <span className="absolute inset-0 grid place-items-center bg-w-danger/55 motion-safe:animate-w-fade">
              {canRetry ? (
                <button type="button" onClick={onRetry} aria-label={`Retry ${p.name}`} title="Retry" className="grid size-8 place-items-center rounded-lg border border-w-line2 bg-w-field text-w-strong transition-transform duration-150 ease-w-press hover:scale-105 active:scale-95">
                  <ArrowClockwise size={14} weight="bold" />
                </button>
              ) : (
                <span className="rounded-md bg-w-field px-1 text-w-3xs font-bold text-w-danger">10 MB+</span>
              )}
            </span>
          )}
          {done && (
            <motion.span initial={{ opacity: 0, scale: 0.6 }} animate={{ opacity: [0, 1, 1, 0], scale: [0.6, 1, 1, 0.9], transition: { duration: 1.1, times: [0, 0.2, 0.75, 1] } }} className="absolute bottom-1 right-1 grid size-4 place-items-center rounded-full bg-w-teal text-w-strong" aria-hidden>
              <Check size={9} weight="bold" />
            </motion.span>
          )}
        </span>
        {close}
      </span>
    );
  }
  return (
    <span role="group" aria-label={label} title={p.error ?? p.name} className="relative block">
      <span className={cn("relative flex h-14 w-56 items-center gap-2.5 overflow-hidden rounded-lg border bg-w-field px-2.5 shadow-[0_1px_0_rgb(var(--w-line2)/0.75)]", p.failed ? "border-w-danger" : "border-w-line2")}>
        <span className={cn("grid size-9 shrink-0 place-items-center rounded-md border text-w-3xs font-bold", p.failed ? "border-w-danger/50 bg-w-rose text-w-danger" : "border-w-line2 bg-w-sand text-w-text2")}>{extensionOf(p.name)}</span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-w-xs font-semibold text-w-strong">{p.name}</span>
          <span className={cn("block truncate text-w-2xs tabular-nums", p.failed ? "text-w-danger" : "text-w-muted")}>
            {p.failed ? p.error : busy ? `${Math.round(p.progress * 100)}% of ${fileSize(p.size)}` : fileSize(p.size)}
          </span>
        </span>
        {canRetry && (
          <button type="button" onClick={onRetry} aria-label={`Retry ${p.name}`} title="Retry" className="grid size-7 shrink-0 place-items-center rounded-md text-w-text2 transition-colors hover:bg-w-sand hover:text-w-strong">
            <ArrowClockwise size={14} weight="bold" />
          </button>
        )}
        <span aria-hidden className={cn("absolute inset-x-0 bottom-0 h-0.5 origin-left bg-w-teal transition-[transform,translate,scale,rotate,opacity] duration-200 ease-w-out", busy ? "opacity-100" : "opacity-0")} style={{ transform: `scaleX(${Math.max(0.03, p.progress)})` }} />
      </span>
      {close}
    </span>
  );
}

const STRIP_SPRING = { type: "spring" as const, bounce: 0, visualDuration: 0.28 };

export function PendingStrip({ pending, onRemove, onRetry, notice }: { pending: Pending[]; onRemove: (key: string) => void; onRetry?: (key: string) => void; notice?: string | null }) {
  const open = pending.length > 0 || !!notice;
  const body = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(0);
  const [viewing, setViewing] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = body.current;
    if (!el) return;
    const measure = () => setHeight(el.offsetHeight);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const media = pending.flatMap((p) => (p.preview ? [{ key: p.key, item: { id: p.key, mime: p.mime, name: p.name, url: p.preview } as Attachment }] : []));
  const shown = viewing !== null && viewing < media.length ? viewing : null;
  return (
    <>
      <motion.div
        initial={false}
        animate={{ height: open ? height : 0, opacity: open ? 1 : 0 }}
        transition={{ height: STRIP_SPRING, opacity: open ? { duration: 0.18, ease: "linear" } : { duration: 0.2, delay: 0.06, ease: "linear" } }}
        aria-hidden={!open}
        className="overflow-hidden"
      >
        <div ref={body}>
          <div className={cn("flex flex-wrap items-center gap-2.5 px-3", open && "pb-0.5 pt-3.5")}>
            <AnimatePresence initial={false} mode="popLayout">
              {pending.map((p) => {
                const at = media.findIndex((m) => m.key === p.key);
                return (
                  <motion.span key={p.key} layout="position" {...TILE_MOTION} className="block">
                    <PendingTile p={p} onRemove={() => onRemove(p.key)} onRetry={onRetry ? () => onRetry(p.key) : undefined} onOpen={at >= 0 ? () => setViewing(at) : undefined} />
                  </motion.span>
                );
              })}
            </AnimatePresence>
          </div>
          <AnimatePresence initial={false}>
            {notice && (
              <motion.p key={notice} role="status" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} className="px-3 pt-1.5 text-w-xs text-w-warn">
                {notice}
              </motion.p>
            )}
          </AnimatePresence>
        </div>
      </motion.div>
      <AnimatePresence>{shown !== null && <Lightbox key="pending" items={media.map((m) => m.item)} start={shown} onClose={() => setViewing(null)} />}</AnimatePresence>
    </>
  );
}

export function useTurnOptions(agent: WorldAgent) {
  const key = `world.turn.${agent.id}`;
  const [options, setOptions] = useState<TurnOptions>({});
  useEffect(() => {
    try {
      const raw = window.localStorage.getItem(key);
      setOptions(raw ? (JSON.parse(raw) as TurnOptions) : {});
    } catch {
      setOptions({});
    }
  }, [key]);
  const update = (patch: TurnOptions) =>
    setOptions((cur) => {
      const next = { ...cur, ...patch };
      try {
        window.localStorage.setItem(key, JSON.stringify(next));
      } catch {}
      return next;
    });
  const { backends } = useBackendCatalog();
  const { levels: allowedEfforts } = useAgentEfforts(agent.id, agent.cli, options.model || agent.model, backends);
  const validEffort = options.effort && allowedEfforts.includes(options.effort) ? options.effort : undefined;
  const effective: TurnOptions | undefined =
    options.model || validEffort || options.fast
      ? { model: options.model || undefined, effort: validEffort, fast: Boolean(options.fast) }
      : undefined;
  return { options: validEffort === options.effort ? options : { ...options, effort: "" }, update, effective };
}

export function useComposerFocus(boxRef: RefObject<HTMLElement | null>) {
  const [focused, setFocused] = useState(false);

  const onFocusCapture = useCallback(() => {
    setFocused(true);
  }, []);

  const onPointerDownCapture = useCallback(() => {
    setFocused(true);
  }, []);

  useEffect(() => {
    if (!focused) return;
    let raf = 0;
    const isInside = (node: EventTarget | null) => {
      if (!(node instanceof Node)) return false;
      const box = boxRef.current;
      if (box?.contains(node)) return true;
      if (node instanceof Element && node.closest("[data-radix-popper-content-wrapper], [role='listbox'], [cmdk-root]")) return true;
      return false;
    };
    const hasOpenMenu = () => Boolean(boxRef.current?.querySelector('[aria-expanded="true"], [data-state="open"]'));
    const checkLeave = () => {
      raf = 0;
      if (!boxRef.current) {
        setFocused(false);
        return;
      }
      if (hasOpenMenu() || isInside(document.activeElement)) return;
      setFocused(false);
    };
    const onPointerDown = (e: PointerEvent) => {
      if (isInside(e.target)) return;
      if (hasOpenMenu()) {
        window.cancelAnimationFrame(raf);
        raf = window.requestAnimationFrame(checkLeave);
        return;
      }
      setFocused(false);
    };
    const onFocusIn = (e: FocusEvent) => {
      if (isInside(e.target) || hasOpenMenu()) return;
      setFocused(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("focusin", onFocusIn, true);
    return () => {
      window.cancelAnimationFrame(raf);
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("focusin", onFocusIn, true);
    };
  }, [focused, boxRef]);

  return { focused, onFocusCapture, onPointerDownCapture };
}

export function TurnControls({
  agent,
  options,
  onChange,
  onAgentUpdated,
  compact = false,
}: {
  agent: WorldAgent;
  options: TurnOptions;
  onChange: (patch: TurnOptions) => void;
  onAgentUpdated?: (agent: WorldAgent) => void;
  compact?: boolean;
}) {
  const { backends, loading: backendsLoading } = useBackendCatalog();
  const [switching, setSwitching] = useState(false);
  const [switchError, setSwitchError] = useState("");
  const targetCli = agent.pending_switch?.cli ?? agent.cli;
  const { models: ompModels, loading: ompLoading } = useOmpAgentModels(agent.id, agent.cli);
  const models = cliModelsFor(agent.cli, backends, ompModels);
  const { levels: effortLevels } = useAgentEfforts(agent.id, agent.cli, options.model || agent.model, backends);
  const fastable = agent.cli === "claude" || agent.cli === "codex";
  const switchCli = async (cli: string) => {
    if (cli === targetCli || !onAgentUpdated) return;
    setSwitching(true);
    setSwitchError("");
    try {
      const updated = await worldApi.update(agent.id, { cli, model: cli === agent.cli ? agent.model : backends[cli]?.default_model ?? backends[cli]?.models[0] ?? "" });
      onChange({ model: "", effort: "", fast: false });
      onAgentUpdated(updated);
    } catch (error) {
      setSwitchError(error instanceof WorldApiError && error.message ? error.message : "Could not switch the CLI.");
    } finally {
      setSwitching(false);
    }
  };
  return (
    <div className="flex flex-nowrap items-center gap-0.5 overflow-x-auto border-b border-w-line bg-w-sand/25 px-1.5 py-1 text-w-xs text-w-muted scrollbar-none [&::-webkit-scrollbar]:hidden *:shrink-0 @[24rem]/composer:gap-1 @[28rem]/composer:gap-1.5 @2xl/composer:flex-wrap @2xl/composer:overflow-visible">
      {onAgentUpdated && (
        <span className="flex" title="Switching CLI moves memory to a new session">
          <CliPicker
            size="sm"
            ariaLabel="Coding CLI"
            className={cn("h-7! w-auto whitespace-nowrap rounded-md! border-0! bg-transparent! px-2! shadow-none! hover:bg-w-sand!", compact ? "max-w-38 @md/composer:max-w-50" : "max-w-44 sm:max-w-56")}
            labelClassName="hidden @[34rem]/composer:inline"
            value={targetCli}
            disabled={switching}
            loading={backendsLoading}
            currentCli={agent.cli}
            pendingCli={targetCli !== agent.cli ? targetCli : undefined}
            onChange={(v) => void switchCli(v)}
          />
        </span>
      )}
      <div className="flex min-w-0 max-w-full shrink">
        <ModelPicker
          size="sm"
          menuWidth="menu"
          cli={agent.cli}
          ariaLabel="Model for this message"
          mark={!onAgentUpdated}
          className={cn("h-7! w-auto whitespace-nowrap rounded-md! border-0! bg-transparent! px-2! shadow-none! hover:bg-w-sand!", compact ? "max-w-32 @[24rem]/composer:max-w-40 @[28rem]/composer:max-w-48" : "max-w-36 @[24rem]/composer:max-w-44 @2xl/composer:max-w-56")}
          value={options.model ?? ""}
          onChange={(v) => onChange({ model: v === agent.model ? "" : v })}
          placeholder={modelName(agent.model)}
          placeholderIsValue
          options={models}
          loading={backendsLoading || ompLoading}
          defaultModel={backends[agent.cli]?.default_model}
          usualModel={agent.model}
          labels={backends[agent.cli]?.labels}
        />
      </div>
      <EffortControl
        cli={agent.cli}
        levels={effortLevels}
        defaultEffort={agent.reasoning_effort}
        value={options.effort ?? ""}
        onChange={(v) => onChange({ effort: v })}
        className="[&_button]:h-7! [&_button]:border-0! [&_button]:bg-transparent! [&_button]:shadow-none! [&_button]:hover:bg-w-sand!"
      />
      <AnimatePresence initial={false}>
        {fastable && (
          <motion.span key="fast-toggle" {...chipMotion} className="inline-flex">
            <FastToggle checked={Boolean(options.fast)} onChange={(next) => onChange({ fast: next })} className="h-7! w-8 justify-center border-0! bg-transparent! px-0 shadow-none! hover:bg-w-sand! @[34rem]/composer:w-auto @[34rem]/composer:px-2.5" labelClassName="hidden @[34rem]/composer:inline" />
          </motion.span>
        )}
      </AnimatePresence>
      <ResetOverridesButton
        visible={Boolean(options.model || options.effort || options.fast)}
        onClick={() => onChange({ model: "", effort: "", fast: false })}
        label="Reset message options"
        className="h-7! w-7! border-0! bg-transparent! shadow-none!"
      />
      {switchError && <p role="alert" className="w-full basis-full text-w-xs text-w-danger">{switchError}</p>}
    </div>
  );
}

export type AsideChoice = { cli?: string; model?: string; effort?: string };

export function useAsideChoice(agent: WorldAgent | null) {
  const key = agent ? `world.aside.${agent.id}` : null;
  const [choice, setChoice] = useState<AsideChoice>({});
  useEffect(() => {
    if (!key) {
      setChoice({});
      return;
    }
    try {
      const raw = window.localStorage.getItem(key);
      setChoice(raw ? (JSON.parse(raw) as AsideChoice) : {});
    } catch {
      setChoice({});
    }
  }, [key]);
  const update = (next: AsideChoice) => {
    setChoice(next);
    if (!key) return;
    try {
      window.localStorage.setItem(key, JSON.stringify(next));
    } catch {}
  };
  const effective: AsideChoice | undefined =
    agent && (choice.model || choice.effort || (choice.cli && choice.cli !== agent.cli)) ? choice : undefined;
  return { choice, update, effective };
}

export function AsideControls({ agent, choice, onChange }: { agent: WorldAgent; choice: AsideChoice; onChange: (next: AsideChoice) => void }) {
  const { backends, loading } = useBackendCatalog();
  const cli = choice.cli || agent.cli;
  const own = cli === agent.cli;
  const models = cliModelsFor(cli, backends);
  const asideModel = choice.model || (own ? agent.model : backends[cli]?.default_model);
  const { levels: effortLevels } = useAgentEfforts(agent.id, cli, asideModel, backends);
  return (
    <div className="flex flex-nowrap items-center gap-0.5 overflow-x-auto border-b border-w-line bg-w-sand/25 px-1.5 py-1 text-w-xs text-w-muted scrollbar-none [&::-webkit-scrollbar]:hidden *:shrink-0 @[24rem]/composer:gap-1 @[28rem]/composer:gap-1.5 @2xl/composer:flex-wrap @2xl/composer:overflow-visible">
      <span className="flex" title="Another CLI starts from notes, not full memory">
        <CliPicker
          size="sm"
          ariaLabel="CLI for this aside"
          className="h-7! w-auto max-w-44 whitespace-nowrap rounded-md! border-0! bg-transparent! px-2! shadow-none! hover:bg-w-sand! sm:max-w-56"
          labelClassName="hidden @[34rem]/composer:inline"
          value={cli}
          loading={loading}
          currentCli={agent.cli}
          onChange={(v) => onChange({ cli: v === agent.cli ? undefined : v, model: v === agent.cli ? undefined : backends[v]?.default_model || backends[v]?.models[0], effort: undefined })}
        />
      </span>
      <div className="flex min-w-0 max-w-full shrink">
        <ModelPicker
          size="sm"
          menuWidth="menu"
          cli={cli}
          ariaLabel="Model for this aside"
          mark={false}
          className="h-7! w-auto max-w-36 whitespace-nowrap rounded-md! border-0! bg-transparent! px-2! shadow-none! hover:bg-w-sand! @[24rem]/composer:max-w-44 @2xl/composer:max-w-56"
          value={choice.model ?? ""}
          onChange={(v) => onChange({ ...choice, model: own && v === agent.model ? undefined : v || undefined })}
          placeholder={own ? modelName(agent.model) : "Pick a model"}
          options={models}
          loading={loading}
          defaultModel={backends[cli]?.default_model}
          usualModel={own ? agent.model : undefined}
          labels={backends[cli]?.labels}
        />
      </div>
      <EffortControl
        cli={cli}
        levels={effortLevels}
        defaultEffort={own ? agent.reasoning_effort : null}
        value={choice.effort ?? ""}
        onChange={(v) => onChange({ ...choice, effort: v || undefined })}
        className="[&_button]:h-7! [&_button]:border-0! [&_button]:bg-transparent! [&_button]:shadow-none! [&_button]:hover:bg-w-sand!"
      />
      <span className="hidden @2xl/composer:inline">{own ? "Same memory, pick a smaller model for a quicker answer." : "Fresh mind with their notes, no full memory."}</span>
      <ResetOverridesButton
        visible={Boolean(choice.cli || choice.model || choice.effort)}
        onClick={() => onChange({})}
        label="Reset aside options"
        className="h-7! w-7! border-0! bg-transparent! shadow-none!"
      />
    </div>
  );
}
