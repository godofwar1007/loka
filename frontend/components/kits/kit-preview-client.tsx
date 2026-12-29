"use client";

import { useState } from "react";
import Link from "next/link";
import { ArrowSquareOut, Check, CheckCircle, Copy, DownloadSimple, FileArrowDown, Globe, Key, ShieldWarning, Terminal } from "@phosphor-icons/react";
import {
  downloadKitSnapshot,
  KitApiError,
  kitDeepLink,
  kitsApi,
  type InstallKitResult,
  type KitScheduleAction,
  type KitStdioCommand,
  type PublicKitPreview,
} from "@/lib/kits";
import { BTN_PRIMARY, BTN_SECONDARY } from "@/components/world/styles";
import { Shimmer } from "@/components/world/shimmer";
import { Checkbox } from "@/components/world/controls";

export function KitPreviewClient({
  kit,
  signedIn,
  shareUrl,
  untrustedCommands,
  scheduleActions,
}: {
  kit: PublicKitPreview;
  signedIn: boolean;
  shareUrl: string;
  untrustedCommands: KitStdioCommand[];
  scheduleActions: KitScheduleAction[];
}) {
  const [trusted, setTrusted] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [webSignedIn, setWebSignedIn] = useState(signedIn);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<InstallKitResult | null>(null);

  const needsReview = untrustedCommands.length > 0 || scheduleActions.length > 0;
  const canInstall = !installing && (!needsReview || trusted);
  const freeDeepLink = kitDeepLink("loka", kit.token, shareUrl);
  const proDeepLink = kitDeepLink("lokapro", kit.token, shareUrl);
  const secretCount = kit.needs.filter((n) => n.kind === "secret").length;

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(shareUrl);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      setError("Could not copy the link automatically.");
    }
  };

  const handleInstall = async () => {
    setError(null);
    setInstalling(true);
    try {
      const res = await kitsApi.install(kit.token, {
        trust_stdio_commands: untrustedCommands.length > 0 && trusted,
        accepted_stdio_commands: untrustedCommands.map((c) => c.display),
        trust_schedule_actions: scheduleActions.length > 0 && trusted,
        accepted_schedule_actions: scheduleActions.map((a) => a.display),
      });
      setResult(res);
    } catch (err) {
      if (err instanceof KitApiError && err.status === 401) {
        setWebSignedIn(false);
      } else if (err instanceof Error) {
        setError(err.message);
      } else {
        setError("Could not install this setup right now.");
      }
    } finally {
      setInstalling(false);
    }
  };

  if (result) {
    const secretNeeds = result.needs.filter((n) => n.kind === "secret");
    return (
      <section className="rounded-xl border-2 border-w-ok/60 bg-w-mint/45 p-5">
        <div className="flex items-start gap-3">
          <CheckCircle size={22} weight="fill" className="mt-0.5 shrink-0 text-w-ok" />
          <div className="min-w-0 flex-1 space-y-3">
            <div>
              <h2 className="text-w-md font-semibold text-w-strong">Installed {result.title}</h2>
              <p className="mt-1 text-w-sm text-w-text2">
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
            {secretNeeds.length > 0 && (
              <div className="rounded-lg border-2 border-w-line bg-w-paper p-3 text-w-xs text-w-text">
                <p className="flex items-center gap-1.5 font-semibold text-w-strong">
                  <Key size={14} weight="bold" />
                  Add these keys in Settings &gt; Keys to finish setup
                </p>
                <ul className="mt-1.5 space-y-1 font-mono text-w-xs text-w-text2">
                  {secretNeeds.map((n) => (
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
            <div className="flex flex-wrap gap-2 pt-1">
              <Link href="/app" className={BTN_PRIMARY}>
                <ArrowSquareOut size={15} weight="bold" />
                Open in Loka
              </Link>
            </div>
          </div>
        </div>
      </section>
    );
  }

  return (
    <section className="space-y-4 rounded-xl border-2 border-w-ink bg-w-card p-5 shadow-[0_4px_0_rgb(var(--w-ink))]">
      {needsReview && (
        <div className="rounded-lg border-2 border-w-warn/70 bg-w-lemon/60 p-4">
          <div className="flex items-start gap-2.5">
            <ShieldWarning size={20} weight="fill" className="mt-0.5 shrink-0 text-w-warn" />
            <div className="min-w-0 flex-1 space-y-2.5">
              <p className="text-w-sm font-semibold text-w-strong">Review commands and URLs before installing</p>
              <p className="text-w-xs leading-relaxed text-w-text2">
                {untrustedCommands.length > 0 && scheduleActions.length > 0
                  ? "This setup includes custom local MCP commands as well as script or HTTP schedules (which install paused until you turn them on). Only install if you trust the author and each item below."
                  : untrustedCommands.length > 0
                    ? "This setup includes local stdio MCP commands that are not on Loka's standard stateless list. Only install if you trust the author and each command below."
                    : "This setup includes script or HTTP schedules. They install paused so nothing runs automatically until you enable them. Review each command and URL below before installing."}
              </p>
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
              {webSignedIn && (
                <label className="mt-2 flex cursor-pointer items-start gap-2 pt-1 text-w-xs font-medium text-w-strong">
                  <Checkbox
                    checked={trusted}
                    onChange={(e) => setTrusted(e.target.checked)}
                    className="mt-0.5"
 />
                  <span>I reviewed these exact commands and URLs and trust this setup.</span>
                </label>
              )}
            </div>
          </div>
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <p className="text-w-sm font-semibold text-w-strong">Ready to install {kit.title}</p>
          <p className="mt-0.5 text-w-xs text-w-muted">
            Installed agents always start private, in read-only approval mode, with no elevated permissions.
            {secretCount > 0 ? " No secret values are included." : ""}
          </p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          {webSignedIn ? (
            <>
              <button type="button" onClick={() => void handleInstall()} disabled={!canInstall} className={BTN_PRIMARY}>
                <DownloadSimple size={15} weight="bold" />
                {installing ? <Shimmer>Installing setup</Shimmer> : "Install setup"}
              </button>
              <button type="button" onClick={() => void handleCopy()} className={BTN_SECONDARY}>
                {copied ? <Check size={15} weight="bold" /> : <Copy size={15} weight="bold" />}
                {copied ? "Copied" : "Copy link"}
              </button>
              <button type="button" onClick={() => downloadKitSnapshot(kit)} className={BTN_SECONDARY}>
                <FileArrowDown size={15} weight="bold" />
                Download file
              </button>
              <Link href="/app" className={BTN_SECONDARY}>
                Open Loka
              </Link>
            </>
          ) : (
            <>
              <a href={freeDeepLink} className={BTN_PRIMARY}>
                <ArrowSquareOut size={15} weight="bold" />
                Open in Loka
              </a>
              <a href={proDeepLink} className={BTN_SECONDARY}>
                <ArrowSquareOut size={15} weight="bold" />
                Open in Loka Pro
              </a>
              <button type="button" onClick={() => void handleCopy()} className={BTN_SECONDARY}>
                {copied ? <Check size={15} weight="bold" /> : <Copy size={15} weight="bold" />}
                {copied ? "Copied" : "Copy link"}
              </button>
              <Link href={`/login?callbackUrl=${encodeURIComponent(`/kit/${kit.token}`)}`} className={BTN_SECONDARY}>
                Sign in on web
              </Link>
            </>
          )}
        </div>
      </div>

      {!webSignedIn && (
        <p className="text-w-xs text-w-text2">
          Works in Loka Free and Loka Pro. You can also paste this link in Settings &gt; Shared setups or any Loka chat,{" "}
          <button
            type="button"
            onClick={() => downloadKitSnapshot(kit)}
            className="font-semibold text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link"
          >
            download the setup file
          </button>
          , or{" "}
          <Link href="/download" className="font-semibold text-w-link underline decoration-w-link/30 underline-offset-4 hover:decoration-w-link">
            download Loka Free
          </Link>
          .
        </p>
      )}
      {error && (
        <p role="alert" className="rounded-lg border-2 border-w-danger/60 bg-w-rose/60 px-3 py-2 text-w-xs font-medium text-w-danger">
          {error}
        </p>
      )}
    </section>
  );
}
