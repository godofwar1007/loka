"use client";

import { Fragment, useMemo, type ReactNode } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { Check, FileText, Globe, ListChecks, MagnifyingGlass, PencilSimple, Robot, Terminal, Wrench, type Icon } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import type { ActivityLaneMeta } from "@/lib/activity-log";
import { Shimmer } from "./shimmer";
import { EASE_SMOOTH } from "./motion";
import { ThoughtMatrix, type ThoughtMatrixAccent, type ThoughtMatrixBadgeVariant } from "./thought-matrix";

export type ActivityToolKind = "command" | "read" | "edit" | "search" | "web" | "helper" | "plan" | "other";

export const ACTIVITY_TOOL_ORDER: readonly ActivityToolKind[] = ["command", "read", "edit", "search", "web", "helper", "plan", "other"];

const TOOL_META: Record<ActivityToolKind, { icon: Icon; badge: string; tile: string; bar: string; singular: string; plural: string }> = {
  command: { icon: Terminal, badge: "text-w-link", tile: "border-w-teal/35 bg-w-aqua/65", bar: "bg-w-teal", singular: "command", plural: "commands" },
  read: { icon: FileText, badge: "text-w-ok", tile: "border-w-ok/35 bg-w-mint/65", bar: "bg-w-ok", singular: "read", plural: "reads" },
  edit: { icon: PencilSimple, badge: "text-w-warn", tile: "border-w-warn/40 bg-w-lemon/75", bar: "bg-w-warn", singular: "edit", plural: "edits" },
  search: { icon: MagnifyingGlass, badge: "text-w-text2", tile: "border-w-line2 bg-w-sand/90", bar: "bg-w-text2/70", singular: "search", plural: "searches" },
  web: { icon: Globe, badge: "text-w-link", tile: "border-w-teal/35 bg-w-aqua/55", bar: "bg-w-link", singular: "lookup", plural: "lookups" },
  helper: { icon: Robot, badge: "text-w-alert", tile: "border-w-alert/35 bg-w-rose/45", bar: "bg-w-alert", singular: "helper", plural: "helpers" },
  plan: { icon: ListChecks, badge: "text-w-ok", tile: "border-w-ok/35 bg-w-mint/55", bar: "bg-w-ok/80", singular: "plan update", plural: "plan updates" },
  other: { icon: Wrench, badge: "text-w-muted", tile: "border-w-line bg-w-field", bar: "bg-w-muted/70", singular: "tool", plural: "tools" },
};

export function classifyToolKind(tool: string | null | undefined): ActivityToolKind {
  const t = (tool ?? "").toLowerCase();
  if (/^(bash|shell|exec|exec_command|command|commandexecution|command_execution|run)$/.test(t)) return "command";
  if (/^(read|view|cat|notebookread)$/.test(t)) return "read";
  if (/^(edit|multiedit|write|delete|filechange|file_change|apply_patch|patch|notebookedit)$/.test(t)) return "edit";
  if (/^(grep|glob|search|find|ls|list)$/.test(t)) return "search";
  if (/^(webfetch|websearch|fetch|web_search)$/.test(t)) return "web";
  if (/^(agent|task)$/.test(t)) return "helper";
  if (/^(todowrite|todo|update_plan)$/.test(t)) return "plan";
  return "other";
}

export function toolKindBarClass(kind: ActivityToolKind): string {
  return TOOL_META[kind].bar;
}

export function toolActionLabel(tool: string | null | undefined): string {
  const kind = classifyToolKind(tool);
  switch (kind) {
    case "read":
      return "Read";
    case "edit":
      return "Edited";
    case "search":
      return "Searched";
    case "command":
      return "Ran";
    case "web":
      return "Looked up";
    case "helper":
      return "Delegated";
    case "plan":
      return "Updated plan";
    default: {
      const clean = (tool ?? "tool").split("/").pop()?.split("__").pop() ?? "tool";
      return clean.replace(/[_-]+/g, " ").replace(/^\w/, (c) => c.toUpperCase());
    }
  }
}

