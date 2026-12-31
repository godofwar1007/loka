"use client";

import { useEffect, useState, type CSSProperties } from "react";
import { motion } from "motion/react";
import { cn } from "@/lib/utils";
import { PixelCloud } from "@/components/landing/clouds";
import { Shimmer } from "./shimmer";
import { LokaMark } from "./loka-mark";
import { PIXEL } from "./styles";

const SHIMMER_MS = 2400;
const HOP_MS = 700;
const DRIFT_MS = 28000;
const SHOW_AFTER_MS = 0;
let startedAt: number | null = null;

const CREW = [
  { file: "priya-peacock", at: "12%" },
  { file: "rocket-raccoon", at: "27%" },
  { file: "mochi-panda", at: "41%" },
  { file: "ember-fox", at: "58%" },
  { file: "oak-owl", at: "71%" },
  { file: "kit-cat", at: "84%" },
  { file: "bun-rabbit", at: "93%" },
];

const CLOUDS = [
  { shape: 2, scale: 5, x: "8%", y: "12%", o: 0.95, lag: 0 },
  { shape: 1, scale: 4, x: "74%", y: "8%", o: 0.9, lag: 0.35 },
  { shape: 0, scale: 4, x: "62%", y: "30%", o: 0.8, lag: 0.6 },
  { shape: 3, scale: 4, x: "20%", y: "38%", o: 0.65, lag: 0.15 },
  { shape: 1, scale: 3, x: "88%", y: "44%", o: 0.55, lag: 0.8 },
];

function phase(period: number, offset = 0, since: number | null = null): CSSProperties {
  const ran = since === null ? 0 : performance.now() - since;
  return { animationDelay: `-${Math.round((ran + offset * period) % period)}ms` };
}

const SKY: CSSProperties = {
  background: "linear-gradient(180deg, rgb(var(--w-sky-1)) 0%, rgb(var(--w-sky-2)) 55%, rgb(var(--w-sky-3)) 100%)",
};

const DAY_TOWN = "absolute inset-x-0 bottom-0 h-[150px] bg-[url(/landing/town-strip.webp)] bg-size-[auto_150px] bg-bottom bg-repeat-x [image-rendering:pixelated] in-data-[theme=dark]:hidden";
const NIGHT_TOWN =
  "absolute inset-x-0 bottom-0 hidden h-[300px] bg-[url(/landing/town-night.webp)] bg-size-[auto_300px] bg-bottom bg-repeat-x [image-rendering:pixelated] mask-[linear-gradient(to_bottom,transparent,#000_35%)] in-data-[theme=dark]:block";

function useSplashClock() {
  const [since] = useState(() => startedAt);
  const entering = since === null;
  const [clock] = useState(() => ({
    shimmer: entering ? undefined : phase(SHIMMER_MS, 0, since),
    hops: CREW.map((_, i) => phase(HOP_MS, i * 0.37, since)),
    drifts: CLOUDS.map((c) => phase(DRIFT_MS, c.lag, since)),
  }));
  useEffect(() => {
    startedAt ??= performance.now();
  }, []);
  const rise = (step: number, kind = "motion-safe:animate-w-splash-in") =>
    entering ? { className: `${kind} motion-reduce:animate-w-fade`, style: { animationDelay: `${SHOW_AFTER_MS + step * 60}ms` } } : { className: "", style: undefined };
  return { clock, rise };
}

type Rise = ReturnType<typeof useSplashClock>["rise"];

