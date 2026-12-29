"use client";

import { useEffect, useMemo, useRef } from "react";
import { isAppVisible, subscribeAppVisibility } from "@/lib/app-visibility";
import { cn } from "@/lib/utils";
import type { OutcomePattern } from "@/lib/reply-outcome";
import { buildThoughtProfile } from "@/lib/thought-steps";

export type ThoughtMatrixMode = "live" | "compact" | "rail" | "badge";
export type ThoughtMatrixAccent = "teal" | "alert" | "ok" | "quiet" | "warn" | "danger";
export type ThoughtMatrixBadgeVariant = "wave" | "scan" | "idle";

export interface RailBand {
  top: number;
  bottom: number;
}

export interface RailSegment extends RailBand {
  accent: ThoughtMatrixAccent;
}

interface Palette {
  strong: string;
  muted: string;
  accent: string;
}

const FRAME_INTERVAL_MS = 45;
const activePainters = new Set<(now: number) => void>();
const staticRepainters = new Set<() => void>();
let rafId: number | null = null;
let lastFrameMs = 0;
let themeObserver: MutationObserver | null = null;
let unsubscribeVisibility: (() => void) | null = null;
function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function stopLoop() {
  if (rafId !== null && typeof cancelAnimationFrame === "function") {
    cancelAnimationFrame(rafId);
  }
  rafId = null;
}

function tick(now: number) {
  rafId = null;
  if (activePainters.size === 0 || !isAppVisible()) return;
  const resizing = typeof document !== "undefined" && document.documentElement.hasAttribute("data-pane-resizing");
  if (!resizing && now - lastFrameMs >= FRAME_INTERVAL_MS) {
    lastFrameMs = now;
    for (const paint of activePainters) paint(now);
  }
  if (activePainters.size > 0 && isAppVisible()) {
    rafId = requestAnimationFrame(tick);
  }
}

function ensureLoop() {
  if (typeof window === "undefined" || prefersReducedMotion()) return;
  if (!unsubscribeVisibility) {
    unsubscribeVisibility = subscribeAppVisibility(() => {
      if (!isAppVisible()) {
        stopLoop();
      } else if (activePainters.size > 0 && rafId === null) {
        rafId = requestAnimationFrame(tick);
      }
    });
  }
  if (rafId === null && activePainters.size > 0 && isAppVisible()) {
    rafId = requestAnimationFrame(tick);
  }
}

function subscribeTheme(repaint: () => void): () => void {
  staticRepainters.add(repaint);
  if (!themeObserver && typeof document !== "undefined" && typeof MutationObserver !== "undefined") {
    themeObserver = new MutationObserver(() => {
      for (const fn of staticRepainters) fn();
      const now = performance.now();
      for (const fn of activePainters) fn(now);
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-loka-palette", "class"],
    });
  }
  return () => {
    staticRepainters.delete(repaint);
    if (staticRepainters.size === 0 && activePainters.size === 0 && themeObserver) {
      themeObserver.disconnect();
      themeObserver = null;
    }
  };
}

const ACCENT_VAR: Record<Exclude<ThoughtMatrixAccent, "teal">, string> = {
  alert: "--w-alert",
  ok: "--w-ok",
  quiet: "--w-muted",
  warn: "--w-warn",
  danger: "--w-danger",
};

function readPalette(accent: ThoughtMatrixAccent): Palette {
  if (typeof window === "undefined") {
    return { strong: "38 24 34", muted: "138 112 90", accent: "15 163 163" };
  }
  const styles = getComputedStyle(document.documentElement);
  const dark = document.documentElement.dataset.theme === "dark";
  const strong = styles.getPropertyValue("--w-strong").trim() || "38 24 34";
  const muted = styles.getPropertyValue("--w-muted").trim() || "138 112 90";
  const accentVar = accent === "teal" ? (dark ? "--w-link" : "--w-teal") : accent === "warn" && !dark ? "--w-gold" : ACCENT_VAR[accent];
  const accentRgb = styles.getPropertyValue(accentVar).trim() || "15 163 163";
  return { strong, muted, accent: accentRgb };
}

function rgba(rgb: string, alpha: number): string {
  return `rgb(${rgb} / ${alpha})`;
}

function hashCell(col: number, row: number, phase: number): number {
  const n = Math.sin(col * 12.9898 + row * 78.233 + phase * 1.7) * 43758.5453;
  return n - Math.floor(n);
}

function paintHalftoneCell(ctx: CanvasRenderingContext2D, x: number, y: number, size: number) {
  const radius = size / 2;
  const cx = x + radius;
  const cy = y + radius;
  ctx.beginPath();
  ctx.moveTo(cx, cy - radius);
  ctx.lineTo(cx + radius, cy);
  ctx.lineTo(cx, cy + radius);
  ctx.lineTo(cx - radius, cy);
  ctx.closePath();
  ctx.fill();
}