export function isCodeLikePreview(kind: ActivityToolKind, preview: string): boolean {
  const s = preview.trim();
  if (!s) return false;
  if (kind === "read" || kind === "edit") {
    return /(?:\/|\.[a-z0-9]{1,8}$)/i.test(s);
  }
  if (kind === "command") {
    return /^(?:npm|npx|pnpm|yarn|bun|cargo|git|cd|sh|bash|zsh|node|python|python3|pytest|uv|go|rustc|curl|rg|grep|find|ls|cat|sed|awk|mkdir|rm|cp|mv|docker|kubectl|swift|xcodebuild|make|\.\/|\$)/i.test(s) || /(?:&&|\|\||--[a-z]|\/[a-z0-9._-]+)/i.test(s);
  }
  return /(?:\/|\.tsx?$|\.rs$|\.swift$|\.css$|\.json$|&&|--)/.test(s);
}

function splitFilePath(value: string): { dir: string; name: string } | null {
  const trimmed = value.trim();
  if (!trimmed || /\s/.test(trimmed)) return null;
  const idx = trimmed.lastIndexOf("/");
  if (idx > 0 && idx < trimmed.length - 1) {
    return { dir: trimmed.slice(0, idx + 1), name: trimmed.slice(idx + 1) };
  }
  if (/\.[a-z0-9]{1,8}$/i.test(trimmed)) {
    return { dir: "", name: trimmed };
  }
  return null;
}

export function ActivityStepPreview({
  kind,
  preview,
  running = false,
}: {
  kind: ActivityToolKind;
  preview: string;
  running?: boolean;
}) {
  const trimmed = preview.trim();
  if (!trimmed) return null;

  if ((kind === "read" || kind === "edit") && isCodeLikePreview(kind, trimmed)) {
    const parts = splitFilePath(trimmed);
    if (parts) {
      return (
        <span className="flex min-w-0 flex-1 items-center overflow-hidden">
          <span
            title={trimmed}
            className="inline-flex min-w-0 max-w-full items-baseline rounded-[0.3125rem] border border-w-line/85 bg-w-paper px-1.5 py-0.5 font-mono text-w-2xs leading-tight"
          >
            {parts.dir && (
              <span className="hidden min-w-0 truncate text-w-faint @sm/tools:inline">{parts.dir}</span>
            )}
            <span className={cn("font-medium text-w-strong", parts.dir ? "shrink-0" : "min-w-0 truncate")}>
              {running ? <Shimmer className="block truncate">{parts.name}</Shimmer> : parts.name}
            </span>
          </span>
        </span>
      );
    }
  }

  if (kind === "command" && isCodeLikePreview(kind, trimmed)) {
    return (
      <span className="flex min-w-0 flex-1 items-center overflow-hidden">
        <span
          title={trimmed}
          className="inline-flex min-w-0 max-w-full items-center gap-1 rounded-[0.3125rem] border border-w-line/85 bg-w-sand/55 px-1.5 py-0.5 font-mono text-w-2xs leading-tight text-w-text"
        >
          <span aria-hidden className="shrink-0 select-none text-w-faint">$</span>
          <span className="min-w-0 truncate">
            {running ? <Shimmer className="block truncate">{trimmed}</Shimmer> : trimmed}
          </span>
        </span>
      </span>
    );
  }

  if (kind === "helper") {
    const colon = trimmed.indexOf(":");
    if (colon > 0 && colon < 28) {
      const actor = trimmed.slice(0, colon);
      const rest = trimmed.slice(colon + 1).trim();
      return (
        <span title={trimmed} className="min-w-0 flex-1 truncate text-w-muted">
          <span className="font-medium text-w-text">{actor}</span>
          {rest ? ` · ${rest}` : ""}
        </span>
      );
    }
  }

  return (
    <span title={trimmed} className="min-w-0 flex-1 truncate text-w-muted">
      {running ? <Shimmer className="block truncate">{trimmed}</Shimmer> : trimmed}
    </span>
  );
}

export function ToolKindIcon({ kind, size = 12, className }: { kind: ActivityToolKind; size?: number; className?: string }) {
  const Glyph = TOOL_META[kind].icon;
  return <Glyph size={size} weight="duotone" aria-hidden className={cn("shrink-0", TOOL_META[kind].badge, className)} />;
}

export function ToolKindTile({
  kind,
  size = "sm",
  error = false,
  className,
}: {
  kind: ActivityToolKind;
  size?: "xs" | "sm";
  error?: boolean;
  className?: string;
}) {
  return (
    <span
      aria-hidden
      className={cn(
        "grid shrink-0 place-items-center border shadow-[0_1px_0_rgb(var(--w-ink)/0.08)]",
        size === "xs" ? "size-4.5 rounded-[0.3125rem]" : "size-5 rounded-[0.375rem]",
        error ? "border-w-danger/45 bg-w-rose/70" : TOOL_META[kind].tile,
        className,
      )}
    >
      <ToolKindIcon kind={kind} size={size === "xs" ? 11 : 12} className={error ? "text-w-danger" : undefined} />
    </span>
  );
}

