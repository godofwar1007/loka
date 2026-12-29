"use client";

import { useCallback, useEffect, useState } from "react";
import { Broom, Database } from "@phosphor-icons/react";
import { WSelect } from "./controls";
import { EmptyState, InfoNote, ListEmpty, Loaded, SettingsCard, SettingsGroup, SettingsRow } from "./settings-shell";
import { BTN_DANGER, BTN_SECONDARY } from "./styles";
import { RelativeTime } from "./relative-time";
import { Shimmer } from "./work-ui";

type CleanupKind = "run_logs" | "quests" | "chats" | "activity" | "quest_folders" | "caches";

type AgentStorage = {
  agent_id: string;
  name: string;
  slug: string;
  messages: number;
  message_bytes: number;
  runs: number;
  run_bytes: number;
  steps: number;
  step_bytes: number;
  events: number;
  event_bytes: number;
  total_bytes: number;
  last_active: string | null;
};

type PastCleanup = {
  kind: CleanupKind;
  agent_id: string | null;
  by_agent_id: string | null;
  older_than: number;
  rows_removed: number;
  bytes_freed: number;
  created_at: string;
};

type WorkspaceUse = {
  runner_id: string;
  name: string;
  online: boolean;
  bytes: number;
  tasks: number;
  free_gb: number | null;
  total_gb: number | null;
  low: boolean;
  reclaimable_bytes: number;
  reclaimable_tasks: number;
  temp_bytes: number;
  reclaimable_temp_bytes: number;
  build_bytes: number;
  seed_bytes: number;
  reclaimable_cache_bytes: number;
};

type Report = { agents: AgentStorage[]; total_bytes: number; cleanups: PastCleanup[]; workspaces: WorkspaceUse[] };

type Result = { kind: CleanupKind; older_than_days: number; agent_id: string | null; rows: number; bytes: number; applied: boolean };

const KINDS: { kind: CleanupKind; title: string; description: string; scoped?: boolean }[] = [
  { kind: "run_logs", title: "Run step logs", description: "Steps and raw output of finished runs. Usually the biggest part." },
  { kind: "quests", title: "Closed tasks", description: "Done, failed and cancelled tasks. Cost totals stay." },
  { kind: "chats", title: "Old chat messages", description: "Agents keep what they remember." },
  { kind: "activity", title: "Old activity", description: "Task room and bell history." },
  {
    kind: "quest_folders",
    title: "Closed task folders and temp folders",
    description: "Checkouts and scratch files of closed tasks. Branches and pull requests stay.",
    scoped: false,
  },
  {
    kind: "caches",
    title: "Build caches",
    description: "Build output of idle tasks. The next build is just slower.",
    scoped: false,
  },
];

const AGES = [
  { value: "30", label: "Older than 30 days" },
  { value: "90", label: "Older than 90 days" },
  { value: "180", label: "Older than 6 months" },
  { value: "365", label: "Older than a year" },
];

const LABEL: Record<CleanupKind, string> = { run_logs: "Run step logs", quests: "Closed tasks", chats: "Chat messages", activity: "Activity", quest_folders: "Task folders and temp folders", caches: "Build caches" };

