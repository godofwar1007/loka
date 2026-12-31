"use client";

import { memo, useEffect, useMemo, useState } from "react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { CaretDown, CaretRight, Check, ClockCounterClockwise, GitBranch, GitCommit, PencilSimple, PushPin, Repeat, WarningCircle } from "@phosphor-icons/react";
import { formatDuration } from "@/lib/duration";
import { cn } from "@/lib/utils";
import { runtimeName } from "@/lib/model-names";
import { classifyAttemptCheckpoints, evalVerdictMeta, formatEvalMetric, formatReasoningCountdown, hasEvalGuardMetrics, type AttemptCheckpointNode, type EvalVerdictTone } from "@/lib/persistent-reasoning";
import { useNow } from "@/lib/clock";
import type { ReasoningLedgerResponse, ReasoningPatch, WorldAgent } from "@/lib/world";
import { CollapsibleContent, CollapsibleDisclosure, CollapsibleSwap, TextArea } from "./controls";
import { AgentProfileAvatar } from "./profile-card";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS, INPUT, LIFT } from "./styles";
import { EmptyState } from "./settings-shell";
import { Shimmer } from "./work-ui";
import { CliMark, CliPicker, ModelPicker, cliModelsFor, useBackendCatalog } from "./runtime-controls";

export const ReasoningCountdown = memo(function ReasoningCountdown({
  deadlineAt,
  pausedRemainingSecs,
}: {
  deadlineAt: string | null;
  pausedRemainingSecs: number | null;
}) {
  const now = useNow(1000, pausedRemainingSecs === null && Boolean(deadlineAt));
  return <>{formatReasoningCountdown(deadlineAt, pausedRemainingSecs, now)}</>;
});

function evalToneClass(tone: EvalVerdictTone): string {
  switch (tone) {
    case "ok":
      return "text-w-ok";
    case "warn":
      return "text-w-alert";
    case "danger":
      return "text-w-danger";
    default:
      return "text-w-muted";
  }
}

function EvalVerdictInline({ verdict }: { verdict: string | null | undefined }) {
  const meta = evalVerdictMeta(verdict);
  if (!meta) return null;
  const tone = evalToneClass(meta.tone);
  return (
    <span className={cn("inline-flex items-center gap-1 font-semibold", tone)}>
      {meta.tone === "ok" ? <Check size={12} weight="bold" aria-hidden /> : <WarningCircle size={12} weight="bold" aria-hidden />}
      <span>{meta.label}</span>
    </span>
  );
}