export function RaySpinner({
  size = 14,
  variant = "wave",
  accent = "teal",
  className,
}: {
  size?: number;
  variant?: ThoughtMatrixBadgeVariant;
  accent?: ThoughtMatrixAccent;
  className?: string;
}) {
  const hasExplicitSize = /\b(?:size|w|h)-/.test(className ?? "");
  const sizeClass = hasExplicitSize ? "" : size <= 11 ? "size-3" : size <= 13 ? "size-3.5" : "size-4";
  return <ThoughtMatrix mode="badge" badgeVariant={variant} accent={accent} className={cn(sizeClass, className)} />;
}

export function PhaseText({
  text,
  live = true,
  className,
}: {
  text: string;
  live?: boolean;
  className?: string;
}) {
  const reduced = useReducedMotion();
  return (
    <span className={cn("relative inline-grid min-w-0 overflow-hidden align-middle", className)}>
      <AnimatePresence initial={false}>
        <motion.span
          key={text}
          initial={reduced ? { opacity: 0 } : { opacity: 0, y: 4 }}
          animate={reduced ? { opacity: 1 } : { opacity: 1, y: 0 }}
          exit={reduced ? { opacity: 0, transition: { duration: 0.08 } } : { opacity: 0, y: -3, transition: { duration: 0.08 } }}
          transition={{ duration: 0.18, delay: 0.08, ease: EASE_SMOOTH }}
          className="col-start-1 row-start-1 truncate"
        >
          {live ? <Shimmer className="block truncate">{text}</Shimmer> : text}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

export function ActivityPhasePill({
  text,
  done = false,
  elapsed,
  className,
}: {
  text: string;
  done?: boolean;
  elapsed?: string | null;
  className?: string;
}) {
  return (
    <span role="status" aria-live="polite" className={cn("inline-flex min-w-0 max-w-full items-center gap-2 overflow-hidden text-w-xs text-w-text2", className)}>
      <span
        className={cn(
          "grid size-5 shrink-0 place-items-center overflow-hidden rounded-[0.375rem] border-[1.5px] shadow-[0_1px_0_rgb(var(--w-ink)/0.1)]",
          done ? "border-w-ok/65 bg-w-mint text-w-ok" : "border-w-teal bg-w-aqua/75 text-w-link",
        )}
      >
        {done ? <Check size={12} weight="bold" /> : <RaySpinner size={12} className="size-3" />}
      </span>
      <PhaseText text={text} live={!done} className="min-w-0 flex-1 font-medium text-w-strong" />
      {elapsed && <span className="shrink-0 tabular-nums text-w-muted">{elapsed}</span>}
    </span>
  );
}

export function ActivityPhaseRow({
  phase,
  hasHelperLane,
  hasPrev,
}: {
  phase: string;
  hasHelperLane: boolean;
  hasPrev: boolean;
}) {
  return (
    <li
      aria-hidden
      className={cn(
        "grid min-w-0 items-stretch gap-x-1.5",
        hasHelperLane ? "grid-cols-[2.125rem_minmax(0,1fr)]" : "grid-cols-[1.25rem_minmax(0,1fr)]",
      )}
    >
      <span className="relative self-stretch text-w-line2">
        {hasPrev && (
          <svg className="pointer-events-none absolute inset-0 size-full overflow-visible" aria-hidden>
            <line x1={10} y1={0} x2={10} y2="100%" stroke="currentColor" strokeWidth={1.5} />
          </svg>
        )}
      </span>
      <span className={cn("pl-2 text-w-3xs font-semibold tracking-wide text-w-muted", hasPrev ? "pb-0.5 pt-2.5" : "pb-0.5 pt-0.5")}>
        {phase}
      </span>
    </li>
  );
}

export function ActivityLaneRail({
  meta,
  hasHelperLane,
  running = false,
  error = false,
  done = false,
}: {
  meta: ActivityLaneMeta;
  hasHelperLane: boolean;
  running?: boolean;
  error?: boolean;
  done?: boolean;
}) {
  const isHelper = meta.lane === 1;
  const forkTop = isHelper && !meta.prevHelper;
  const mergeBottom = isHelper && !meta.nextHelper;

  return (
    <span aria-hidden className={cn("relative self-stretch", hasHelperLane ? "w-8.5" : "w-5")}>
      <svg className="pointer-events-none absolute inset-0 size-full overflow-visible" aria-hidden>
        {meta.hasPrev && (
          <line x1={10} y1={0} x2={10} y2={18} stroke="currentColor" strokeWidth={1.5} className="text-w-line2" />
        )}
        {meta.hasNext && (
          <line x1={10} y1={18} x2={10} y2="100%" stroke="currentColor" strokeWidth={1.5} className="text-w-line2" />
        )}
        {isHelper && meta.prevHelper && (
          <line x1={24} y1={0} x2={24} y2={18} stroke="currentColor" strokeWidth={1.5} className="text-w-teal/85" />
        )}
        {isHelper && meta.nextHelper && (
          <line x1={24} y1={18} x2={24} y2="100%" stroke="currentColor" strokeWidth={1.5} className="text-w-teal/85" />
        )}
        {forkTop && (
          <path
            d="M 10 0 C 10 10, 24 8, 24 18"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.5}
            strokeLinecap="round"
            className="text-w-teal/85"
          />
        )}
      </svg>
      {mergeBottom && meta.hasNext && (
        <>
          <svg
            className="pointer-events-none absolute inset-x-0 top-4.5 w-full overflow-visible text-w-teal/85"
            style={{ height: "calc(100% - 2.25rem)" }}
            aria-hidden
          >
            <line x1={24} y1={0} x2={24} y2="100%" stroke="currentColor" strokeWidth={1.5} />
          </svg>
          <svg
            className="pointer-events-none absolute bottom-0 left-0 h-4.5 w-8.5 overflow-visible text-w-teal/85"
            viewBox="0 0 34 18"
            aria-hidden
          >
            <path
              d="M 24 0 C 24 10, 10 8, 10 18"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.5}
              strokeLinecap="round"
            />
          </svg>
        </>
      )}
      {running ? (
        <span
          className={cn(
            "absolute top-[0.6875rem] z-10 grid size-3.5 place-items-center overflow-hidden rounded-[0.25rem] border-[1.5px] border-w-teal bg-w-aqua/75 shadow-[0_1px_0_rgb(var(--w-ink)/0.1)]",
            isHelper ? "left-[1.0625rem]" : "left-[0.1875rem]",
          )}
        >
          <RaySpinner size={10} variant="scan" className="size-2.5" />
        </span>
      ) : (
        <span
          className={cn(
            "absolute top-[0.8125rem] z-10 block size-2.5 rounded-[0.2rem] border-[1.5px] shadow-[0_1px_0_rgb(var(--w-ink)/0.08)]",
            isHelper ? "left-[1.1875rem]" : "left-[0.3125rem]",
            error
              ? "border-w-danger bg-w-rose"
              : isHelper
                ? "border-w-teal bg-w-aqua"
                : done
                  ? "border-w-ok/85 bg-w-mint"
                  : "border-w-line2 bg-w-card",
          )}
        />
      )}
    </span>
  );
}