function size(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(1)} MB`;
  if (bytes >= 1e3) return `${Math.round(bytes / 1e3)} KB`;
  return `${Math.max(0, bytes)} B`;
}

async function readError(r: Response): Promise<string> {
  const body = (await r.json().catch(() => null)) as { error?: string } | null;
  return body?.error ?? "Something went wrong. Try again in a minute.";
}

function Cleanup({
  kind,
  title,
  description,
  agents,
  scoped = true,
  onDone,
}: {
  kind: CleanupKind;
  title: string;
  description: string;
  agents: AgentStorage[];
  scoped?: boolean;
  onDone: () => void;
}) {
  const [days, setDays] = useState("90");
  const [agent, setAgent] = useState("");
  const [preview, setPreview] = useState<Result | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => setPreview(null), [days, agent]);
  const run = async (apply: boolean) => {
    setBusy(true);
    setNote(null);
    try {
      const r = await fetch("/api/world/storage/cleanup", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ kind, older_than_days: scoped ? Number(days) : 0, agent_id: scoped && agent ? agent : null, apply }),
      });
      if (!r.ok) {
        setNote(await readError(r));
        return;
      }
      const result = (await r.json()) as Result;
      if (apply) {
        setPreview(null);
        setNote(
          !result.applied
            ? "Nothing was left to delete."
            : scoped
              ? `Deleted ${result.rows.toLocaleString()} items, about ${size(result.bytes)} freed.`
              : kind === "caches"
                ? `Asked your devices to clear their build caches, up to ${size(result.bytes)}. They finish within a minute or two.`
                : `Asked your devices to remove the task folders and temp folders of ${result.rows.toLocaleString()} closed tasks, about ${size(result.bytes)}. They finish within a minute or two.`,
        );
        onDone();
      } else {
        setPreview(result);
      }
    } catch {
      setNote("Could not reach Loka. Nothing was removed.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsRow title={title} description={description}>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        {scoped && <WSelect value={days} onChange={setDays} options={AGES} ariaLabel={`${title}: how old`} size="sm" disabled={busy} />}
        {scoped && (
          <WSelect
            value={agent || "all"}
            onChange={(v) => setAgent(v === "all" ? "" : v)}
            options={[{ value: "all", label: "All my agents" }, ...agents.map((a) => ({ value: a.agent_id, label: a.name }))]}
            ariaLabel={`${title}: which agent`}
            size="sm"
            disabled={busy}
          />
        )}
        {!preview && (
          <button type="button" className={BTN_SECONDARY} onClick={() => void run(false)} disabled={busy}>
            {busy ? <Shimmer>Checking</Shimmer> : "Check what would go"}
          </button>
        )}
      </div>
      {preview && (
        <div className="mt-3 rounded-lg border-2 border-dashed border-w-line2 px-3 py-2.5">
          {preview.rows === 0 ? (
            <ListEmpty className="p-0">{scoped ? "Nothing is that old, so there is nothing to delete." : kind === "caches" ? "Build caches show up here once your devices build something." : "Closed task folders and temp folders show up here once tasks finish."}</ListEmpty>
          ) : (
            <>
              <p className="text-w-sm text-w-text">
                {kind === "caches" ? `${preview.rows.toLocaleString()} ${preview.rows === 1 ? "device" : "devices"}` : `${preview.rows.toLocaleString()} ${scoped ? "items" : "closed tasks"}`}, {kind === "caches" ? "up to " : "about "}<span className="font-semibold">{size(preview.bytes)}</span>. {kind === "caches" ? "Builds rerun from scratch, nothing else is lost." : "Deleting them is permanent and cannot be undone."}
              </p>
              <div className="mt-2.5 flex flex-wrap gap-2">
                <button type="button" className={BTN_DANGER} onClick={() => void run(true)} disabled={busy}>
                  {busy ? <Shimmer>{kind === "caches" ? "Clearing" : "Deleting"}</Shimmer> : kind === "caches" ? "Clear build caches" : "Delete permanently"}
                </button>
                <button type="button" className={BTN_SECONDARY} onClick={() => setPreview(null)} disabled={busy}>
                  Keep them
                </button>
              </div>
            </>
          )}
        </div>
      )}
      {note && <p className="mt-2 text-w-xs text-w-muted">{note}</p>}
    </SettingsRow>
  );
}

let lastReport: Report | null = null;

export function StorageSection() {
  const [report, setReport] = useState<Report | null>(lastReport);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    fetch("/api/world/storage", { cache: "no-store" })
      .then(async (r) => {
        if (!r.ok) throw new Error(await readError(r));
        const next = (await r.json()) as Report;
        lastReport = next;
        setReport(next);
        setError(null);
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : "Could not measure your storage."));
  }, []);
  useEffect(load, [load]);
  const names = new Map((report?.agents ?? []).map((a) => [a.agent_id, a.name]));
  return (
    <Loaded
      ready={report !== null}
      error={error}
      onRetry={load}
      label="Measuring your storage"
      className="space-y-8"
    >
      <SettingsGroup
        title="What your agents keep"
        description={report ? `About ${size(report.total_bytes)} across ${report.agents.length} agents in this organization.` : "Measuring your agents' chats, runs and activity."}
      >
        {report && report.agents.length === 0 && <EmptyState icon={Database} title="What your agents keep will show up here" description="Once they chat and work, you can see how much space each one uses." />}
        {report && report.agents.length > 0 && (
          <SettingsCard rows>
            {report.agents.map((a) => (
              <div key={a.agent_id} className="flex flex-wrap items-baseline gap-x-4 gap-y-1 px-4 py-3">
                <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-text">{a.name}</span>
                <span className="text-w-sm font-semibold tabular-nums text-w-strong">{size(a.total_bytes)}</span>
                <span className="basis-full text-w-xs leading-relaxed text-w-muted">
                  Chats {size(a.message_bytes)} ({a.messages.toLocaleString()} messages), runs {size(a.run_bytes)} ({a.runs.toLocaleString()}), step logs {size(a.step_bytes)}, activity {size(a.event_bytes)}.{" "}
                  {a.last_active ? (
                    <>
                      Last active <RelativeTime at={a.last_active} />.
                    </>
                  ) : (
                    "Never active."
                  )}
                </span>
              </div>
            ))}
          </SettingsCard>
        )}
      </SettingsGroup>

      {report && report.workspaces.length > 0 && (
        <SettingsGroup
          title="Task folders on your devices"
          description="Loka clears these a few days after a task closes, sooner when the disk runs low."
        >
          <SettingsCard rows>
            {report.workspaces.map((w) => (
              <div key={w.runner_id} className="flex flex-wrap items-baseline gap-x-4 gap-y-1 px-4 py-3">
                <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-text">
                  {w.name}
                  {!w.online && <span className="ml-2 text-w-xs font-normal text-w-muted">offline</span>}
                </span>
                <span className="text-w-sm font-semibold tabular-nums text-w-strong">{size(w.bytes)}</span>
                <span className="basis-full text-w-xs leading-relaxed text-w-muted">
                  {w.tasks.toLocaleString()} folders{w.temp_bytes > 0 ? `, ${size(w.temp_bytes)} of it temp build output and test databases` : ""}, {size(w.reclaimable_bytes)} from closed tasks ({w.reclaimable_tasks.toLocaleString()}){w.reclaimable_temp_bytes > 0 ? `, ${size(w.reclaimable_temp_bytes)} of that temp` : ""}.{w.reclaimable_cache_bytes > 0 ? ` Build caches take ${size(w.build_bytes)}${w.seed_bytes > 0 ? ` plus ${size(w.seed_bytes)} of shared dependency caches` : ""}, and can be cleared without losing anything.` : ""}
                  {w.free_gb !== null && (
                    <>
                      {" "}
                      <span className={w.low ? "font-semibold text-w-alert" : undefined}>
                        {w.free_gb.toLocaleString()} GB{w.total_gb ? ` of ${w.total_gb.toLocaleString()} GB` : ""} of disk free{w.low ? ", closed task folders are being cleared and new task runs wait for room" : ""}.
                      </span>
                    </>
                  )}
                </span>
              </div>
            ))}
          </SettingsCard>
        </SettingsGroup>
      )}

      <SettingsGroup title="Clean up" description="Check what would go, then confirm.">
        <SettingsCard rows>
          {KINDS.map((k) => (
            <Cleanup key={k.kind} {...k} agents={report?.agents ?? []} onDone={load} />
          ))}
        </SettingsCard>
        <InfoNote>Your main agent can do this too. It asks before deleting.</InfoNote>
      </SettingsGroup>

      {report && report.cleanups.length > 0 && (
        <SettingsGroup title="Past cleanups">
          <SettingsCard rows>
            {report.cleanups.map((c) => (
              <div key={`${c.created_at}-${c.kind}`} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3">
                <Broom size={16} weight="duotone" className="shrink-0 text-w-muted" />
                <span className="min-w-0 flex-1 text-w-sm text-w-text">
                  {LABEL[c.kind] ?? c.kind}
                  {c.older_than > 0 ? ` older than ${c.older_than} days` : ""}
                  {c.agent_id ? ` for ${names.get(c.agent_id) ?? "one agent"}` : ""}: {c.rows_removed.toLocaleString()} items, {size(c.bytes_freed)}
                  {c.by_agent_id ? `, by ${names.get(c.by_agent_id) ?? "your main agent"}` : ""}
                </span>
                <RelativeTime at={c.created_at} className="text-w-2xs text-w-muted" />
              </div>
            ))}
          </SettingsCard>
        </SettingsGroup>
      )}
    </Loaded>
  );
}
