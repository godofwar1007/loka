"use client";

import { useEffect, useState } from "react";
import { Check, PaperPlaneTilt, Terminal, X } from "@phosphor-icons/react";
import { formatDurationMs } from "@/lib/duration";
import { cn } from "@/lib/utils";
import { worldApi, type MessageMeta, type ShellRun } from "@/lib/world";
import { BTN, BTN_SECONDARY_SM, BTN_SM } from "./styles";
import { Shimmer } from "./work-ui";
import { ThoughtMatrix } from "./thought-matrix";
import { CodeCopy, CornerCopy } from "./chat-kit";

function StatusBadge({ meta, run }: { meta: MessageMeta; run: ShellRun | null }) {
  const status = run?.status ?? meta.status;
  if (status === "queued")
    return (
      <span className="inline-flex items-center gap-1.5 text-w-xs">
        <ThoughtMatrix mode="badge" badgeVariant="idle" className="size-3.5" />
        <Shimmer>Waiting for {meta.device ?? "device"}</Shimmer>
      </span>
    );
  if (status === "running")
    return (
      <span className="inline-flex items-center gap-1.5 text-w-xs">
        <ThoughtMatrix mode="badge" badgeVariant="scan" className="size-3.5" />
        <Shimmer>Running on {meta.device ?? "device"}</Shimmer>
      </span>
    );
  if (status === "cancelled") return <span className="text-w-xs font-semibold text-w-muted">Cancelled</span>;
  if (status === "failed" && (run?.exit_code ?? meta.exit_code) == null)
    return <span className="text-w-xs font-semibold text-w-danger">Failed</span>;
  const code = run?.exit_code ?? meta.exit_code ?? 0;
  const ms = run?.duration_ms ?? meta.duration_ms;
  return (
    <span className={cn("text-w-xs font-semibold", code === 0 ? "text-w-ok" : "text-w-danger")}>
      exit {code}
      {ms != null ? ` · ${formatDurationMs(ms)}` : ""}
    </span>
  );
}

export function ShellRunCard({ meta, body, agentName, canRun }: { meta: MessageMeta; body: string; agentName: string; canRun: boolean }) {
  const runId = meta.shell_run_id;
  const [run, setRun] = useState<ShellRun | null>(null);
  const [busy, setBusy] = useState(false);
  const [sharedHere, setShared] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const active = (run?.status ?? meta.status) === "running" || (run?.status ?? meta.status) === "queued";

  useEffect(() => {
    if (!runId) return;
    let stop = false;
    const pull = () => {
      worldApi
        .shellRun(runId)
        .then((r) => {
          if (!stop) setRun(r);
        })
        .catch(() => {});
    };
    pull();
    if (!active) return;
    const timer = window.setInterval(pull, 1200);
    return () => {
      stop = true;
      window.clearInterval(timer);
    };
  }, [runId, active]);

  const cancel = async () => {
    if (!runId || busy) return;
    setBusy(true);
    setErr(null);
    try {
      const updated = await worldApi.cancelShell(runId);
      setRun(updated);
    } catch {
      setErr("Could not cancel that command.");
    } finally {
      setBusy(false);
    }
  };

  const share = async () => {
    if (!runId || busy || sharedHere || meta.shared || meta.auto_share) return;
    setBusy(true);
    setErr(null);
    try {
      await worldApi.shareShell(runId);
      setShared(true);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "Could not share the output.");
    } finally {
      setBusy(false);
    }
  };

  const shared = sharedHere || !!meta.shared || (!active && !!meta.auto_share);
  const output = run && (active || run.output) ? run.output : "";
  const shown = active || !run ? "" : run.truncated || output ? output : body;

  return (
    <div className="group/code max-w-184 overflow-hidden rounded-lg border border-w-line2 bg-w-field">
      <div className="flex h-8 min-w-0 items-center gap-2 border-b border-w-line2 bg-w-sand/55 pl-3 pr-1">
        <Terminal size={12} weight="bold" className="shrink-0 text-w-muted" />
        <span className="min-w-0 flex-1 truncate font-mono text-w-2xs text-w-muted">{meta.shell ?? "Command"}</span>
        <StatusBadge meta={meta} run={run} />
        {meta.command && <CodeCopy text={() => meta.command ?? ""} label="Copy command" />}
      </div>
      <p className="truncate px-3 py-2 font-mono text-w-sm text-w-strong" title={meta.command ?? ""}>
        <span aria-hidden className="select-none text-w-faint">$ </span>
        {meta.command ?? ""}
      </p>
      {(active || shown) && (
        <div className="relative border-t border-w-line2">
          <pre className="max-h-64 overflow-auto whitespace-pre px-3 py-2 pr-10 font-mono text-w-xs leading-relaxed text-w-text2">
            {active ? output || " " : shown}
          </pre>
          {!active && <CornerCopy text={shown} label="Copy output" className="absolute right-1.5 top-1.5" />}
        </div>
      )}
      {!active && run?.error && <p className="border-t border-w-line2 px-3 py-2 text-w-sm text-w-danger">{run.error}</p>}
      {err && <p className="border-t border-w-line2 px-3 py-2 text-w-sm text-w-danger">{err}</p>}
      <div className="flex flex-wrap items-center gap-1.5 border-t border-w-line2 bg-w-card/60 px-2 py-1.5 empty:hidden">
        {active && meta.auto_share && <span className="text-w-xs text-w-muted">The output goes back to {agentName} when it finishes.</span>}
        {active && canRun && (
          <button type="button" onClick={cancel} disabled={busy} className={cn(BTN, BTN_SM, "bg-w-rose text-w-danger hover:bg-w-rose/80")}>
            <X size={12} weight="bold" />
            Stop
          </button>
        )}
        {!active && canRun && runId && (
          shared ? (
            <span className="inline-flex items-center gap-1 text-w-xs text-w-ok">
              <Check size={12} weight="bold" />
              Sent to {agentName}
            </span>
          ) : (
            <button
              type="button"
              onClick={share}
              disabled={busy}
              className={BTN_SECONDARY_SM}
            >
              <PaperPlaneTilt size={12} weight="bold" />
              Send to {agentName}
            </button>
          )
        )}
      </div>
    </div>
  );
}