export function RunActivitySummary({
  counts,
  extra,
  className,
}: {
  counts: Partial<Record<ActivityToolKind, number>>;
  extra?: ReactNode;
  className?: string;
}) {
  const entries = useMemo(
    () => ACTIVITY_TOOL_ORDER.filter((k) => (counts[k] ?? 0) > 0).map((k) => ({ kind: k, count: counts[k] ?? 0 })),
    [counts],
  );
  const total = entries.reduce((sum, item) => sum + item.count, 0);
  if (total === 0 && !extra) return null;

  return (
    <div className={cn("min-w-0 max-w-full space-y-2 overflow-hidden rounded-xl border border-w-line bg-w-card/85 px-3 py-2.5 text-w-2xs", className)}>
      {entries.length > 0 && (
        <div aria-hidden className="flex h-1.5 w-full gap-0.5 overflow-hidden rounded-xs bg-w-sand/70">
          {entries.map((item) => (
            <span
              key={item.kind}
              style={{ width: `${Math.max(6, (item.count / Math.max(total, 1)) * 100)}%` }}
              className={cn("h-full rounded-[0.15rem] transition-[width] duration-300 ease-w-out motion-reduce:transition-none", TOOL_META[item.kind].bar)}
            />
          ))}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-x-3.5 gap-y-1.5">
        {entries.map((item) => {
          const meta = TOOL_META[item.kind];
          return (
            <span key={item.kind} className="inline-flex items-center gap-1.5 text-w-text2">
              <ToolKindIcon kind={item.kind} size={12} />
              <span className="font-semibold tabular-nums text-w-strong">{item.count}</span>
              <span className="text-w-muted">{item.count === 1 ? meta.singular : meta.plural}</span>
            </span>
          );
        })}
        {extra && <span className="ml-auto flex shrink-0 flex-wrap items-center gap-1.5">{extra}</span>}
      </div>
    </div>
  );
}

export function extractThoughtTitle(raw: string): { title: string | null; body: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { title: null, body: "" };
  const lines = trimmed.split("\n");
  const first = lines[0]?.trim() ?? "";
  const boldHeading = first.match(/^\*\*([^*\n]{2,90})\*\*$/);
  const mdHeading = first.match(/^#{1,4}\s+([^\n]{2,90})$/);
  const match = boldHeading ?? mdHeading;
  if (match) {
    const rest = lines.slice(1).join("\n").trim();
    if (rest) return { title: match[1].trim(), body: rest };
    return { title: match[1].trim(), body: "" };
  }
  return { title: null, body: trimmed };
}

function renderInlineFormatted(text: string): ReactNode[] {
  const tokens = text.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*)/g);
  return tokens.map((token, idx) => {
    if (!token) return null;
    if (token.startsWith("`") && token.endsWith("`") && token.length > 2) {
      return (
        <code key={idx} className="rounded-[0.25rem] border border-w-line bg-w-sand/75 px-1 py-px font-mono text-[0.92em] text-w-strong">
          {token.slice(1, -1)}
        </code>
      );
    }
    if (token.startsWith("**") && token.endsWith("**") && token.length > 4) {
      return (
        <strong key={idx} className="font-semibold text-w-strong">
          {token.slice(2, -2)}
        </strong>
      );
    }
    if (token.startsWith("*") && token.endsWith("*") && token.length > 2) {
      return (
        <em key={idx} className="italic text-w-text">
          {token.slice(1, -1)}
        </em>
      );
    }
    return <Fragment key={idx}>{token}</Fragment>;
  });
}

export function ReasoningContent({ text, className }: { text: string; className?: string }) {
  const blocks = useMemo(() => {
    const parts = text.trim().split(/\n{2,}/).map((p) => p.trim()).filter(Boolean);
    return parts;
  }, [text]);

  if (blocks.length === 0) return null;

  return (
    <div className={cn("space-y-2 text-w-xs leading-relaxed text-w-text2", className)}>
      {blocks.map((block, index) => {
        const headingMatch = block.match(/^(?:\*\*([^*\n]{2,100})\*\*|#{1,4}\s+([^\n]{2,100}))$/);
        if (headingMatch) {
          return (
            <p key={index} className="pt-0.5 text-w-xs font-semibold text-w-strong">
              {headingMatch[1] ?? headingMatch[2]}
            </p>
          );
        }
        const lines = block.split("\n");
        const isBulletList = lines.every((line) => /^\s*[-*•]\s+/.test(line));
        if (isBulletList) {
          return (
            <ul key={index} className="list-disc space-y-1 pl-4">
              {lines.map((line, li) => (
                <li key={li}>{renderInlineFormatted(line.replace(/^\s*[-*•]\s+/, ""))}</li>
              ))}
            </ul>
          );
        }
        const isOrderedList = lines.every((line) => /^\s*\d+\.\s+/.test(line));
        if (isOrderedList) {
          return (
            <ol key={index} className="list-decimal space-y-1 pl-4">
              {lines.map((line, li) => (
                <li key={li}>{renderInlineFormatted(line.replace(/^\s*\d+\.\s+/, ""))}</li>
              ))}
            </ol>
          );
        }
        const firstLineHeading = lines.length > 1 ? lines[0].trim().match(/^(?:\*\*([^*\n]{2,100})\*\*|#{1,4}\s+([^\n]{2,100}))$/) : null;
        if (firstLineHeading) {
          return (
            <div key={index} className="space-y-1">
              <p className="text-w-xs font-semibold text-w-strong">{firstLineHeading[1] ?? firstLineHeading[2]}</p>
              <p className="wrap-break-word">{renderInlineFormatted(lines.slice(1).join(" "))}</p>
            </div>
          );
        }
        return (
          <p key={index} className="wrap-break-word">
            {lines.map((line, li) => (
              <Fragment key={li}>
                {li > 0 && <br />}
                {renderInlineFormatted(line)}
              </Fragment>
            ))}
          </p>
        );
      })}
    </div>
  );
}
