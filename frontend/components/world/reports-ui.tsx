"use client";

import { ErrorState, InlineError } from "./error-ui";
import { quoteProps } from "./quote";
import { SOLO } from "@/lib/edition";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { createPortal } from "react-dom";
import { qk } from "@/lib/query-keys";
import {
  getWorldScopeTag,
  seedReportDetailCache,
  useWorldPrefetchers,
  useWorldScopeTag,
} from "@/lib/world-queries";
import { applyLatest, latestOnly } from "@/lib/latest";
import { guardedDetailLoader, mergeReportCandidates, type NavigationRequest } from "@/lib/exact-world-navigation";
import { navigationDetails } from "@/lib/navigation-details";
import { ArrowsOut, ArrowCounterClockwise, ArrowRight, SquaresFour, Student, GraduationCap, ArrowLeft, CaretDown, CaretRight, Check, ClockCounterClockwise, FileText, Folder, FolderOpen, Globe, Link as LinkIcon, ListBullets, Lock, Code, Copy, DownloadSimple, PencilSimple, Plus, Trash, Clock, Files, FolderSimple, Hash, Notebook, PushPinSimple, UserCircle, UsersThree, type Icon as PhosphorIcon, Phone } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { useTabTitle } from "./tab-title";
import { WelcomeFrame } from "./welcome-guide";
import { isWelcomePage } from "@/lib/welcome";
import { WindowHeader, EmptyStage, EmptyState, GHOST_ICON_BTN, ListEmpty, SidebarEdgeToggle } from "./settings-shell";
import { CollapsibleContent } from "./controls";
import { AgentFace } from "./channel-ui";
import { KeyHints, isMac } from "./keycap";
import { worldUrl } from "./message-links";
import { workspaceHref } from "@/lib/feature-links";
import { worldApi, type WorldAgent } from "@/lib/world";
import {
  folderParts,
  headingsOf,
  isHtmlPage,
  pageFrameSrc,
  REPORTS_STALE,
  reportsApi,
  reportCollection,
  secureRequestId,
  wikify,
  ReportError,
  StaleReport,
  type Report,
  type ReportBrief,
  type ReportCollection,
  type ReportDetail,
  type ReportListFilter,
  type Revision,
  type RevisionBrief,
} from "@/lib/reports";
import { RichText, useAgentHandles } from "./chat-kit";
import { RunCommandContext, useRunCommand } from "./run-command";
import { LocalPathContext } from "./local-path";
import { UiCard } from "./lazy";
import { PageFrame } from "./page-frame";
import { PageShare } from "./page-share";
import { FilterField } from "./filter-field";
import { RelativeTime } from "./relative-time";
import { ScopeToggle, setEveryone, useEveryone } from "./scope";
import { BAR_SEARCH, BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, CHUNKY, COUNT, EASE, FOCUS, ICON_BTN, LIFT, NAV_GLIDE, NAV_ITEM, NAV_OFF, NAV_ON, NAV_PILL, PILL_INFO, PILL_NEUTRAL, SIDEBAR, WINDOW, VIEW_BAR, SIDEBAR_BAR } from "./styles";
import Glide from "./glide";
import { Shimmer } from "./work-ui";
import { scrollWithin } from "@/lib/scroll";
import { escapeTaken, takeEscape } from "@/lib/escape";
import dynamic from "next/dynamic";
import { focusPointAt, type FocusPoint } from "@/lib/caret";
import { downloadText, fileSlug, useCopy } from "@/lib/copy";
import { PaneResizer, usePaneWidth } from "./pane-resizer";
import { companionSourceProps, openCompanionSource, opensInNewTab } from "./companion-source";
import { AnimatePresence, motion } from "motion/react";
import { EASE_SMOOTH } from "./motion";
import { attemptFromItem, keptInReport, subjectLabel } from "@/lib/practice";
import { openAcademy } from "@/lib/loka";
import { PRACTICE_THIS_HINT, usePracticeThis } from "./practice-this";
import { fixedRefresh, type FixedRefresh } from "@/lib/fixed-refresh";
import { confirmAction } from "./confirm-dialog";
import { ListSkeleton, PageSkeleton, StateReveal, WorkspaceSkeleton } from "./skeleton";

const ReportCanvas = dynamic(() => import("./report-canvas"), {
  ssr: false,
  loading: () => <WorkspaceSkeleton label="Opening the workspace" />,
});

const PracticeView = dynamic(() => import("./practice-view").then((m) => m.PracticeView), {
  ssr: false,
  loading: () => (
    <div className="grid h-full place-items-center text-w-base text-w-muted motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">
      <Shimmer>Opening the practice</Shimmer>
    </div>
  ),
});


const DocEditor = dynamic(() => import("./doc-editor").then((m) => m.DocEditor), {
  ssr: false,
  loading: () => (
    <p className="min-h-[40vh] text-w-sm text-w-muted motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">
      <Shimmer>Opening the editor</Shimmer>
    </p>
  ),
});

type Scope = { kind: "all" } | { kind: "pinned" } | { kind: "shared" } | { kind: "folder"; path: string } | { kind: "tag"; tag: string };
type Mode = "read" | "edit" | "history";
type Draft = { title: string; folder: string; tags: string; body: string };
type SaveState = "idle" | "saving" | "saved" | "failed";
type DraftField = keyof Draft;
type Conflict = { latest: Report; fields: DraftField[] };
type PanelFailure = { kind: "detail"; id: string; message: string } | { kind: "link"; title: string; message: string } | { kind: "workspace"; message: string };

const DRAFT_FIELDS: DraftField[] = ["title", "body", "folder", "tags"];
const FIELD_NAMES: Record<DraftField, string> = { title: "title", body: "text", folder: "folder", tags: "tags" };
const SAVE_TRIES = 3;
const MAX_TAGS = 12;
const WORKSPACE_DETAIL_REFRESH_MS = 90;
const WORKSPACE_LIST_REFRESH_MS = 350;

const words = (text: string) => text.split(/\s+/).filter(Boolean).join(" ");