function sizeCanvas(canvas: HTMLCanvasElement, fallbackW: number, fallbackH: number): { ctx: CanvasRenderingContext2D; w: number; h: number } | null {
  const rect = canvas.getBoundingClientRect();
  if (rect.width === 0 || rect.height === 0) return null;
  const w = Math.max(1, Math.round(rect.width || fallbackW));
  const h = Math.max(1, Math.round(rect.height || fallbackH));
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const targetW = Math.round(w * dpr);
  const targetH = Math.round(h * dpr);
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW;
    canvas.height = targetH;
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  return { ctx, w, h };
}

function paintLive(
  canvas: HTMLCanvasElement,
  now: number,
  startMs: number,
  accent: ThoughtMatrixAccent,
  energy: number,
) {
  const sized = sizeCanvas(canvas, 220, 28);
  if (!sized) return;
  const { ctx, w, h } = sized;
  const palette = readPalette(accent);
  const reduced = prefersReducedMotion();

  const cell = 3;
  const gap = 1.5;
  const step = cell + gap;
  const cols = Math.max(8, Math.floor(w / step));
  const rows = Math.max(5, Math.min(7, Math.floor(h / step)));
  const oy = Math.floor((h - (rows * cell + (rows - 1) * gap)) / 2);

  const t = reduced ? 2.2 : (now - startMs) / 1000;
  const sweep = reduced ? 0.78 : ((t * 0.24) % 1);
  const headCol = Math.floor((0.12 + sweep * 0.86) * (cols - 1));
  const boost = Math.max(0, Math.min(0.28, energy));

  for (let c = 0; c < cols; c += 1) {
    const dist = headCol - c;
    const wave =
      0.5 +
      0.3 * Math.sin(c * 0.27 - t * 3.1) +
      0.16 * Math.cos(c * 0.58 - t * 1.9) +
      boost;

    for (let r = 0; r < rows; r += 1) {
      const centerDist = Math.abs((r - (rows - 1) / 2) / Math.max(1, (rows - 1) / 2));
      const yNorm = 1 - centerDist;
      const noise = hashCell(c, r, Math.floor(t * 6.5));
      const x = c * step + (r % 2) * (step / 2);
      const y = oy + r * step;

      if (dist >= 0 && dist <= 1) {
        if (noise > 0.18 || yNorm > 0.55) {
          ctx.fillStyle = rgba(palette.accent, dist === 0 ? 0.96 : 0.62);
          paintHalftoneCell(ctx, x, y, cell);
        }
      } else if (dist > 1) {
        const trail = Math.max(0.18, 1 - dist / (cols * 1.1));
        const density = wave * 0.64 + yNorm * 0.42;
        if (noise < density * trail) {
          const core = noise < density * 0.5;
          ctx.fillStyle = rgba(palette.strong, core ? 0.86 * trail : 0.32 * trail);
          paintHalftoneCell(ctx, x, y, cell);
        }
      } else if (c < cols && noise < 0.09 * yNorm) {
        ctx.fillStyle = rgba(palette.strong, 0.14);
        paintHalftoneCell(ctx, x, y, cell);
      }
    }
  }
}

interface CompactColumn {
  filled: number;
  lit: "crest" | "all" | "top" | "none";
}

function compactColumn(pattern: OutcomePattern, at: number, filled: number, rows: number): CompactColumn {
  if (pattern === "cut") return at < 0.55 ? { filled, lit: "crest" } : { filled: 0, lit: "none" };
  if (pattern === "ceiling") return { filled: at < 0.3 ? Math.min(filled, rows - 1) : rows, lit: at < 0.3 ? "none" : "top" };
  if (pattern === "gap") return at > 0.35 && at < 0.65 ? { filled: 0, lit: "none" } : { filled, lit: "crest" };
  if (pattern === "flat") return at < 0.4 ? { filled, lit: "crest" } : { filled: 1, lit: "all" };
  if (pattern === "wall") return at < 0.5 ? { filled, lit: "none" } : at < 0.72 ? { filled: rows, lit: "all" } : { filled: 0, lit: "none" };
  return { filled, lit: "crest" };
}

