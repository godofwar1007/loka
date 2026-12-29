"use client";

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import { ArrowsClockwise, FileCode, GitDiff, X } from "@phosphor-icons/react";
import { boundedPatchBytes, fetchPatchUpload, parseGitPatch, type ParsedPatch } from "@/lib/patch-data";
import { worldApi } from "@/lib/world";
import { useWorldScopeTag } from "@/lib/world-queries";
import { cn } from "@/lib/utils";
import { DiffView } from "./diff-view";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS } from "./styles";
import { Shimmer } from "./work-ui";
import { companionSourceProps } from "./companion-source";

export const OPEN_PATCH = "world:open-patch";

export interface T3DiffSource {
  sessionId?: string;
  runnerId?: string;
  threadId?: string;
  turnId?: string | null;
}

export interface PatchPresentation {
  uploadId: string;
  title: string;
  summary: string;
  t3Diff?: T3DiffSource;
}

export function requestPatch(presentation: PatchPresentation): boolean {
  return !window.dispatchEvent(new CustomEvent<PatchPresentation>(OPEN_PATCH, { detail: presentation, cancelable: true }));
}
const PUBLIC_ERRORS = new Set([
  "This patch is too large to open here.",
  "This patch has too many files to open here.",
  "This patch has too many lines to open here.",
  "This patch has an invalid file path.",
  "This file is not a supported unified git patch.",
  "This patch is missing or you no longer have access to it.",
  "Could not load this patch.",
]);

function statusLabel(status: string): string {
  return status === "added" ? "Added" : status === "deleted" ? "Deleted" : status === "renamed" ? "Renamed" : status === "binary" ? "Binary" : status === "metadata" ? "Metadata" : "Modified";
}

const STATUS_MARK: Record<string, { letter: string; tone: string }> = {
  added: { letter: "A", tone: "bg-w-ok/20 text-w-ok" },
  deleted: { letter: "D", tone: "bg-w-danger/10 text-w-danger" },
  renamed: { letter: "R", tone: "bg-w-teal/15 text-w-link" },
  binary: { letter: "B", tone: "bg-w-sand text-w-muted" },
  metadata: { letter: "T", tone: "bg-w-sand text-w-muted" },
};

function StatusMark({ status }: { status: string }) {
  const mark = STATUS_MARK[status] ?? { letter: "M", tone: "bg-w-warn/15 text-w-warn" };
  return (
    <span aria-label={statusLabel(status)} title={statusLabel(status)} className={cn("grid size-4.5 shrink-0 place-items-center rounded-sm font-mono text-w-3xs font-bold", mark.tone)}>
      {mark.letter}
    </span>
  );
}

function Counts({ additions, deletions, className }: { additions: number; deletions: number; className?: string }) {
  return (
    <span className={cn("shrink-0 font-mono tabular-nums", className)}>
      <span className="text-w-ok">+{additions}</span> <span className="text-w-danger">-{deletions}</span>
    </span>
  );
}

function splitPath(path: string): { dir: string; name: string } {
  const at = path.lastIndexOf("/");
  return at < 0 ? { dir: "", name: path } : { dir: path.slice(0, at + 1), name: path.slice(at + 1) };
}

