"use client";

import { useMemo, useState } from "react";
import { cn } from "@/lib/utils";
import { Segmented } from "./controls";
import { StatusBadge } from "./quest-ui";

export type GanttStatus = "planned" | "in-progress" | "done" | "blocked";

export type GanttRow = {
  id: string;
  label: string;
  start?: string | null;
  end?: string | null;
  owner?: string | null;
  status?: GanttStatus | null;
  dependsOn?: string[] | null;
};

const DAY = 86400000;
const DATE = new Intl.DateTimeFormat("en-GB", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });

const STATUS_LABEL: Record<GanttStatus, string> = {
  planned: "Planned",
  "in-progress": "In progress",
  done: "Done",
  blocked: "Blocked",
};

const STATUS_BAR: Record<GanttStatus, string> = {
  planned: "border-w-line2 bg-w-sand/85 text-w-strong",
  "in-progress": "border-w-teal/65 bg-w-aqua text-w-strong",
  done: "border-w-ok/65 bg-w-mint text-w-strong",
  blocked: "border-w-danger/65 bg-w-rose text-w-strong",
};

const STATUS_ACCENT: Record<GanttStatus, string> = {
  planned: "bg-w-faint/80",
  "in-progress": "bg-w-teal",
  done: "bg-w-ok",
  blocked: "bg-w-danger",
};

const STATUS_QUEST: Record<GanttStatus, string> = {
  planned: "todo",
  "in-progress": "in_progress",
  done: "done",
  blocked: "failed",
};

function ordinal(value: string): number {
  const [year, month, day] = value.split("-").map(Number);
  return Date.UTC(year, month - 1, day) / DAY;
}

function dateLabel(value: string): string {
  return DATE.format(new Date(ordinal(value) * DAY));
}

function DependencyText({ row, labels }: { row: GanttRow; labels: Map<string, string> }) {
  if (!row.dependsOn?.length) return null;
  return <p className="mt-0.5 truncate text-w-3xs text-w-faint" title={row.dependsOn.map((id) => labels.get(id) ?? id).join(", ")}>After {row.dependsOn.map((id) => labels.get(id) ?? id).join(", ")}</p>;
}

function RowMeta({ row }: { row: GanttRow }) {
  const status = row.status ?? "planned";
  return (
    <div className="mt-1 flex min-w-0 items-center gap-1.5">
      <StatusBadge status={STATUS_QUEST[status]} label={STATUS_LABEL[status]} size={11} />
      {row.owner && <span className="min-w-0 truncate text-w-2xs text-w-muted">{row.owner}</span>}
    </div>
  );
}