function paintCompact(canvas: HTMLCanvasElement, profile: readonly number[], accent: ThoughtMatrixAccent, pattern: OutcomePattern) {
  const sized = sizeCanvas(canvas, 56, 18);
  if (!sized) return;
  const { ctx, w, h } = sized;
  const palette = readPalette(accent);

  const cell = 2;
  const gap = 1;
  const step = cell + gap;
  const maxCols = Math.min(profile.length, Math.max(8, Math.floor((w + gap) / step)));
  const rows = Math.max(4, Math.min(6, Math.floor((h + gap) / step)));
  const ox = Math.floor((w - (maxCols * cell + (maxCols - 1) * gap)) / 2);
  const oy = h - (rows * cell + (rows - 1) * gap);

  for (let c = 0; c < maxCols; c += 1) {
    const at = c / Math.max(1, maxCols - 1);
    const pIdx = Math.min(profile.length - 1, Math.floor(at * (profile.length - 1)));
    const { filled, lit } = compactColumn(pattern, at, Math.max(1, Math.round(profile[pIdx] * rows)), rows);
    for (let r = 0; r < rows; r += 1) {
      const fromBottom = rows - 1 - r;
      const x = ox + c * step;
      const y = oy + r * step;
      if (fromBottom < filled) {
        const top = fromBottom === filled - 1;
        const hot = lit === "all" || (top && lit !== "none");
        ctx.fillStyle = hot ? rgba(palette.accent, 0.96) : rgba(palette.strong, accent === "quiet" ? 0.5 : 0.8);
        ctx.fillRect(x, y, cell, cell);
      } else if (filled === 0 ? fromBottom === 0 : fromBottom === filled && c % 2 === 0) {
        ctx.fillStyle = rgba(palette.strong, filled === 0 ? 0.24 : 0.14);
        ctx.fillRect(x, y, cell, cell);
      }
    }
  }
}

function paintRail(
  canvas: HTMLCanvasElement,
  profile: readonly number[],
  accent: ThoughtMatrixAccent,
  activeBand: RailBand | null,
  segments: readonly RailSegment[],
) {
  const sized = sizeCanvas(canvas, 24, 160);
  if (!sized) return;
  const { ctx, w, h } = sized;
  const palette = readPalette(accent);
  const accents = new Map(segments.map((segment) => [segment.accent, readPalette(segment.accent).accent]));

  const cell = 2.25;
  const gap = 1.5;
  const step = cell + gap;
  const totalRows = Math.max(6, Math.floor(h / step));
  const maxCols = Math.max(3, Math.min(6, Math.floor((w - 2) / step)));

  for (let r = 0; r < totalRows; r += 1) {
    const y = r * step;
    const t = r / Math.max(1, totalRows - 1);
    const pIdx = Math.min(profile.length - 1, Math.floor(t * profile.length));
    const filled = Math.max(1, Math.round(profile[pIdx] * maxCols));
    const hot = Boolean(activeBand && y >= activeBand.top && y <= activeBand.bottom);
    const segment = segments.find((item) => y >= item.top && y <= item.bottom);
    const tone = (segment && accents.get(segment.accent)) ?? palette.accent;

    for (let c = 0; c < maxCols; c += 1) {
      const x = 1 + c * step;
      if (c < filled) {
        ctx.fillStyle = segment ? rgba(tone, hot || c === filled - 1 ? 0.96 : 0.62) : rgba(hot ? tone : palette.strong, hot ? 0.96 : 0.7);
        ctx.fillRect(x, y, cell, cell);
      } else if (c === filled && r % 2 === 0) {
        ctx.fillStyle = hot ? rgba(tone, 0.28) : rgba(palette.strong, 0.13);
        ctx.fillRect(x, y, cell, cell);
      }
    }
  }
}

function paintBadge(
  canvas: HTMLCanvasElement,
  now: number,
  variant: ThoughtMatrixBadgeVariant,
  accent: ThoughtMatrixAccent,
) {
  const sized = sizeCanvas(canvas, 16, 16);
  if (!sized) return;
  const { ctx, w, h } = sized;
  const palette = readPalette(accent);
  const reduced = prefersReducedMotion();
  const phase = reduced ? 1.4 : now / 220;

  const n = 5;
  const side = Math.min(w, h);
  const inset = Math.max(0.5, side * 0.08);
  const avail = Math.max(4, side - inset * 2);
  const cell = avail / (n + (n - 1) * 0.42);
  const gap = cell * 0.42;
  const step = cell + gap;
  const total = n * cell + (n - 1) * gap;
  const ox = (w - total) / 2;
  const oy = (h - total) / 2;

  for (let r = 0; r < n; r += 1) {
    for (let c = 0; c < n; c += 1) {
      const x = ox + c * step;
      const y = oy + r * step;
      if (variant === "idle") {
        const on = r >= 3 || (r === 2 && c >= 1 && c <= 3);
        ctx.fillStyle = rgba(palette.muted, on ? 0.55 : 0.14);
        ctx.fillRect(x, y, cell, cell);
      } else if (variant === "scan") {
        const head = Math.floor(phase) % n;
        const dist = (head - c + n) % n;
        if (dist === 0) ctx.fillStyle = rgba(palette.accent, 0.96);
        else if (dist === 1) ctx.fillStyle = rgba(palette.strong, 0.74);
        else ctx.fillStyle = rgba(palette.strong, 0.16);
        ctx.fillRect(x, y, cell, cell);
      } else {
        const v = Math.sin(c * 0.9 - phase * 0.95) * 0.5 + 0.5;
        const filled = Math.max(1, Math.round(v * n));
        const fromBottom = n - 1 - r;
        if (fromBottom < filled) {
          ctx.fillStyle = fromBottom === filled - 1 ? rgba(palette.accent, 0.96) : rgba(palette.strong, 0.78);
          ctx.fillRect(x, y, cell, cell);
        } else {
          ctx.fillStyle = rgba(palette.strong, 0.11);
          ctx.fillRect(x, y, cell, cell);
        }
      }
    }
  }
}

