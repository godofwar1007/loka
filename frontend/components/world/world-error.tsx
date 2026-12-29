"use client";

import { useEffect, useState } from "react";
import { motion } from "motion/react";
import { ArrowClockwise, Check, CloudSlash, Copy, House, Lifebuoy, SignIn, UserCircleDashed, WarningCircle, WifiSlash, type Icon } from "@phosphor-icons/react";
import { ERROR_COPY, errorKind, type ErrorKind } from "@/lib/error-kind";
import { useOnline } from "@/lib/use-online";
import { pixel } from "@/lib/pixel-font";
import { cn } from "@/lib/utils";
import { MODAL_MOTION } from "./motion";
import { Shimmer } from "./shimmer";
import { SplashScene } from "./world-splash";
import { BTN_PRIMARY, BTN_SECONDARY, CENTER_CARD, PIXEL } from "./styles";

const GLYPH: Record<ErrorKind, Icon> = { update: ArrowClockwise, offline: WifiSlash, unknown: WarningCircle };

export function WorldError({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  const online = useOnline();
  const kind = errorKind(error, online);
  const copy = ERROR_COPY[kind];
  const Glyph = GLYPH[kind];
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    console.error(error);
  }, [error]);
  useEffect(() => {
    if (!copied) return;
    const t = window.setTimeout(() => setCopied(false), 1600);
    return () => window.clearTimeout(t);
  }, [copied]);
  const details = [error.digest ? `Reference ${error.digest}` : null, error.message ? `${error.name}: ${error.message}` : error.name].filter(Boolean).join("\n");
  const copyDetails = () => void navigator.clipboard?.writeText(details).then(() => setCopied(true)).catch(() => {});
  return (
    <div className={pixel.variable}>
      <SplashScene label="Loka hit a problem">
        <motion.section {...MODAL_MOTION} role="alertdialog" aria-modal aria-labelledby="world-error-title" aria-describedby="world-error-body" className={cn(CENTER_CARD, "w-full max-w-sm p-5 sm:max-w-md sm:p-6")}>
          <span aria-hidden className={cn("grid h-11 w-11 -rotate-3 place-items-center rounded-xl border-2 border-w-ink bg-w-card shadow-[0_3px_0_rgb(var(--w-ink))] motion-safe:animate-[w-pop_380ms_cubic-bezier(0.3,1.3,0.55,1)_120ms_both]", kind === "unknown" ? "text-w-danger" : "text-w-text2")}>
            <Glyph size={22} weight="duotone" />
          </span>
          <h1 id="world-error-title" className={cn(PIXEL, "mt-4 text-balance text-w-lg leading-tight text-w-strong sm:text-w-xl")}>
            {copy.title}
          </h1>
          <p id="world-error-body" className="mt-1.5 text-pretty text-w-sm leading-relaxed text-w-text2 sm:text-w-base">
            {copy.body}
          </p>
          <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
            {kind === "unknown" && (
              <button type="button" onClick={() => window.location.assign("/app")} className={BTN_SECONDARY}>
                <House size={15} weight="bold" aria-hidden />
                Back to Loka
              </button>
            )}
            <button type="button" onClick={kind === "unknown" ? reset : () => window.location.reload()} disabled={kind === "offline"} className={BTN_PRIMARY}>
              <ArrowClockwise size={15} weight="bold" aria-hidden />
              {kind === "offline" ? "Waiting for a connection" : kind === "update" ? "Reload Loka" : "Try again"}
            </button>
          </div>
          {kind === "unknown" && details && (
            <div className="mt-5 flex flex-wrap items-center gap-x-3 gap-y-1 border-t-2 border-dashed border-w-line pt-3.5 text-w-xs text-w-muted">
              <Lifebuoy size={14} weight="duotone" aria-hidden className="shrink-0" />
              <span className="min-w-0 flex-1">Still stuck? Send these details with your report.</span>
              <button type="button" onClick={copyDetails} className="inline-flex h-8 items-center gap-1.5 rounded-md px-2 font-medium text-w-text2 transition-colors duration-150 ease-w-press hover:bg-w-sand hover:text-w-text">
                {copied ? <Check size={13} weight="bold" aria-hidden /> : <Copy size={13} weight="bold" aria-hidden />}
                {copied ? "Copied" : "Copy details"}
              </button>
            </div>
          )}
        </motion.section>
      </SplashScene>
    </div>
  );
}

