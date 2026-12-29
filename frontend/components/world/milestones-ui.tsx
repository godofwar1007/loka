"use client";

import { useState } from "react";
import { ArrowsClockwise, Check, GitMerge, Plus, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { messageTime, worldApi, type Milestone, type MilestoneDraft } from "@/lib/world";
import { INPUT, INPUT_SM } from "./styles";
import { Shimmer } from "./shimmer";
import { ThoughtMatrix } from "./thought-matrix";
import { Checkbox } from "./controls";

const MERGE_TITLE = "Get the PR reviewed and merged";

export function milestoneProgress(milestones: Milestone[] | undefined): string | null {
  const counted = (milestones ?? []).filter((m) => m.status !== "skipped");
  if (!counted.length) return null;
  return `${counted.filter((m) => m.status === "done").length}/${counted.length}`;
}

function mergeLine(m: Milestone): string {
  if (m.status === "done") return "Merged";
  if (m.status === "failed") return m.detail ?? "Closed without merging";
  if (m.status === "skipped") return m.detail ?? "Skipped";
  if (m.status === "pending") return "Starts when the PR opens";
  const next = m.next_check_at ? `, next check ${messageTime(m.next_check_at)}` : "";
  return `${m.detail ?? "Waiting for review"}${next}`;
}

export function MilestoneList({
  taskId,
  milestones,
  editable,
  retryable,
  onChanged,
  className,
}: {
  taskId: string;
  milestones: Milestone[];
  editable: boolean;
  retryable?: boolean;
  onChanged: () => void;
  className?: string;
}) {
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [checking, setChecking] = useState(false);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await fn();
      onChanged();
    } catch {
      return;
    } finally {
      setBusy(false);
    }
  };
  if (!milestones.length && !editable) return null;
  const hasMerge = milestones.some((m) => m.kind === "merge");
  return (
    <div className={cn("@container/ms min-w-0 space-y-2", className)} onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
      {milestones.length > 0 && (
        <ol className="min-w-0">
          {milestones.map((m, index) => {
            const done = m.status === "done";
            const active = m.status === "active";
            const failed = m.status === "failed";
            const merge = m.kind === "merge";
            const hasPrev = index > 0;
            const hasNext = index + 1 < milestones.length;
            return (
              <li
                key={m.id}
                aria-current={active ? "step" : undefined}
                className="group/ms grid min-w-0 grid-cols-[1.5rem_minmax(0,1fr)] items-stretch gap-x-2 text-w-xs"
              >
                <div className="relative flex justify-center self-stretch">
                  {hasPrev && (
                    <span
                      aria-hidden
                      className={cn("absolute left-[0.6875rem] top-0 h-3.5 w-0.5", done || active ? "bg-w-ok/50" : "bg-w-line2")}
                    />
                  )}
                  {hasNext && (
                    <span
                      aria-hidden
                      className={cn("absolute bottom-0 left-[0.6875rem] top-3.5 w-0.5", done ? "bg-w-ok/50" : active ? "bg-w-warn/55" : "bg-w-line2")}
                    />
                  )}
                  {merge ? (
                    <span
                      className={cn(
                        "relative z-10 mt-1.5 grid size-5 shrink-0 place-items-center overflow-hidden rounded-[0.375rem] border-2 shadow-[0_1px_0_rgb(var(--w-ink)/0.12)]",
                        done
                          ? "border-w-ok bg-w-mint text-w-ok"
                          : failed
                            ? "border-w-danger/70 bg-w-rose text-w-danger"
                            : "border-dashed border-w-warn bg-w-lemon text-w-warn",
                      )}
                      aria-hidden
                    >
                      <GitMerge size={10} weight="bold" />
                    </span>
                  ) : (
                    <button
                      type="button"
                      disabled={!editable || busy}
                      onClick={() => void act(() => worldApi.updateMilestone(m.id, { status: done ? "pending" : "done" }))}
                      aria-label={done ? `Mark "${m.title}" not done` : `Mark "${m.title}" done`}
                      className={cn(
                        "relative z-10 mt-1.5 grid size-5 shrink-0 place-items-center overflow-hidden rounded-[0.375rem] border-2 shadow-[0_1px_0_rgb(var(--w-ink)/0.12)] transition-colors",
                        done
                          ? "border-w-ok bg-w-mint text-w-ok"
                          : active
                            ? "border-w-warn bg-w-lemon/70"
                            : "border-w-line2 bg-w-card hover:border-w-ink hover:bg-w-sand",
                      )}
                    >
                      {done ? (
                        <Check size={10} weight="bold" />
                      ) : active ? (
                        <ThoughtMatrix mode="badge" badgeVariant="scan" className="size-3" />
                      ) : null}
                    </button>
                  )}
                </div>
                <div
                  className={cn(
                    "my-0.5 flex min-w-0 items-start gap-2 rounded-lg border px-2.5 py-1.5 transition-colors",
                    active
                      ? merge
                        ? "border-dashed border-w-warn/70 bg-w-lemon/45"
                        : "border-w-warn/45 bg-w-lemon/30"
                      : merge && !done
                        ? "border-dashed border-w-warn/45 bg-w-lemon/20"
                        : "border-transparent hover:bg-w-sand/35",
                  )}
                >
                  <span className="min-w-0 flex-1">
                    <span
                      className={cn(
                        "block wrap-break-word leading-snug",
                        done
                          ? "font-normal text-w-muted line-through decoration-w-muted/60"
                          : active
                            ? "font-semibold text-w-strong"
                            : "font-medium text-w-text",
                      )}
                    >
                      {active ? <Shimmer className="font-semibold text-w-strong">{m.title}</Shimmer> : m.title}
                    </span>
                    {merge && <span className="mt-0.5 block text-w-2xs text-w-muted">{mergeLine(m)}</span>}
                    {!merge && m.status === "skipped" && <span className="mt-0.5 block text-w-2xs text-w-muted">Skipped</span>}
                  </span>
                  {merge && !done && !failed && (
                    <span className="hidden shrink-0 rounded-[0.3125rem] border border-w-warn/40 bg-w-paper px-1.5 py-0.5 text-w-3xs font-semibold text-w-warn @xs/ms:inline">
                      Gate
                    </span>
                  )}
                  {merge && retryable && (active || (failed && m.detail === "Closed without merging") || (m.status === "skipped" && m.detail === "No pull request was opened")) && editable && (
                    <button
                      type="button"
                      disabled={checking}
                      onClick={() => {
                        setChecking(true);
                        void worldApi
                          .checkMilestones(taskId)
                          .then(({ queued }) => {
                            onChanged();
                            if (!queued) {
                              setChecking(false);
                              return;
                            }
                            window.setTimeout(() => setChecking(false), 60000);
                          })
                          .catch(() => setChecking(false));
                      }}
                      title="Check the PR on the next sweep, within a minute"
                      className="inline-flex shrink-0 items-center gap-1 rounded-md px-1 text-w-2xs text-w-link hover:bg-w-sand disabled:text-w-muted"
                    >
                      <ArrowsClockwise size={11} weight="bold" />
                      {checking ? "Checking soon" : "Check now"}
                    </button>
                  )}
                  {editable && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void act(() => worldApi.deleteMilestone(m.id))}
                      aria-label={`Remove "${m.title}"`}
                      className="shrink-0 rounded-md p-0.5 text-w-muted opacity-0 hover:bg-w-sand hover:text-w-strong focus-visible:opacity-100 group-hover/ms:opacity-100 [@media(hover:none)]:opacity-100"
                    >
                      <X size={11} weight="bold" />
                    </button>
                  )}
                </div>
              </li>
            );
          })}
        </ol>
      )}
      {editable && (
        <form
          className="flex flex-wrap items-center gap-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            const title = draft.trim();
            if (!title) return;
            setDraft("");
            void act(() => worldApi.addMilestones(taskId, [{ title, kind: "work" }]));
          }}
        >
          <input
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Add a milestone"
            aria-label="New milestone"
            className={cn(INPUT_SM, "min-w-0 flex-1")}
          />
          {!hasMerge && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void act(() => worldApi.addMilestones(taskId, [{ title: MERGE_TITLE, kind: "merge" }]))}
              className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-xs text-w-link hover:bg-w-sand"
            >
              <GitMerge size={11} weight="bold" />
              Wait for merge
            </button>
          )}
        </form>
      )}
    </div>
  );
}