function normalized(field: DraftField, value: string): string {
  if (field === "title") return words(value.replace(/[[\]|]/g, ""));
  if (field === "folder") return value.split(/[/\\]/).map(words).filter((p) => p && p !== "." && p !== "..").join("/");
  if (field === "tags") {
    const tags = value.split(",").map((t) => words(t.trim().replace(/^#+/, "").toLowerCase()).replace(/ /g, "-").replace(/[^\p{L}\p{N}_/-]/gu, "").slice(0, 40));
    return [...new Set(tags.filter(Boolean))].slice(0, MAX_TAGS).join(", ");
  }
  return value;
}

function rebaseDraft(mine: Draft, base: Draft, theirs: Draft): { draft: Draft; clashes: DraftField[] } {
  const draft = { ...mine };
  const clashes: DraftField[] = [];
  const same = (field: DraftField, a: Draft, b: Draft) => normalized(field, a[field]) === normalized(field, b[field]);
  for (const field of DRAFT_FIELDS) {
    if (same(field, mine, base)) draft[field] = theirs[field];
    else if (!same(field, theirs, base) && !same(field, theirs, mine)) clashes.push(field);
  }
  return { draft, clashes };
}

function fieldList(fields: DraftField[]): string {
  const names = fields.map((f) => FIELD_NAMES[f]);
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}` : names[0] ?? "page";
}

function same(a: Draft, b: Draft): boolean {
  return a.title === b.title && a.body === b.body && a.folder === b.folder && a.tags === b.tags;
}

function draftOf(r: { title: string; folder: string; tags: string[]; body: string }): Draft {
  return { title: r.title, folder: r.folder, tags: r.tags.join(", "), body: r.body };
}

function grow(el: HTMLTextAreaElement | null) {
  if (!el) return;
  el.style.height = "auto";
  el.style.height = `${el.scrollHeight}px`;
}

interface FolderNode {
  name: string;
  path: string;
  count: number;
  children: FolderNode[];
}

const MAX_BYTES = 512 * 1024;
const PROSE = "text-w-md leading-[1.75] text-w-text [&_li]:my-1 [&_p]:my-3 [&_blockquote]:my-4 [&_ul]:my-3 [&_ol]:my-3";
const TOOL_BTN = cn("inline-flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-w-xs font-medium text-w-text2 hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0");
const TOOL_ICON = cn("grid h-8 w-8 shrink-0 place-items-center rounded-md text-w-muted hover:bg-w-sand hover:text-w-strong", FOCUS, "focus-visible:ring-offset-0");
const assumeLinkExists = () => true;

function folderTree(reports: ReportBrief[]): FolderNode[] {
  const root: FolderNode = { name: "", path: "", count: 0, children: [] };
  for (const r of reports) {
    let node = root;
    const parts = folderParts(r.folder);
    parts.forEach((part, i) => {
      const path = parts.slice(0, i + 1).join("/");
      let child = node.children.find((c) => c.path === path);
      if (!child) {
        child = { name: part, path, count: 0, children: [] };
        node.children.push(child);
      }
      child.count += 1;
      node = child;
    });
  }
  const sort = (nodes: FolderNode[]) => {
    nodes.sort((a, b) => a.name.localeCompare(b.name));
    nodes.forEach((n) => sort(n.children));
  };
  sort(root.children);
  return root.children;
}

function inScope(r: ReportBrief, scope: Scope): boolean {
  if (scope.kind === "pinned") return r.pinned;
  if (scope.kind === "shared") return r.shared === true;
  if (scope.kind === "folder") return r.folder === scope.path || r.folder.startsWith(`${scope.path}/`);
  if (scope.kind === "tag") return r.tags.includes(scope.tag);
  return true;
}

function sizeLabel(bytes: number): string {
  return bytes < 1024 ? `${bytes} B` : `${Math.round(bytes / 1024)} KB`;
}

function RecentPicker({ items, agents, workspaces, onPick }: { items: ReportBrief[]; agents: WorldAgent[]; workspaces: boolean; onPick: (id: string) => void }) {
  const recent = [...items].sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at)).slice(0, 4);
  return (
    <div className="w-full max-w-xl">
      <p className="text-w-lg font-semibold text-w-strong">{workspaces ? "Pick up where you left off" : "Pick a page to read"}</p>
      <p className="mt-1 text-w-sm text-w-muted">{workspaces ? "Your most recent workspaces." : "Recently updated, newest first. Search or browse the library for the rest."}</p>
      <ul className="mt-5 space-y-2">
        {recent.map((r) => {
          const agent = r.author_agent_id ? agents.find((a) => a.id === r.author_agent_id) : undefined;
          const excerpt = excerptText(r.excerpt);
          return (
            <li key={r.id}>
              <button
                type="button"
                onClick={() => onPick(r.id)}
                className={cn("group flex w-full items-start gap-3 rounded-lg bg-w-card/60 px-4 py-3 text-left transition-transform duration-150 ease-w-out hover:-translate-y-px hover:bg-w-card hover:shadow-[0_4px_0_rgb(var(--w-ink))] active:translate-y-0.5 active:shadow-none motion-reduce:translate-none", LIFT, FOCUS)}
              >
                <span className="mt-0.5 grid h-9 w-9 shrink-0 place-items-center rounded-lg bg-w-sand text-w-text2">
                  {agent ? <AgentFace agent={agent} size={24} /> : workspaces ? <SquaresFour size={18} weight="duotone" /> : <Notebook size={18} weight="duotone" />}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-baseline gap-2">
                    <span className="min-w-0 flex-1 truncate text-w-base font-semibold text-w-strong">{r.title}</span>
                    <RelativeTime at={r.updated_at} className="shrink-0 text-w-2xs text-w-muted" />
                  </span>
                  {excerpt && <span className="mt-0.5 line-clamp-1 text-w-sm text-w-muted">{excerpt}</span>}
                </span>
                <ArrowRight size={14} weight="bold" className="mt-3 shrink-0 text-w-faint transition-[transform,translate,color] duration-200 ease-w-out group-hover:translate-x-0.5 group-hover:text-w-text motion-reduce:transition-colors motion-reduce:translate-none" />
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function readMinutes(bytes: number): string {
  return `${Math.max(1, Math.round(bytes / 1300))} min read`;
}

function excerptText(text: string): string {
  return text
    .replace(/```[\s\S]*?(```|$)/g, " ")
    .replace(/^#+\s.*$/gm, " ")
    .replace(/^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/gm, " ")
    .replace(/^\s*(-{3,}|\*{3,}|_{3,})\s*$/gm, " ")
    .replace(/^\s*([-*+]|\d+[.)])\s+(\[[ xX]\]\s+)?/gm, "")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, " ")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g, (_, t: string, a?: string) => a ?? t)
    .replace(/^\s*\|.*$/gm, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/\|/g, " ")
    .replace(/[*`>#~]+/g, "")
    .replace(/\s+([.,;:!?])/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
}

function withoutTitle(body: string, title: string): string {
  const match = body.match(/^\s*#\s+(.+?)\s*\n/);
  if (!match || match[1].trim().toLowerCase() !== title.trim().toLowerCase()) return body;
  return body.slice(match[0].length);
}

function asMarkdown(title: string, body: string): string {
  const text = withoutTitle(body, title).replace(/^\s+/, "");
  return `# ${title.trim()}\n\n${text}`.replace(/\s+$/, "") + "\n";
}

function byteLength(text: string): number {
  return new TextEncoder().encode(text).length;
}

function FolderRow({ node, depth, scope, open, onToggle, onPick }: { node: FolderNode; depth: number; scope: Scope; open: Set<string>; onToggle: (path: string) => void; onPick: (path: string) => void }) {
  const expanded = open.has(node.path);
  const active = scope.kind === "folder" && scope.path === node.path;
  return (
    <li>
      <div className={cn("relative flex items-center gap-0.5 rounded-lg pr-2.5 text-w-sm", active ? NAV_ON : NAV_OFF)} style={{ paddingLeft: depth === 0 && !node.children.length ? "0.625rem" : `${0.25 + depth * 0.85}rem` }}>
        <button
          type="button"
          onClick={() => onToggle(node.path)}
          aria-label={expanded ? `Collapse ${node.name}` : `Expand ${node.name}`}
          className={cn("grid h-8 w-5 shrink-0 place-items-center text-w-muted", !node.children.length && (depth === 0 ? "hidden" : "invisible"))}
        >
          <CaretRight size={11} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", expanded && "rotate-90")} />
        </button>
        <button type="button" onClick={() => onPick(node.path)} className="flex h-8 min-w-0 flex-1 items-center gap-2 text-left">
          {expanded || active ? <FolderOpen size={16} weight={active ? "fill" : "regular"} className={cn("shrink-0", active ? "text-w-link" : "text-w-muted")} /> : <Folder size={16} className="shrink-0 text-w-muted" />}
          <span className="min-w-0 flex-1 truncate">{node.name}</span>
          <span className="text-w-2xs font-normal tabular-nums text-w-muted">{node.count}</span>
        </button>
      </div>
      <CollapsibleContent open={expanded && node.children.length > 0}>
        <ul className="mt-0.5 space-y-0.5">
          {node.children.map((c) => (
            <FolderRow key={c.path} node={c} depth={depth + 1} scope={scope} open={open} onToggle={onToggle} onPick={onPick} />
          ))}
        </ul>
      </CollapsibleContent>
    </li>
  );
}

function ScopeButton({ active, onClick, icon: ScopeIcon, label, count }: { active: boolean; onClick: () => void; icon: PhosphorIcon; label: string; count: number }) {
  return (
    <button type="button" onClick={onClick} aria-current={active ? "page" : undefined} className={cn(NAV_ITEM, "@max-2xl/lib:h-8 @max-2xl/lib:w-auto @max-2xl/lib:max-w-full @max-2xl/lib:gap-2 @max-2xl/lib:py-0", active ? NAV_ON : NAV_OFF)}>
      <ScopeIcon size={16} weight={active ? "fill" : "regular"} className={cn("shrink-0", active ? "text-w-link" : "text-w-muted")} />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      <span className="text-w-2xs font-normal tabular-nums text-w-muted @max-2xl/lib:pl-1">{count}</span>
    </button>
  );
}

function SideHeading({ children }: { children: ReactNode }) {
  return <h3 className="mb-1.5 mt-5 px-2.5 text-w-xs font-medium text-w-muted">{children}</h3>;
}

function Property({ icon: PropIcon, label, children }: { icon: PhosphorIcon; label: string; children: ReactNode }) {
  return (
    <>
      <dt className="flex items-center gap-2 py-1.5 text-w-sm text-w-muted">
        <PropIcon size={15} className="shrink-0" />
        {label}
      </dt>
      <dd className="flex min-w-0 flex-wrap items-center gap-1.5 py-1.5 text-w-sm text-w-text">{children}</dd>
    </>
  );
}

function LinkList({ title, items, onOpen }: { title: string; items: ReportBrief[]; onOpen: (report: ReportBrief) => void }) {
  if (!items.length) return null;
  return (
    <div className="mt-6 first:mt-0">
      <h3 className="mb-1.5 text-w-xs font-medium text-w-muted">{title}</h3>
      <ul className="space-y-0.5">
        {items.map((r) => (
          <li key={r.id}>
            <button type="button" onClick={() => onOpen(r)} className="group flex w-full items-start gap-2 rounded-lg px-2 py-1.5 text-left hover:bg-w-sand/70">
              {r.kind === "canvas" ? <SquaresFour size={15} className="mt-0.5 shrink-0 text-w-muted group-hover:text-w-link" /> : <FileText size={15} className="mt-0.5 shrink-0 text-w-muted group-hover:text-w-link" />}
              <span className="min-w-0 flex-1">
                <span className="block truncate text-w-sm font-medium text-w-text">{r.title}</span>
                <span className="line-clamp-1 text-w-xs leading-snug text-w-muted">{excerptText(r.excerpt)}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function ReportCard({
  source,
  stateKey,
  report,
  author,
  handles,
  onOpenAgent,
}: {
  source: string;
  stateKey: string;
  report: { id: string; title: string } | null;
  author: WorldAgent | undefined;
  handles: Map<string, WorldAgent>;
  onOpenAgent: (id: string) => void;
}) {
  const spec = useMemo(() => {
    try {
      return JSON.parse(source) as unknown;
    } catch {
      return null;
    }
  }, [source]);
  const [sent, setSent] = useState(false);
  const [failed, setFailed] = useState(false);
  const answer = async (text: string) => {
    if (!author || !report) return false;
    setFailed(false);
    try {
      await worldApi.send(author.id, `About report:${report.id} "${report.title}":\n\n${text}`);
      setSent(true);
      return true;
    } catch {
      setFailed(true);
      return false;
    }
  };
  return (
    <div className="my-5 text-w-base leading-normal [&_li]:my-0! [&_ol]:my-0! [&_p]:my-0! [&_ul]:my-0!">
      <UiCard
        spec={spec}
        stateKey={stateKey}
        handles={handles}
        onOpenAgent={onOpenAgent}
        canAnswer={!!author && !!report}
        answered={sent}
        answeredLabel={author ? `Sent to @${author.slug}` : "Sent"}
        onAnswer={answer}
      />
      {failed && <p className="mt-1 text-w-xs text-w-danger">That did not reach @{author?.slug}. Try again.</p>}
    </div>
  );
}

type ReportSelection = { id: string | null; item?: string | null; title?: string; missing?: () => void; loaded?: boolean; detail?: ReportDetail; request?: number; workspace?: boolean; collection?: ReportCollection; draft?: { title: string; folder: string } };

const REPORT_PAGE = 100;

async function readReportCollection(filter: ReportListFilter, current: () => boolean): Promise<ReportBrief[] | null> {
  if (filter.kind !== "canvas") {
    const reports = await reportsApi.list(filter);
    return current() ? reports : null;
  }
  const reports: ReportBrief[] = [];
  const seen = new Set<string>();
  for (let offset = 0; ; offset += REPORT_PAGE) {
    const page = await reportsApi.list({ ...filter, limit: REPORT_PAGE, offset });
    if (!current()) return null;
    let added = 0;
    for (const report of page) {
      if (seen.has(report.id)) continue;
      seen.add(report.id);
      reports.push(report);
      added += 1;
    }
    if (page.length < REPORT_PAGE || added === 0) return reports;
  }
}

export interface WorkspaceKit {
  summary: ReactNode;
  onCall?: (() => void) | null;
  channel: string | null;
  onShowChannel: (id: string) => void;
  onDetail?: (detail: ReportDetail | null) => void;
}

function reportVersion(report: Report): string {
  const match = /^(.*?)(?:\.(\d+))?(Z|[+-]\d\d:\d\d)$/.exec(report.updated_at);
  return match ? `${match[1]}.${(match[2] ?? "").padEnd(9, "0").slice(0, 9)}${match[3]}` : report.updated_at;
}

const LIBRARY_EMPTY_KEY = "world.reports.empty";
const lastLibraryEmpty: Record<string, boolean> = (() => {
  if (typeof window === "undefined") return {};
  try {
    const saved = JSON.parse(window.localStorage.getItem(LIBRARY_EMPTY_KEY) ?? "{}");
    return saved && typeof saved === "object" ? (saved as Record<string, boolean>) : {};
  } catch {
    return {};
  }
})();

function rememberLibraryEmpty(collection: ReportCollection, empty: boolean) {
  if (lastLibraryEmpty[collection] === empty) return;
  lastLibraryEmpty[collection] = empty;
  try {
    window.localStorage.setItem(LIBRARY_EMPTY_KEY, JSON.stringify(lastLibraryEmpty));
  } catch {}
}

export function ReportsPanel({
  agents,
  meId,
  canWrite,
  selection,
  onClose,
  onOpenAgent,
  leaveRequest,
  onNavigate,
  onBeginNavigation,
  workspace,
  onNotice,
  pane = false,
  onTitle,
}: {
  agents: WorldAgent[];
  meId: string | null;
  canWrite: boolean;
  selection: ReportSelection;
  workspace?: WorkspaceKit;
  onClose: () => void;
  onOpenAgent: (id: string) => void;
  leaveRequest?: RefObject<((current: () => boolean) => Promise<boolean>) | null>;
  onNavigate?: (selection: ReportSelection, request?: NavigationRequest) => void;
  onBeginNavigation?: () => NavigationRequest;
  pane?: boolean;
  onNotice?: (text: string) => void;
  onTitle?: (title: string) => void;
}) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const prefetchers = useWorldPrefetchers();
  const handles = useAgentHandles(agents);
  const everyone = useEveryone("pages");
  const collection = selection.collection ?? (selection.detail ? reportCollection(selection.detail.report) : "reports");
  const cachedInitialDetail = selection.id && !selection.draft
    ? queryClient.getQueryData<ReportDetail>(qk.scoped(scopeTag).reportDetail(selection.id)) ?? null
    : null;
  const initialDetail = selection.detail && selection.id === selection.detail.report.id && selection.detail.report.kind === "doc" && !selection.detail.report.practice && !selection.draft
    ? selection.detail
    : cachedInitialDetail && cachedInitialDetail.report.kind === "doc" && !cachedInitialDetail.report.practice
      ? cachedInitialDetail
      : null;
  const [lists, setLists] = useState<Record<ReportCollection, ReportBrief[] | null>>(() => ({
    reports: queryClient.getQueryData<ReportBrief[]>(qk.scoped(scopeTag).reports("reports")) ?? null,
    workspaces: queryClient.getQueryData<ReportBrief[]>(qk.scoped(scopeTag).reports("workspaces")) ?? null,
  }));
  const all = lists[collection];
  const setCollection = useCallback((target: ReportCollection, reports: ReportBrief[]) => {
    queryClient.setQueryData<ReportBrief[]>(qk.scoped(getWorldScopeTag()).reports(target), reports);
    setLists((current) => ({ ...current, [target]: reports }));
  }, [queryClient]);
  const clearCollection = useCallback((target: ReportCollection) => {
    queryClient.removeQueries({ queryKey: qk.scoped(getWorldScopeTag()).reports(target) });
    setLists((current) => current[target] === null ? current : { ...current, [target]: null });
  }, [queryClient]);
  const setAll = useCallback((reports: ReportBrief[]) => {
    setCollection(collection, reports);
  }, [collection, setCollection]);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<ReportBrief[] | null>(null);
  const [hitQuery, setHitQuery] = useState("");
  const [hitScope, setHitScope] = useState("");
  const [listError, setListError] = useState(false);
  const [searchError, setSearchError] = useState(false);
  const [searching, setSearching] = useState(false);
  const [searchRetry, setSearchRetry] = useState(0);
  const [scope, setScope] = useState<Scope>({ kind: "all" });
  const scopeKey = scope.kind === "all" || scope.kind === "pinned" || scope.kind === "shared" ? scope.kind : `${scope.kind}:${scope.kind === "folder" ? scope.path : scope.tag}`;
  const queryRef = useRef(query);
  queryRef.current = query;
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const scopeKeyRef = useRef(scopeKey);
  scopeKeyRef.current = scopeKey;
  const [openFolders, setOpenFolders] = useState<Set<string>>(new Set());
  const [selected, setSelected] = useState<string | null>(() => initialDetail?.report.id ?? null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const [focus, setFocus] = useState<ReportSelection | null>(() => initialDetail ? selection : null);
  const selectionRequests = useRef(latestOnly()).current;
  const actionRequests = useRef(latestOnly()).current;
  const listRequests = useRef(latestOnly()).current;
  const linkRequests = useRef(latestOnly()).current;
  const linkCandidatesFresh = useRef(new Set<ReportCollection>());
  const searchRequests = useRef(latestOnly()).current;
  const readerCurrentRef = useRef<() => boolean>(() => false);
  const detailLoader = useRef(guardedDetailLoader()).current;
  const revisionListLoader = useRef(guardedDetailLoader()).current;
  const revisionLoader = useRef(guardedDetailLoader()).current;
  const ownReader = useCallback((current: () => boolean) => {
    readerCurrentRef.current = current;
    detailLoader.invalidate();
    revisionListLoader.invalidate();
    revisionLoader.invalidate();
  }, [detailLoader, revisionListLoader, revisionLoader]);
  const [detail, setDetail] = useState<ReportDetail | null>(() => initialDetail);
  const meRef = useRef(meId);
  meRef.current = meId;
  const deletedRef = useRef(new Set<string>());
  const accessEndedRef = useRef<(noun: string) => void>(() => {});
  const detailRef = useRef(detail);
  detailRef.current = detail;
  const shareDetailRef = useRef(workspace?.onDetail);
  shareDetailRef.current = workspace?.onDetail;
  useEffect(() => {
    shareDetailRef.current?.(detail);
  }, [detail]);
  const reportTitle = detail?.report.title ?? null;
  useEffect(() => {
    if (reportTitle) onTitle?.(reportTitle);
  }, [reportTitle, onTitle]);
  useTabTitle(pane ? undefined : selected ? reportTitle ?? undefined : null);
  const [missing, setMissing] = useState(false);
  const [panelFailure, setPanelFailure] = useState<PanelFailure | null>(null);
  const [mode, setMode] = useState<Mode>("read");
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const [draft, setDraft] = useState<Draft | null>(null);
  const [source, setSource] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveState, setSaveState] = useState<SaveState>("idle");
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState<Conflict | null>(null);
  const [revisions, setRevisions] = useState<RevisionBrief[] | null>(null);
  const [revision, setRevision] = useState<Revision | null>(null);
  const clearRevision = useCallback(() => {
    revisionLoader.invalidate();
    setRevision(null);
  }, [revisionLoader]);
  const showRevision = useCallback((id: string, number: number) => {
    const cached = queryClient.getQueryData<Revision>(qk.scoped(getWorldScopeTag()).reportRevision(id, number));
    if (cached) setRevision(cached);
    const navigation = onBeginNavigation?.();
    const intent = revisionLoader.begin(() => (!navigation || navigation.current()) && modeRef.current === "history" && selectedRef.current === id && readerCurrentRef.current());
    void navigationDetails.reportRevision(intent, id, number).then((next) => {
      if (next && intent.current()) {
        queryClient.setQueryData<Revision>(qk.scoped(getWorldScopeTag()).reportRevision(id, number), next);
        setRevision(next);
      }
    }).catch(() => {
      if (intent.current() && !cached) setRevision(null);
    });
  }, [onBeginNavigation, queryClient, revisionLoader]);
  const showCurrentRevision = useCallback(() => {
    onBeginNavigation?.();
    clearRevision();
  }, [clearRevision, onBeginNavigation]);
  const setHistoryOpen = useCallback((open: boolean) => {
    onBeginNavigation?.();
    revisionListLoader.invalidate();
    clearRevision();
    modeRef.current = open ? "history" : "read";
    setMode(modeRef.current);
  }, [clearRevision, onBeginNavigation, revisionListLoader]);
  const [copied, copy] = useCopy();
  const [copiedText, copyText] = useCopy();
  const [tocOpen, setTocOpen] = useState(false);
  const readerRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const libraryPane = usePaneWidth("reports.library", 18, 13, 34);
  const channelsPane = usePaneWidth("workspace.channels", 20, 16, 32);
  const [roomHidden, setRoomHidden] = useState(() => {
    if (typeof window === "undefined") return true;
    try {
      return window.localStorage.getItem("world.workspace.side") !== "shown";
    } catch {
      return true;
    }
  });
  const [roomMoving, setRoomMoving] = useState(false);
  const roomMoveTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (roomMoveTimer.current) window.clearTimeout(roomMoveTimer.current);
  }, []);
  const toggleRoom = () => {
    setRoomMoving(true);
    if (roomMoveTimer.current) window.clearTimeout(roomMoveTimer.current);
    roomMoveTimer.current = window.setTimeout(() => setRoomMoving(false), 360);
    if (roomHidden) channelsPane.set(null);
    setRoomHidden((hidden) => {
      try {
        window.localStorage.setItem("world.workspace.side", hidden ? "shown" : "hidden");
      } catch {}
      return !hidden;
    });
  };
  const [workspaceList, setWorkspaceList] = useState(false);
  const workspaceReport = selection.workspace ? selection.id : null;
  useEffect(() => setWorkspaceList(false), [workspaceReport]);
  const [libraryHidden, setLibraryHidden] = useState(() => {
    if (typeof window === "undefined") return collection === "workspaces";
    try {
      const stored = window.localStorage.getItem(`world.${collection}.library`);
      return stored !== "shown";
    } catch {
      return true;
    }
  });
  const readerOpenRef = useRef(false);
  const libraryCollectionRef = useRef(collection);
  useEffect(() => {
    if (libraryCollectionRef.current === collection) return;
    libraryCollectionRef.current = collection;
    try {
      const stored = window.localStorage.getItem(`world.${collection}.library`);
      setLibraryHidden(stored !== "shown");
    } catch {
      setLibraryHidden(true);
    }
  }, [collection]);
  const [libraryMoving, setLibraryMoving] = useState(false);
  const libraryMoveTimer = useRef<number | null>(null);
  useEffect(() => () => {
    if (libraryMoveTimer.current) window.clearTimeout(libraryMoveTimer.current);
  }, []);
  const [readerLibrary, setReaderLibrary] = useState(false);
  useEffect(() => {
    try {
      setReaderLibrary(window.localStorage.getItem(`world.${collection}.library.reader`) === "shown");
    } catch {
      setReaderLibrary(false);
    }
  }, [collection]);
  const toggleLibrary = () => {
    setLibraryMoving(true);
    if (libraryMoveTimer.current) window.clearTimeout(libraryMoveTimer.current);
    libraryMoveTimer.current = window.setTimeout(() => setLibraryMoving(false), 360);
    if (readerOpenRef.current) {
      if (!readerLibrary) libraryPane.set(null);
      setReaderLibrary((v) => {
        try {
          window.localStorage.setItem(`world.${collection}.library.reader`, v ? "hidden" : "shown");
        } catch {}
        return !v;
      });
      return;
    }
    if (libraryHidden) libraryPane.set(null);
    setLibraryHidden((v) => {
      try {
        window.localStorage.setItem(`world.${collection}.library`, v ? "shown" : "hidden");
      } catch {}
      return !v;
    });
  };
  const [focusPoint, setFocusPoint] = useState<FocusPoint | null>(null);
  const creatingWorkspaceRef = useRef(false);
  const workspaceCreationRef = useRef<Parameters<typeof reportsApi.create>[0] | null>(null);
  const [creatingWorkspace, setCreatingWorkspace] = useState(false);
  const editing = mode === "edit";
  const linkCandidatesNeeded = collection === "reports"
    ? editing || (revision?.body ?? detail?.report.body ?? "").includes("[[")
    : detail?.report.kind === "canvas";
  const linkCandidatesNeededRef = useRef(linkCandidatesNeeded);
  linkCandidatesNeededRef.current = linkCandidatesNeeded;
  const dirty = useMemo(() => {
    if (!draft) return false;
    if (!detail || selected === null) return Boolean(draft.title.trim() || draft.body.trim());
    const r = detail.report;
    return draft.title !== r.title || draft.body !== r.body || draft.folder !== r.folder || draft.tags !== r.tags.join(", ");
  }, [draft, detail, selected]);

  const loadSearch = useCallback((delay: number) => {
    const q = queryRef.current.trim();
    const targetScope = scopeRef.current;
    const targetScopeKey = scopeKeyRef.current;
    const current = searchRequests.begin();
    if (!q) {
      setHits(null);
      setHitQuery("");
      setHitScope("");
      setSearchError(false);
      setSearching(false);
      return () => {
        searchRequests.begin();
      };
    }
    setSearchError(false);
    setSearching(true);
    const timeout = window.setTimeout(() => {
      readReportCollection({
          query: q,
          kind: collection === "workspaces" ? "canvas" : "doc",
          folder: targetScope.kind === "folder" ? targetScope.path : undefined,
          tag: targetScope.kind === "tag" ? targetScope.tag : undefined,
        }, current)
        .then((reports) => {
          if (!reports || !current() || queryRef.current.trim() !== q || scopeKeyRef.current !== targetScopeKey) return;
          setHits(reports.filter((report) => reportCollection(report) === collection));
          setHitQuery(q);
          setHitScope(targetScopeKey);
          setSearching(false);
        })
        .catch(() => {
          if (!current() || queryRef.current.trim() !== q || scopeKeyRef.current !== targetScopeKey) return;
          setSearchError(true);
          setSearching(false);
        });
    }, delay);
    return () => {
      window.clearTimeout(timeout);
      if (current()) searchRequests.begin();
    };
  }, [collection, searchRequests]);

  const loadAll = useCallback(() => {
    const current = listRequests.begin();
    setListError(false);
    loadSearch(0);
    return readReportCollection({ kind: collection === "workspaces" ? "canvas" : "doc" }, current)
      .then((reports) => {
        reports && current() && setAll(reports.filter((report) => reportCollection(report) === collection));
      })
      .catch(() => {
        if (current()) setListError(true);
      });
  }, [collection, listRequests, loadSearch, setAll]);

  const loadLinkCandidates = useCallback(() => {
    const target: ReportCollection = collection === "workspaces" ? "reports" : "workspaces";
    if (linkCandidatesFresh.current.has(target)) return;
    clearCollection(target);
    const kind = target === "workspaces" ? "canvas" : "doc";
    const current = linkRequests.begin();
    readReportCollection({ kind }, current)
      .then((reports) => {
        if (!reports || !current()) return;
        linkCandidatesFresh.current.add(target);
        setCollection(target, reports.filter((report) => reportCollection(report) === target));
      })
      .catch(() => undefined);
  }, [clearCollection, collection, linkRequests, setCollection]);

  const loadDetail = useCallback((id: string, current: () => boolean = () => true) => {
    if (selectedRef.current !== id || !current()) return Promise.resolve();
    setPanelFailure((failure) => failure?.kind === "detail" && failure.id === id ? null : failure);
    const intent = detailLoader.begin(() => selectedRef.current === id && readerCurrentRef.current() && current());
    return navigationDetails
      .report(intent, id)
      .then((d) => {
        if (!d || !intent.current()) return;
        seedReportDetailCache(queryClient, getWorldScopeTag(), d);
        setDetail(d);
        setMissing(false);
        setPanelFailure((failure) => failure?.kind === "detail" && failure.id === id ? null : failure);
      })
      .catch((e) => {
        if (!intent.current()) return;
        if (e instanceof ReportError && e.status === 404) {
          const lost = detailRef.current?.report.id === id && detailRef.current.report.owner_user_id !== meRef.current && !deletedRef.current.has(id);
          const kind = detailRef.current?.report.kind;
          queryClient.removeQueries({ queryKey: qk.scoped(getWorldScopeTag()).reportDetail(id) });
          setDetail(null);
          setMissing(true);
          if (lost) accessEndedRef.current(kind === "canvas" ? "workspace" : "page");
          setPanelFailure((failure) => failure?.kind === "detail" && failure.id === id ? null : failure);
        } else if (detailRef.current?.report.id !== id) {
          setPanelFailure({ kind: "detail", id, message: `Could not open this ${collection === "workspaces" ? "workspace" : "page"}.` });
        }
      });
  }, [collection, detailLoader, queryClient]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);
  useEffect(() => {
    if (pane) return;
    const other: ReportCollection = collection === "workspaces" ? "reports" : "workspaces";
    const cachedOther = queryClient.getQueryData<ReportBrief[]>(qk.scoped(getWorldScopeTag()).reports(other));
    if (cachedOther !== undefined) return;
    let live = true;
    readReportCollection({ kind: other === "workspaces" ? "canvas" : "doc" }, () => live)
      .then((reports) => {
        if (!reports || !live) return;
        const mine = reports.filter((report) => reportCollection(report) === other);
        setCollection(other, mine);
        rememberLibraryEmpty(other, mine.length === 0);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [collection, pane, queryClient, setCollection]);
  useEffect(() => {
    if (!linkCandidatesNeeded) {
      linkRequests.begin();
      return;
    }
    loadLinkCandidates();
    return () => void linkRequests.begin();
  }, [linkCandidatesNeeded, linkRequests, loadLinkCandidates]);

  useEffect(() => {
    return loadSearch(220);
  }, [collection, loadSearch, query, scopeKey, searchRetry]);

  useEffect(() => {
    setQuery("");
    setHits(null);
    setHitQuery("");
    setHitScope("");
    setSearchError(false);
    setSearching(false);
    setScope({ kind: "all" });
  }, [collection]);

  useLayoutEffect(() => {
    setRevision(null);
    setRevisions(null);
    setTocOpen(false);
    readerRef.current?.scrollTo({ top: 0 });
  }, [selected]);

  const editingRef = useRef(editing);
  editingRef.current = editing;
  const workspaceDetailRefresh = useRef<FixedRefresh | null>(null);
  const workspaceListRefresh = useRef<FixedRefresh | null>(null);
  useEffect(() => {
    const detailRefresh = fixedRefresh(async () => {
      const current = selectedRef.current;
      if (!current || editingRef.current || !readerCurrentRef.current()) return;
      await loadDetail(current);
    }, WORKSPACE_DETAIL_REFRESH_MS);
    const listRefresh = fixedRefresh(() => loadAll(), WORKSPACE_LIST_REFRESH_MS);
    workspaceDetailRefresh.current = detailRefresh;
    workspaceListRefresh.current = listRefresh;
    return () => {
      detailRefresh.cancel();
      listRefresh.cancel();
      if (workspaceDetailRefresh.current === detailRefresh) workspaceDetailRefresh.current = null;
      if (workspaceListRefresh.current === listRefresh) workspaceListRefresh.current = null;
    };
  }, [loadAll, loadDetail]);
  useEffect(() => {
    const onStale = (e: Event) => {
      const event = (e as CustomEvent<{ report_id?: string; collection_only?: boolean; event_type?: string; canvas_change?: boolean } | undefined>).detail;
      const canvasChange = event?.canvas_change === true || event?.event_type?.startsWith("canvas.mark") === true;
      if (canvasChange) {
        if (collection !== "workspaces") return;
        workspaceListRefresh.current?.request();
        const current = selectedRef.current;
        if (current && (!event?.report_id || event.report_id === current) && !editingRef.current) workspaceDetailRefresh.current?.request();
        return;
      }
      void loadAll();
      const target: ReportCollection = collection === "workspaces" ? "reports" : "workspaces";
      linkCandidatesFresh.current.delete(target);
      clearCollection(target);
      if (linkCandidatesNeededRef.current) loadLinkCandidates();
      if (event?.event_type === "report.deleted" && event.report_id) deletedRef.current.add(event.report_id);
      if (event?.collection_only) return;
      const id = event?.report_id;
      const current = selectedRef.current;
      if (current && (!id || id === current) && !editingRef.current) loadDetail(current);
    };
    window.addEventListener(REPORTS_STALE, onStale);
    return () => window.removeEventListener(REPORTS_STALE, onStale);
  }, [clearCollection, collection, loadAll, loadDetail, loadLinkCandidates]);

  useEffect(() => {
    if (mode !== "history" || !selected) return;
    const id = selected;
    const cached = queryClient.getQueryData<RevisionBrief[]>(qk.scoped(getWorldScopeTag()).reportRevisions(id));
    if (cached) setRevisions(cached);
    const intent = revisionListLoader.begin(() => modeRef.current === "history" && selectedRef.current === id && readerCurrentRef.current());
    navigationDetails
      .reportRevisions(intent, id)
      .then((next) => {
        if (next && intent.current()) {
          queryClient.setQueryData<RevisionBrief[]>(qk.scoped(getWorldScopeTag()).reportRevisions(id), next);
          setRevisions(next);
        }
      })
      .catch(() => {
        if (intent.current() && !cached) setRevisions([]);
      });
    return () => revisionListLoader.invalidate();
  }, [mode, queryClient, selected, detail?.report.revision, revisionListLoader]);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const changeDraft = useCallback((change: (current: Draft) => Draft) => {
    const current = draftRef.current;
    if (!current) return;
    const next = change(current);
    draftRef.current = next;
    setDraft(next);
  }, []);
  const savingRef = useRef<Promise<boolean> | null>(null);
  const editorRef = useRef(0);
  const creatingRef = useRef<number | null>(null);
  const baseRef = useRef<Report | null>(null);
  const conflictRef = useRef(conflict);
  conflictRef.current = conflict;

  const showConflict = useCallback((next: Conflict | null) => {
    conflictRef.current = next;
    setConflict(next);
  }, []);

  const adoptLatest = useCallback((latest: Report): DraftField[] => {
    const base = baseRef.current;
    const mine = draftRef.current;
    baseRef.current = latest;
    setDetail((d) => (d && d.report.id === latest.id ? { ...d, report: latest } : d));
    if (!base || !mine) return [];
    const { draft, clashes } = rebaseDraft(mine, draftOf(base), draftOf(latest));
    draftRef.current = draft;
    setDraft(draft);
    return clashes;
  }, []);

  const persist = useCallback(async (): Promise<boolean> => {
    const id = selectedRef.current;
    const current = draftRef.current;
    if (!id || !current) return true;
    while (savingRef.current) await savingRef.current;
    if (conflictRef.current) return false;
    const snapshot = selectedRef.current === id ? draftRef.current ?? current : current;
    if (!snapshot.title.trim()) {
      setError("Give it a title first.");
      return false;
    }
    if (byteLength(snapshot.body) > MAX_BYTES) {
      setError("Pages are at most 512 KB. Split it into linked pages with [[Title]] links.");
      return false;
    }
    setSaveState("saving");
    const send = async (): Promise<Report> => {
      let mine = snapshot;
      for (let tries = 1; ; tries++) {
        const base = baseRef.current?.id === id ? baseRef.current.updated_at : undefined;
        if (tries > 1 && !base) throw new Error("Could not save. Your text is still here, try again.");
        const tags = mine.tags.split(",").map((t) => t.trim()).filter(Boolean);
        try {
          return await reportsApi.update(id, { title: mine.title, body: mine.body, folder: mine.folder, tags, base_updated_at: base });
        } catch (e) {
          if (!(e instanceof StaleReport) || selectedRef.current !== id || tries >= SAVE_TRIES) throw e;
          const clashes = adoptLatest(e.latest);
          if (clashes.length) {
            showConflict({ latest: e.latest, fields: clashes });
            throw e;
          }
          if (!draftRef.current) throw e;
          mine = draftRef.current;
        }
      }
    };
    const run = send()
      .then((saved) => {
        if (baseRef.current?.id === saved.id) baseRef.current = saved;
        setDetail((d) => (d && d.report.id === saved.id ? { ...d, report: { ...d.report, ...saved } } : d));
        setError(null);
        setSaveState("saved");
        void loadAll();
        window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: { report_id: saved.id, from_editor: true } }));
        return true;
      })
      .catch((e) => {
        setSaveState("failed");
        if (!draftRef.current) return false;
        setError(conflictRef.current ? null : e instanceof Error && e.message ? e.message : "Could not save. Your text is still here, try again.");
        return false;
      })
      .finally(() => {
        if (savingRef.current === run) savingRef.current = null;
      });
    savingRef.current = run;
    return run;
  }, [loadAll, adoptLatest, showConflict]);

  const settleConflict = (keep: "mine" | "theirs") => {
    const open = conflictRef.current;
    if (!open) return;
    showConflict(null);
    if (keep === "mine") {
      void persist();
      return;
    }
    const mine = draftRef.current;
    if (!mine) return;
    const theirs = draftOf(open.latest);
    const next = { ...mine };
    for (const field of open.fields) next[field] = theirs[field];
    draftRef.current = next;
    setDraft(next);
    setSaveState(same(next, theirs) ? "saved" : "idle");
  };

  const autosavePendingRef = useRef(false);
  const persistRef = useRef(persist);
  persistRef.current = persist;

  useEffect(() => {
    if (mode !== "edit" || !selected || !draft || !dirty || conflict) {
      autosavePendingRef.current = false;
      return;
    }
    autosavePendingRef.current = true;
    const t = window.setTimeout(() => {
      autosavePendingRef.current = false;
      void persist();
    }, 1200);
    return () => window.clearTimeout(t);
  }, [mode, selected, draft, dirty, conflict, persist]);

  useEffect(() => {
    const flush = () => {
      if (!autosavePendingRef.current) return;
      autosavePendingRef.current = false;
      void persistRef.current();
    };
    const onVisibility = () => {
      if (document.visibilityState === "hidden") flush();
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", flush);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pagehide", flush);
      flush();
    };
  }, []);
  const finishEdit = useCallback(() => {
    editorRef.current += 1;
    creatingRef.current = null;
    draftRef.current = null;
    setDraft(null);
    setMode("read");
    setSaving(false);
    setError(null);
    setSource(false);
    setSaveState("idle");
    showConflict(null);
    baseRef.current = null;
  }, [showConflict]);

  useEffect(() => () => {
    editorRef.current += 1;
    creatingRef.current = null;
  }, []);

  const canLeaveEdit = useCallback(async () => {
    if (!dirty) return true;
    return selectedRef.current ? persist() : confirmAction("Discard this new page?", { action: "Discard", danger: true });
  }, [dirty, persist]);

  const leaveEdit = useCallback(async () => {
    if (!(await canLeaveEdit())) return false;
    finishEdit();
    return true;
  }, [canLeaveEdit, finishEdit]);

  useEffect(() => {
    if (!leaveRequest) return;
    leaveRequest.current = async (current) => current() && (!editing || await canLeaveEdit());
    return () => {
      leaveRequest.current = null;
    };
  }, [canLeaveEdit, editing, leaveRequest]);

  useEffect(() => {
    const theirs = (e: KeyboardEvent) => (pane ? !rootRef.current?.contains(e.target as Node) : e.target instanceof Element && e.target.closest("[data-companion]") !== null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e) || theirs(e)) return;
      e.preventDefault();
      if (mode === "edit") {
        void leaveEdit();
        return;
      }
      if (mode === "history") {
        setHistoryOpen(false);
        return;
      }
      onClose();
    };
    const onEditKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() !== "e" || e.metaKey || e.ctrlKey || e.altKey || mode !== "read" || !detailRef.current?.can_edit || theirs(e)) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      e.preventDefault();
      startEditRef.current();
    };
    window.addEventListener("keydown", onEditKey);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keydown", onEditKey);
    };
  }, [mode, dirty, leaveEdit, onClose, setHistoryOpen, pane]);

  const collectionItems = useMemo(() => (all ?? []).filter((r) => reportCollection(r) === collection), [all, collection]);
  const visible = useMemo(() => collectionItems.filter((r) => everyone || r.owner_user_id === meId || r.shared), [collectionItems, everyone, meId]);
  const othersCount = collectionItems.length - visible.length;
  const tree = useMemo(() => folderTree(visible), [visible]);
  const tags = useMemo(() => {
    const counts = new Map<string, number>();
    for (const r of visible) for (const t of r.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
    return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  }, [visible]);
  const folders = useMemo(() => [...new Set(visible.map((r) => r.folder).filter(Boolean))].sort(), [visible]);
  const shown = useMemo(() => {
    if (!query.trim()) return visible.filter((r) => inScope(r, scope));
    if (hitQuery !== query.trim() || hitScope !== scopeKey) return [];
    return (hits ?? []).filter((r) => (everyone || r.owner_user_id === meId || r.shared) && inScope(r, scope));
  }, [everyone, hitQuery, hitScope, hits, meId, query, scope, scopeKey, visible]);
  const report = detail?.report;
  const body = revision?.body ?? report?.body ?? "";
  const readerTitle = revision?.title ?? report?.title ?? "";
  const readerBody = useMemo(() => withoutTitle(body, readerTitle), [body, readerTitle]);
  const headings = useMemo(() => readerBody ? headingsOf(readerBody) : [], [readerBody]);
  const linkedReports = useMemo(() => {
    return mergeReportCandidates(lists.reports, lists.workspaces, detail?.backlinks, detail?.outlinks);
  }, [detail, lists]);
  const known = useMemo(() => {
    if (lists.reports === null || lists.workspaces === null) return undefined;
    const titles = new Set(linkedReports.flatMap((r) => [r.title.toLowerCase(), r.slug]));
    return (title: string) => titles.has(title.toLowerCase());
  }, [linkedReports, lists.reports, lists.workspaces]);
  const readerMarkdown = useMemo(() => readerBody.includes("[[") ? wikify(readerBody, known) : readerBody, [known, readerBody]);

  const author = (agentId: string | null, userId: string | null) => {
    const agent = agentId ? agents.find((a) => a.id === agentId) : undefined;
    if (agent)
      return (
        <button type="button" onClick={() => onOpenAgent(agent.id)} className="inline-flex items-center gap-1.5 rounded-md font-medium text-w-text hover:text-w-link">
          <AgentFace agent={agent} size={18} />
          {agent.name}
        </button>
      );
    if (agentId) return <span>an agent</span>;
    return <span>{userId && userId === meId ? "you" : "someone"}</span>;
  };

  const select = async (id: string | null, requested?: ReportSelection) => {
    const current = selectionRequests.begin();
    await applyLatest(() => !editing || leaveEdit(), current, (allowed) => {
      if (!allowed) return;
      ownReader(current);
      setError(null);
      setPanelFailure(null);
      if (requested?.draft) {
        editorRef.current += 1;
        creatingRef.current = null;
        selectedRef.current = null;
        setDetail(null);
        setMissing(false);
        setSelected(null);
        const nextDraft = { title: requested.draft.title, folder: requested.draft.folder, tags: "", body: "" };
        draftRef.current = nextDraft;
        setDraft(nextDraft);
        setMode("edit");
        setSource(false);
        setSaveState("idle");
        return;
      }
      setMode("read");
      selectedRef.current = id;
      if (requested?.detail?.report.id === id) {
        const incoming = requested.detail;
        seedReportDetailCache(queryClient, getWorldScopeTag(), incoming);
        setDetail((detail) => detail?.report.id === incoming.report.id && reportVersion(detail.report) > reportVersion(incoming.report)
          ? { ...incoming, report: { ...incoming.report, ...detail.report } }
          : incoming);
        setMissing(false);
      } else if (id) {
        const cached = queryClient.getQueryData<ReportDetail>(qk.scoped(getWorldScopeTag()).reportDetail(id)) ?? null;
        setDetail((detail) => (detail?.report.id === id ? detail : cached));
        setMissing(false);
      } else {
        setDetail(null);
        setMissing(false);
      }
      setSelected(id);
      setFocus(requested ?? null);
      if (id && !requested?.detail) loadDetail(id, current);
    });
  };
  const selectRef = useRef(select);
  selectRef.current = select;
  const requestSelection = (selection: ReportSelection, request?: NavigationRequest) => {
    const replacingReport = !editing && collection === "reports" && Boolean(detail && selection.id && selection.id !== detail.report.id);
    const next = { collection, ...selection, loaded: selection.loaded ?? Boolean(selection.id && !replacingReport) };
    return onNavigate ? onNavigate(next, request) : void select(next.id, next);
  };
  const openLibrary = () => requestSelection({ id: null, workspace: false });
  accessEndedRef.current = (noun: string) => {
    onNotice?.(`${noun === "workspace" ? "Workspace" : "Page"} access ended`);
    openLibrary();
  };
  useEffect(() => {
    if (!onNavigate) {
      if (selection.id) void selectRef.current(selection.id, selection);
      return;
    }
    const current = selectionRequests.begin();
    ownReader(current);
    finishEdit();
    setPanelFailure(null);
    if (selection.draft) {
      editorRef.current += 1;
      creatingRef.current = null;
      selectedRef.current = null;
      setDetail(null);
      setMissing(false);
      setSelected(null);
      const nextDraft = { title: selection.draft.title, folder: selection.draft.folder, tags: "", body: "" };
      draftRef.current = nextDraft;
      setDraft(nextDraft);
      setMode("edit");
      setSource(false);
      setSaveState("idle");
      setError(null);
      setFocus(selection);
      return;
    }
    if (selection.detail) {
      const incoming = selection.detail;
      detailLoader.invalidate();
      seedReportDetailCache(queryClient, getWorldScopeTag(), incoming);
      setDetail((current) => current?.report.id === incoming.report.id && reportVersion(current.report) > reportVersion(incoming.report)
        ? { ...incoming, report: { ...incoming.report, ...current.report } }
        : incoming);
      setMissing(false);
    } else if (selection.id) {
      const cached = queryClient.getQueryData<ReportDetail>(qk.scoped(getWorldScopeTag()).reportDetail(selection.id)) ?? null;
      setDetail((detail) => (detail?.report.id === selection.id ? detail : cached));
      setMissing(false);
    } else {
      setDetail(null);
      setMissing(false);
    }
    selectedRef.current = selection.id;
    setSelected(selection.id);
    setFocus(selection);
    if (selection.id && !selection.detail) loadDetail(selection.id, current);
  }, [detailLoader, finishEdit, loadDetail, ownReader, selection, selectionRequests]);
  useEffect(() => () => {
    selectionRequests.begin();
    detailLoader.invalidate();
    revisionListLoader.invalidate();
    revisionLoader.invalidate();
  }, [detailLoader, revisionListLoader, revisionLoader, selectionRequests]);

  const openWiki = (title: string) => {
    const missing = async () => {
      if (canWrite && detail?.can_edit !== false && (await confirmAction(`There is no page called "${title}" yet. Start it now?`, { action: "Start it" }))) {
        requestSelection({ id: null, collection: "reports", draft: { title, folder: detail?.report.folder ?? "" } });
      }
    };
    if (onNavigate) onNavigate({ id: null, title, missing });
    else {
      const current = selectionRequests.begin();
      ownReader(current);
      const intent = detailLoader.begin(current);
      void navigationDetails.reportFind(intent, title).then((r) => {
        if (r && intent.current()) requestSelection({ id: r.id });
      }).catch((error) => {
        if (!intent.current()) return;
        if (error instanceof ReportError && error.status === 404) missing();
        else setPanelFailure({ kind: "link", title, message: `Could not open “${title}”.` });
      });
    }
  };

  const startNew = async (title = "", folder = scope.kind === "folder" ? scope.path : "") => {
    const navigation = onBeginNavigation?.();
    if (editing && !(await canLeaveEdit())) return;
    if (navigation && !navigation.current()) return;
    if (editing) finishEdit();
    editorRef.current += 1;
    creatingRef.current = null;
    const current = selectionRequests.begin();
    ownReader(current);
    selectedRef.current = null;
    setDetail(null);
    setMissing(false);
    setSelected(null);
    const nextDraft = { title, folder, tags: scope.kind === "tag" ? scope.tag : "", body: "" };
    draftRef.current = nextDraft;
    setDraft(nextDraft);
    setMode("edit");
    setSource(false);
    setSaveState("idle");
    setError(null);
    setPanelFailure(null);
  };

  const newWorkspace = async (retry = false) => {
    if (creatingWorkspaceRef.current) return;
    creatingWorkspaceRef.current = true;
    setCreatingWorkspace(true);
    setPanelFailure(null);
    const navigation = onBeginNavigation?.();
    try {
      if (editing && !(await canLeaveEdit())) return;
      if (navigation && !navigation.current()) return;
      if (editing) finishEdit();
      setError(null);
      if (!retry || !workspaceCreationRef.current) {
        const day = new Date().toLocaleDateString(undefined, { month: "short", day: "numeric" });
        workspaceCreationRef.current = {
          request_id: secureRequestId(),
          title: `Workspace ${day}`,
          body: "",
          folder: scope.kind === "folder" ? scope.path : "",
          canvas: { items: [], edges: [] },
        };
      }
      const saved = await reportsApi.create(workspaceCreationRef.current);
      workspaceCreationRef.current = null;
      const savedDetail = { report: saved, backlinks: [], outlinks: [], can_edit: true, marks: [] };
      void loadAll();
      window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: { report_id: saved.id } }));
      if (navigation && !navigation.current()) return;
      if (onNavigate) requestSelection({ id: saved.id, detail: savedDetail, workspace: true, collection: "workspaces" }, navigation);
      else {
        const current = selectionRequests.begin();
        ownReader(current);
        setMode("read");
        draftRef.current = null;
        setDraft(null);
        selectedRef.current = saved.id;
        setSelected(saved.id);
        setDetail(savedDetail);
      }
    } catch {
      if (navigation && !navigation.current()) return;
      setPanelFailure({ kind: "workspace", message: "Could not start a workspace." });
    } finally {
      creatingWorkspaceRef.current = false;
      setCreatingWorkspace(false);
    }
  };

  const retryPanelFailure = () => {
    const failure = panelFailure;
    if (!failure) return;
    setPanelFailure(null);
    if (failure.kind === "workspace") {
      void newWorkspace(true);
      return;
    }
    if (failure.kind === "link") {
      openWiki(failure.title);
      return;
    }
    if (selectedRef.current === failure.id) loadDetail(failure.id);
  };

  const startEdit = (point: FocusPoint | null = null) => {
    if (!detail || revision || detail.report.kind === "canvas") return;
    onBeginNavigation?.();
    detailLoader.invalidate();
    editorRef.current += 1;
    creatingRef.current = null;
    setFocusPoint(point);
    const nextDraft = draftOf(detail.report);
    draftRef.current = nextDraft;
    setDraft(nextDraft);
    baseRef.current = detail.report;
    showConflict(null);
    setMode("edit");
    setSource(false);
    setSaveState("idle");
    setError(null);
  };

  const startEditRef = useRef(startEdit);
  startEditRef.current = startEdit;

  const save = async () => {
    if (selectedRef.current) {
      await persist();
      return;
    }
    const editor = editorRef.current;
    const submission = draftRef.current;
    if (!submission || creatingRef.current === editor) return;
    if (!submission.title.trim()) {
      setError("Give it a title first.");
      return;
    }
    if (byteLength(submission.body) > MAX_BYTES) {
      setError("Pages are at most 512 KB. Split it into linked pages with [[Title]] links.");
      return;
    }
    onBeginNavigation?.();
    creatingRef.current = editor;
    setSaving(true);
    setError(null);
    const tagList = submission.tags.split(",").map((t) => t.trim()).filter(Boolean);
    try {
      const saved = await reportsApi.create({ title: submission.title, body: submission.body, folder: submission.folder, tags: tagList });
      const savedDetail: ReportDetail = { report: saved, backlinks: [], outlinks: [], can_edit: true, marks: [] };
      seedReportDetailCache(queryClient, getWorldScopeTag(), savedDetail);
      const savedBrief: ReportBrief = {
        id: saved.id,
        title: saved.title,
        slug: saved.slug,
        folder: saved.folder,
        tags: saved.tags,
        pinned: saved.pinned,
        visibility: saved.visibility,
        revision: saved.revision,
        task_id: saved.task_id,
        size: saved.body.length,
        kind: saved.kind,
        format: saved.format,
        excerpt: saved.body.slice(0, 200),
        owner_user_id: saved.owner_user_id,
        author_user_id: saved.author_user_id,
        author_agent_id: saved.author_agent_id,
        updated_at: saved.updated_at,
        created_at: saved.created_at,
        item_count: 0,
        open_marks: 0,
      };
      setAll(all ? [savedBrief, ...all.filter((r) => r.id !== saved.id)] : [savedBrief]);
      void loadAll();
      window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: { report_id: saved.id } }));
      if (editorRef.current !== editor || selectedRef.current !== null || !draftRef.current) return;
      const savedDraft = draftOf(saved);
      const nextDraft = rebaseDraft(draftRef.current, submission, savedDraft).draft;
      selectedRef.current = saved.id;
      const current = selectionRequests.begin();
      ownReader(current);
      setSelected(saved.id);
      setDetail(savedDetail);
      draftRef.current = nextDraft;
      setDraft(nextDraft);
      baseRef.current = saved;
      setSaveState(same(nextDraft, savedDraft) ? "saved" : "idle");
    } catch (e) {
      if (editorRef.current !== editor || selectedRef.current !== null || !draftRef.current) return;
      setError(e instanceof Error && e.message ? e.message : "Could not save. Try again.");
    } finally {
      if (creatingRef.current === editor) {
        creatingRef.current = null;
        setSaving(false);
      }
    }
  };

  const beginReportAction = (id: string) => {
    const navigation = onBeginNavigation?.();
    const action = actionRequests.begin();
    const reader = readerCurrentRef.current;
    const editor = editorRef.current;
    return () => (!navigation || navigation.current()) && action() && reader() && selectedRef.current === id && editorRef.current === editor;
  };

  const patch = async (change: { pinned?: boolean; visibility?: "private" | "public" }) => {
    if (!detail) return;
    const id = detail.report.id;
    const current = beginReportAction(id);
    const prevDetail = detail;
    const prevList = all;
    const optimisticDetail: ReportDetail = { ...detail, report: { ...detail.report, ...change } };
    setError(null);
    setDetail(optimisticDetail);
    seedReportDetailCache(queryClient, getWorldScopeTag(), optimisticDetail);
    if (prevList) {
      setAll(prevList.map((r) => (r.id === id ? { ...r, ...change } : r)));
    }
    try {
      const updated = await reportsApi.update(id, change);
      if (current()) {
        const nextDetail: ReportDetail = { ...optimisticDetail, report: { ...optimisticDetail.report, ...updated } };
        seedReportDetailCache(queryClient, getWorldScopeTag(), nextDetail);
        setDetail(nextDetail);
      }
      void loadAll();
    } catch {
      if (current()) {
        setDetail(prevDetail);
        seedReportDetailCache(queryClient, getWorldScopeTag(), prevDetail);
        if (prevList) setAll(prevList);
        setError("That change did not save. Try again.");
      }
    }
  };

  const remove = async () => {
    if (!detail || !(await confirmAction(`Delete "${detail.report.title}" and its history for good?`, { action: "Delete", danger: true }))) return;
    const id = detail.report.id;
    const prevDetail = detail;
    const prevList = all;
    const current = beginReportAction(id);
    setError(null);
    deletedRef.current.add(id);
    if (prevList) setAll(prevList.filter((r) => r.id !== id));
    queryClient.removeQueries({ queryKey: qk.scoped(getWorldScopeTag()).reportDetail(id) });
    const selection = selectionRequests.begin();
    ownReader(selection);
    selectedRef.current = null;
    setDetail(null);
    setMissing(false);
    setSelected(null);
    try {
      await reportsApi.remove(id);
      void loadAll();
      window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: { report_id: id, collection_only: true } }));
    } catch {
      deletedRef.current.delete(id);
      if (prevList) setAll(prevList);
      seedReportDetailCache(queryClient, getWorldScopeTag(), prevDetail);
      if (current() || selectedRef.current === null) {
        selectedRef.current = id;
        setSelected(id);
        setDetail(prevDetail);
        setError("Could not delete this page. Try again.");
      }
    }
  };
  const restore = async (n: number) => {
    if (!detail || !(await confirmAction(`Restore revision ${n}? The current text stays in the history.`, { action: "Restore" }))) return;
    const id = detail.report.id;
    const current = beginReportAction(id);
    setError(null);
    try {
      await reportsApi.restore(id, n);
    } catch {
      if (current()) setError(`Could not restore revision ${n}. Try again.`);
      return;
    }
    void loadAll();
    if (!current()) return;
    clearRevision();
    modeRef.current = "read";
    setMode(modeRef.current);
    loadDetail(id, current);
  };

  const copyLink = async () => {
    if (detail) await copy(detail.report.kind === "canvas" ? workspaceHref(window.location.origin, detail.report.id) : worldUrl("report", detail.report.id));
  };

  const htmlPage = isHtmlPage(detail?.report);
  const [fullPage, setFullPage] = useState(false);
  useEffect(() => setFullPage(false), [detail?.report.id]);
  useEffect(() => {
    if (!fullPage) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      takeEscape(e);
      setFullPage(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [fullPage]);
  const shownMarkdown = () => (detail ? (htmlPage ? revision?.body ?? detail.report.body : asMarkdown(revision?.title ?? detail.report.title, revision?.body ?? detail.report.body)) : "");

  const copyMarkdown = async () => {
    if (detail) await copyText(shownMarkdown());
  };

  const downloadMarkdown = () => {
    if (!detail) return;
    const title = revision?.title ?? detail.report.title;
    const name = `${fileSlug(title, "page")}${revision ? `-revision-${revision.revision}` : ""}`;
    if (htmlPage) downloadText(shownMarkdown(), `${name}.html`, "text/html;charset=utf-8");
    else downloadText(shownMarkdown(), `${name}.md`);
  };

  const [activeHeading, setActiveHeading] = useState<string | null>(null);
  useEffect(() => {
    const box = readerRef.current;
    if (!box || headings.length < 2) {
      setActiveHeading(null);
      return;
    }
    let raf = 0;
    const measure = () => {
      raf = 0;
      const top = box.getBoundingClientRect().top + box.clientHeight * 0.25;
      let current: string | null = headings[0]?.id ?? null;
      for (const h of headings) {
        const el = box.querySelector<HTMLElement>(`#${CSS.escape(h.id)}`);
        if (!el) continue;
        if (el.getBoundingClientRect().top <= top) current = h.id;
        else break;
      }
      if (box.scrollTop + box.clientHeight >= box.scrollHeight - 4) current = headings[headings.length - 1].id;
      setActiveHeading(current);
    };
    const onScroll = () => {
      if (!raf) raf = requestAnimationFrame(measure);
    };
    measure();
    box.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      box.removeEventListener("scroll", onScroll);
      cancelAnimationFrame(raf);
    };
  }, [headings]);
  const jump = (id: string) => {
    const el = readerRef.current?.querySelector(`#${CSS.escape(id)}`);
    scrollWithin(el, { block: "start", smooth: true });
    setActiveHeading(id);
    setTocOpen(false);
  };

  const toggleFolder = (path: string) =>
    setOpenFolders((cur) => {
      const next = new Set(cur);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  const pickFolder = (path: string) => {
    setScope({ kind: "folder", path });
    setOpenFolders((cur) => new Set([...cur, ...folderParts(path).map((_, i, parts) => parts.slice(0, i + 1).join("/"))]));
  };

  const readerOpen = Boolean(selected) || mode === "edit";
  readerOpenRef.current = readerOpen;
  const libraryCollapsed = readerOpen ? !readerLibrary : libraryHidden;

  const firstLoadFailed = all === null && listError;
  const sidebar = firstLoadFailed ? null : (
    <nav aria-label={collection === "workspaces" ? "Workspace folders" : "Page folders"}>
      <div className="space-y-0.5 @max-2xl/lib:flex @max-2xl/lib:flex-wrap @max-2xl/lib:gap-1.5 @max-2xl/lib:space-y-0">
        <ScopeButton active={scope.kind === "all"} onClick={() => setScope({ kind: "all" })} icon={Files} label={collection === "workspaces" ? "All workspaces" : "All pages"} count={visible.length} />
        {visible.some((r) => r.pinned) && (
          <ScopeButton active={scope.kind === "pinned"} onClick={() => setScope({ kind: "pinned" })} icon={PushPinSimple} label="Pinned" count={visible.filter((r) => r.pinned).length} />
        )}
        {!SOLO && visible.some((r) => r.shared) && (
          <ScopeButton active={scope.kind === "shared"} onClick={() => setScope({ kind: "shared" })} icon={UsersThree} label="Shared with you" count={visible.filter((r) => r.shared).length} />
        )}
      </div>
      {tree.length > 0 && (
        <>
          <SideHeading>Folders</SideHeading>
          <ul className="space-y-0.5">
            {tree.map((n) => (
              <FolderRow key={n.path} node={n} depth={0} scope={scope} open={openFolders} onToggle={toggleFolder} onPick={pickFolder} />
            ))}
          </ul>
        </>
      )}
      {tags.length > 0 && (
        <>
          <SideHeading>Tags</SideHeading>
          <div className="flex flex-wrap gap-1 px-2">
            {tags.slice(0, 30).map(([t, n]) => {
              const active = scope.kind === "tag" && scope.tag === t;
              return (
                <button
                  key={t}
                  type="button"
                  onClick={() => setScope(active ? { kind: "all" } : { kind: "tag", tag: t })}
                  aria-pressed={active}
                  className={cn(
                    "inline-flex items-center gap-0.5 rounded-[0.3rem] border px-1.5 py-0.5 text-w-xs",
                    FOCUS,
                    active ? "border-w-teal/60 bg-w-aqua font-medium text-w-link" : "border-w-line bg-w-paper/60 text-w-text2 hover:border-w-line2 hover:text-w-text",
                  )}
                >
                  <Hash size={10} weight="bold" className="opacity-50" />
                  {t}
                  <span className="ml-0.5 tabular-nums opacity-50">{n}</span>
                </button>
              );
            })}
          </div>
        </>
      )}
    </nav>
  );

  const libraryEmpty = (all !== null ? !listError && collectionItems.length === 0 : lastLibraryEmpty[collection] === true) && !query.trim();
  useEffect(() => {
    if (all !== null && !listError) rememberLibraryEmpty(collection, collectionItems.length === 0);
  }, [all, listError, collection, collectionItems.length]);
  const libraryShut = libraryCollapsed || (libraryEmpty && !readerOpen);
  const scopeLabel = scope.kind === "all" ? collection === "workspaces" ? "All workspaces" : "All pages" : scope.kind === "pinned" ? "Pinned" : scope.kind === "shared" ? "Shared with you" : scope.kind === "folder" ? folderParts(scope.path).slice(-1)[0] : `#${scope.tag}`;
  const searchPending = Boolean(query.trim() && !searchError && (searching || hitQuery !== query.trim() || hitScope !== scopeKey));
  const searchSettled = Boolean(query.trim() && !searchPending && !searchError);

  const list = (
    <div className={cn(query.trim() ? "" : "mt-4 border-t border-w-line pt-3")}>
      <h3 className={cn("mb-2 flex items-center justify-between px-2.5 text-w-sm font-semibold text-w-strong", !query.trim() && scope.kind === "all" && "sr-only")}>
        <span className="truncate">{query.trim() ? "Results" : scopeLabel}</span>
        {(query.trim() ? searchSettled : all !== null && !listError) && <span className={COUNT}>{shown.length}</span>}
      </h3>
      <ul
        ref={listRef}
        key={all === null ? "loading" : "ready"}
        className="animate-w-fade space-y-0.5 motion-reduce:animate-none"
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
          const rows = [...(listRef.current?.querySelectorAll<HTMLButtonElement>("button[data-report]") ?? [])];
          const at = rows.indexOf(document.activeElement as HTMLButtonElement);
          if (at < 0) return;
          e.preventDefault();
          const next = rows[at + (e.key === "ArrowDown" ? 1 : -1)];
          if (next) {
            next.focus();
            requestSelection({ id: next.dataset.report ?? null });
          }
        }}
      >
        {!query.trim() && all === null && !listError ? (
          <li><ListSkeleton rows={6} compact label="Opening the library" /></li>
        ) : !query.trim() && listError ? (
          <li className="px-1 py-1">
            <InlineError onRetry={() => loadAll()}>{all === null ? "Could not load." : "Could not refresh."}</InlineError>
          </li>
        ) : query.trim() && searchError ? (
          <li className="px-1 py-1">
            <InlineError
              onRetry={() => {
                setSearchError(false);
                setSearching(true);
                setSearchRetry((value) => value + 1);
              }}
            >
              Could not search.
            </InlineError>
          </li>
        ) : query.trim() && searchPending ? (
          <li className="px-2.5 py-2 text-w-sm text-w-muted"><Shimmer>Searching the library</Shimmer></li>
        ) : (query.trim() ? searchSettled : all !== null) && shown.length === 0 ? (
          <ListEmpty as="li" search={!!query.trim()}>{query.trim() ? `No ${collection} match.` : visible.length ? "Nothing here yet." : `No ${collection} yet.`}</ListEmpty>
        ) : null}
        {(!query.trim() || searchSettled) && shown.map((r) => {
          const agent = r.author_agent_id ? agents.find((a) => a.id === r.author_agent_id) : undefined;
          const on = selected === r.id;
          return (
            <li key={r.id}>
              <button
                type="button"
                data-report={r.id}
                {...(pane ? {} : companionSourceProps<HTMLButtonElement>({ kind: "report", id: r.id, title: r.title, canvas: r.kind === "canvas" && !r.practice }))}
                {...prefetchers.reportProps(r.id)}
                onClick={(e) => {
                  if (!pane && opensInNewTab(e) && openCompanionSource({ kind: "report", id: r.id, title: r.title, canvas: r.kind === "canvas" && !r.practice }, undefined, true)) return;
                  requestSelection(workspaceList && r.kind === "canvas" && !r.practice ? { id: r.id, workspace: true, collection: "workspaces" } : { id: r.id });
                }}
                onAuxClick={(e) => {
                  if (pane || e.button !== 1) return;
                  e.preventDefault();
                  openCompanionSource({ kind: "report", id: r.id, title: r.title, canvas: r.kind === "canvas" && !r.practice }, undefined, true);
                }}
                aria-current={on}
                className={cn("w-full rounded-lg px-2.5 py-2.5 text-left", FOCUS, "focus-visible:ring-offset-0", on ? "bg-w-paper ring-1 ring-inset ring-w-line2" : "hover:bg-w-paper/60")}
              >
                <span className="flex items-start gap-2">
                  <span className="min-w-0 flex-1 text-w-sm font-semibold leading-snug text-w-strong">{r.title}</span>
                  {r.practice ? (
                    <span className={cn(PILL_INFO, "mt-0.5 shrink-0 gap-1")} title={`Practice workspace for ${subjectLabel(r.practice.subject)}`}>
                      <Student size={11} weight="bold" aria-hidden />
                      {subjectLabel(r.practice.subject)}
                    </span>
                  ) : r.kind === "canvas" && (r.item_count > 0 || r.open_marks > 0) && (
                    <span className={cn(PILL_INFO, "mt-0.5 shrink-0 gap-1")} title={`Workspace with ${r.item_count} ${r.item_count === 1 ? "item" : "items"}${r.open_marks ? ` and ${r.open_marks} open ${r.open_marks === 1 ? "mark" : "marks"}` : ""}`}>
                      <SquaresFour size={11} weight="bold" aria-hidden />
                      {r.item_count > 0 ? `${r.item_count} ${r.item_count === 1 ? "item" : "items"}` : `${r.open_marks} open`}
                    </span>
                  )}
                  {!SOLO && r.shared && <UsersThree size={12} weight="bold" className="mt-1 shrink-0 text-w-link" aria-label="Shared with you" />}
                  {r.pinned && <PushPinSimple size={12} weight="fill" className="mt-1 shrink-0 text-w-faint" aria-label="Pinned" />}
                </span>
                <span className="mt-0.5 line-clamp-2 text-w-xs leading-relaxed text-w-text2">{excerptText(r.excerpt) || "Empty"}</span>
                <span className="mt-1.5 flex min-w-0 items-center gap-1.5 text-w-2xs text-w-muted">
                  {agent && <AgentFace agent={agent} size={16} />}
                  <RelativeTime at={r.updated_at} className="shrink-0" />
                  {r.folder && (
                    <>
                      <span aria-hidden>·</span>
                      <span className="min-w-0 truncate">{r.folder}</span>
                    </>
                  )}
                  {!SOLO && r.visibility === "public" && <Globe size={11} weight="bold" className="ml-auto shrink-0" aria-label="Public" />}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );

  const reportAuthor = report?.author_agent_id ? agents.find((a) => a.id === report.author_agent_id) : undefined;
  const liveCard = (source: string, index: number) => (
    <ReportCard source={source} stateKey={`report:${report?.id ?? "none"}:${revision ? `r${revision.revision}` : "live"}:${index}`} report={report && !revision ? report : null} author={reportAuthor} handles={handles} onOpenAgent={onOpenAgent} />
  );
  const practice = usePracticeThis(report?.id ?? "");
  const ownReport = Boolean(report && meId && report.owner_user_id === meId);
  const focusAttempt = report && focus?.id && report.id.startsWith(focus.id) ? attemptFromItem(focus.item) : null;
  const lessonRedirect = report && !revision && report.practice && detail?.lesson && ownReport && !keptInReport(report.id) ? report.id : null;
  useEffect(() => {
    if (lessonRedirect) openAcademy({ reportId: lessonRedirect, attemptId: focusAttempt, request: focus?.request });
  }, [lessonRedirect, focusAttempt, focus?.request]);
  const reportRunner = useRunCommand(revision ? null : reportAuthor, meId, {
    where: reportAuthor ? (reportAuthor.runner_name ? `on ${reportAuthor.runner_name}, output goes to ${reportAuthor.name}'s chat` : `on ${reportAuthor.name}'s device, output goes to its chat`) : undefined,
  });

  const titles = useMemo(() => {
    const unique = new Map<string, string>();
    for (const report of linkedReports) if (!unique.has(report.title.toLowerCase())) unique.set(report.title.toLowerCase(), report.title);
    return [...unique.values()];
  }, [linkedReports]);
  const focusBody = () => {
    const box = readerRef.current;
    const target = box?.querySelector<HTMLElement>(".ProseMirror") ?? box?.querySelector<HTMLTextAreaElement>("textarea[data-source]");
    target?.focus();
  };
  const status =
    saveState === "saving" ? (
      <Shimmer>Saving</Shimmer>
    ) : saveState === "failed" ? (
      <span className="text-w-danger">Not saved</span>
    ) : selected && dirty ? (
      <span>Editing</span>
    ) : saveState === "saved" ? (
      <span className="inline-flex items-center gap-1">
        <Check size={12} weight="bold" className="text-w-ok" /> Saved
      </span>
    ) : selected ? (
      <span>Changes save as you type</span>
    ) : (
      <span>New page</span>
    );

  const editor = draft && (
    <div className="mx-auto flex w-full max-w-6xl gap-12 px-5 pb-20 pt-5 @xl/reader:px-10 @xl/reader:pt-6 @4xl/reader:px-14">
      <article className="mx-auto min-w-0 max-w-[72ch] flex-1">
        <header className="mb-6">
          <div className="mb-6 flex flex-wrap items-center gap-2">
            <span className="flex min-w-0 flex-1 items-center gap-1.5 text-w-xs text-w-muted" aria-live="polite">
              <PencilSimple size={13} className="shrink-0" />
              {status}
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => setSource((v) => !v)}
                aria-pressed={source}
                title={source ? "Back to the page view" : "Edit the raw markdown"}
                className={cn(TOOL_BTN, source && "bg-w-sand text-w-strong")}
              >
                <Code size={15} />
                <span className="hidden @md/reader:inline">Markdown</span>
              </button>
              {selected ? (
                <button type="button" onClick={() => void leaveEdit()} className={cn(BTN_PRIMARY, "ml-1")} title="Save and stop editing (Esc)">
                  Done
                </button>
              ) : (
                <>
                  <button type="button" onClick={() => void leaveEdit()} className={BTN_SECONDARY}>
                    Cancel
                  </button>
                  <button type="button" onClick={() => void save()} disabled={saving} className={BTN_PRIMARY}>
                    {saving ? <Shimmer>Creating</Shimmer> : "Create page"}
                  </button>
                </>
              )}
            </div>
          </div>
          {conflict && (
            <div role="alert" className="mb-6 rounded-lg bg-w-warn/15 px-4 py-3 text-w-sm text-w-text">
              <p>
                Someone changed the {fieldList(conflict.fields)} while you were editing. Keep mine saves yours over theirs, and a version saved by someone else stays in History. Use theirs swaps in their {fieldList(conflict.fields)} and keeps the rest of your changes.
              </p>
              <div className="mt-3 flex flex-wrap gap-2">
                <button type="button" onClick={() => settleConflict("mine")} className={BTN_PRIMARY_SM}>
                  Keep mine
                </button>
                <button type="button" onClick={() => settleConflict("theirs")} className={BTN_SECONDARY_SM}>
                  Use theirs
                </button>
              </div>
            </div>
          )}
          <textarea
            ref={grow}
            rows={1}
            value={draft.title}
            onChange={(e) => {
              grow(e.target);
              changeDraft((current) => ({ ...current, title: e.target.value.replace(/\n/g, " ") }));
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" || (e.key === "ArrowDown" && e.currentTarget.selectionStart === e.currentTarget.value.length)) {
                e.preventDefault();
                focusBody();
              }
              if ((e.metaKey || e.ctrlKey) && e.key === "s") {
                e.preventDefault();
                void save();
              }
            }}
            placeholder="Untitled"
            aria-label="Title"
            autoFocus={!draft.title}
            className="block w-full resize-none overflow-hidden bg-transparent text-[2.1rem] font-bold leading-[1.15] tracking-[-0.02em] text-w-strong outline-hidden placeholder:text-w-faint @xl/reader:text-[2.5rem]"
          />
          <dl className="mt-5 grid grid-cols-[7.5rem_minmax(0,1fr)] items-center gap-x-3 border-b-2 border-w-line pb-5 @xl/reader:grid-cols-[9rem_minmax(0,1fr)]">
            <Property icon={Folder} label="Folder">
              <input
                list="report-folders"
                value={draft.folder}
                onChange={(e) => changeDraft((current) => ({ ...current, folder: e.target.value }))}
                placeholder="Empty, like research/infra"
                aria-label="Folder"
                className="-mx-1.5 min-w-0 flex-1 rounded-md bg-transparent px-1.5 py-0.5 text-w-sm text-w-text outline-hidden placeholder:text-w-faint hover:bg-w-sand/70 focus:bg-w-field focus:ring-1 focus:ring-inset focus:ring-w-ink/40"
              />
              <datalist id="report-folders">
                {folders.map((f) => (
                  <option key={f} value={f} />
                ))}
              </datalist>
            </Property>
            <Property icon={Hash} label="Tags">
              <input
                value={draft.tags}
                onChange={(e) => changeDraft((current) => ({ ...current, tags: e.target.value }))}
                placeholder="Empty, comma separated"
                aria-label="Tags"
                className="-mx-1.5 min-w-0 flex-1 rounded-md bg-transparent px-1.5 py-0.5 text-w-sm text-w-text outline-hidden placeholder:text-w-faint hover:bg-w-sand/70 focus:bg-w-field focus:ring-1 focus:ring-inset focus:ring-w-ink/40"
              />
            </Property>
          </dl>
        </header>
        {source ? (
          <textarea
            ref={grow}
            data-source
            value={draft.body}
            onChange={(e) => {
              grow(e.target);
              changeDraft((current) => ({ ...current, body: e.target.value }));
            }}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === "s") {
                e.preventDefault();
                void save();
              }
            }}
            placeholder="Write in markdown. Link other pages with [[Their title]]."
            aria-label="Page markdown"
            spellCheck
            className="block min-h-[40vh] w-full resize-none overflow-hidden bg-transparent font-mono text-w-base leading-relaxed text-w-text outline-hidden placeholder:text-w-faint"
          />
        ) : (
          <DocEditor
            key={selected ?? "new"}
            value={draft.body}
            onChange={(body) => changeDraft((current) => ({ ...current, body }))}
            onLossy={() => {
              setSource(true);
              setError("This page uses formatting the editor cannot keep, so it opened as markdown.");
            }}
            onSave={() => void save()}
            titles={titles}
            autoFocus={Boolean(draft.title)}
            focusPoint={focusPoint}
          />
        )}
        {error && <p className="mt-4 text-w-sm text-w-danger">{error}</p>}
        <p className="mt-6 flex flex-wrap items-center gap-x-3 gap-y-1 border-t-2 border-w-line pt-3 text-w-xs text-w-muted">
          <KeyHints
            hints={[
              { keys: ["/"], label: "Blocks" },
              { keys: ["[", "["], label: "Link a page" },
              { keys: [isMac() ? "⌘" : "Ctrl", "S"], label: "Save" },
              { keys: ["Esc"], label: selected ? "Done" : "Cancel" },
            ]}
          />
          <span className="ml-auto tabular-nums">{sizeLabel(byteLength(draft.body))} of 512 KB</span>
        </p>
      </article>
    </div>
  );

  const toc = headings.length > 1 && (
    <div>
      <h3 className="mb-2.5 text-w-xs font-medium text-w-muted">On this page</h3>
      <ul className="space-y-0.5 border-l-2 border-w-line">
        {headings.map((h, i) => (
          <li key={`${h.id}-${i}`}>
            <button
              type="button"
              onClick={() => jump(h.id)}
              aria-current={activeHeading === h.id ? "location" : undefined}
              className={cn(
                "-ml-0.5 block w-full truncate border-l-2 py-1.5 pr-1 text-left text-w-sm",
                activeHeading === h.id ? "border-w-teal font-medium text-w-strong" : "border-transparent text-w-muted hover:border-w-line2 hover:text-w-text",
              )}
              style={{ paddingLeft: `${0.5 + (h.depth - 1) * 0.7}rem` }}
            >
              {h.text}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );

  const pageChrome = !pane && Boolean(report && detail && report.kind === "doc" && !report.practice && mode === "read" && collection === "reports" && selected);
  const pageFolder = report?.folder ? (
    <nav aria-label="Folder" className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden text-w-sm text-w-muted">
      <FolderSimple size={14} className="shrink-0" />
      {folderParts(report.folder).map((part, i, parts) => (
        <span key={i} className={cn("flex min-w-0 items-center gap-1", i === parts.length - 1 ? "truncate" : "shrink-0")}>
          {i > 0 && <CaretRight size={10} weight="bold" className="shrink-0 text-w-faint" />}
          <button type="button" onClick={() => pickFolder(parts.slice(0, i + 1).join("/"))} className="truncate rounded px-0.5 hover:text-w-text">
            {part}
          </button>
        </span>
      ))}
    </nav>
  ) : null;
  const pageTools = report && detail ? (
    <>
      {htmlPage && !revision && (
        <button type="button" onClick={() => setFullPage(true)} className={TOOL_BTN} title="Show the page on its own">
          <ArrowsOut size={15} />
          <span>Full screen</span>
        </button>
      )}
      {detail.can_edit && !revision && report.kind !== "canvas" && !htmlPage && (
        <button type="button" onClick={() => startEdit()} className={TOOL_BTN} title="Edit (E, or double-click the page)">
          <PencilSimple size={15} />
          <span>Edit</span>
        </button>
      )}
      {(htmlPage && !revision || (detail.can_edit && !revision && report.kind !== "canvas" && !htmlPage)) && (
        <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-w-line" />
      )}
      <button type="button" onClick={() => void copyMarkdown()} className={copiedText ? TOOL_BTN : TOOL_ICON} aria-label={htmlPage ? "Copy the HTML" : "Copy as Markdown"} title={htmlPage ? "Copy the page's HTML" : revision ? `Copy revision ${revision.revision} as Markdown` : "Copy the whole page as Markdown"}>
        {copiedText ? <Check size={15} weight="bold" className="text-w-ok" /> : <Copy size={16} />}
        {copiedText && <span>Copied</span>}
      </button>
      <button type="button" onClick={() => void copyLink()} className={copied ? TOOL_BTN : TOOL_ICON} aria-label="Copy a share link" title="Copy a link. Paste it in chat to share it as a card">
        {copied ? <Check size={15} weight="bold" className="text-w-ok" /> : <LinkIcon size={16} />}
        {copied && <span>Link copied</span>}
      </button>
      {ownReport && !revision && !htmlPage && (
        <button type="button" onClick={practice.run} disabled={practice.busy} className={practice.busy ? TOOL_BTN : TOOL_ICON} aria-label="Practice this" title={practice.error ?? PRACTICE_THIS_HINT}>
          <GraduationCap size={16} />
          {practice.busy && <span>Making the lesson</span>}
        </button>
      )}
      <button type="button" onClick={downloadMarkdown} title={htmlPage ? "Download as an HTML file" : "Download as a Markdown file"} aria-label={htmlPage ? "Download as an HTML file" : "Download as a Markdown file"} className={TOOL_ICON}>
        <DownloadSimple size={16} />
      </button>
      <button
        type="button"
        onClick={() => setHistoryOpen(mode !== "history")}
        aria-pressed={mode === "history"}
        title="History"
        aria-label="History"
        className={cn(TOOL_ICON, mode === "history" && "bg-w-sand text-w-strong")}
      >
        <ClockCounterClockwise size={16} />
      </button>
      {detail.can_edit && (
        <button
          type="button"
          onClick={() => void patch({ pinned: !report.pinned })}
          aria-pressed={report.pinned}
          title={report.pinned ? "Unpin" : "Pin"}
          aria-label={report.pinned ? "Unpin" : "Pin"}
          className={cn(TOOL_ICON, report.pinned && "text-w-strong")}
        >
          <PushPinSimple size={16} weight={report.pinned ? "fill" : "regular"} />
        </button>
      )}
      {detail.can_edit && <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-w-line" />}
      {detail.can_edit && (
        <button type="button" onClick={() => void remove()} title="Delete" aria-label="Delete" className={cn(TOOL_ICON, "hover:bg-w-rose hover:text-w-danger")}>
          <Trash size={16} />
        </button>
      )}
    </>
  ) : null;
  const pageBar = pageChrome && report ? (
    <div className={VIEW_BAR}>
      <button type="button" onClick={openLibrary} aria-label="Back to all pages" className={TOOL_ICON}>
        <ArrowLeft size={16} weight="bold" />
      </button>
      {pageFolder}
      <div className="-mr-1 ml-auto flex min-w-0 items-center gap-0.5 overflow-x-auto py-0.5 pr-1 scrollbar-none">{pageTools}</div>
    </div>
  ) : null;
  const welcomeGuide = Boolean(report && detail && isWelcomePage(report) && !revision && !htmlPage && mode !== "history");
  const reader = report && (
    <div key={`${report.id}:${revision?.revision ?? "live"}`} className={cn("mx-auto flex w-full max-w-6xl gap-12 px-5 pb-20 motion-safe:animate-w-rise @xl/reader:px-10 @4xl/reader:px-14 pt-5 @xl/reader:pt-6")}>
      <article className={cn("mx-auto min-w-0 flex-1", !htmlPage && (welcomeGuide ? "max-w-5xl" : "max-w-[72ch]"))}>
        <header className={welcomeGuide ? undefined : "mb-8"}>
          {practice.error && (
            <p role="alert" className="mb-2 text-w-sm text-w-danger">
              {practice.error}
            </p>
          )}
          {!pageChrome && (
            <div className="mb-6 flex flex-wrap items-center gap-x-2 gap-y-1.5">
              {report.folder && <div className="order-1 flex min-w-0 flex-1 items-center gap-1.5">{pageFolder}</div>}
              <div className={cn("order-3 -mx-1 flex max-w-full basis-full items-center gap-0.5 overflow-x-auto px-1 py-0.5 scrollbar-none", report.folder ? "@2xl/reader:order-2 @2xl/reader:ml-auto @2xl/reader:basis-auto" : "@lg/reader:order-2 @lg/reader:ml-auto @lg/reader:basis-auto")}>
                {pageTools}
              </div>
            </div>
          )}
          {error && (
            <p role="alert" className="mb-4 rounded-lg border border-w-danger/40 bg-w-rose px-3 py-2 text-w-sm text-w-danger">
              {error}
            </p>
          )}
          <h2 className={cn("text-w-2xl font-bold leading-tight tracking-[-0.02em] text-w-strong @xl/reader:text-w-3xl", welcomeGuide && "sr-only")}>{revision ? revision.title : report.title}</h2>
          <dl className={cn("mt-5 grid grid-cols-[7.5rem_minmax(0,1fr)] gap-x-3 border-b border-w-line pb-5 @xl/reader:grid-cols-[9rem_minmax(0,1fr)]", welcomeGuide && "hidden")}>
            <Property icon={UserCircle} label="Author">{author(report.author_agent_id, report.author_user_id)}</Property>
            <Property icon={Clock} label="Updated">
              <RelativeTime at={report.updated_at} />
              <span className="text-w-muted">· {htmlPage ? "HTML page" : readMinutes(byteLength(report.body))} · revision {report.revision}</span>
            </Property>
            {!SOLO && report.kind === "doc" && !report.practice && (detail.can_manage || detail.share_url) && (
              <Property icon={LinkIcon} label="Public link">
                <PageShare id={report.id} url={detail.share_url ?? null} canManage={Boolean(detail.can_manage)} onChange={() => loadDetail(report.id, () => selectedRef.current === report.id)} />
              </Property>
            )}
            {!SOLO && (
              <Property icon={report.visibility === "public" ? Globe : Lock} label="Access">
                {detail.can_edit ? (
                  <button
                    type="button"
                    onClick={() => void patch({ visibility: report.visibility === "public" ? "private" : "public" })}
                    title={report.visibility === "public" ? "Make private" : "Share with everyone"}
                    className={cn(report.visibility === "public" ? PILL_INFO : PILL_NEUTRAL, "hover:border-w-ink")}
                  >
                    {report.visibility === "public" ? <Globe size={11} weight="bold" /> : <Lock size={11} weight="bold" />}
                    {report.visibility === "public" ? "Everyone can read" : "Only you"}
                  </button>
                ) : (
                  <span className={cn(report.visibility === "public" ? PILL_INFO : PILL_NEUTRAL)}>{report.visibility === "public" ? "Everyone can read" : "Private"}</span>
                )}
              </Property>
            )}
            {report.tags.length > 0 && (
              <Property icon={Hash} label="Tags">
                {report.tags.map((t) => (
                  <button key={t} type="button" onClick={() => setScope({ kind: "tag", tag: t })} className="rounded-md bg-w-sand px-2 py-0.5 text-w-xs text-w-text2 hover:bg-w-line hover:text-w-text">
                    {t}
                  </button>
                ))}
              </Property>
            )}
          </dl>
        </header>
        {mode === "history" && (
          <section aria-label="Revision history" className="mb-8 rounded-xl border border-w-line bg-w-card/70 p-4">
            <div className="mb-2 flex items-center justify-between gap-2">
              <h3 className="text-w-base font-semibold">History</h3>
              {revision && (
                <button type="button" onClick={showCurrentRevision} className="text-w-xs text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link">
                  Back to the current text
                </button>
              )}
            </div>
            {revisions === null ? (
              <p className="text-w-sm text-w-muted">
                <Shimmer>Reading the history</Shimmer>
              </p>
            ) : (
              <ul className="max-h-64 space-y-1 overflow-y-auto">
                {revisions.map((rv) => {
                  const current = rv.revision === report.revision;
                  const viewing = revision?.revision === rv.revision;
                  return (
                    <li key={rv.revision} className={cn("flex items-center gap-2 rounded-lg px-2 py-1.5 text-w-sm", viewing ? "bg-w-sand ring-1 ring-inset ring-w-line2" : "hover:bg-w-sand/70")}>
                      <button
                        type="button"
                        onClick={() =>
                          current
                            ? showCurrentRevision()
                            : showRevision(report.id, rv.revision)
                        }
                        className="flex min-w-0 flex-1 items-center gap-2 text-left"
                      >
                        <span className="w-8 shrink-0 tabular-nums text-w-muted">r{rv.revision}</span>
                        <span className="min-w-0 flex-1 truncate">
                          {author(rv.author_agent_id, rv.author_user_id)}
                          {rv.title !== report.title && <span className="text-w-muted"> as &ldquo;{rv.title}&rdquo;</span>}
                        </span>
                        <span className="shrink-0 tabular-nums text-w-2xs text-w-muted">{sizeLabel(rv.size)}</span>
                        <RelativeTime at={rv.created_at} className="shrink-0 text-w-2xs text-w-muted" />
                      </button>
                      {current ? (
                        <span className="shrink-0 rounded-[0.3rem] border-[1.5px] border-w-ok/55 bg-w-mint px-1.5 text-w-2xs font-semibold text-w-ok">current</span>
                      ) : (
                        detail.can_edit && (
                          <button type="button" onClick={() => void restore(rv.revision)} className="shrink-0 rounded-md p-1 text-w-muted hover:bg-w-card hover:text-w-text" aria-label={`Restore revision ${rv.revision}`} title="Restore">
                            <ArrowCounterClockwise size={13} weight="bold" />
                          </button>
                        )
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
            {revision && <p className="mt-2 text-w-xs text-w-warn">Showing revision {revision.revision} from {new Date(revision.created_at).toLocaleString()}.</p>}
          </section>
        )}
        {headings.length > 2 && !welcomeGuide && (
          <div className="mb-5 @4xl/reader:hidden">
            <button type="button" onClick={() => setTocOpen((v) => !v)} aria-expanded={tocOpen} className="flex items-center gap-1.5 text-w-sm font-semibold text-w-text2 hover:text-w-strong">
              <ListBullets size={14} weight="bold" /> Contents
              <CaretRight size={11} weight="bold" className={cn("transition-transform duration-200 ease-w-out motion-reduce:transition-none", tocOpen && "rotate-90")} />
            </button>
            <CollapsibleContent open={tocOpen}>
              <div className="mt-2 rounded-xl border border-w-line bg-w-card/70 p-3">{toc}</div>
            </CollapsibleContent>
          </div>
        )}
        {htmlPage ? (
          revision ? (
            <pre className="max-h-[70vh] overflow-auto rounded-xl border border-w-line bg-w-card p-4 font-mono text-w-xs leading-relaxed text-w-text2">{revision.body}</pre>
          ) : (
            <div className="overflow-hidden rounded-xl border border-w-line bg-w-card">
              <PageFrame src={pageFrameSrc(report.id)} title={report.title} />
            </div>
          )
        ) : (
        <WelcomeFrame on={welcomeGuide} agent={reportAuthor ?? null}>
        <div
          className={PROSE}
          onDoubleClick={(e) => {
            if (!detail.can_edit || revision || (e.target as HTMLElement).closest("a,button,input,textarea")) return;
            startEdit(focusPointAt(e.clientX, e.clientY));
          }}
        >
          {body.trim() ? (
            <RunCommandContext.Provider value={reportRunner}>
              <LocalPathContext.Provider value={reportAuthor && meId && reportAuthor.owner_user_id === meId ? reportAuthor : null}>
                <div {...quoteProps(`report:${report.id}`, `Report "${revision ? revision.title : report.title}"`)}>
                  <RichText text={readerMarkdown} handles={handles} onOpenAgent={onOpenAgent} onWiki={openWiki} renderUi={liveCard} prose />
                </div>
              </LocalPathContext.Provider>
            </RunCommandContext.Provider>
          ) : (
            detail.can_edit && !revision ? (
              <button type="button" onClick={() => startEdit()} className="text-w-muted hover:text-w-text">
                Empty page. Click to start writing.
              </button>
            ) : (
              <p className="text-w-muted">This page is empty.</p>
            )
          )}
        </div>
        </WelcomeFrame>
        )}
        {typeof document !== "undefined" &&
          createPortal(
            <AnimatePresence>
              {fullPage && htmlPage && !revision && (
                <motion.div
                  key="full-page"
                  initial={{ opacity: 0, scale: 0.97 }}
                  animate={{ opacity: 1, scale: 1, transition: { type: "spring", bounce: 0, visualDuration: 0.3 } }}
                  exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.16, ease: EASE_SMOOTH } }}
                  className="fixed inset-0 z-96 flex flex-col bg-w-paper text-w-text"
                  role="dialog"
                  aria-modal="true"
                  aria-label={report.title}
                >
                  <div className="flex shrink-0 items-center gap-2 border-b-2 border-w-line px-4 py-2">
                    <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">{report.title}</span>
                    <button type="button" onClick={() => setFullPage(false)} className={BTN_SECONDARY_SM}>
                      Close
                    </button>
                  </div>
                  <div className="min-h-0 flex-1">
                    <PageFrame src={pageFrameSrc(report.id)} title={report.title} fill />
                  </div>
                </motion.div>
              )}
            </AnimatePresence>,
            document.body,
          )}
        {(detail.backlinks.length > 0 || detail.outlinks.length > 0) && (
          <footer className="mt-12 grid gap-4 border-t-2 border-w-line pt-5 @xl/reader:grid-cols-2 @4xl/reader:hidden">
            <LinkList title={`Linked from (${detail.backlinks.length})`} items={detail.backlinks} onOpen={(linked) => requestSelection({ id: linked.id, collection: reportCollection(linked) })} />
            <LinkList title={`Links to (${detail.outlinks.length})`} items={detail.outlinks} onOpen={(linked) => requestSelection({ id: linked.id, collection: reportCollection(linked) })} />
          </footer>
        )}
      </article>
      <aside className={cn("sticky top-6 hidden max-h-[calc(100vh-12rem)] w-56 shrink-0 self-start overflow-y-auto pt-12", !welcomeGuide && "@4xl/reader:block")}>
        {toc}
        <LinkList title={`Linked from (${detail.backlinks.length})`} items={detail.backlinks} onOpen={(linked) => requestSelection({ id: linked.id, collection: reportCollection(linked) })} />
        {detail.backlinks.length === 0 && (
          <>
            <h3 className="mb-1.5 mt-6 text-w-xs font-medium text-w-muted">Linked from</h3>
            <ListEmpty className="px-2 py-1.5 text-w-xs">No other page links.</ListEmpty>
          </>
        )}
        <LinkList title={`Links to (${detail.outlinks.length})`} items={detail.outlinks} onOpen={(linked) => requestSelection({ id: linked.id, collection: reportCollection(linked) })} />
      </aside>
    </div>
  );

  const workspaceMode = Boolean(workspace && selection.workspace && report?.kind === "canvas" && !report.practice && mode === "read");
  const openAsWorkspace = report?.kind === "canvas" && !report.practice && workspace ? () => requestSelection({ id: report.id, workspace: true, collection: "workspaces" }) : undefined;
  const surfaceTitle = collection === "workspaces" ? "Workspaces" : "Pages";
  const canvasBack = Boolean(report && detail && report.kind === "canvas" && !report.practice && mode === "read" && (workspaceMode || collection === "workspaces"));
  const canvasChrome = !pane && canvasBack;
  const backButton = (
    <button type="button" onClick={openLibrary} aria-label={collection === "workspaces" ? "Back to all workspaces" : "Back to all pages"} title={collection === "workspaces" ? "All workspaces" : "All pages"} className={GHOST_ICON_BTN}>
      <ArrowLeft size={16} weight="bold" />
    </button>
  );
  const emptyCreateShown = canWrite && mode !== "edit" && !selected && !query.trim() && all !== null && !missing && visible.length === 0;
  const emptyCreateButton = canWrite && collection === "workspaces" ? (
    <button type="button" disabled={creatingWorkspace} onClick={() => void newWorkspace()} className={BTN_PRIMARY}>
      <Plus size={14} weight="bold" />
      {creatingWorkspace ? "Creating" : "New workspace"}
    </button>
  ) : canWrite && collection === "reports" ? (
    <button type="button" onClick={() => startNew()} className={BTN_PRIMARY}>
      <Plus size={14} weight="bold" />
      New page
    </button>
  ) : null;
  const createAction = emptyCreateShown ? null : canWrite && collection === "workspaces" ? (
    <button type="button" disabled={creatingWorkspace} onClick={() => void newWorkspace()} className={cn(BTN_PRIMARY, "w-8 px-0! touch:w-10 @lg/lib:@max-2xl/lib:w-auto @lg/lib:@max-2xl/lib:px-3! @2xl/lib:@lg/reader:w-auto @2xl/lib:@lg/reader:px-3!")} aria-label="New workspace" title="New workspace">
      <Plus size={14} weight="bold" />
      <span className="sr-only @lg/lib:@max-2xl/lib:not-sr-only @2xl/lib:@lg/reader:not-sr-only">{creatingWorkspace ? "Creating" : "New workspace"}</span>
    </button>
  ) : canWrite && collection === "reports" ? (
    <button type="button" onClick={() => startNew()} className={cn(BTN_PRIMARY, "w-8 px-0! touch:w-10 @lg/lib:@max-2xl/lib:w-auto @lg/lib:@max-2xl/lib:px-3! @2xl/lib:@md/reader:w-auto @2xl/lib:@md/reader:px-3!")} aria-label="New page" title="New page">
      <Plus size={14} weight="bold" />
      <span className="sr-only @lg/lib:@max-2xl/lib:not-sr-only @2xl/lib:@md/reader:not-sr-only">New page</span>
    </button>
  ) : null;
  const workspaceActions = workspace ? (
    <>
      {workspace.onCall && (
        <button type="button" onClick={workspace.onCall} aria-label="Call" className={cn(CHUNKY, "inline-flex h-8 w-8 shrink-0 items-center justify-center gap-1.5 bg-w-teal px-0 text-w-sm font-semibold text-w-strong hover:bg-w-teal2 @lg:w-auto @lg:px-3 touch:h-10")} title="Call your main agent about this workspace">
          <Phone size={14} weight="bold" />
          <span className="sr-only @lg:not-sr-only">Call</span>
        </button>
      )}
      <button
        type="button"
        onClick={() => {
          if (!workspaceList) libraryPane.set(null);
          setWorkspaceList((open) => !open);
        }}
        aria-pressed={workspaceList}
        aria-label="All workspaces"
        className={cn(CHUNKY, "inline-flex h-8 w-8 shrink-0 items-center justify-center gap-1.5 px-0 text-w-sm font-semibold @lg:w-auto @lg:px-3 touch:h-10", workspaceList ? "bg-w-sand" : "bg-w-card hover:bg-w-sand")}
        title={workspaceList ? "Back to this workspace's people and decisions" : "Show all workspaces beside the board"}
      >
        <SquaresFour size={14} weight="bold" />
        <span className="sr-only @lg:not-sr-only">All workspaces</span>
      </button>
    </>
  ) : null;
  return (
    <div ref={rootRef} role={pane ? "region" : "dialog"} aria-modal={pane ? undefined : true} aria-label={workspaceMode ? "Workspace" : surfaceTitle} className={cn(WINDOW, "pointer-events-auto flex h-full w-full flex-col overflow-hidden @container/lib", pane && "border-0 shadow-none")}>
      {pane || canvasChrome || pageChrome ? null : workspaceMode && workspace && report ? (
        <WindowHeader
          title={report.title}
          subtitle="Workspace: the board, its room and your agents in one place"
          className="group-data-tabs/app:hidden"
          onClose={onClose}
          actions={workspaceActions}
        />
      ) : (
      <WindowHeader
        title={surfaceTitle}
        subtitle={collection === "workspaces" ? "Shared boards for notes, media and live work" : "Write-ups from your agents and you, linked like a notebook"}
        className="group-data-tabs/app:hidden"
        leading={
          readerOpen ? (
            backButton
          ) : (
            <ScopeToggle view="pages" others={othersCount} labelClassName="sr-only @lg:not-sr-only" />
          )
        }
        onClose={onClose}
        actions={
          <>
            {readerOpen && <ScopeToggle view="pages" others={othersCount} labelClassName="sr-only @3xl:not-sr-only" />}
            {createAction}
          </>
        }
      />
      )}
      {panelFailure && (
        <div className="shrink-0 px-3 pt-2">
          <InlineError onRetry={retryPanelFailure}>{panelFailure.message}</InlineError>
        </div>
      )}
      <div key={collection} className="flex min-h-0 flex-1 animate-w-fade motion-reduce:animate-none">
        {workspaceMode && workspace && !workspaceList && (
          <div className="relative hidden min-h-0 shrink-0 @3xl:flex">
            <aside style={channelsPane.style} aria-label="This workspace" aria-hidden={roomHidden || undefined} className={cn("flex min-h-0 shrink-0 flex-col overflow-hidden border-r border-w-line *:min-w-[16rem]", roomMoving && "transition-[width,opacity,padding,visibility] duration-300 ease-w-drawer motion-reduce:transition-none", SIDEBAR, roomHidden ? "invisible w-0! border-r-0 opacity-0" : channelsPane.custom ? "w-(--pane-w)" : "w-[18rem] 2xl:w-[20rem]")}>
              {workspace.summary}
            </aside>
            {!roomHidden && <PaneResizer pane={channelsPane} edge="right" label="Resize the side" onCollapse={toggleRoom} />}
            <SidebarEdgeToggle
              open={!roomHidden}
              onToggle={toggleRoom}
              showLabel="Show this workspace's side"
              hideLabel="Hide this workspace's side"
            />
          </div>
        )}
        <div
          className={cn(
            "relative min-h-0 flex-col @2xl:w-auto @2xl:shrink-0 @2xl:flex-row",
            workspaceMode && !workspaceList
              ? "hidden"
              : readerOpen || libraryEmpty
                ? "hidden @2xl:flex"
                : "flex w-full",
          )}
        >
        <div
          style={libraryPane.style}
          className={cn(
            "flex min-h-0 w-full flex-1 flex-col overflow-hidden border-w-line @2xl:flex-initial @2xl:shrink-0",
            libraryMoving && "transition-[width,opacity,padding,visibility] duration-300 ease-w-drawer motion-reduce:transition-none",
            libraryShut && !workspaceMode ? "@2xl:invisible @2xl:w-0! @2xl:border-r-0 @2xl:opacity-0" : cn("@2xl:border-r", libraryPane.custom ? "@2xl:w-(--pane-w)" : "@2xl:w-72 @5xl:w-80"),
            SIDEBAR,
          )}
        >
          <div
            className={cn(
              SIDEBAR_BAR, "border-w-line @max-2xl:border-b @2xl:min-w-[16rem]",
              (libraryEmpty || firstLoadFailed) && (pane || canvasChrome || pageChrome ? "hidden" : "hidden group-data-tabs/app:flex @2xl:hidden!"),
            )}
          >
            {!(libraryEmpty || firstLoadFailed) && (
              <>
                {!pane && !canvasChrome && !pageChrome && !(workspaceMode && workspace && report) && (
                  <span className="hidden min-w-0 items-center gap-2 text-w-sm font-semibold text-w-strong group-data-tabs/app:@2xl:inline-flex">
                    <span className="truncate">{collection === "workspaces" ? "Workspaces" : "Pages"}</span>
                    <span className="inline-grid h-5 min-w-5 place-items-center rounded-[0.3rem] bg-w-paper px-1.5 text-w-3xs font-semibold tabular-nums text-w-text2 ring-1 ring-inset ring-w-line">
                      {shown.length}
                    </span>
                  </span>
                )}
                <FilterField
                  value={query}
                  onChange={(value) => {
                    setQuery(value);
                    setSearchError(false);
                    setSearching(Boolean(value.trim()));
                  }}
                  placeholder={collection === "workspaces" ? "Search workspaces" : "Search pages"}
                  className={cn(
                    BAR_SEARCH,
                    !pane && !canvasChrome && !pageChrome && !(workspaceMode && workspace && report)
                      ? "flex-1 group-data-tabs/app:@2xl:hidden"
                      : "@2xl:w-auto @2xl:flex-1",
                  )}
                  findTarget={!readerOpen}
                  onEnter={() => shown[0] && requestSelection({ id: shown[0].id })}
                  onArrowDown={() => listRef.current?.querySelector<HTMLButtonElement>("button[data-report]")?.focus()}
                />
              </>
            )}
            {!pane && !canvasChrome && !pageChrome && (
              <div className="ml-auto hidden shrink-0 items-center gap-2 group-data-tabs/app:flex @2xl:hidden!">
                <ScopeToggle view="pages" others={othersCount} labelClassName="sr-only @xl/lib:not-sr-only" />
                {createAction}
              </div>
            )}
          </div>
          <div className={cn("min-h-0 flex-1 overflow-y-auto scrollbar-gutter-stable px-3 pb-4 pt-1 @2xl:min-w-[16rem]", NAV_GLIDE)}>
            <Glide hover=".nav-off" className={NAV_PILL} />
            {libraryEmpty ? (
              <p className="px-2.5 py-2 text-w-sm leading-relaxed text-w-muted">{collection === "workspaces" ? "Workspaces you or your agents make show up here." : "Reports you or your agents write show up here."}</p>
            ) : (
              all === null && !listError && !query.trim() ? (
                <ListSkeleton rows={6} compact label="Opening the library" />
              ) : (
                <div key={everyone ? "everyone" : "mine"} className="animate-w-fade motion-reduce:animate-none">
                  {sidebar}
                  {list}
                </div>
              )
            )}
          </div>
        </div>
        {(workspaceMode ? workspaceList : !libraryShut) && <PaneResizer pane={libraryPane} edge="right" label="Resize the library" className="hidden @2xl:block" onCollapse={workspaceMode ? () => setWorkspaceList(false) : toggleLibrary} />}
        {!workspaceMode && !libraryEmpty && (
          <SidebarEdgeToggle
            open={!libraryCollapsed}
            onToggle={toggleLibrary}
            showLabel="Show the library"
            hideLabel="Hide the library"
            className="hidden @2xl:grid"
          />
        )}
        </div>
        <div className={cn("flex min-h-0 min-w-0 flex-1 flex-col @container/reader", !readerOpen && !libraryEmpty && "hidden @2xl:flex")}>
          {!pane && !canvasChrome && !pageChrome && (
            <div className={cn(VIEW_BAR, "hidden group-data-tabs/app:flex")}>
              {workspaceMode && workspace && report ? (
                <div className="ml-auto flex items-center gap-2">{workspaceActions}</div>
              ) : (
                <>
                  {readerOpen && backButton}
                  <div className="ml-auto flex min-w-0 flex-1 items-center justify-end gap-2">
                    <ScopeToggle view="pages" others={othersCount} labelClassName="sr-only @2xl/reader:not-sr-only" />
                    {!(libraryEmpty || firstLoadFailed) && (
                      <FilterField
                        value={query}
                        onChange={(value) => {
                          setQuery(value);
                          setSearchError(false);
                          setSearching(Boolean(value.trim()));
                        }}
                        placeholder={collection === "workspaces" ? "Search workspaces" : "Search pages"}
                        className={cn(BAR_SEARCH, "hidden @2xl:flex")}
                        findTarget={!readerOpen}
                        onEnter={() => shown[0] && requestSelection({ id: shown[0].id })}
                        onArrowDown={() => listRef.current?.querySelector<HTMLButtonElement>("button[data-report]")?.focus()}
                      />
                    )}
                    {createAction}
                  </div>
                </>
              )}
            </div>
          )}
          {pageBar}
          <div ref={readerRef} data-report-reader className={cn("min-h-0 flex-1", report?.kind === "canvas" && mode === "read" ? "overflow-hidden" : "overflow-y-auto")}>
          <StateReveal
            stateKey={
              mode === "edit"
                ? "edit"
                : lessonRedirect
                  ? "redirect"
                  : detail && report?.practice && mode !== "history"
                    ? "practice"
                    : detail && report?.kind === "canvas" && mode !== "history"
                      ? "canvas"
                      : reader
                        ? "reader"
                        : !selected && query.trim()
                          ? "search"
                          : !selected && all === null && !listError && lastLibraryEmpty[collection] !== true
                            ? "loading:library"
                            : !selected && all === null && listError
                              ? "error:library"
                              : missing
                                ? "missing"
                                : selected && panelFailure?.kind !== "detail"
                                  ? "loading:detail"
                                  : selected
                                    ? "detail-failed"
                                    : "empty"
            }
            className="h-full"
          >
          {mode === "edit" ? (
            editor
          ) : lessonRedirect ? (
            <div className="grid h-full place-items-center p-6 text-w-base text-w-muted motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">
              <Shimmer>Opening the lesson in Learn</Shimmer>
            </div>
          ) : detail && report?.practice && mode !== "history" ? (
            <PracticeView
              key={report.id}
              detail={detail}
              agents={agents}
              meId={meId}
              focusItem={focus && focus.id && report.id.startsWith(focus.id) ? (focus.item ?? null) : null}
              focusRequest={focus?.request}
              onOpenAgent={onOpenAgent}
              onChanged={() => {
                loadDetail(report.id);
                void loadAll();
              }}
            />
          ) : detail && report?.kind === "canvas" && mode !== "history" ? (
            <ReportCanvas
              key={report.id}
              focus={focus && focus.id && report.id.startsWith(focus.id) ? focus : null}
              detail={detail}
              agents={agents}
              meId={meId}
              handles={handles}
              known={known ?? assumeLinkExists}
              onWiki={openWiki}
              onOpenAgent={onOpenAgent}
              onChanged={() => {
                workspaceDetailRefresh.current?.request();
                workspaceListRefresh.current?.request();
              }}
              onRename={async (title) => {
                await reportsApi.update(report.id, { title });
                loadDetail(report.id);
                void loadAll();
              }}
              folders={folders}
              onMoveFolder={async (folder) => {
                await reportsApi.update(report.id, { folder });
                loadDetail(report.id);
                void loadAll();
              }}
              onHistory={() => {
                setHistoryOpen(true);
              }}
              onWorkspace={openAsWorkspace}
              inWorkspace={workspaceMode}
              workspaceChannel={workspaceMode ? (workspace?.channel ?? null) : null}
              onShowChannel={workspace?.onShowChannel}
              onBack={canvasBack ? openLibrary : undefined}
              backLabel="Back to all workspaces"
              onAllWorkspaces={canvasChrome && workspaceMode ? () => setWorkspaceList((open) => !open) : undefined}
              allWorkspacesOn={workspaceList}
            />
          ) : reader ? (
            reader
          ) : !selected && query.trim() ? (
            <div className="grid h-full animate-w-fade place-items-center p-6 text-w-base text-w-muted motion-reduce:animate-none">
              {searchError ? "Could not search. Try again from the library." : searchPending ? <Shimmer>Searching the library</Shimmer> : shown.length ? `Pick a ${collection === "workspaces" ? "workspace" : "page"} to open` : `No ${collection} match.`}
            </div>
          ) : !selected && all === null && !listError && lastLibraryEmpty[collection] !== true ? (
            collection === "workspaces" ? <WorkspaceSkeleton label="Opening the library" /> : <PageSkeleton label="Opening the library" />
          ) : !selected && all === null && listError ? (
            <EmptyStage className="h-full">
              <ErrorState size="lg" title={`Your ${collection === "workspaces" ? "workspaces" : "pages"} could not load`} description="Check your connection and try again." onRetry={() => loadAll()} />
            </EmptyStage>
          ) : missing ? (
            <EmptyStage className="h-full">
              <EmptyState
                size="lg"
                icon={Lock}
                title={`This ${collection === "workspaces" ? "workspace" : "page"} is not available`}
                description="It was deleted, or it is not shared with you. Ask the owner to share it with you, then open the link again."
                action={
                  <button type="button" onClick={openLibrary} className={BTN_SECONDARY}>
                    <ArrowLeft size={14} weight="bold" /> {collection === "workspaces" ? "All workspaces" : "All pages"}
                  </button>
                }
              />
            </EmptyStage>
          ) : selected && panelFailure?.kind !== "detail" ? (
            collection === "workspaces" ? <WorkspaceSkeleton label="Opening the workspace" /> : <PageSkeleton label="Opening the page" />
          ) : selected ? (
            <div className="h-full" />
          ) : (
            <EmptyStage className="h-full">
              <div key={`${collection}:${visible.length > 0 ? "recent" : othersCount > 0 ? "others" : "empty"}`} className="grid w-full animate-w-fade place-items-center motion-reduce:animate-none">
              {visible.length > 0 ? (
                <RecentPicker
                  items={visible}
                  agents={agents}
                  workspaces={collection === "workspaces"}
                  onPick={(id) => requestSelection({ id })}
                />
              ) : othersCount > 0 ? (
                <EmptyState
                  size="lg"
                  icon={collection === "workspaces" ? SquaresFour : Notebook}
                  title={collection === "workspaces" ? "No workspaces of yours yet" : "No pages of yours yet"}
                  description={`Your team has ${othersCount} more. Switch to Everyone's to see them, or start a new ${collection === "workspaces" ? "workspace" : "page"}.`}
                  action={
                    <div className="flex flex-wrap items-center justify-center gap-2">
                      {emptyCreateButton}
                      <button type="button" onClick={() => setEveryone("pages", true)} className={BTN_SECONDARY}>
                        Show everyone&apos;s
                      </button>
                    </div>
                  }
                />
              ) : collection === "workspaces" ? (
                <EmptyState
                  size="lg"
                  icon={SquaresFour}
                  title="Your workspaces will live here"
                  description="Keep notes, media and live work together on a shared board. Agents can make and update workspaces with you."
                  action={emptyCreateButton}
                  docs={{ slug: "memory", label: "How workspaces work" }}
                />
              ) : (
                <EmptyState
                  size="lg"
                  icon={Notebook}
                  title="Your pages will live here"
                  description="Agents write a page when their findings are too long for chat, or when you ask for something to share, then post it as a card. You can start one yourself too."
                  action={emptyCreateButton}
                  docs={{ slug: "memory", label: "How pages work" }}
                />
              )}
              </div>
            </EmptyStage>
          )}
          </StateReveal>
        </div>
        </div>
      </div>
    </div>
  );
}