export function StartupError() {
  const online = useOnline();
  useEffect(() => {
    if (!online) return;
    const timer = window.setTimeout(() => window.location.reload(), 15_000);
    return () => window.clearTimeout(timer);
  }, [online]);
  return (
    <div className={pixel.variable}>
      <SplashScene label="Loka could not start">
        <motion.section {...MODAL_MOTION} role="alertdialog" aria-modal aria-labelledby="startup-error-title" aria-describedby="startup-error-body" className={cn(CENTER_CARD, "w-full max-w-sm p-5 sm:max-w-md sm:p-6")}>
          <span aria-hidden className="grid h-11 w-11 -rotate-3 place-items-center rounded-xl border-2 border-w-ink bg-w-card text-w-text2 shadow-[0_3px_0_rgb(var(--w-ink))] motion-safe:animate-[w-pop_380ms_cubic-bezier(0.3,1.3,0.55,1)_120ms_both]">
            {online ? <CloudSlash size={22} weight="duotone" /> : <WifiSlash size={22} weight="duotone" />}
          </span>
          <h1 id="startup-error-title" className={cn(PIXEL, "mt-4 text-balance text-w-lg leading-tight text-w-strong sm:text-w-xl")}>
            {online ? "Can’t reach Loka" : "You are offline"}
          </h1>
          <p id="startup-error-body" className="mt-1.5 text-pretty text-w-sm leading-relaxed text-w-text2 sm:text-w-base">
            {online ? "The server did not answer, so the town could not open. Your agents keep working." : "Loka opens once you are back online. Your agents keep working."}
          </p>
          <div className="mt-5 flex items-center justify-between gap-3">
            <span className="text-w-xs text-w-muted">{online ? <Shimmer>Trying again shortly</Shimmer> : <Shimmer>Waiting for a connection</Shimmer>}</span>
            <button type="button" onClick={() => window.location.reload()} disabled={!online} className={BTN_PRIMARY}>
              <ArrowClockwise size={15} weight="bold" aria-hidden />
              Try again
            </button>
          </div>
        </motion.section>
      </SplashScene>
    </div>
  );
}

export function SignedOut() {
  const [local, setLocal] = useState(false);
  useEffect(() => {
    setLocal(["localhost", "127.0.0.1", "[::1]"].includes(window.location.hostname));
  }, []);
  const signIn = () => {
    const back = `${window.location.pathname}${window.location.search}`;
    window.location.assign(`/login?callbackUrl=${encodeURIComponent(back)}`);
  };
  return (
    <div className={pixel.variable}>
      <SplashScene label="Sign in to open Loka">
        <motion.section {...MODAL_MOTION} role="alertdialog" aria-modal aria-labelledby="signed-out-title" aria-describedby="signed-out-body" className={cn(CENTER_CARD, "w-full max-w-sm p-5 sm:max-w-md sm:p-6")}>
          <span aria-hidden className="grid h-11 w-11 -rotate-3 place-items-center rounded-xl border-2 border-w-ink bg-w-card text-w-text2 shadow-[0_3px_0_rgb(var(--w-ink))] motion-safe:animate-[w-pop_380ms_cubic-bezier(0.3,1.3,0.55,1)_120ms_both]">
            <UserCircleDashed size={22} weight="duotone" />
          </span>
          <h1 id="signed-out-title" className={cn(PIXEL, "mt-4 text-balance text-w-lg leading-tight text-w-strong sm:text-w-xl")}>
            Your session ended
          </h1>
          <p id="signed-out-body" className="mt-1.5 text-pretty text-w-sm leading-relaxed text-w-text2 sm:text-w-base">
            Sign in again to open your town. Your agents keep working in the meantime.
          </p>
          {local && <p className="mt-3 text-pretty text-w-xs leading-relaxed text-w-muted">Running Loka on this computer? Run ./loka login in a terminal to open it signed in.</p>}
          <div className="mt-5 flex justify-end">
            <button type="button" onClick={signIn} className={BTN_PRIMARY}>
              <SignIn size={15} weight="bold" aria-hidden />
              Sign in
            </button>
          </div>
        </motion.section>
      </SplashScene>
    </div>
  );
}