export function PatchViewer({ title, uploadId, summary, t3Diff, onClose }: PatchPresentation & { onClose?: () => void }) {
  const [patch, setPatch] = useState<ParsedPatch | null>(null);
  const [empty, setEmpty] = useState(false);
  const [truncated, setTruncated] = useState(false);
  const [selected, setSelected] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);

  const t3SessionId = t3Diff?.sessionId;
  const t3RunnerId = t3Diff?.runnerId;
  const t3ThreadId = t3Diff?.threadId;
  const t3TurnId = t3Diff?.turnId ?? null;

  useEffect(() => {
    const controller = new AbortController();
    setPatch(null);
    setEmpty(false);
    setTruncated(false);
    setSelected(0);
    setError(null);
    const load = async () => {
      try {
        if (t3SessionId || (t3RunnerId && t3ThreadId)) {
          const result = t3SessionId
            ? await worldApi.t3SessionDiff(t3SessionId, t3TurnId, controller.signal)
            : await worldApi.t3ThreadDiff(t3RunnerId!, t3ThreadId!, t3TurnId, controller.signal);
          setTruncated(!!result.truncated);
          if (!result.diff.trim()) {
            setEmpty(true);
            return;
          }
          setPatch(parseGitPatch(result.diff));
          return;
        }
        const response = await fetchPatchUpload(uploadId, controller.signal);
        if (response.status === 401 || response.status === 403 || response.status === 404) throw new Error("This patch is missing or you no longer have access to it.");
        if (!response.ok) throw new Error("Could not load this patch.");
        const bytes = await boundedPatchBytes(response);
        const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
        setPatch(parseGitPatch(text));
      } catch (cause) {
        if (controller.signal.aborted) return;
        if (t3SessionId || t3RunnerId) {
          setError(cause instanceof Error && cause.message ? cause.message : "Could not load changes from T3 Code.");
        } else {
          setError(cause instanceof Error && PUBLIC_ERRORS.has(cause.message) ? cause.message : "Could not load this patch.");
        }
      }
    };
    void load();
    return () => controller.abort();
  }, [uploadId, t3SessionId, t3RunnerId, t3ThreadId, t3TurnId, reloadTick]);

  const file = patch?.files[selected] ?? null;
  const many = (patch?.files.length ?? 0) > 1;
  const isT3 = !!(t3SessionId || (t3RunnerId && t3ThreadId));
  return (
    <section className="@container/patch flex min-h-0 min-w-0 flex-1 flex-col bg-w-paper" aria-label={title}>
      <header className="flex items-start gap-3 border-b border-w-line bg-w-card px-4 py-3">
        <span aria-hidden className="mt-0.5 hidden size-8 shrink-0 place-items-center rounded-lg border border-w-line bg-w-paper text-w-link @md/patch:grid">
          {isT3 ? <GitDiff size={16} weight="duotone" /> : <FileCode size={16} weight="duotone" />}
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="line-clamp-2 text-w-base font-semibold leading-snug text-w-strong" title={title}>{title}</h3>
          {summary && <p className="mt-0.5 line-clamp-2 text-w-xs leading-relaxed text-w-muted" title={summary}>{summary}</p>}
          {patch && (
            <p className="mt-1.5 flex items-center gap-2 text-w-2xs text-w-text2">
              <span className="tabular-nums">{patch.files.length} {patch.files.length === 1 ? "file" : "files"}</span>
              <Counts additions={patch.additions} deletions={patch.deletions} />
              {truncated && <span className="text-w-muted">truncated</span>}
            </p>
          )}
        </div>
        {isT3 && (
          <button
            type="button"
            onClick={() => setReloadTick((n) => n + 1)}
            aria-label="Refresh changes"
            title="Refresh changes"
            className={cn("-mt-0.5 grid size-8 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 hover:bg-w-sand hover:text-w-strong", FOCUS)}
          >
            <ArrowsClockwise size={14} weight="bold" aria-hidden />
          </button>
        )}
        {onClose && (
          <button type="button" onClick={onClose} aria-label="Close patch" title="Close" className={cn("-mr-1.5 -mt-0.5 grid size-8 shrink-0 place-items-center rounded-md text-w-muted transition-colors duration-150 hover:bg-w-sand hover:text-w-strong", FOCUS)}>
            <X size={14} weight="bold" aria-hidden />
          </button>
        )}
      </header>
      {!patch && !empty && !error && <div className="grid flex-1 place-items-center p-6 text-w-sm text-w-muted"><Shimmer>{isT3 ? "Loading changes" : "Loading patch"}</Shimmer></div>}
      {empty && !error && <div className="grid flex-1 place-items-center p-6 text-w-sm text-w-muted">No changes yet.</div>}
      {error && <div className="grid flex-1 place-items-center p-6"><p role="alert" className="max-w-md text-center text-w-sm text-w-danger">{error}</p></div>}
      {patch && file && (
        <div className={cn("min-h-0 flex-1 overflow-y-auto scrollbar-thin", many && "@2xl/patch:grid @2xl/patch:grid-cols-[minmax(13rem,17rem)_minmax(0,1fr)] @2xl/patch:overflow-hidden")}>
          {many && (
            <nav aria-label="Changed files" className="max-h-48 overflow-y-auto border-b border-w-line bg-w-card/60 p-1.5 scrollbar-thin @2xl/patch:max-h-none @2xl/patch:min-h-0 @2xl/patch:border-b-0 @2xl/patch:border-r">
              {patch.files.map((item, index) => {
                const { dir, name } = splitPath(item.path);
                const current = index === selected;
                return (
                  <button
                    key={item.id}
                    type="button"
                    aria-current={current ? "true" : undefined}
                    onClick={() => setSelected(index)}
                    title={item.path}
                    className={cn(
                      "flex h-8 w-full min-w-0 items-center gap-2 rounded-md px-2 text-left text-w-xs transition-colors duration-150",
                      current ? "bg-w-sand text-w-strong" : "text-w-text2 hover:bg-w-sand/60 hover:text-w-strong",
                      FOCUS,
                      "focus-visible:ring-offset-0",
                    )}
                  >
                    <StatusMark status={item.status} />
                    <span className="min-w-0 flex-1 truncate font-mono" dir="rtl">
                      <bdi>
                        <span className="text-w-muted">{dir}</span>
                        <span className={current ? "font-semibold" : undefined}>{name}</span>
                      </bdi>
                    </span>
                    <Counts additions={item.additions} deletions={item.deletions} className="text-w-2xs" />
                  </button>
                );
              })}
            </nav>
          )}
          <div className="min-w-0 p-3 @xl/patch:p-4 @2xl/patch:min-h-0 @2xl/patch:overflow-auto @2xl/patch:scrollbar-thin">
            {file.patch ? (
              <DiffView path={file.path} patch={file.patch} summary={file.detail} />
            ) : (
              <div className="rounded-lg border border-w-line2 bg-w-card p-5">
                <p className="break-all font-mono text-w-xs text-w-strong">{file.path}</p>
                <p className="mt-2 text-w-sm text-w-muted">{file.detail ?? "This file has no text changes to display."}</p>
              </div>
            )}
          </div>
        </div>
      )}
    </section>
  );
}