const NO_SEGMENTS: readonly RailSegment[] = [];

export function ThoughtMatrix({
  mode,
  seed = "loka",
  profile: profileProp,
  weights,
  activeBand = null,
  energy = 0,
  badgeVariant = "wave",
  accent = "teal",
  pattern = "full",
  segments = NO_SEGMENTS,
  className,
}: {
  mode: ThoughtMatrixMode;
  seed?: string;
  profile?: readonly number[];
  weights?: readonly number[];
  activeBand?: RailBand | null;
  energy?: number;
  badgeVariant?: ThoughtMatrixBadgeVariant;
  accent?: ThoughtMatrixAccent;
  pattern?: OutcomePattern;
  segments?: readonly RailSegment[];
  className?: string;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const startRef = useRef<number>(0);
  const weightsKey = weights?.join(",") ?? "";
  const profile = useMemo(
    () => profileProp ?? buildThoughtProfile(seed, weights, mode === "compact" ? 18 : 22),
    [profileProp, seed, weightsKey, mode],
  );
  const stateRef = useRef({ mode, profile, activeBand, energy, badgeVariant, accent, pattern, segments });
  stateRef.current = { mode, profile, activeBand, energy, badgeVariant, accent, pattern, segments };

  const animated = mode === "live" || (mode === "badge" && badgeVariant !== "idle");

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    if (!startRef.current) startRef.current = performance.now();

    const paint = (now: number) => {
      const s = stateRef.current;
      if (s.mode === "live") paintLive(canvas, now, startRef.current, s.accent, s.energy);
      else if (s.mode === "compact") paintCompact(canvas, s.profile, s.accent, s.pattern);
      else if (s.mode === "rail") paintRail(canvas, s.profile, s.accent, s.activeBand, s.segments);
      else paintBadge(canvas, now, s.badgeVariant, s.accent);
    };

    paint(performance.now());
    const unsubTheme = subscribeTheme(() => paint(performance.now()));
    let resizeFrame: number | null = null;
    const observer =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            if (resizeFrame !== null) return;
            resizeFrame = requestAnimationFrame(() => {
              resizeFrame = null;
              paint(performance.now());
            });
          })
        : null;
    observer?.observe(canvas);

    if (animated && !prefersReducedMotion()) {
      activePainters.add(paint);
      ensureLoop();
    }

    return () => {
      activePainters.delete(paint);
      if (activePainters.size === 0) {
        stopLoop();
        unsubscribeVisibility?.();
        unsubscribeVisibility = null;
      }
      if (resizeFrame !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(resizeFrame);
      observer?.disconnect();
      unsubTheme();
    };
  }, [animated]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const now = performance.now();
    if (mode === "compact") paintCompact(canvas, profile, accent, pattern);
    else if (mode === "rail") paintRail(canvas, profile, accent, activeBand, segments);
    else if (mode === "badge" && badgeVariant === "idle") paintBadge(canvas, now, "idle", accent);
    else if (prefersReducedMotion()) {
      if (mode === "live") paintLive(canvas, now, startRef.current || now, accent, energy);
      else paintBadge(canvas, now, badgeVariant, accent);
    }
  }, [mode, profile, accent, pattern, segments, activeBand?.top, activeBand?.bottom, badgeVariant, energy]);

  const cls = className ?? "";
  const hasWidth = /\b(?:size|w)-/.test(cls);
  const hasHeight = /\b(?:size|h)-/.test(cls);
  const defaultSize =
    mode === "live"
      ? cn(!hasHeight && "h-7", !hasWidth && "w-full")
      : mode === "compact"
        ? cn(!hasHeight && "h-4.5", !hasWidth && "w-14", "shrink-0")
        : mode === "rail"
          ? cn(!hasHeight && "h-full", !hasWidth && "w-6", "shrink-0")
          : cn(!hasWidth && !hasHeight && "size-4", "shrink-0");

  return <canvas ref={canvasRef} aria-hidden="true" className={cn("block", defaultSize, className)} />;
}