export function MilestoneDraftEditor({
  steps,
  onSteps,
  waitForMerge,
  onWaitForMerge,
  hasRepo,
}: {
  steps: string[];
  onSteps: (steps: string[]) => void;
  waitForMerge: boolean;
  onWaitForMerge: (value: boolean) => void;
  hasRepo: boolean;
}) {
  const [draft, setDraft] = useState("");
  const add = () => {
    const title = draft.trim();
    if (!title) return;
    onSteps([...steps, title]);
    setDraft("");
  };
  return (
    <div className="space-y-1.5 rounded-md border-2 border-dashed border-w-line2 p-2">
      <p className="text-w-xs font-semibold text-w-muted">Milestones</p>
      {steps.length > 0 && (
        <ol className="space-y-1">
          {steps.map((step, i) => (
            <li key={`${i}-${step}`} className="flex items-center gap-2 text-w-sm">
              <span className="w-4 shrink-0 text-right tabular-nums text-w-2xs text-w-muted">{i + 1}.</span>
              <span className="min-w-0 flex-1 truncate">{step}</span>
              <button
                type="button"
                onClick={() => onSteps(steps.filter((_, j) => j !== i))}
                aria-label={`Remove "${step}"`}
                className="rounded-md p-0.5 text-w-muted hover:bg-w-sand hover:text-w-strong"
              >
                <X size={11} weight="bold" />
              </button>
            </li>
          ))}
        </ol>
      )}
      <div className="flex gap-1.5">
        <input
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add();
            }
          }}
          placeholder="Add a step (optional)"
          aria-label="New milestone step"
          className={cn(INPUT, "h-8 min-w-0 flex-1 py-0 text-w-sm")}
        />
        <button type="button" onClick={add} disabled={!draft.trim()} aria-label="Add step" className="rounded-md border-2 border-w-ink bg-w-field px-2 hover:bg-w-sand disabled:opacity-50">
          <Plus size={12} weight="bold" />
        </button>
      </div>
      <label className={cn("flex items-center gap-2 text-w-sm", !hasRepo && "text-w-muted")}>
        <Checkbox checked={hasRepo && waitForMerge} disabled={!hasRepo} onChange={(e) => onWaitForMerge(e.target.checked)} />
        Wait for review and merge {hasRepo ? "(checks the PR every 30 minutes)" : "(needs a repo)"}
      </label>
    </div>
  );
}

export function draftsFrom(steps: string[]): MilestoneDraft[] {
  return steps.map((title) => ({ title, kind: "work" }));
}
