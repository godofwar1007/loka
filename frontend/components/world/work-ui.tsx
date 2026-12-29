"use client";

import { useEffect, useState } from "react";
import { CaretDown, CheckCircle, Hammer, HandWaving, WarningCircle, XCircle } from "@phosphor-icons/react";
import { CollapsibleContent } from "./controls";
import { Shimmer } from "./shimmer";
import { ThoughtMatrix } from "./thought-matrix";
import { useNow } from "@/lib/clock";
import { cn } from "@/lib/utils";
import { TRADES, WAITING_FOR_DISK, type AgentJob, type WorldAgent } from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import type { Trade } from "./types";
import { OpenWorkshop } from "./workbench/open-workshop";

const KIND_LABEL: Record<AgentJob["kind"], string> = {
  task: "Build",
  review: "Review",
  followup: "Follow-up",
  publish: "Ship",
};

export { Shimmer };

export function elapsed(since: string, now: number): string {
  const s = Math.max(0, Math.floor((now - new Date(since).getTime()) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

export function tradeVerb(trade: Trade): string {
  return TRADES.find((t) => t.id === trade)?.verb ?? "Working";
}

const JOBS_OPEN_KEY = "world.jobs.open";

function readJobsOpen(): boolean {
  try {
    return window.localStorage.getItem(JOBS_OPEN_KEY) === "1";
  } catch {
    return false;
  }
}

export function JobList({
  agent,
  trade,
  className,
  onOpen,
}: {
  agent: WorldAgent;
  trade: Trade;
  className?: string;
  onOpen?: (job: AgentJob) => void;
}) {
  const jobs = dedupeAgentJobs(agent.jobs);
  const now = useNow(1000, jobs.length > 0);
  const [open, setOpen] = useState(false);
  useEffect(() => setOpen(readJobsOpen()), []);
  if (!jobs.length) return null;
  const lead = jobs[0];
  const leadQueued = lead.status === "queued";
  const toggle = () =>
    setOpen((was) => {
      try {
        window.localStorage.setItem(JOBS_OPEN_KEY, was ? "0" : "1");
      } catch {}
      return !was;
    });
  return (
    <div className={cn("@container/jobs overflow-hidden rounded-xl border border-w-line bg-w-card/85 shadow-[0_1px_0_rgb(var(--w-line))]", className)}>
      <button
        type="button"
        onClick={toggle}
        aria-expanded={open}
        aria-label={open ? "Hide what is running" : "Show what is running"}
        className="flex w-full min-w-0 items-center gap-2 px-3 py-2 text-left text-w-xs transition-colors hover:bg-w-sand/50"
      >
        <span className="flex shrink-0 items-center gap-1.5 font-semibold text-w-muted">
          <ThoughtMatrix mode="badge" badgeVariant={leadQueued ? "idle" : "wave"} className="size-3.5" />
          <span className="hidden animate-pop-in @sm/jobs:inline">{tradeVerb(trade)}</span>
          <span key={jobs.length} className="inline-flex h-4.5 min-w-4.5 animate-pop-in items-center justify-center rounded-[0.3125rem] bg-w-invert px-1 text-w-3xs font-bold tabular-nums text-w-oninvert">
            {jobs.length}
          </span>
        </span>
        <span className={cn("flex min-w-0 flex-1 items-baseline gap-1.5 overflow-hidden transition-opacity duration-150", open && "opacity-0")} aria-hidden={open}>
          <span className="min-w-0 truncate font-semibold text-w-strong">{lead.title ?? "Untitled task"}</span>
          <span className="hidden shrink-0 text-w-muted @md/jobs:inline">·</span>
          <span className="hidden min-w-0 flex-1 truncate @md/jobs:block">
            {leadQueued ? (
              <span className="text-w-muted">{lead.waiting === "disk" ? WAITING_FOR_DISK : "Waiting for a free workbench"}</span>
            ) : (
              <Shimmer className="block truncate">{lead.activity ?? "Getting started"}</Shimmer>
            )}
          </span>
        </span>
        <span className={cn("shrink-0 text-w-2xs tabular-nums text-w-muted transition-opacity duration-150", open && "opacity-0")}>{elapsed(lead.started_at, now)}</span>
        <CaretDown size={13} weight="bold" className={cn("shrink-0 text-w-muted transition-transform duration-200", open && "rotate-180")} />
      </button>
      <CollapsibleContent open={open}>
        <ul className="space-y-1.5 border-t border-w-line/70 px-2.5 py-2">
          {jobs.map((job) => {
            const queued = job.status === "queued";
            return (
              <li key={job.run_id} className="flex animate-job-in items-center gap-2 rounded-lg px-1 py-1 transition-colors hover:bg-w-sand/45">
                <button
                  type="button"
                  disabled={!onOpen}
                  title={onOpen ? (job.task_id ? "Open task room" : job.session_id ? "Open session" : undefined) : job.title ?? undefined}
                  onClick={() => onOpen?.(job)}
                  className="flex min-w-0 flex-1 items-start gap-2 rounded-md px-1 py-0.5 text-left text-w-xs transition-colors disabled:cursor-default"
                >
                  <span className="min-w-0 flex-1">
                    <span className="flex min-w-0 items-baseline gap-2">
                      <span className="min-w-0 flex-1 truncate font-semibold leading-snug text-w-strong">{job.title ?? "Untitled task"}</span>
                      <span className="shrink-0 text-w-2xs tabular-nums text-w-muted">{elapsed(job.started_at, now)}</span>
                    </span>
                    <span key={job.activity ?? (queued ? "queued" : "starting")} className="mt-0.5 flex min-w-0 animate-fade-in items-center gap-1.5 overflow-hidden text-w-2xs">
                      <span className="shrink-0 rounded-[0.25rem] border border-w-line bg-w-sand/85 px-1.5 py-px text-w-3xs font-medium text-w-muted">
                        {KIND_LABEL[job.kind] ?? job.kind}
                      </span>
                      <span className="min-w-0 flex-1 overflow-hidden">
                        {queued ? (
                          <span className="block truncate text-w-muted">{job.waiting === "disk" ? WAITING_FOR_DISK : "Waiting for a free workbench"}</span>
                        ) : (
                          <Shimmer className="block truncate">{job.activity ?? "Getting started"}</Shimmer>
                        )}
                      </span>
                    </span>
                  </span>
                </button>
                {(job.session_id || job.task_id) && (
                  <OpenWorkshop
                    className="shrink-0"
                    detail={{ sessionId: job.kind === "review" ? null : job.session_id ?? null, taskId: job.task_id, agentId: agent.id }}
                  />
                )}
              </li>
            );
          })}
        </ul>
      </CollapsibleContent>
    </div>
  );
}

export function LiveJobLine({ job }: { job: AgentJob }) {
  const now = useNow(1000);
  const queued = job.status === "queued";
  return (
    <p className="mt-1.5 flex items-center gap-2 text-w-sm">
      <span className="min-w-0 flex-1 overflow-hidden">
        {queued ? (
          <span className="block truncate text-w-muted">{job.waiting === "disk" ? WAITING_FOR_DISK : "Waiting for a free workbench"}</span>
        ) : (
          <Shimmer className="block truncate">{job.activity ?? "Working on it"}</Shimmer>
        )}
      </span>
      <span className="shrink-0 text-w-2xs tabular-nums text-w-muted">{elapsed(job.started_at, now)}</span>
    </p>
  );
}

export const STATUS_LABEL: Record<WorldAgent["status"], string> = {
  idle: "Hanging around",
  thinking: "Thinking",
  away: "Working on a task",
  waiting: "Waiting on you",
  error: "Something went wrong",
};

export function AgentStatus({ agent, size = 12, detail = true }: { agent: WorldAgent; size?: number; detail?: boolean }) {
  return (
    <>
      {agent.status === "thinking" ? (
        <Shimmer className="shrink-0">{STATUS_LABEL.thinking}</Shimmer>
      ) : (
        <span className="flex shrink-0 items-center gap-1.5">
          <StatusMark status={agent.status} working={!!agent.jobs?.length} size={size} />
          {agent.status === "idle" && agent.jobs?.length ? "Free to chat" : STATUS_LABEL[agent.status]}
        </span>
      )}
      {detail && agent.status_detail && agent.status !== "error" && <span className="min-w-0 truncate">· {agent.status_detail}</span>}
    </>
  );
}

export function StatusMark({ status, working = false, size = 13, className }: { status: string; working?: boolean; size?: number; className?: string }) {
  if (status === "thinking") return <Shimmer className={cn("shrink-0 text-w-3xs", className)}>thinking</Shimmer>;
  if (status === "pass") return <CheckCircle size={size} weight="bold" aria-label="Passed" className={cn("shrink-0 text-w-ok", className)} />;
  if (status === "fail") return <XCircle size={size} weight="bold" aria-label="Failed" className={cn("shrink-0 text-w-danger", className)} />;
  if (status === "error") return <WarningCircle size={size} weight="bold" aria-label="Something went wrong" className={cn("shrink-0 text-w-danger", className)} />;
  if (status === "waiting") return <HandWaving size={size} weight="bold" aria-label="Waiting on you" className={cn("shrink-0 text-w-alert", className)} />;
  if (working) return <Hammer size={size} weight="bold" aria-label="On a task" className={cn("shrink-0 text-w-link", className)} />;
  return null;
}