export function PatchCard(props: PatchPresentation) {
  const [fallback, setFallback] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const open = () => {
    if (!requestPatch(props)) setFallback(true);
  };
  useEffect(() => {
    if (!fallback) return;
    dialogRef.current?.showModal();
  }, [fallback]);
  const close = () => dialogRef.current?.close();
  const source = { kind: "patch" as const, id: props.uploadId, title: props.title, summary: props.summary };
  return (
    <>
      <section {...companionSourceProps(source)} className="w-full max-w-xl overflow-hidden rounded-xl border border-w-line2 bg-w-card shadow-[0_1px_0_rgb(var(--w-ink)/0.1)] in-data-ui-card:rounded-lg in-data-ui-card:border-transparent in-data-ui-card:bg-w-sand/45 in-data-ui-card:shadow-none" aria-label={props.title}>
        <div className="@container/patchcard flex items-start gap-3 px-3.5 py-3">
          <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-md border border-w-line bg-w-paper text-w-link @max-xs/patchcard:hidden">
            <FileCode size={15} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h3 className="line-clamp-2 text-w-sm font-semibold leading-snug text-w-strong" title={props.title}>{props.title}</h3>
            {props.summary && <p className="mt-0.5 line-clamp-2 text-w-xs leading-relaxed text-w-muted" title={props.summary}>{props.summary}</p>}
            <div className="mt-2.5 flex items-center gap-1.5">
              <button {...companionSourceProps(source)} ref={triggerRef} type="button" onClick={open} className={BTN_PRIMARY_SM}>
                <FileCode size={12} weight="bold" aria-hidden />
                Open patch
              </button>
            </div>
          </div>
        </div>
      </section>
      {fallback && createPortal(
        <dialog ref={dialogRef} aria-label={props.title} onClose={() => { setFallback(false); triggerRef.current?.focus(); }} className="fixed inset-4 z-120 m-auto h-[calc(100%-2rem)] w-[calc(100%-2rem)] max-w-360 overflow-hidden rounded-xl border-2 border-w-ink bg-w-paper p-0 shadow-[0_6px_0_rgb(var(--w-ink))] backdrop:bg-w-ink/35 lg:inset-8 lg:h-[calc(100%-4rem)] lg:w-[calc(100%-4rem)]">
          <div className="flex h-full min-h-0 w-full">
            <PatchViewer {...props} onClose={close} />
          </div>
        </dialog>,
        document.body,
      )}
    </>
  );
}
export function OpenT3DiffButton({
  runnerId,
  sessionId,
  title,
  summary = "",
  label = "View changes",
  labelClassName,
  className,
}: {
  runnerId: string | null | undefined;
  sessionId: string | null | undefined;
  title: string;
  summary?: string;
  label?: string;
  labelClassName?: string;
  className?: string;
}) {
  const scope = useWorldScopeTag();
  const [fallback, setFallback] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const { data: runners } = useQuery({
    queryKey: ["world", "runners", scope],
    queryFn: ({ signal }) => worldApi.runners(signal),
    staleTime: 60_000,
    enabled: !!runnerId && !!sessionId,
  });
  useEffect(() => {
    if (!fallback) return;
    dialogRef.current?.showModal();
  }, [fallback]);
  if (!runnerId || !sessionId) return null;
  const runner = runners?.find((r) => r.id === runnerId);
  if (!runner || runner.platform !== "t3code") return null;
  const presentation: PatchPresentation = {
    uploadId: `t3-diff:session:${sessionId}`,
    title,
    summary,
    t3Diff: { sessionId },
  };
  const open = () => {
    if (!requestPatch(presentation)) setFallback(true);
  };
  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        onClick={open}
        title={label}
        aria-label={label}
        className={className ?? BTN_SECONDARY_SM}
      >
        <GitDiff size={13} weight="bold" aria-hidden />
        <span className={labelClassName}>{label}</span>
      </button>
      {fallback && createPortal(
        <dialog ref={dialogRef} aria-label={title} onClose={() => { setFallback(false); triggerRef.current?.focus(); }} className="fixed inset-4 z-120 m-auto h-[calc(100%-2rem)] w-[calc(100%-2rem)] max-w-360 overflow-hidden rounded-xl border-2 border-w-ink bg-w-paper p-0 shadow-[0_6px_0_rgb(var(--w-ink))] backdrop:bg-w-ink/35 lg:inset-8 lg:h-[calc(100%-4rem)] lg:w-[calc(100%-4rem)]">
          <div className="flex h-full min-h-0 w-full">
            <PatchViewer {...presentation} onClose={() => dialogRef.current?.close()} />
          </div>
        </dialog>,
        document.body,
      )}
    </>
  );
}
