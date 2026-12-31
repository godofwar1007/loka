"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowsClockwise,
  ArrowSquareOut,
  Check,
  CheckCircle,
  Copy,
  DownloadSimple,
  FileArrowDown,
  FileArrowUp,
  Globe,
  Key,
  Package,
  Robot,
  ShareNetwork,
  PaperPlaneTilt,
  ShieldWarning,
  Terminal,
  Trash,
  X,
} from "@phosphor-icons/react";
import {
  downloadKitSnapshot,
  isLocalKitUrl,
  KitApiError,
  kitsApi,
  marketplaceApi,
  OPEN_KIT_EVENT,
  openKitInstall,
  parseKitSnapshot,
  type InstallKitResult,
  type KitScanReport,
  type PublicKitPreview,
  type PublishedKit,
  type ResolvedKitPreview,
} from "@/lib/kits";
import { SubmitMarketplaceDialog } from "./marketplace-panel";
import { qk } from "@/lib/query-keys";
import { cn } from "@/lib/utils";
import { BTN_DANGER_GHOST_SM, BTN_GHOST, BTN_GHOST_SM, BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, INPUT, ITEM_CARD, MODAL, PILL_DANGER, PILL_OK, PILL_WARN, SCRIM } from "./styles";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { Shimmer } from "./shimmer";
import { LoadingState, StateReveal } from "./skeleton";
import { CloseButton, EmptyState } from "./settings-shell";
import { TextArea, Checkbox } from "./controls";
import { SOLO } from "@/lib/edition";
function ShareKitDialogBody({
  kind,
  sourceId,
  defaultTitle,
  defaultSummary,
  onClose,
}: {
  kind: "agent" | "team";
  sourceId: string;
  defaultTitle: string;
  defaultSummary: string;
  onClose: () => void;
}) {
  const queryClient = useQueryClient();
  const [title, setTitle] = useState(defaultTitle);
  const [summary, setSummary] = useState(defaultSummary);
  const [expiresDays, setExpiresDays] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scanReport, setScanReport] = useState<KitScanReport | null>(null);
  const [published, setPublished] = useState<PublishedKit | null>(null);
  const [copied, setCopied] = useState(false);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setScanReport(null);
    setBusy(true);
    try {
      const parsedDays = expiresDays.trim() ? Number.parseInt(expiresDays.trim(), 10) : null;
      const kit = await kitsApi.publish({
        kind,
        agent_id: kind === "agent" ? sourceId : undefined,
        team_id: kind === "team" ? sourceId : undefined,
        title: title.trim() || undefined,
        summary: summary.trim() || undefined,
        expires_in_days: parsedDays && Number.isFinite(parsedDays) && parsedDays > 0 ? parsedDays : null,
      });
      setPublished(kit);
      queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) => (prev ? [kit, ...prev.filter((x) => x.id !== kit.id)] : [kit]));
    } catch (err) {
      if (err instanceof KitApiError) {
        setError(err.message);
        if (err.scanReport) setScanReport(err.scanReport);
      } else if (err instanceof Error) {
        setError(err.message);
      } else {
        setError("Could not publish this setup.");
      }
    } finally {
      setBusy(false);
    }
  };

  const copyLink = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {}
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <motion.div
      {...SCRIM_MOTION}
      className={cn(SCRIM, "z-95")}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <motion.div
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label={`Share ${kind} setup`}
        className={cn(MODAL, "flex max-h-[85dvh] max-w-lg flex-col overflow-hidden")}
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
            <ShareNetwork size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-w-lg font-semibold leading-tight text-w-strong">Share {kind} setup</h2>
            <p className="mt-0.5 text-w-xs leading-relaxed text-w-muted">
              Freezes persona, rules, skills, masked MCP servers, schedules and watches. Chats, notes, tasks and keys are never shared.
            </p>
          </div>
          <CloseButton onClose={onClose} />
        </header>

        {published ? (
          <div className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-5">
            <div className="rounded-lg border-2 border-w-ok/60 bg-w-mint/45 p-3.5">
              <p className="text-w-sm font-semibold text-w-strong">Share link ready (v{published.version})</p>
              <p className="mt-1 break-all font-mono text-w-xs text-w-text">{published.url}</p>
              {published.share_error ? (
                <p className="mt-2 text-w-xs text-w-text2">{published.share_error} This link works on this Mac only until you update the setup again.</p>
              ) : (
                isLocalKitUrl(published.url) && (
                  <p className="mt-2 text-w-xs text-w-text2">
                    This link works on this Mac only. Download the setup file to share it with someone on another device.
                  </p>
                )
              )}
            </div>
            {published.needs.length > 0 && (
              <div className="rounded-lg border border-w-line bg-w-card p-3 text-w-xs text-w-text2">
                <p className="font-semibold text-w-strong">Installers will see these requirements:</p>
                <ul className="mt-1 space-y-1">
                  {published.needs.map((n) => (
                    <li key={`${n.kind}:${n.name}`}>
                      <span className="font-mono text-w-strong">{n.name}</span> - {n.detail}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
              <button type="button" onClick={() => void copyLink(published.url)} className={BTN_PRIMARY}>
                {copied ? <Check size={15} weight="bold" /> : <Copy size={15} weight="bold" />}
                {copied ? "Copied link" : "Copy link"}
              </button>
              <button type="button" onClick={() => downloadKitSnapshot(published)} className={BTN_SECONDARY}>
                <FileArrowDown size={15} weight="bold" />
                Download file
              </button>
              <a href={`/kit/${published.token}`} target="_blank" rel="noopener noreferrer" className={BTN_SECONDARY}>
                <ArrowSquareOut size={15} weight="bold" />
                Open preview
              </a>
              <span className="flex-1" />
              <button type="button" onClick={onClose} className={BTN_GHOST}>
                Done
              </button>
            </div>
          </div>
        ) : (
          <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1 space-y-3.5 overflow-y-auto p-5">
            <label className="block space-y-1">
              <span className="text-w-xs font-semibold text-w-strong">Title</span>
              <input className={cn(INPUT, "w-full")} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Setup title" maxLength={120} required />
            </label>
            <label className="block space-y-1">
              <span className="text-w-xs font-semibold text-w-strong">Summary</span>
              <TextArea
                minRows={3}
                className={cn(INPUT, "w-full")}
                value={summary}
                onChange={(e) => setSummary(e.target.value)}
                placeholder="What this setup helps with"
                maxLength={600}
              />
            </label>
            <label className="block space-y-1">
              <span className="text-w-xs font-semibold text-w-strong">Expires after (optional days)</span>
              <input
                type="number"
                min={1}
                max={365}
                className={cn(INPUT, "w-36")}
                value={expiresDays}
                onChange={(e) => setExpiresDays(e.target.value)}
                placeholder="Never"
              />
            </label>

            {typeof window !== "undefined" && isLocalKitUrl(window.location.href) && (
              <p className="rounded-lg border border-w-line bg-w-card p-3 text-w-xs text-w-text2">
                This Loka runs on your Mac, so publishing puts an unlisted copy on loka.ygpt.dev and the link opens anywhere. Revoke it here to take it down.
              </p>
            )}

            {error && (
              <div role="alert" className="rounded-lg border-2 border-w-danger/60 bg-w-rose/60 p-3 text-w-xs text-w-danger">
                <p className="flex items-center gap-1.5 font-semibold">
                  <ShieldWarning size={15} weight="fill" />
                  {error}
                </p>
                {scanReport && scanReport.findings.length > 0 && (
                  <ul className="mt-2 space-y-1 font-mono text-w-2xs text-w-text">
                    {scanReport.findings.map((f, i) => (
                      <li key={`${f.location}-${i}`}>
                        {f.location}: <span className="font-sans text-w-text2">{f.reason}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}

            </div>
            <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-5 py-3.5">
              <button type="button" onClick={onClose} className={BTN_SECONDARY}>
                Cancel
              </button>
              <button type="submit" disabled={busy || !title.trim()} className={BTN_PRIMARY}>
                <ShareNetwork size={15} weight="bold" />
                {busy ? <Shimmer>Scanning and publishing</Shimmer> : "Publish setup"}
              </button>
            </div>
          </form>
        )}
      </motion.div>
    </motion.div>
  );
}

export function ShareKitButton({
  kind,
  sourceId,
  defaultTitle,
  defaultSummary = "",
  compact = false,
  className,
}: {
  kind: "agent" | "team";
  sourceId: string;
  defaultTitle: string;
  defaultSummary?: string;
  compact?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        onClick={() => setOpen(true)}
        className={cn(compact ? cn(BTN_GHOST, "h-8 px-2 text-w-xs") : BTN_SECONDARY_SM, className)}
        title={`Share ${defaultTitle} setup`}
      >
        <ShareNetwork size={14} weight="bold" />
        Share setup
      </button>
      {typeof document !== "undefined" &&
        createPortal(
          <AnimatePresence>
            {open && (
              <ShareKitDialogBody
                key="share-kit"
                kind={kind}
                sourceId={sourceId}
                defaultTitle={defaultTitle}
                defaultSummary={defaultSummary}
                onClose={() => setOpen(false)}
              />
            )}
          </AnimatePresence>,
          document.body,
        )}
    </>
  );
}

function KitsSkeleton() {
  return <LoadingState label="Loading shared setups" rows={2} />;
}

export function SharedKitsSection() {
  const queryClient = useQueryClient();
  const { data: kits, isLoading, isError, refetch } = useQuery({
    queryKey: qk.sharedKits(),
    queryFn: () => kitsApi.list(),
  });
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const copy = async (kit: PublishedKit) => {
    try {
      await navigator.clipboard.writeText(kit.url);
      setCopiedId(kit.id);
      window.setTimeout(() => setCopiedId((cur) => (cur === kit.id ? null : cur)), 1800);
    } catch {}
  };

  const republish = async (kit: PublishedKit) => {
    setError(null);
    setNotice(null);
    setBusyId(kit.id);
    try {
      const updated = await kitsApi.republish(kit.id);
      queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) => prev?.map((x) => (x.id === kit.id ? updated : x)) ?? [updated]);
      setNotice(`Updated ${updated.title} to v${updated.version}.`);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not update that setup.");
    } finally {
      setBusyId(null);
    }
  };

  const revoke = async (kit: PublishedKit) => {
    setError(null);
    setNotice(null);
    const snapshot = queryClient.getQueryData<PublishedKit[]>(qk.sharedKits());
    const now = new Date().toISOString();
    queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) =>
      prev?.map((x) => (x.id === kit.id ? { ...x, revoked_at: now } : x)),
    );
    try {
      const res = await kitsApi.revoke(kit.id);
      queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) => prev?.map((x) => (x.id === kit.id ? res.kit : x)));
      setNotice(res.note);
    } catch (err) {
      queryClient.setQueryData(qk.sharedKits(), snapshot);
      setError(err instanceof Error ? err.message : "Could not revoke that setup.");
    }
  };
  const [submittingKit, setSubmittingKit] = useState<PublishedKit | null>(null);
  const [installLink, setInstallLink] = useState("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [fileSnapshot, setFileSnapshot] = useState<PublicKitPreview | null>(null);

  const withdrawMarketplace = async (kit: PublishedKit) => {
    setError(null);
    setNotice(null);
    try {
      const updated = await marketplaceApi.withdraw(kit.id);
      queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) => prev?.map((x) => (x.id === kit.id ? updated : x)));
      setNotice(`Withdrew ${updated.title} from the public Marketplace.`);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not withdraw from Marketplace.");
    }
  };

  const submitInstallLink = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = installLink.trim();
    if (!trimmed) return;
    openKitInstall(trimmed);
    setInstallLink("");
  };

  const pickFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    setError(null);
    try {
      const text = await file.text();
      const parsed = parseKitSnapshot(text);
      if (!parsed) {
        setError("That file is not a valid Loka setup file (.loka-kit.json).");
        return;
      }
      setFileSnapshot(parsed);
    } catch {
      setError("Could not read that setup file.");
    }
  };

  return (
    <div className="space-y-4">
      <form onSubmit={submitInstallLink} className={cn(ITEM_CARD, "space-y-2.5 p-4")}>
        <div>
          <p className="text-w-sm font-semibold text-w-strong">Install from link or file</p>
          <p className="mt-0.5 text-w-xs text-w-muted">
            Paste any unlisted setup link (such as from loka.ygpt.dev) or import a .loka-kit.json file to preview and install.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <input
            className={cn(INPUT, "min-w-0 flex-1")}
            value={installLink}
            onChange={(e) => setInstallLink(e.target.value)}
            placeholder="https://loka.ygpt.dev/kit/..."
            aria-label="Shared setup link or token"
          />
          <button type="submit" disabled={!installLink.trim()} className={BTN_PRIMARY}>
            <DownloadSimple size={15} weight="bold" />
            Preview &amp; install
          </button>
          <button type="button" onClick={() => fileInputRef.current?.click()} className={BTN_SECONDARY}>
            <FileArrowUp size={15} weight="bold" />
            Import file
          </button>
          <input ref={fileInputRef} type="file" accept=".json,.loka-kit.json,application/json" onChange={(e) => void pickFile(e)} className="hidden" />
        </div>
      </form>

      {notice && <p className="rounded-lg border-2 border-w-ok/50 bg-w-mint/45 px-3 py-2 text-w-xs font-medium text-w-strong">{notice}</p>}
      {error && (
        <p role="alert" className="rounded-lg border-2 border-w-danger/60 bg-w-rose/60 px-3 py-2 text-w-xs font-medium text-w-danger">
          {error}
        </p>
      )}
      <StateReveal stateKey={isLoading ? "loading" : isError ? "error" : !kits || kits.length === 0 ? "empty" : "ready"}>
      {isLoading ? (
        <KitsSkeleton />
      ) : isError ? (
        <div className="rounded-xl border-2 border-w-line bg-w-card p-4 text-w-sm text-w-text2">
          <p>Your shared setups could not load.</p>
          <button type="button" onClick={() => void refetch()} className={cn(BTN_SECONDARY_SM, "mt-2")}>
            Try again
          </button>
        </div>
      ) : !kits || kits.length === 0 ? (
        <EmptyState
          icon={Package}
          title="No shared setups yet"
          description="Click Share setup on an agent or team to make an install link or setup file."
        />
      ) : (
        <ul className="space-y-3">
          {kits.map((kit) => {
            const revoked = Boolean(kit.revoked_at);
            const localOnly = isLocalKitUrl(kit.url);
            return (
              <li key={kit.id} className={cn(ITEM_CARD, "p-4", revoked && "opacity-70")}>
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="truncate text-w-sm font-semibold text-w-strong">{kit.title}</span>
                      <span className="text-w-2xs font-medium text-w-muted">
                        {kit.kind === "team" ? "Team setup" : kit.kind === "skill" ? "Skill setup" : "Agent setup"} · v{kit.version} · {kit.install_count} {kit.install_count === 1 ? "install" : "installs"}
                      </span>
                      {kit.marketplace_status && kit.marketplace_status !== "unlisted" && (
                        <span
                          className={
                            kit.marketplace_status === "approved"
                              ? PILL_OK
                              : kit.marketplace_status === "pending_review"
                                ? PILL_WARN
                                : PILL_DANGER
                          }
                        >
                          {kit.marketplace_status === "pending_review"
                            ? "Pending review"
                            : kit.marketplace_status === "approved"
                              ? "In Marketplace"
                              : "Rejected"}
                        </span>
                      )}
                      {revoked && <span className="text-w-2xs font-semibold text-w-danger">Revoked</span>}
                      {!revoked && localOnly && <span className="text-w-2xs font-medium text-w-muted">Local link only</span>}
                    </div>
                    {kit.summary && <p className="mt-1 line-clamp-2 text-w-xs text-w-text2">{kit.summary}</p>}
                    <p className="mt-1.5 truncate font-mono text-w-2xs text-w-muted">{kit.url}</p>
                  </div>
                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    {!revoked && (
                      <>
                        {!SOLO && (kit.marketplace_status === "unlisted" || kit.marketplace_status === "rejected" || !kit.marketplace_status) && (
                          <button type="button" onClick={() => setSubmittingKit(kit)} className={BTN_PRIMARY_SM}>
                            <PaperPlaneTilt size={13} weight="bold" />
                            Submit to Marketplace
                          </button>
                        )}
                        {!SOLO && (kit.marketplace_status === "pending_review" || kit.marketplace_status === "approved") && (
                          <button type="button" onClick={() => void withdrawMarketplace(kit)} className={BTN_SECONDARY_SM}>
                            Withdraw
                          </button>
                        )}
                        <button type="button" onClick={() => void copy(kit)} className={BTN_SECONDARY_SM}>
                          {copiedId === kit.id ? <Check size={14} weight="bold" /> : <Copy size={14} weight="bold" />}
                          {copiedId === kit.id ? "Copied" : "Copy link"}
                        </button>
                        <button type="button" onClick={() => downloadKitSnapshot(kit)} className={BTN_SECONDARY_SM}>
                          <FileArrowDown size={14} weight="bold" />
                          Download file
                        </button>
                        <a href={`/kit/${kit.token}`} target="_blank" rel="noopener noreferrer" className={BTN_SECONDARY_SM}>
                          <ArrowSquareOut size={14} weight="bold" />
                          Preview
                        </a>
                        <button
                          type="button"
                          onClick={() => void republish(kit)}
                          disabled={busyId === kit.id}
                          className={BTN_GHOST_SM}
                          title="Update frozen snapshot from current agent, team, or skill"
                        >
                          <ArrowsClockwise size={14} weight="bold" />
                          {busyId === kit.id ? <Shimmer>Updating</Shimmer> : "Update"}
                        </button>
                        <button type="button" onClick={() => void revoke(kit)} className={BTN_DANGER_GHOST_SM}>
                          <Trash size={14} weight="bold" />
                          Revoke
                        </button>
                      </>
                    )}
                  </div>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      </StateReveal>
      {fileSnapshot && (
        <InstallKitModal
          initialSnapshot={fileSnapshot}
          onClose={() => setFileSnapshot(null)}
          onInstalled={() => {
            void queryClient.invalidateQueries({ queryKey: qk.worldRoot() });
          }}
        />
      )}
      {submittingKit && (
        <SubmitMarketplaceDialog
          kit={submittingKit}
          onClose={() => setSubmittingKit(null)}
          onSubmitted={(updated) => {
            queryClient.setQueryData<PublishedKit[]>(qk.sharedKits(), (prev) =>
              prev ? prev.map((x) => (x.id === updated.id ? updated : x)) : [updated],
            );
            setNotice(`Submitted ${updated.title} to the Marketplace review queue.`);
          }}
        />
      )}
    </div>
  );
}

export function InstallKitModal({
  initialKit,
  initialSnapshot,
  onClose,
  onInstalled,
}: {
  initialKit?: string;
  initialSnapshot?: PublicKitPreview;
  onClose: () => void;
  onInstalled?: () => void;
}) {
  const queryClient = useQueryClient();
  const fileRef = useRef<HTMLInputElement | null>(null);
  const [input, setInput] = useState(initialKit ?? "");
  const [loading, setLoading] = useState(() => Boolean(initialKit && !initialSnapshot));
  const [installing, setInstalling] = useState(false);
  const [trusted, setTrusted] = useState(false);
  const [preview, setPreview] = useState<PublicKitPreview | null>(initialSnapshot ?? null);
  const [sourceUrl, setSourceUrl] = useState<string | null>(null);
  const [fromFile, setFromFile] = useState(Boolean(initialSnapshot));
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<InstallKitResult | null>(null);

  const loadPreview = useCallback(async (raw: string) => {
    const trimmed = raw.trim();
    if (!trimmed) return;
    setError(null);
    setResult(null);
    setTrusted(false);
    setFromFile(false);
    setLoading(true);
    try {
      const resolved = await kitsApi.preview(trimmed);
      setPreview(resolved.preview);
      setSourceUrl(resolved.source_url);
    } catch (err) {
      setPreview(null);
      setSourceUrl(null);
      setError(err instanceof Error ? err.message : "Could not load that setup link.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (initialKit && !initialSnapshot) {
      void loadPreview(initialKit);
    }
  }, [initialKit, initialSnapshot, loadPreview]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const untrustedCommands = preview ? preview.stdio_commands.filter((c) => c.needs_trust) : [];
  const scheduleActions = preview?.schedule_actions ?? [];
  const secretNeeds = preview ? preview.needs.filter((n) => n.kind === "secret") : [];
  const needsReview = untrustedCommands.length > 0 || scheduleActions.length > 0;
  const canInstall = Boolean(preview) && !installing && !loading && (!needsReview || trusted);

  const onPickFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    setError(null);
    setResult(null);
    setTrusted(false);
    try {
      const parsed = parseKitSnapshot(await file.text());
      if (!parsed) {
        setError("That file is not a valid Loka setup file (.loka-kit.json).");
        return;
      }
      setPreview(parsed);
      setSourceUrl(null);
      setFromFile(true);
    } catch {
      setError("Could not read that setup file.");
    }
  };

  const handleInstall = async () => {
    if (!preview) return;
    setError(null);
    setInstalling(true);
    try {
      const installed = await kitsApi.installRef({
        kit: fromFile ? undefined : (sourceUrl ?? input.trim()),
        snapshot: fromFile ? preview : undefined,
        trust_stdio_commands: untrustedCommands.length > 0 && trusted,
        accepted_stdio_commands: untrustedCommands.map((c) => c.display),
        trust_schedule_actions: scheduleActions.length > 0 && trusted,
        accepted_schedule_actions: scheduleActions.map((a) => a.display),
      });
      setResult(installed);
      void queryClient.invalidateQueries({ queryKey: qk.worldRoot() });
      onInstalled?.();
    } catch (err) {
      if (err instanceof KitApiError && err.status === 428 && (err.stdioCommands?.length || err.scheduleActions?.length)) {
        setPreview((cur) =>
          cur
            ? {
                ...cur,
                stdio_commands: err.stdioCommands?.length ? err.stdioCommands : cur.stdio_commands,
                schedule_actions: err.scheduleActions?.length ? err.scheduleActions : cur.schedule_actions,
              }
            : cur,
        );
        setTrusted(false);
      }
      setError(err instanceof Error ? err.message : "Could not install this setup.");
    } finally {
      setInstalling(false);
    }
  };

  return (
    <motion.div
      {...SCRIM_MOTION}
      className={cn(SCRIM, "z-95")}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <motion.div
        {...MODAL_MOTION}
        role="dialog"
        aria-modal="true"
        aria-label="Install shared setup"
        className={cn(MODAL, "flex max-h-[85dvh] max-w-2xl flex-col overflow-hidden")}
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-w-line px-5 py-4">
          <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl border-2 border-w-ink bg-w-aqua text-w-link shadow-[0_2px_0_rgb(var(--w-ink))]">
            <DownloadSimple size={19} weight="duotone" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-w-lg font-semibold leading-tight text-w-strong">Install shared setup</h2>
            <p className="mt-0.5 text-w-xs leading-relaxed text-w-muted">
              Agents start private in read-only approval mode with no elevated permissions. Script and HTTP schedules start paused.
            </p>
          </div>
          <CloseButton onClose={onClose} />
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto p-5">
        {!result && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void loadPreview(input);
            }}
            className="flex flex-wrap items-center gap-2"
          >
            <input
              className={cn(INPUT, "min-w-0 flex-1")}
              value={input}
              onChange={(e) => setInput(e.target.value)}
              placeholder="https://loka.ygpt.dev/kit/..."
              aria-label="Setup link or token"
            />
            <button type="submit" disabled={loading || !input.trim()} className={BTN_SECONDARY}>
              {loading ? <Shimmer>Loading</Shimmer> : "Preview"}
            </button>
            <button type="button" onClick={() => fileRef.current?.click()} className={BTN_SECONDARY}>
              <FileArrowUp size={15} weight="bold" />
              File
            </button>
            <input ref={fileRef} type="file" accept=".json,.loka-kit.json,application/json" onChange={(e) => void onPickFile(e)} className="hidden" />
          </form>
        )}

        {error && (
          <p role="alert" className="mt-3 rounded-lg border-2 border-w-danger/60 bg-w-rose/60 px-3 py-2 text-w-xs font-medium text-w-danger">
            {error}
          </p>
        )}

        {loading && !preview && (
          <div className="mt-4 rounded-xl border-2 border-w-line bg-w-card p-5 text-w-sm text-w-muted">
            <Shimmer>Loading setup preview</Shimmer>
          </div>
        )}

        {result && (
          <div className="mt-4 rounded-xl border-2 border-w-ok/60 bg-w-mint/45 p-4">
            <div className="flex items-start gap-3">
              <CheckCircle size={20} weight="fill" className="mt-0.5 shrink-0 text-w-ok" />
              <div className="min-w-0 flex-1 space-y-2.5">
                <div>
                  <h3 className="text-w-sm font-semibold text-w-strong">Installed {result.title}</h3>
                  <p className="mt-0.5 text-w-xs text-w-text2">
                    Added {result.created_agent_ids.length} {result.created_agent_ids.length === 1 ? "agent" : "agents"}
                    {result.created_team_id ? " and 1 team" : ""} in read-only approval mode with no elevated permissions.
                  </p>
                </div>
                {result.summary.renamed.length > 0 && (
                  <ul className="space-y-1 text-w-xs text-w-text2">
                    {result.summary.renamed.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                )}
                {result.needs.filter((n) => n.kind === "secret").length > 0 && (
                  <div className="rounded-lg border border-w-line bg-w-paper p-3 text-w-xs">
                    <p className="flex items-center gap-1.5 font-semibold text-w-strong">
                      <Key size={13} weight="bold" />
                      Add these keys in Settings &gt; Keys
                    </p>
                    <ul className="mt-1 space-y-1 font-mono text-w-2xs text-w-text2">
                      {result.needs
                        .filter((n) => n.kind === "secret")
                        .map((n) => (
                          <li key={n.name}>
                            {n.name} <span className="font-sans text-w-muted">- {n.detail}</span>
                          </li>
                        ))}
                    </ul>
                  </div>
                )}
                {result.summary.notes.length > 0 && (
                  <ul className="space-y-1 text-w-xs text-w-muted">
                    {result.summary.notes.map((note) => (
                      <li key={note}>{note}</li>
                    ))}
                  </ul>
                )}
                <div className="flex justify-end pt-1">
                  <button type="button" onClick={onClose} className={BTN_PRIMARY}>
                    Done
                  </button>
                </div>
              </div>
            </div>
          </div>
        )}

        {preview && !result && (
          <div className="mt-4 space-y-4">
            <div className="rounded-xl border-2 border-w-line bg-w-card p-4">
              <div className="flex flex-wrap items-center gap-2 text-w-2xs font-semibold text-w-muted">
                <Package size={14} weight="duotone" className="text-w-link" />
                <span>{preview.kind === "team" ? "Team setup" : "Agent setup"}</span>
                <span>·</span>
                <span>v{preview.version}</span>
                {preview.author && (
                  <>
                    <span>·</span>
                    <span>Shared by {preview.author}</span>
                  </>
                )}
              </div>
              <h3 className="mt-1 text-w-md font-bold text-w-strong">{preview.title}</h3>
              {preview.summary && <p className="mt-1 text-w-xs leading-relaxed text-w-text2">{preview.summary}</p>}
              <div className="mt-3 flex flex-wrap gap-x-4 gap-y-1 text-w-xs text-w-muted">
                <span>{preview.manifest.agents.length} {preview.manifest.agents.length === 1 ? "agent" : "agents"}</span>
                {preview.manifest.team && <span>1 team</span>}
                {preview.manifest.skills.length > 0 && <span>{preview.manifest.skills.length} {preview.manifest.skills.length === 1 ? "skill" : "skills"}</span>}
                {preview.manifest.mcp_servers.length > 0 && <span>{preview.manifest.mcp_servers.length} MCP {preview.manifest.mcp_servers.length === 1 ? "server" : "servers"}</span>}
                {preview.manifest.rules.length > 0 && <span>{preview.manifest.rules.length} {preview.manifest.rules.length === 1 ? "rule" : "rules"}</span>}
                {preview.manifest.schedules.length > 0 && <span>{preview.manifest.schedules.length} {preview.manifest.schedules.length === 1 ? "schedule" : "schedules"}</span>}
                {preview.manifest.watches.length > 0 && <span>{preview.manifest.watches.length} {preview.manifest.watches.length === 1 ? "watch" : "watches"}</span>}
              </div>
              <ul className="mt-3 space-y-1.5">
                {preview.manifest.agents.map((agent) => (
                  <li key={agent.id} className="flex items-baseline justify-between gap-2 rounded-lg border border-w-line bg-w-paper px-3 py-2 text-w-xs">
                    <span className="flex items-center gap-1.5 font-semibold text-w-strong">
                      <Robot size={13} weight="duotone" className="text-w-link" />
                      {agent.name}
                    </span>
                    <span className="font-mono text-w-2xs text-w-muted">
                      @{agent.slug} · {agent.model ? `${agent.cli}/${agent.model}` : agent.cli}
                    </span>
                  </li>
                ))}
              </ul>
            </div>

            {secretNeeds.length > 0 && (
              <div className="rounded-lg border border-w-line bg-w-card p-3.5 text-w-xs">
                <p className="flex items-center gap-1.5 font-semibold text-w-strong">
                  <Key size={14} weight="bold" className="text-w-link" />
                  Keys you will add after installing (Settings &gt; Keys)
                </p>
                <ul className="mt-1.5 space-y-1 font-mono text-w-2xs text-w-text2">
                  {secretNeeds.map((n) => (
                    <li key={n.name}>
                      {n.name} <span className="font-sans text-w-muted">- {n.detail}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {needsReview && (
              <div className="rounded-lg border-2 border-w-warn/70 bg-w-lemon/60 p-4">
                <div className="flex items-start gap-2.5">
                  <ShieldWarning size={18} weight="fill" className="mt-0.5 shrink-0 text-w-warn" />
                  <div className="min-w-0 flex-1 space-y-2">
                    <p className="text-w-sm font-semibold text-w-strong">Review commands and URLs before installing</p>
                    {untrustedCommands.length > 0 && (
                      <ul className="space-y-1.5">
                        {untrustedCommands.map((cmd) => (
                          <li key={`${cmd.server_name}:${cmd.display}`} className="rounded-md border border-w-line bg-w-paper px-3 py-2">
                            <span className="flex items-center gap-1.5 text-w-xs font-semibold text-w-strong">
                              <Terminal size={13} weight="bold" />
                              MCP server: {cmd.server_name}
                            </span>
                            <code className="mt-1 block break-all font-mono text-w-xs text-w-text">{cmd.display}</code>
                          </li>
                        ))}
                      </ul>
                    )}
                    {scheduleActions.length > 0 && (
                      <ul className="space-y-1.5">
                        {scheduleActions.map((act) => (
                          <li key={`${act.kind}:${act.schedule_name}:${act.display}`} className="rounded-md border border-w-line bg-w-paper px-3 py-2">
                            <span className="flex items-center gap-1.5 text-w-xs font-semibold text-w-strong">
                              {act.kind === "http" ? <Globe size={13} weight="bold" /> : <Terminal size={13} weight="bold" />}
                              {act.kind === "http" ? "HTTP schedule" : "Script schedule"}: {act.schedule_name}
                              <span className="font-normal text-w-muted">(installs paused)</span>
                            </span>
                            <code className="mt-1 block break-all font-mono text-w-xs text-w-text">{act.display}</code>
                          </li>
                        ))}
                      </ul>
                    )}
                    <label className="mt-2 flex cursor-pointer items-start gap-2 pt-1 text-w-xs font-medium text-w-strong">
                      <Checkbox
                        checked={trusted}
                        onChange={(e) => setTrusted(e.target.checked)}
                        className="mt-0.5"
 />
                      <span>I reviewed these exact commands and URLs and trust this setup.</span>
                    </label>
                  </div>
                </div>
              </div>
            )}

            <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
              <button type="button" onClick={onClose} className={BTN_SECONDARY}>
                Cancel
              </button>
              <button type="button" onClick={() => void handleInstall()} disabled={!canInstall} className={BTN_PRIMARY}>
                <DownloadSimple size={15} weight="bold" />
                {installing ? <Shimmer>Installing setup</Shimmer> : "Install setup"}
              </button>
            </div>
          </div>
        )}
        </div>
      </motion.div>
    </motion.div>
  );
}

export function KitInstallHost({ onInstalled }: { onInstalled?: () => void }) {
  const [request, setRequest] = useState<{ id: number; kit?: string } | null>(null);

  useEffect(() => {
    const onOpen = (event: Event) => {
      const detail = (event as CustomEvent<{ kit?: string } | undefined>).detail;
      setRequest({ id: Date.now(), kit: detail?.kit });
    };
    window.addEventListener(OPEN_KIT_EVENT, onOpen);
    const params = new URLSearchParams(window.location.search);
    const linked = params.get("kit")?.trim();
    if (linked) {
      params.delete("kit");
      const query = params.toString();
      window.history.replaceState(null, "", `${window.location.pathname}${query ? `?${query}` : ""}${window.location.hash}`);
      setRequest({ id: Date.now(), kit: linked });
    }
    return () => window.removeEventListener(OPEN_KIT_EVENT, onOpen);
  }, []);

  if (typeof document === "undefined") return null;
  return createPortal(
    <AnimatePresence>
      {request && (
        <InstallKitModal
          key={request.id}
          initialKit={request.kit}
          onClose={() => setRequest(null)}
          onInstalled={onInstalled}
        />
      )}
    </AnimatePresence>,
    document.body,
  );
}

export function KitChatCard({ token }: { token: string }) {
  const { data, isLoading, isError } = useQuery({
    queryKey: ["world", "kit-preview", token],
    queryFn: () => kitsApi.preview(`kit:${token}`),
    staleTime: 60_000,
    retry: false,
  });
  if (isLoading) {
    return (
      <span className="my-1 block rounded-xl border-2 border-w-line bg-w-card px-3.5 py-3 text-w-xs text-w-muted">
        <Shimmer>Loading setup preview</Shimmer>
      </span>
    );
  }
  if (isError || !data) {
    return (
      <span className="font-mono text-w-xs text-w-muted">
        kit:{token}
      </span>
    );
  }
  const kit = data.preview;
  const kindLabel = kit.kind === "team" ? "Team setup" : kit.kind === "skill" ? "Skill setup" : "Agent setup";
  const runsCommands =
    kit.stdio_commands.some((c) => c.needs_trust) || (kit.schedule_actions?.length ?? 0) > 0;
  const needsKeys = kit.needs.some((n) => n.kind === "secret");
  const safety = runsCommands
    ? "Runs local commands - preview required"
    : needsKeys
      ? "Needs key or sign-in"
      : "Skill / prompt only";
  return (
    <div className="my-1.5 rounded-xl border-2 border-w-line bg-w-card p-3.5 shadow-[0_2px_0_rgb(var(--w-line))]">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5 text-w-2xs font-medium text-w-muted">
            <Package size={13} weight="duotone" className="text-w-link" />
            <span className="font-semibold text-w-strong">{kindLabel}</span>
            <span>·</span>
            <span>v{kit.version}</span>
            {kit.author && (
              <>
                <span>·</span>
                <span>By {kit.author}</span>
              </>
            )}
          </div>
          <p className="mt-1 text-w-sm font-bold text-w-strong">{kit.title}</p>
          {kit.summary && <p className="mt-0.5 line-clamp-2 text-w-xs text-w-text2">{kit.summary}</p>}
          <p className="mt-1.5 text-w-2xs font-medium text-w-muted">{safety}</p>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            onClick={() => openKitInstall(`kit:${kit.token}`)}
            className={BTN_PRIMARY_SM}
          >
            <DownloadSimple size={13} weight="bold" />
            Preview &amp; install
          </button>
          <a
            href={`/kit/${kit.token}`}
            target="_blank"
            rel="noopener noreferrer"
            className={BTN_SECONDARY_SM}
          >
            <ArrowSquareOut size={13} weight="bold" />
          </a>
        </div>
      </div>
    </div>
  );
}
