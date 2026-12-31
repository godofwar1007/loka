"use client";

import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CaretRight, Check, Copy, WarningCircle } from "@phosphor-icons/react";
import { formatDurationMs } from "@/lib/duration";
import { computeActivityLanes, type ActivityLaneMeta } from "@/lib/activity-log";
import { cn } from "@/lib/utils";
import { useCopy } from "@/lib/copy";
import {
  worldApi,
  WorldApiError,
  type TranscriptBlock,
  type TranscriptDevice,
  type TranscriptState,
} from "@/lib/world";
import { ConnectionMark } from "./connection-mark";
import { CollapsibleContent } from "./controls";
import { ActivityLaneRail, ActivityPhaseRow, ActivityStepPreview, classifyToolKind, toolActionLabel, ToolKindIcon, ToolKindTile, type ActivityToolKind } from "./agentic-ui";
import { Shimmer } from "./work-ui";

const PAGE_LIMIT = 40;

type ToolBlock = Extract<TranscriptBlock, { kind: "tool" }>;

function isEmptyInput(input: unknown): boolean {
  if (input === null || input === undefined) return true;
  if (typeof input === "string") return input.trim().length === 0;
  if (typeof input === "object" && !Array.isArray(input)) {
    return Object.keys(input as Record<string, unknown>).length === 0;
  }
  return false;
}

function mergeToolBlock(earlier: ToolBlock, later: ToolBlock): ToolBlock {
  const tool = earlier.tool && earlier.tool !== "tool_result" ? earlier.tool : later.tool;
  const input = !isEmptyInput(earlier.input) ? earlier.input : later.input;
  return {
    ...earlier,
    tool,
    intent: earlier.intent ?? later.intent,
    input,
    output: later.output ?? earlier.output,
    duration_ms: later.duration_ms ?? earlier.duration_ms,
    is_error: later.is_error ?? earlier.is_error,
    truncated: earlier.truncated || later.truncated ? true : undefined,
  };
}

export function mergeTranscriptBlocks(
  existing: TranscriptBlock[],
  incoming: TranscriptBlock[],
  position: "prepend" | "append",
): TranscriptBlock[] {
  const combined = position === "prepend" ? [...incoming, ...existing] : [...existing, ...incoming];
  const out: TranscriptBlock[] = [];
  const toolIndex = new Map<string, number>();
  const seenNonTool = new Set<string>();

  for (const block of combined) {
    if (block.kind === "tool") {
      const priorIdx = toolIndex.get(block.id);
      if (priorIdx !== undefined) {
        const prior = out[priorIdx];
        if (prior && prior.kind === "tool") {
          out[priorIdx] = mergeToolBlock(prior, block);
        }
        continue;
      }
      toolIndex.set(block.id, out.length);
      out.push(block);
      continue;
    }
    const key = `${block.kind}:${block.id}`;
    if (seenNonTool.has(key)) continue;
    seenNonTool.add(key);
    out.push(block);
  }
  return out;
}

export type GroupedTranscriptItem =
  | { kind: "tools"; id: string; tools: ToolBlock[] }
  | { kind: "block"; id: string; block: Exclude<TranscriptBlock, { kind: "tool" }> };

export function groupTranscriptBlocks(blocks: TranscriptBlock[]): GroupedTranscriptItem[] {
  const out: GroupedTranscriptItem[] = [];
  for (const block of blocks) {
    if (block.kind === "tool") {
      const prev = out[out.length - 1];
      if (prev && prev.kind === "tools") {
        prev.tools.push(block);
      } else {
        out.push({ kind: "tools", id: `tools:${block.id}`, tools: [block] });
      }
    } else {
      out.push({ kind: "block", id: `${block.kind}:${block.id}`, block });
    }
  }
  return out;
}

export interface RunTranscriptHook {
  state: TranscriptState | "idle" | "forbidden";
  device: TranscriptDevice | null;
  blocks: TranscriptBlock[];
  prevCursor: string | null;
  nextCursor: string | null;
  hasMore: boolean;
  loading: boolean;
  loadingMore: boolean;
  retry: () => void;
  loadEarlier: () => void;
  loadMore: () => void;
}