function SplashBackdrop({ clock, exit = false }: { clock: ReturnType<typeof useSplashClock>["clock"]; rise?: Rise; exit?: boolean }) {
  return (
    <>
      <div aria-hidden className="pointer-events-none absolute inset-0 in-data-[theme=dark]:opacity-[0.12]">
        {CLOUDS.map((c, i) => (
          <div key={i} className="absolute" style={{ left: c.x, top: c.y, opacity: c.o }}>
            <div style={clock.drifts[i]} className="motion-safe:animate-w-drift">
              <PixelCloud shape={c.shape} scale={c.scale} className="drop-shadow-[0_6px_0_rgba(40,90,160,0.08)]" />
            </div>
          </div>
        ))}
      </div>

      <motion.div
        aria-hidden
        initial={false}
        exit={exit ? { opacity: 0, y: "45%", transition: { duration: 0.36, ease: SINK } } : undefined}
        className="pointer-events-none absolute inset-x-0 bottom-0 h-[300px]"
      >
        <div className={DAY_TOWN} />
        <div className={NIGHT_TOWN} />
        <div className="absolute inset-x-0 bottom-[22px] mx-auto h-[34px] max-w-208">
          {CREW.map((c, i) => (
            <img
              key={c.file}
              src={`/landing/agents/${c.file}.png`}
              alt=""
              decoding="sync"
              width={28}
              height={34}
              style={{ left: c.at, ...clock.hops[i] }}
              className={cn("absolute bottom-0 h-[34px] w-[28px] -translate-x-1/2 [image-rendering:pixelated] drop-shadow-[0_2px_0_rgb(var(--w-ink)/0.18)] motion-safe:animate-w-hop", i > 3 && "hidden sm:block")}
            />
          ))}
        </div>
      </motion.div>
    </>
  );
}

export function SplashScene({ children, label }: { children: React.ReactNode; label?: string }) {
  const { clock, rise } = useSplashClock();
  return (
    <div className="fixed inset-0 overflow-hidden text-w-text" style={SKY} aria-label={label}>
      <SplashBackdrop clock={clock} rise={rise} />
      <div className="relative grid h-full place-items-center overflow-y-auto p-4 sm:p-6">{children}</div>
    </div>
  );
}

const LEAVE = [0.22, 1, 0.36, 1] as const;
const SINK = [0.4, 0, 0.2, 1] as const;

function isReloadVisit(): boolean {
  if (typeof window === "undefined") return false;
  const nav = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
  if (nav?.type === "reload") return true;
  try {
    return window.sessionStorage.getItem("world.visited") === "1";
  } catch {
    return false;
  }
}

export function WorldSplash({ exit = false }: { exit?: boolean }) {
  const { clock, rise } = useSplashClock();
  const [reload, setReload] = useState(false);
  useEffect(() => {
    setReload(isReloadVisit());
    const id = window.setTimeout(() => {
      try {
        window.sessionStorage.setItem("world.visited", "1");
      } catch {}
    }, 1000);
    return () => window.clearTimeout(id);
  }, []);

  return (
    <motion.div
      initial={false}
      exit={exit ? { opacity: 0, scale: 1.04, pointerEvents: "none", transition: { duration: 0.42, delay: 0.08, ease: LEAVE } } : undefined}
      className="fixed inset-0 z-200 overflow-hidden text-w-strong will-change-[transform,opacity]"
      style={SKY}
      role="status"
      aria-label="Loading Loka"
    >
      <SplashBackdrop clock={clock} rise={rise} exit={exit} />

      <div className="relative grid h-full place-items-center pb-[150px]">
        <motion.div
          initial={false}
          exit={exit ? { opacity: 0, y: "-1.25rem", scale: 0.94, transition: { duration: 0.22, ease: LEAVE } } : undefined}
          className="flex flex-col items-center"
        >
          <div className="flex items-center gap-3.5">
            <LokaMark style={rise(0, "motion-safe:animate-w-sunrise").style} className={cn("h-14 w-14 in-data-[loka-return=1]:animate-none!", rise(0, "motion-safe:animate-w-sunrise").className)} />
            <span style={rise(1).style} className={cn(PIXEL, "text-5xl font-semibold leading-none tracking-[0.02em] in-data-[loka-return=1]:animate-none!", rise(1).className)}>
              Loka
            </span>
          </div>
          <div
            style={rise(2).style}
            className={cn("mt-5 text-w-sm font-medium", rise(2).className)}
          >
            <Shimmer style={clock.shimmer}>{reload ? "Rebuilding your world" : "Building your world"}</Shimmer>
          </div>
        </motion.div>
      </div>
    </motion.div>
  );
}