export function GanttView({ title, rows }: { title: string; rows: GanttRow[] }) {
  const [mode, setMode] = useState<"timeline" | "list">("timeline");
  const labels = useMemo(() => new Map(rows.map((row) => [row.id, row.label])), [rows]);
  const scheduled = rows.filter((row): row is GanttRow & { start: string; end: string } => Boolean(row.start && row.end));
  const unscheduled = rows.filter((row) => !row.start || !row.end);
  const range = scheduled.length
    ? {
        first: Math.min(...scheduled.map((row) => ordinal(row.start))),
        last: Math.max(...scheduled.map((row) => ordinal(row.end))),
      }
    : null;
  const total = range ? Math.max(1, range.last - range.first + 1) : 1;
  const guideColumns = Math.min(Math.max(total, 2), 8);
  return (
    <section className="@container/gantt min-w-0 max-w-full overflow-hidden rounded-xl border border-w-line2 bg-w-card shadow-[0_1px_0_rgb(var(--w-ink)/0.1)] in-data-ui-card:rounded-lg in-data-ui-card:border-transparent in-data-ui-card:bg-w-sand/45 in-data-ui-card:shadow-none" aria-label={title}>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-dashed border-w-line2 bg-w-paper/45 px-3 py-2">
        <div className="min-w-0">
          <h3 className="truncate text-w-sm font-semibold text-w-strong" title={title}>{title}</h3>
          <p className="text-w-2xs text-w-muted">{scheduled.length} scheduled{unscheduled.length ? `, ${unscheduled.length} unscheduled` : ""}</p>
        </div>
        <Segmented kind="toggle" ariaLabel="Gantt view" value={mode} onChange={setMode} className="shrink-0 border-w-line2 shadow-none" options={[{ value: "timeline", label: "Timeline" }, { value: "list", label: "List" }]} />
      </div>
      {mode === "timeline" ? (
        <div className="min-w-0 max-w-full max-h-[min(25rem,56dvh)] overflow-auto scrollbar-thin" role="region" aria-label={`${title} timeline`} tabIndex={0}>
          {range ? (
            <div className="min-w-[28rem] @xl/gantt:min-w-0">
              <div className="sticky top-0 z-3 grid grid-cols-[minmax(9.5rem,12.5rem)_minmax(16rem,1fr)] border-b border-w-line bg-w-card text-w-2xs font-semibold text-w-muted @2xl/gantt:grid-cols-[minmax(11rem,14rem)_minmax(18rem,1fr)]">
                <div className="sticky left-0 z-4 border-r border-w-line bg-w-card px-2.5 py-2">Work</div>
                <div className="flex items-center justify-between gap-2 px-2.5 py-2 tabular-nums">
                  <span className="truncate">Planned: {DATE.format(new Date(range.first * DAY))}</span>
                  <span className="shrink-0">{DATE.format(new Date(range.last * DAY))}</span>
                </div>
              </div>
              <div role="list">
                {scheduled.map((row) => {
                  const status = row.status ?? "planned";
                  const start = ordinal(row.start);
                  const end = ordinal(row.end);
                  const left = ((start - range.first) / total) * 100;
                  const width = ((end - start + 1) / total) * 100;
                  const dates = `${dateLabel(row.start)} to ${dateLabel(row.end)}`;
                  return (
                    <div key={row.id} role="listitem" className="grid min-h-14 grid-cols-[minmax(9.5rem,12.5rem)_minmax(16rem,1fr)] items-center border-b border-w-line/70 transition-colors hover:bg-w-sand/20 last:border-b-0 @2xl/gantt:grid-cols-[minmax(11rem,14rem)_minmax(18rem,1fr)]">
                      <div className="sticky left-0 z-2 flex h-full min-w-0 flex-col justify-center border-r border-w-line bg-w-card px-2.5 py-2">
                        <p className="truncate text-w-xs font-semibold leading-tight text-w-strong" title={row.label}>{row.label}</p>
                        <RowMeta row={row} />
                        <DependencyText row={row} labels={labels} />
                      </div>
                      <div className="relative mx-2 my-2 flex h-8 items-center rounded-[0.3rem] bg-w-paper/75" aria-label={`${row.label}, ${dates}, ${STATUS_LABEL[status]}`} role="img">
                        <div aria-hidden className="pointer-events-none absolute inset-0 grid" style={{ gridTemplateColumns: `repeat(${guideColumns}, minmax(0, 1fr))` }}>
                          {Array.from({ length: guideColumns }, (_, i) => (
                            <span key={i} className={cn("h-full", i > 0 && "border-l border-dashed border-w-line/55")} />
                          ))}
                        </div>
                        <div
                          className={cn(
                            "absolute top-1/2 flex h-6.5 min-w-2.5 -translate-y-1/2 items-center overflow-hidden rounded-[0.3rem] border pl-2.5 pr-2 text-w-2xs font-semibold shadow-[0_1px_0_rgb(var(--w-ink)/0.08)] transition-[filter,border-color] hover:brightness-105",
                            STATUS_BAR[status],
                          )}
                          style={{ left: `${left}%`, width: `${width}%` }}
                          title={`${row.label}: ${dates}`}
                        >
                          <span aria-hidden className={cn("absolute inset-y-0 left-0 w-1", STATUS_ACCENT[status])} />
                          <span className="truncate leading-none">{row.label}</span>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ) : (
            <p className="px-3 py-4 text-w-sm text-w-muted">No dates were supplied.</p>
          )}
          {unscheduled.length > 0 && (
            <div className="border-t border-dashed border-w-line2 bg-w-paper/55 px-3 py-2.5">
              <p className="mb-1.5 text-w-xs font-semibold text-w-text2">Unscheduled</p>
              <div className="grid gap-1.5 @lg/gantt:grid-cols-2">
                {unscheduled.map((row) => (
                  <div key={row.id} className="min-w-0 rounded-lg border border-w-line bg-w-card px-2.5 py-1.5">
                    <p className="truncate text-w-xs font-semibold text-w-strong" title={row.label}>{row.label}</p>
                    <RowMeta row={row} />
                    <DependencyText row={row} labels={labels} />
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      ) : (
        <div className="max-h-[min(25rem,56dvh)] divide-y divide-w-line overflow-auto scrollbar-thin" role="list">
          {rows.map((row) => (
            <div key={row.id} role="listitem" className="grid gap-1 px-3 py-2">
              <div className="min-w-0">
                <p className="text-w-xs font-semibold text-w-strong wrap-anywhere">{row.label}</p>
                <RowMeta row={row} />
                <DependencyText row={row} labels={labels} />
              </div>
              <p className="text-w-2xs tabular-nums text-w-text2">{row.start && row.end ? `Planned: ${dateLabel(row.start)} to ${dateLabel(row.end)}` : "Unscheduled"}</p>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