export function ReasoningSummaryControl({
  attempt,
  deadlineAt,
  pausedRemainingSecs,
  checksPassed,
  checksTotal,
  bestTestScore,
  evalVerdict,
  canEdit,
  busy,
  onOpen,
  onExtend,
}: {
  attempt: number;
  deadlineAt: string | null;
  pausedRemainingSecs: number | null;
  checksPassed: number;
  checksTotal: number;
  bestTestScore?: number | null;
  evalVerdict?: string | null;
  canEdit: boolean;
  busy: boolean;
  onOpen: () => void;
  onExtend: (minutes: number) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const extend = async (minutes: number) => {
    setError(null);
    try {
      await onExtend(minutes);
      setOpen(false);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Could not extend the deadline.");
    }
  };
  return (
    <PopoverPrimitive.Root open={open} onOpenChange={(next) => { setOpen(next); if (!next) setError(null); }}>
      <div className={cn(LIFT, "flex min-w-0 items-center overflow-hidden rounded-lg bg-w-card text-w-xs")}>
        <button type="button" onClick={onOpen} className={cn("px-2.5 py-1.5 text-left font-semibold text-w-strong hover:bg-w-sand/50", FOCUS)}>
          Attempt {Math.max(1, attempt)}
        </button>
        {canEdit && (
          <PopoverPrimitive.Trigger asChild>
            <button type="button" aria-label="Extend deadline" className={cn("whitespace-nowrap border-l-2 border-w-ink px-2.5 py-1.5 font-semibold text-w-strong hover:bg-w-sand", FOCUS)}>
              <ReasoningCountdown deadlineAt={deadlineAt} pausedRemainingSecs={pausedRemainingSecs} /> <CaretDown size={12} weight="bold" className="ml-1 inline" />
            </button>
          </PopoverPrimitive.Trigger>
        )}
        {!canEdit && <span className="whitespace-nowrap border-l-2 border-w-ink px-2.5 py-1.5 font-semibold text-w-strong"><ReasoningCountdown deadlineAt={deadlineAt} pausedRemainingSecs={pausedRemainingSecs} /></span>}
        <button type="button" onClick={onOpen} className={cn("whitespace-nowrap border-l-2 border-w-ink px-2.5 py-1.5 font-semibold text-w-strong hover:bg-w-sand/50", FOCUS)}>{checksPassed}/{checksTotal} checks</button>
        {(bestTestScore != null || evalVerdict) && (
          <button type="button" onClick={onOpen} className={cn("inline-flex items-center gap-1.5 whitespace-nowrap border-l-2 border-w-ink px-2.5 py-1.5 hover:bg-w-sand/50", FOCUS)}>
            {formatEvalMetric(bestTestScore) !== null && (
              <span className="font-semibold tabular-nums text-w-strong">Test {formatEvalMetric(bestTestScore)}</span>
            )}
            <EvalVerdictInline verdict={evalVerdict} />
          </button>
        )}
      </div>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content side="bottom" align="end" sideOffset={6} className={cn(LIFT, "z-50 w-44 rounded-lg bg-w-paper p-2")}>
          <p className="mb-1.5 px-1 text-w-xs font-semibold text-w-strong">Extend deadline</p>
          <div className="grid grid-cols-2 gap-1.5">
            {[120, 1440].map((minutes) => (
              <button
                key={minutes}
                type="button"
                disabled={busy}
                onClick={() => void extend(minutes)}
                className={BTN_SECONDARY_SM}
              >
                {busy ? <Shimmer>Saving</Shimmer> : minutes === 120 ? "+2h" : "+24h"}
              </button>
            ))}
          </div>
          {error && <p role="alert" className="mt-2 text-w-xs text-w-danger">{error}</p>}
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

export function ReasoningModelSwitch({
  cli: initialCli,
  model: initialModel,
  disabled,
  busy,
  onSwitch,
}: {
  cli: string;
  model: string;
  disabled: boolean;
  busy: boolean;
  onSwitch: (body: { cli: string; model: string; note?: string | null }) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [cli, setCli] = useState(initialCli);
  const [model, setModel] = useState(initialModel);
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const { backends } = useBackendCatalog();
  useEffect(() => {
    if (open) return;
    setCli(initialCli);
    setModel(initialModel);
    setNote("");
    setError(null);
  }, [initialCli, initialModel, open]);
  const switchModel = async () => {
    setError(null);
    try {
      await onSwitch({ cli, model: model.trim(), note: note.trim() || null });
      setOpen(false);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Could not switch models.");
    }
  };
  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button type="button" className={cn("inline-flex max-w-44 items-center gap-1.5 truncate border-l border-w-line2 px-2 py-1 text-w-2xs font-semibold text-w-link hover:bg-w-sand", FOCUS)}>
          <CliMark cli={initialCli} size={12} />
          <span className="truncate">{runtimeName(initialCli, initialModel)}</span>
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content side="bottom" align="start" sideOffset={8} className={cn(LIFT, "z-50 w-80 space-y-3 rounded-xl bg-w-paper p-3")}>
          <div>
            <h3 className="text-w-sm font-semibold text-w-strong">Switch model and continue</h3>
            <p className="mt-0.5 text-w-xs text-w-muted">The next model receives the ledger and task handoff before its attempt starts.</p>
          </div>
          <div className="grid grid-cols-[7.5rem_minmax(0,1fr)] gap-2">
            <CliPicker
              value={cli}
              currentCli={initialCli}
              onChange={(next) => {
                setCli(next);
                setModel(next === initialCli ? initialModel : backends[next]?.default_model ?? backends[next]?.models[0] ?? "");
              }}
              size="sm"
              className="w-full"
            />
            <ModelPicker
              cli={cli}
              value={model}
              onChange={setModel}
              options={cliModelsFor(cli, backends)}
              defaultModel={backends[cli]?.default_model}
              usualModel={cli === initialCli ? initialModel : undefined}
              labels={backends[cli]?.labels}
              size="sm"
              className="w-full"
            />
          </div>
          <input className={cn(INPUT, "w-full")} value={note} onChange={(event) => setNote(event.target.value)} placeholder="Optional handoff guidance" />
          {disabled && <p className="text-w-xs text-w-alert">Wait for the current run to finish before switching.</p>}
          {error && <p role="alert" className="text-w-xs text-w-danger">{error}</p>}
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => { setError(null); setOpen(false); }} className={BTN_SECONDARY_SM}>Cancel</button>
            <button type="button" disabled={disabled || busy || !cli || !model.trim()} onClick={() => void switchModel()} className={BTN_PRIMARY_SM}>
              {busy ? <Shimmer>Switching</Shimmer> : "Switch and continue"}
            </button>
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

function InlineField({
  label,
  value,
  placeholder,
  icon: Icon = PencilSimple,
  canEdit,
  busy,
  embedded = false,
  onSave,
}: {
  label: string;
  value: string;
  placeholder: string;
  icon?: typeof PencilSimple;
  canEdit: boolean;
  busy: boolean;
  embedded?: boolean;
  onSave: (value: string) => Promise<void>;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!editing) setDraft(value);
  }, [value, editing]);
  const save = async () => {
    setError(null);
    try {
      await onSave(draft.trim());
      setEditing(false);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Could not save this change.");
    }
  };
  return (
    <section className={cn(embedded ? "border-t border-w-line/70 pt-3" : cn(LIFT, "rounded-xl bg-w-card p-4"))}>
      <div className="mb-2 flex items-center gap-2">
        <Icon size={15} weight="duotone" className="text-w-link" />
        <h3 className="min-w-0 flex-1 text-w-xs font-semibold text-w-muted">{label}</h3>
        {canEdit && (
          <button
            type="button"
            tabIndex={editing ? -1 : 0}
            aria-hidden={editing}
            onClick={() => setEditing(true)}
            className={cn(
              "rounded-[0.3125rem] px-1.5 py-0.5 text-w-2xs font-semibold text-w-link transition-[opacity,background-color] duration-150 hover:bg-w-sand/70",
              FOCUS,
              editing && "pointer-events-none opacity-0",
            )}
          >
            {label === "Pinned guidance" && !value ? "Pin guidance" : "Edit"}
          </button>
        )}
      </div>
      <CollapsibleSwap activeKey={editing ? "edit" : "view"}>
        {editing ? (
          <div className="space-y-2">
            <TextArea minRows={4} maxRows={20} className={cn(INPUT, "w-full")} value={draft} onChange={(event) => setDraft(event.target.value)} autoFocus />
            <div className="flex justify-end gap-2">
              <button type="button" disabled={busy} onClick={() => { setError(null); setDraft(value); setEditing(false); }} className={BTN_SECONDARY_SM}>Cancel</button>
              <button type="button" disabled={busy} onClick={() => void save()} className={BTN_PRIMARY_SM}>{busy ? <Shimmer>Saving</Shimmer> : "Save"}</button>
            </div>
          </div>
        ) : (
          <p className={cn("whitespace-pre-wrap text-w-sm leading-relaxed", value ? "text-w-text" : "italic text-w-muted")}>{value || placeholder}</p>
        )}
      </CollapsibleSwap>
      {error && <p role="alert" className="mt-2 text-w-xs text-w-danger">{error}</p>}
    </section>
  );
}

function CheckpointCard({
  node,
  agent,
  onOpenAgent,
}: {
  node: AttemptCheckpointNode;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
}) {
  const { attempt, isBest, isHead, hasFailure, faded, handoff, passedChecks, totalChecks, hasPrev, hasNext } = node;
  const [open, setOpen] = useState(isBest || isHead);
  const hasDetails = Boolean(attempt.approach || attempt.outcome || attempt.key_learning || totalChecks > 0);
  const durationLabel = formatDuration(Math.max(1, attempt.duration_secs));

  return (
    <li className="grid min-w-0 grid-cols-[2rem_minmax(0,1fr)] items-stretch gap-x-2.5">
      <div aria-hidden className="relative self-stretch">
        {hasPrev && (
          <span
            className={cn(
              "absolute left-[0.9375rem] top-0 h-5 w-0.5",
              handoff ? "bg-w-teal" : "bg-w-line2",
            )}
          />
        )}
        {hasNext && (
          <span className="absolute bottom-0 left-[0.9375rem] top-5 w-0.5 bg-w-line2" />
        )}
        <span
          className={cn(
            "absolute left-1 top-2.5 grid size-6 place-items-center rounded-md border-2 tabular-nums text-w-3xs font-bold shadow-[0_1px_0_rgb(var(--w-ink)/0.14)]",
            isBest
              ? "border-w-ok bg-w-mint text-w-ok"
              : isHead
                ? "border-w-teal bg-w-aqua text-w-link"
                : hasFailure
                  ? "border-w-danger/70 bg-w-rose text-w-danger"
                  : "border-w-ink bg-w-sand text-w-strong",
          )}
        >
          {attempt.attempt_num}
        </span>
      </div>
      <div className="min-w-0 pb-3">
        {handoff && (
          <div className="mb-1.5 inline-flex max-w-full items-center gap-1.5 rounded-[0.3125rem] border border-w-teal/40 bg-w-aqua/55 px-2 py-0.5 text-w-3xs font-semibold text-w-link">
            <GitBranch size={12} weight="bold" aria-hidden className="shrink-0" />
            <span className="shrink-0">Branched to</span>
            <CliMark cli={attempt.cli} size={12} />
            <span className="truncate">{runtimeName(attempt.cli, attempt.model)}</span>
          </div>
        )}
        <article
          className={cn(
            "min-w-0 overflow-hidden rounded-xl border-2 transition-[opacity,border-color,background-color,box-shadow] duration-200 ease-w-out",
            isBest
              ? "border-w-ok/65 bg-w-card shadow-[0_2px_0_rgb(var(--w-ok)/0.2)]"
              : isHead
                ? "border-w-teal/65 bg-w-card shadow-[0_2px_0_rgb(var(--w-teal)/0.22)]"
                : faded
                  ? "border-dashed border-w-line2 bg-w-paper/65 opacity-75 hover:opacity-100"
                  : "border-w-line2 bg-w-card shadow-[0_2px_0_rgb(var(--w-ink)/0.1)]",
          )}
        >
          <div className="flex w-full min-w-0 items-start gap-2 px-3 py-2.5 transition-colors hover:bg-w-sand/35 @sm/attempts:px-3.5">
            {agent && (
              <AgentProfileAvatar
                agent={agent}
                size={20}
                rounded="rounded-[0.375rem]"
                onOpen={onOpenAgent ? () => onOpenAgent(agent.id) : undefined}
                className="mt-0.5"
              />
            )}
            <button
              type="button"
              disabled={!hasDetails}
              aria-expanded={hasDetails ? open : undefined}
              onClick={() => hasDetails && setOpen((was) => !was)}
              className="group flex min-w-0 flex-1 items-start gap-2 text-left disabled:cursor-default"
            >
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-w-3xs">
                  <span className="inline-flex items-center gap-1 font-semibold text-w-link">
                    <CliMark cli={attempt.cli} size={12} />
                    <span>{runtimeName(attempt.cli, attempt.model)}</span>
                  </span>
                  {isBest && (
                    <span className="inline-flex items-center gap-1 rounded-[0.3125rem] border border-w-ok/40 bg-w-mint/80 px-1.5 py-px font-semibold text-w-ok">
                      <Check size={9} weight="bold" aria-hidden />
                      Best
                    </span>
                  )}
                  {isHead && !isBest && (
                    <span className="rounded-[0.3125rem] border border-w-teal/40 bg-w-aqua/80 px-1.5 py-px font-semibold text-w-link">
                      Latest
                    </span>
                  )}
                  {formatEvalMetric(attempt.test_score) !== null && (
                    <span className="font-semibold tabular-nums text-w-strong">Test {formatEvalMetric(attempt.test_score)}</span>
                  )}
                  {formatEvalMetric(attempt.train_score) !== null && (
                    <span className="tabular-nums text-w-text2">Train {formatEvalMetric(attempt.train_score)}</span>
                  )}
                  {attempt.score !== null && attempt.score !== attempt.test_score && (
                    <span className="font-semibold tabular-nums text-w-strong">Score {attempt.score}</span>
                  )}
                  <EvalVerdictInline verdict={attempt.eval_verdict} />
                  {totalChecks > 0 && (
                    <span className={cn("tabular-nums", hasFailure ? "text-w-danger" : "text-w-ok")}>
                      {passedChecks}/{totalChecks} checks
                    </span>
                  )}
                  {attempt.git_sha && <span className="hidden font-mono text-w-muted @sm/attempts:inline">{attempt.git_sha.slice(0, 8)}</span>}
                  <span className="tabular-nums text-w-muted">{durationLabel}</span>
                </div>
                {attempt.hypothesis && (
                  <p className="mt-1 wrap-break-word text-w-sm font-medium text-w-strong">{attempt.hypothesis}</p>
                )}
              </div>
              {hasDetails && (
                <CaretRight
                  size={12}
                  weight="bold"
                  aria-hidden
                  className={cn(
                    "mt-1 shrink-0 text-w-faint transition-transform duration-200 ease-w-out group-hover:text-w-strong motion-reduce:transition-none",
                    open && "rotate-90 text-w-text2",
                  )}
                />
              )}
            </button>
          </div>
          {hasDetails && (
            <CollapsibleContent open={open}>
              <div className="space-y-2 border-t border-w-line/70 px-3 py-2.5 text-w-sm @sm/attempts:px-3.5">
                {attempt.approach && <p className="wrap-break-word text-w-text2">{attempt.approach}</p>}
                {attempt.outcome && <p className="wrap-break-word text-w-text">{attempt.outcome}</p>}
                {attempt.key_learning && (
                  <p className="wrap-break-word rounded-lg border border-w-line bg-w-sand/55 px-2.5 py-2 text-w-xs text-w-text2">
                    {attempt.key_learning}
                  </p>
                )}
                {totalChecks > 0 && (
                  <ul className="divide-y divide-w-line rounded-lg border border-w-line bg-w-paper/60">
                    {attempt.checks_summary.map((check, i) => (
                      <li key={`${check.name}:${i}`} className="flex min-w-0 items-start gap-2 px-2.5 py-1.5 text-w-xs">
                        {check.status === "pass" ? (
                          <Check size={12} weight="bold" className="mt-0.5 shrink-0 text-w-ok" />
                        ) : (
                          <WarningCircle size={12} weight="bold" className="mt-0.5 shrink-0 text-w-danger" />
                        )}
                        <span className="min-w-0 flex-1 wrap-break-word text-w-text2">
                          <span className="font-semibold text-w-strong">{check.name}</span>
                          {check.detail ? ` · ${check.detail}` : ""}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </CollapsibleContent>
          )}
        </article>
      </div>
    </li>
  );
}

export function ReasoningInspector({
  ledger,
  loading,
  error,
  canEdit,
  updating,
  agent,
  onOpenAgent,
  onPatch,
}: {
  ledger: ReasoningLedgerResponse | undefined;
  loading: boolean;
  error: string | null;
  canEdit: boolean;
  updating: boolean;
  agent?: WorldAgent | null;
  onOpenAgent?: (id: string) => void;
  onPatch: (patch: ReasoningPatch) => Promise<void>;
}) {
  const checkpoints = useMemo(
    () =>
      classifyAttemptCheckpoints(
        ledger?.attempts ?? [],
        ledger?.state.best_attempt_id ?? null,
        ledger?.state.best_git_sha ?? null,
        ledger?.state.best_score ?? null,
      ),
    [ledger?.attempts, ledger?.state.best_attempt_id, ledger?.state.best_git_sha, ledger?.state.best_score],
  );
  if (loading && !ledger) return <div className="p-6"><Shimmer>Opening the Reasoning Ledger</Shimmer></div>;
  if (error && !ledger) return <EmptyState icon={WarningCircle} title="Reasoning Ledger unavailable" description={error} />;
  if (!ledger) return <EmptyState icon={ClockCounterClockwise} title="No reasoning state yet" description="The first checkpoint will appear here once the agent begins." />;
  const state = ledger.state;
  const best = ledger.attempts.find((attempt) => attempt.id === state.best_attempt_id) ?? [...ledger.attempts].reverse().find((attempt) => attempt.git_sha === state.best_git_sha) ?? null;
  const bestChecks = best?.checks_summary ?? state.constraints_status;
  const passed = bestChecks.filter((check) => check.status === "pass").length;
  return (
    <div className="@container/attempts min-w-0 space-y-5">
      <div className="grid items-start gap-3 @2xl/room:grid-cols-2">
        <InlineField label="Current hypothesis" value={state.hypothesis} placeholder="No hypothesis recorded yet." canEdit={canEdit} busy={updating} onSave={(hypothesis) => onPatch({ hypothesis })} />
        <InlineField label="Pinned guidance" value={state.pinned_guidance} placeholder="Nothing is pinned for the next attempt." icon={PushPin} canEdit={canEdit} busy={updating} onSave={(pinned_guidance) => onPatch({ pinned_guidance })} />
      </div>
      <section className={cn(LIFT, "rounded-xl bg-w-card p-4")}>
        <div className="mb-3 flex items-center gap-2">
          <Check size={15} weight="bold" className="text-w-ok" />
          <h3 className="text-w-xs font-semibold text-w-muted">Best verified state</h3>
        </div>
        {state.best_git_sha || state.best_score !== null || hasEvalGuardMetrics(state) ? (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-w-sm">
              {state.best_git_sha && <span className="inline-flex items-center gap-1.5 font-mono text-w-strong"><GitCommit size={14} />{state.best_git_sha.slice(0, 10)}</span>}
              {state.best_score !== null && state.best_score !== state.best_test_score && <span className="font-semibold text-w-strong">Score {state.best_score}</span>}
              <span className="text-w-text2">{passed}/{bestChecks.length} checks passed</span>
            </div>
            {hasEvalGuardMetrics(state) && (
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-w-line/70 pt-2 text-w-xs">
                {formatEvalMetric(state.best_test_score) !== null && (
                  <span className="font-semibold tabular-nums text-w-strong">Test {formatEvalMetric(state.best_test_score)}</span>
                )}
                {formatEvalMetric(state.best_train_score) !== null && (
                  <span className="tabular-nums text-w-text2">Train {formatEvalMetric(state.best_train_score)}</span>
                )}
                {formatEvalMetric(state.noise_band) !== null && (
                  <span className="tabular-nums text-w-muted">Noise ±{formatEvalMetric(state.noise_band)}</span>
                )}
                {formatEvalMetric(state.quality_floor) !== null && (
                  <span className="tabular-nums text-w-muted">Floor {formatEvalMetric(state.quality_floor)}</span>
                )}
                <EvalVerdictInline verdict={state.latest_eval_verdict} />
              </div>
            )}
            {bestChecks.length > 0 && (
              <ul className="divide-y divide-w-line rounded-lg border border-w-line bg-w-paper/55">
                {bestChecks.map((check, index) => (
                  <li key={`${check.name}:${index}`} className="flex items-start gap-2 px-3 py-2 text-w-xs">
                    {check.status === "pass" ? <Check size={13} weight="bold" className="mt-0.5 shrink-0 text-w-ok" /> : <WarningCircle size={13} weight="bold" className="mt-0.5 shrink-0 text-w-danger" />}
                    <span className="min-w-0 flex-1 text-w-text2"><span className="font-semibold text-w-strong">{check.name}</span>{check.detail ? ` · ${check.detail}` : ""}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : <p className="text-w-sm italic text-w-muted">No verified state yet.</p>}
      </section>
      <InlineField label="Next plan" value={state.next_plan} placeholder="No next plan recorded yet." icon={Repeat} canEdit={canEdit} busy={updating} onSave={(next_plan) => onPatch({ next_plan })} />
      <section className={cn(LIFT, "rounded-xl bg-w-card p-4")}>
        <CollapsibleDisclosure
          caretSize={13}
          summaryClassName="w-full gap-2 text-w-xs font-semibold text-w-muted hover:text-w-strong"
          summary={
            <span className="inline-flex items-center gap-2">
              Ruled-out dead ends
              <span className="text-w-2xs tabular-nums">{state.dead_ends.length}</span>
            </span>
          }
        >
          <div className="mt-3">
            <InlineField
              label="Dead ends"
              value={state.dead_ends.join("\n")}
              placeholder="No dead ends recorded yet."
              canEdit={canEdit}
              busy={updating}
              embedded
              onSave={(value) => onPatch({ dead_ends: value.split("\n").map((item) => item.trim()).filter(Boolean) })}
            />
          </div>
        </CollapsibleDisclosure>
      </section>
      <section className="min-w-0">
        <div className="mb-3 flex items-center justify-between gap-3">
          <div>
            <h3 className="text-w-base font-semibold text-w-strong">Checkpoints</h3>
            <p className="mt-0.5 text-w-xs text-w-muted">Verified attempts and model handoff branches.</p>
          </div>
          <span className="text-w-xs tabular-nums text-w-muted">{checkpoints.length}</span>
        </div>
        {checkpoints.length ? (
          <ol className="min-w-0">
            {checkpoints.map((node) => (
              <CheckpointCard key={node.attempt.id} node={node} agent={agent} onOpenAgent={onOpenAgent} />
            ))}
          </ol>
        ) : <EmptyState icon={ClockCounterClockwise} title="No checkpoints yet" description="Checkpoint history appears after the first attempt." />}
      </section>
    </div>
  );
}
