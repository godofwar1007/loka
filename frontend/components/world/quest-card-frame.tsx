import { CheckCircle, Scroll, WarningCircle } from "@phosphor-icons/react";
import type { QuestStage } from "@/lib/quest-status";
import { cn } from "@/lib/utils";
import type { ReactNode } from "react";
import { ProgressBar } from "./controls";
import { PILL_DANGER, PILL_INFO, PILL_NEUTRAL, PILL_OK, PILL_WARN } from "./styles";

export interface QuestCardProgress {
  done: number;
  total: number;
  label: string;
}

const STAGE_TEXT: Record<QuestStage, string> = {
  needs_you: "text-w-alert",
  working: "text-w-link",
  in_review: "text-w-warn",
  waiting: "text-w-muted",
  done: "text-w-ok",
  stuck: "text-w-danger",
  cancelled: "text-w-muted",
};

const STAGE_PILL: Record<QuestStage, string> = {
  needs_you: PILL_WARN,
  working: PILL_INFO,
  in_review: PILL_WARN,
  waiting: PILL_NEUTRAL,
  done: PILL_OK,
  stuck: PILL_DANGER,
  cancelled: PILL_NEUTRAL,
};

const STAGE_BAR: Record<QuestStage, string> = {
  needs_you: "bg-w-alert",
  working: "bg-w-teal",
  in_review: "bg-w-gold",
  waiting: "bg-w-line2",
  done: "bg-w-ok",
  stuck: "bg-w-danger",
  cancelled: "bg-w-line2",
};

export function QuestCardFrame({
  title,
  label,
  stage,
  repo,
  progress,
  icon,
  started = false,
  failed = false,
  verdict,
  actions,
  children,
}: {
  title?: ReactNode;
  label: string;
  stage?: QuestStage;
  repo?: string | null;
  progress?: QuestCardProgress | null;
  icon?: ReactNode;
  started?: boolean;
  failed?: boolean;
  verdict?: string | null;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const pct = progress && progress.total > 0 ? Math.min(100, Math.round((progress.done / progress.total) * 100)) : null;
  const labelColor = stage ? STAGE_TEXT[stage] : failed ? "text-w-danger" : started ? "text-w-link" : "text-w-ok";
  const labelPill = stage ? STAGE_PILL[stage] : failed ? PILL_DANGER : started ? PILL_INFO : PILL_OK;
  const barColor = stage ? STAGE_BAR[stage] : failed ? "bg-w-danger" : started ? "bg-w-teal" : "bg-w-ok";

  return (
    <div
      className={cn(
        "@container/task-card w-full max-w-[min(100%,32rem)] overflow-hidden rounded-xl border-[1.5px] shadow-[0_2px_0_rgb(var(--w-line2)/0.85)] transition-[border-color,background-color] duration-150 ease-w-out",
        failed
          ? "border-w-danger/45 bg-w-rose/35"
          : stage === "done" || (!stage && !started)
            ? "border-w-ok/40 bg-w-mint/30"
            : stage === "needs_you"
              ? "border-w-warn/55 bg-w-card"
              : "border-w-line2 bg-w-card",
      )}
    >
      <div className="px-3.5 py-2.5">
        <div className="flex min-w-0 items-center gap-2 text-w-xs">
          <span className="flex min-w-0 flex-1 items-center gap-1.5 font-semibold text-w-muted">
            <span className="shrink-0">{icon ?? <Scroll size={13} weight="bold" className={labelColor} />}</span>
            <span className="shrink-0 text-w-muted">Task</span>
            <span className={cn(labelPill, "shrink-0")}>{label}</span>
            {repo && (
              <>
                <span aria-hidden className="text-w-faint">·</span>
                <span className="min-w-0 truncate font-mono text-w-2xs font-medium text-w-muted">{repo}</span>
              </>
            )}
          </span>
          {progress && (
            <span className="shrink-0 rounded-[0.3125rem] border border-w-line bg-w-paper/85 px-1.5 py-0.5 font-mono text-w-2xs font-semibold tabular-nums text-w-text2">
              {progress.label}
            </span>
          )}
          {verdict && (
            <span className="inline-flex shrink-0 items-center gap-1 rounded-[0.3125rem] border border-w-line bg-w-paper/85 px-1.5 py-0.5 text-w-2xs font-semibold text-w-text2">
              {verdict === "approve" ? <CheckCircle size={12} weight="fill" className="text-w-ok" /> : <WarningCircle size={12} weight="fill" className="text-w-alert" />}
              Reviewer: {verdict}
            </span>
          )}
        </div>
        {title && <p className="mt-1.5 text-w-sm font-semibold leading-snug text-w-strong">{title}</p>}
        {pct !== null && (
          <ProgressBar value={progress?.done ?? 0} max={progress?.total ?? 100} steps={progress?.total} size="sm" fill={barColor} label="Task progress" valueText={progress ? `${progress.done} of ${progress.total}` : undefined} className="mt-2" />
        )}
        {children}
      </div>
      {actions && (
        <div className="flex flex-wrap items-center gap-1.5 border-t border-w-line/80 bg-w-paper/65 px-3.5 py-2">
          {actions}
        </div>
      )}
    </div>
  );
}