export function useRunTranscript(runId: string, runStatus: string): RunTranscriptHook {
  const live = runStatus === "running" || runStatus === "queued";
  const [state, setState] = useState<TranscriptState | "idle" | "forbidden">("idle");
  const [device, setDevice] = useState<TranscriptDevice | null>(null);
  const [blocks, setBlocks] = useState<TranscriptBlock[]>([]);
  const [prevCursor, setPrevCursor] = useState<string | null>(null);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (live) return;
    let cancelled = false;
    setLoading(true);
    worldApi
      .runTranscript(runId, { cursor: "tail", limit: PAGE_LIMIT, thinking: true })
      .then((resp) => {
        if (cancelled || !mounted.current) return;
        setState(resp.state);
        setDevice(resp.device ?? null);
        setBlocks(resp.items);
        setPrevCursor(resp.prev_cursor ?? null);
        setNextCursor(resp.next_cursor ?? null);
        setHasMore(resp.has_more);
      })
      .catch((error) => {
        if (cancelled || !mounted.current) return;
        if (error instanceof WorldApiError && (error.status === 403 || error.status === 404)) {
          setState("forbidden");
        } else {
          setState("offline");
        }
      })
      .finally(() => {
        if (!cancelled && mounted.current) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [runId, live, runStatus, attempt]);

  const retry = useCallback(() => {
    setAttempt((n) => n + 1);
  }, []);

  const loadEarlier = useCallback(() => {
    if (!prevCursor || loadingMore) return;
    setLoadingMore(true);
    worldApi
      .runTranscript(runId, { cursor: prevCursor, limit: PAGE_LIMIT, thinking: true })
      .then((resp) => {
        if (!mounted.current) return;
        if (resp.state === "ok") {
          setBlocks((prev) => mergeTranscriptBlocks(prev, resp.items, "prepend"));
          setPrevCursor(resp.prev_cursor ?? null);
          setHasMore(resp.has_more);
        } else {
          setState(resp.state);
          if (resp.device) setDevice(resp.device);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (mounted.current) setLoadingMore(false);
      });
  }, [runId, prevCursor, loadingMore]);

  const loadMore = useCallback(() => {
    if (!nextCursor || loadingMore) return;
    setLoadingMore(true);
    worldApi
      .runTranscript(runId, { cursor: nextCursor, limit: PAGE_LIMIT, thinking: true })
      .then((resp) => {
        if (!mounted.current) return;
        if (resp.state === "ok") {
          setBlocks((prev) => mergeTranscriptBlocks(prev, resp.items, "append"));
          setNextCursor(resp.next_cursor ?? null);
          setHasMore(resp.has_more);
        } else {
          setState(resp.state);
          if (resp.device) setDevice(resp.device);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (mounted.current) setLoadingMore(false);
      });
  }, [runId, nextCursor, loadingMore]);

  return {
    state,
    device,
    blocks,
    prevCursor,
    nextCursor,
    hasMore,
    loading,
    loadingMore,
    retry,
    loadEarlier,
    loadMore,
  };
}

export function TranscriptNotice({
  state,
  deviceName,
  onRetry,
  loading,
}: {
  state: TranscriptState;
  deviceName: string;
  onRetry?: () => void;
  loading?: boolean;
}) {
  if (state === "ok" || state === "unsupported") return null;

  return (
    <div
      role="status"
      className="flex flex-wrap items-center gap-2 rounded-lg border border-w-line bg-w-paper/65 px-2.5 py-1.5 text-w-xs text-w-muted"
    >
      {state === "offline" && <ConnectionMark state="off" size={13} />}
      <span className="min-w-0 flex-1">
        {state === "offline"
          ? `Full reasoning stays on ${deviceName} (offline). Showing saved steps.`
          : state === "missing"
            ? `The local session file on ${deviceName} was cleaned up or rotated. Showing saved steps.`
            : `Cursor encrypted this chat store on ${deviceName}. Showing saved steps.`}
      </span>
      {state === "offline" && onRetry && (
        <button
          type="button"
          onClick={onRetry}
          disabled={loading}
          className="shrink-0 font-medium text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link disabled:opacity-60"
        >
          {loading ? <Shimmer>Retrying</Shimmer> : "Retry"}
        </button>
      )}
    </div>
  );
}

type ToolKind = "command" | "read" | "edit" | "search" | "web" | "helper" | "plan" | "other";

const TOOL_WORDS: Record<ToolKind, (n: number) => string> = {
  command: (n) => (n === 1 ? "ran a command" : `ran ${n} commands`),
  read: (n) => (n === 1 ? "read a file" : `read ${n} files`),
  edit: (n) => (n === 1 ? "edited a file" : `edited ${n} files`),
  search: (n) => (n === 1 ? "searched the code" : `searched ${n} times`),
  web: (n) => (n === 1 ? "looked something up" : `looked ${n} things up`),
  helper: (n) => (n === 1 ? "asked a helper" : `asked ${n} helpers`),
  plan: () => "updated the plan",
  other: (n) => (n === 1 ? "used a tool" : `used ${n} tools`),
};

function toolKind(tool: string): ToolKind {
  const t = tool.toLowerCase();
  if (/^(bash|shell|exec|exec_command|command|commandexecution|command_execution|run)$/.test(t)) return "command";
  if (/^(read|view|cat|notebookread)$/.test(t)) return "read";
  if (/^(edit|multiedit|write|delete|filechange|file_change|apply_patch|patch|notebookedit)$/.test(t)) return "edit";
  if (/^(grep|glob|search|find|ls|list)$/.test(t)) return "search";
  if (/^(webfetch|websearch|fetch|web_search)$/.test(t)) return "web";
  if (/^(agent|task)$/.test(t)) return "helper";
  if (/^(todowrite|todo|update_plan)$/.test(t)) return "plan";
  return "other";
}

function summarizeTools(tools: ToolBlock[]): string {
  const counts = new Map<ToolKind, number>();
  for (const call of tools) {
    const kind = toolKind(call.tool);
    counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }
  const order: ToolKind[] = ["command", "read", "edit", "search", "web", "helper", "plan", "other"];
  const text = order
    .filter((k) => counts.has(k))
    .map((k) => TOOL_WORDS[k](counts.get(k) ?? 0))
    .join(", ");
  return text ? text[0].toUpperCase() + text.slice(1) : "Worked";
}

function formatInputPreview(tool: ToolBlock): string {
  if (tool.intent && tool.intent.trim()) return tool.intent.trim();
  const input = tool.input;
  if (typeof input === "string") return input.trim().slice(0, 140);
  if (input && typeof input === "object" && !Array.isArray(input)) {
    const obj = input as Record<string, unknown>;
    for (const key of ["command", "cmd", "file_path", "path", "pattern", "query", "url", "description"]) {
      const value = obj[key];
      if (typeof value === "string" && value.trim()) return value.trim().slice(0, 140);
    }
  }
  return "";
}

function formatInputDetail(input: unknown): string {
  if (input === null || input === undefined) return "";
  if (typeof input === "string") return input.trim();
  if (typeof input === "object" && !Array.isArray(input) && Object.keys(input as Record<string, unknown>).length === 0) {
    return "";
  }
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return String(input);
  }
}

function TranscriptStepRow({
  step,
  laneMeta,
  hasHelperLane,
}: {
  step: ToolBlock;
  laneMeta: ActivityLaneMeta;
  hasHelperLane: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [copiedIn, copyIn] = useCopy();
  const [copiedOut, copyOut] = useCopy();
  const kind = useMemo(() => classifyToolKind(step.tool), [step.tool]);
  const verb = useMemo(() => toolActionLabel(step.tool), [step.tool]);
  const preview = useMemo(() => formatInputPreview(step), [step]);
  const inputDetail = useMemo(() => formatInputDetail(step.input), [step.input]);
  const output = step.output?.trim() ?? "";
  const expandable = Boolean(inputDetail || output);

  return (
    <li
      className={cn(
        "grid min-w-0 items-stretch gap-x-1.5",
        hasHelperLane ? "grid-cols-[2.125rem_minmax(0,1fr)]" : "grid-cols-[1.25rem_minmax(0,1fr)]",
      )}
    >
      <ActivityLaneRail meta={laneMeta} hasHelperLane={hasHelperLane} error={Boolean(step.is_error)} done={Boolean(output)} />
      <div
        className={cn(
          "my-0.5 min-w-0 rounded-lg border transition-[border-color,background-color] duration-150",
          open
            ? "border-w-line2 bg-w-paper/90 px-2 py-[0.1875rem] pb-2 shadow-[0_1px_0_rgb(var(--w-ink)/0.06)]"
            : "border-transparent px-2 py-[0.1875rem] hover:border-w-line/70 hover:bg-w-sand/40",
          step.is_error && "border-w-danger/35 bg-w-rose/25",
        )}
      >
        <button
          type="button"
          onClick={() => expandable && setOpen((o) => !o)}
          aria-expanded={expandable ? open : undefined}
          className={cn(
            "group flex min-h-6 w-full min-w-0 items-center gap-2 text-left text-w-xs text-w-text2",
            expandable && "hover:text-w-strong",
            step.is_error && "text-w-danger",
          )}
        >
          <ToolKindIcon kind={kind} size={12} className={step.is_error ? "text-w-danger" : undefined} />
          <span className="shrink-0 font-medium text-w-strong">{verb}</span>
          {preview && <ActivityStepPreview kind={kind} preview={preview} />}
          <span className="ml-auto flex shrink-0 items-center gap-2 pl-2">
            {typeof step.duration_ms === "number" && (
              <span className="text-w-3xs tabular-nums text-w-faint">
                {formatDurationMs(step.duration_ms)}
              </span>
            )}
            {step.is_error ? (
              <WarningCircle size={12} weight="fill" aria-hidden className="text-w-danger" />
            ) : output ? (
              <Check size={12} weight="bold" aria-hidden className="text-w-ok/85" />
            ) : null}
            {expandable && (
              <span
                className={cn(
                  "text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none",
                  open && "rotate-90 text-w-text2",
                )}
              >
                <CaretRight size={10} weight="bold" />
              </span>
            )}
          </span>
        </button>
        {expandable && (
          <CollapsibleContent open={open}>
            <div className="mt-2 space-y-2 border-t border-w-line/70 pt-2">
              {inputDetail && (
                <div className="relative">
                  <div className="mb-1 flex items-center justify-between text-w-2xs font-medium text-w-muted">
                    <span>Arguments</span>
                    <button type="button" onClick={() => void copyIn(inputDetail)} className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-medium text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong">
                      {copiedIn ? <Check size={10} weight="bold" className="text-w-ok" /> : <Copy size={10} weight="bold" />}
                      {copiedIn ? "Copied" : "Copy"}
                    </button>
                  </div>
                  <pre className="max-h-60 select-text overflow-auto whitespace-pre-wrap wrap-break-word rounded-lg border border-w-line bg-w-card p-2.5 font-mono text-w-2xs leading-relaxed text-w-text2">
                    {inputDetail}
                  </pre>
                </div>
              )}
              {output && (
                <div className="relative">
                  <div className="mb-1 flex items-center justify-between text-w-2xs font-medium text-w-muted">
                    <span>{step.is_error ? "Error" : "Result"}</span>
                    <button type="button" onClick={() => void copyOut(output)} className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-2xs font-medium text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong">
                      {copiedOut ? <Check size={10} weight="bold" className="text-w-ok" /> : <Copy size={10} weight="bold" />}
                      {copiedOut ? "Copied" : "Copy"}
                    </button>
                  </div>
                  <pre
                    className={cn(
                      "max-h-72 select-text overflow-auto whitespace-pre-wrap wrap-break-word rounded-lg border p-2.5 font-mono text-w-2xs leading-relaxed",
                      step.is_error
                        ? "border-w-danger/35 bg-w-rose/35 text-w-text"
                        : "border-w-line bg-w-card text-w-text2",
                    )}
                  >
                    {output}
                  </pre>
                </div>
              )}
              {step.truncated && (
                <p className="text-w-2xs text-w-faint">Clipped to keep the page responsive.</p>
              )}
            </div>
          </CollapsibleContent>
        )}
      </div>
    </li>
  );
}

export function TranscriptToolGroup({ tools }: { tools: ToolBlock[] }) {
  const [open, setOpen] = useState(false);
  const summary = useMemo(() => summarizeTools(tools), [tools]);
  const kinds = useMemo(() => {
    const seen = new Set<ActivityToolKind>();
    for (const call of tools) seen.add(classifyToolKind(call.tool));
    return [...seen].slice(0, 4);
  }, [tools]);
  const errors = useMemo(() => tools.filter((t) => t.is_error).length, [tools]);
  const totalMs = useMemo(() => tools.reduce((sum, t) => sum + (t.duration_ms ?? 0), 0), [tools]);
  const lanes = useMemo(
    () => computeActivityLanes(tools, (t) => classifyToolKind(t.tool), (t) => formatInputPreview(t)),
    [tools],
  );

  return (
    <div
      className={cn(
        "@container/tools min-w-0 max-w-full overflow-hidden rounded-xl border text-w-xs transition-[border-color,background-color,box-shadow] duration-200 ease-w-out",
        open
          ? "border-w-line2 bg-w-card shadow-[0_2px_0_rgb(var(--w-ink)/0.08)]"
          : "border-w-line bg-w-card/85 hover:border-w-line2 hover:bg-w-card",
      )}
    >
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        className="group flex w-full min-w-0 items-center gap-2 px-3 py-2.5 text-left text-w-text2 hover:text-w-strong"
      >
        <span className="flex shrink-0 items-center gap-0.5">
          {kinds.map((kind) => (
            <ToolKindTile key={kind} kind={kind} size="xs" />
          ))}
        </span>
        <span className="min-w-0 flex-1 truncate font-medium text-w-strong">{summary}</span>
        {errors > 0 && (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-[0.3125rem] border border-w-danger/45 bg-w-rose/80 px-1.5 py-0.5 text-w-3xs font-semibold text-w-danger">
            <WarningCircle size={10} weight="fill" aria-hidden />
            {errors} {errors === 1 ? "error" : "errors"}
          </span>
        )}
        {totalMs > 0 && (
          <span className="hidden shrink-0 text-w-2xs tabular-nums text-w-muted @sm/tools:inline">{formatDurationMs(totalMs)}</span>
        )}
        <span className="shrink-0 rounded-[0.3125rem] border border-w-line bg-w-paper px-1.5 py-0.5 text-w-3xs font-semibold tabular-nums text-w-muted">
          {tools.length} {tools.length === 1 ? "step" : "steps"}
        </span>
        <span className={cn("shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none", open && "rotate-90 text-w-text2")}>
          <CaretRight size={12} weight="bold" />
        </span>
      </button>
      <CollapsibleContent open={open}>
        <div className="border-t border-w-line/70 px-2 pb-2 pt-2">
          <ol className="max-h-96 overflow-y-auto overflow-x-hidden pr-0.5">
            {tools.map((step, idx) => {
              const meta = lanes.rows[idx];
              return (
                <Fragment key={`${step.id}:${step.seq}`}>
                  {meta.showPhase && (
                    <ActivityPhaseRow
                      phase={meta.phase}
                      hasHelperLane={lanes.hasHelperLane}
                      hasPrev={meta.hasPrev}
                    />
                  )}
                  <TranscriptStepRow step={step} laneMeta={meta} hasHelperLane={lanes.hasHelperLane} />
                </Fragment>
              );
            })}
          </ol>
        </div>
      </CollapsibleContent>
    </div>
  );
}
