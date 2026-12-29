import { cn } from "@/lib/utils";

export const COARSE_HIDE = "max-md:hidden! [@media(hover:none)]:hidden! pointer-coarse:hidden!";

const TONES = {
  paper: "border-w-line2 bg-w-card text-w-text2 shadow-[0_1.5px_0_rgb(var(--w-line2)/0.9)]",
  scrim: "border-w-onscrim/30 bg-w-onscrim/10 text-w-onscrim shadow-[0_1.5px_0_rgb(var(--w-onscrim)/0.35)]",
  invert: "border-w-oninvert/25 bg-w-oninvert/10 text-w-oninvert shadow-[0_1.5px_0_rgb(var(--w-oninvert)/0.3)]",
} as const;

const SIZES = {
  sm: "h-5 min-w-5 px-1 text-w-3xs",
  md: "h-6 min-w-6 px-1.5 text-w-2xs",
} as const;

export function Keycap({ children, tone = "paper", size = "md", className }: { children: React.ReactNode; tone?: keyof typeof TONES; size?: keyof typeof SIZES; className?: string }) {
  return (
    <kbd
      className={cn(
        "inline-grid shrink-0 place-items-center rounded-md border font-sans font-semibold not-italic leading-none tracking-normal",
        TONES[tone],
        SIZES[size],
        className,
      )}
    >
      {children}
    </kbd>
  );
}

export function Keys({ keys, tone, size, className }: { keys: string[]; tone?: keyof typeof TONES; size?: keyof typeof SIZES; className?: string }) {
  return (
    <span className={cn("inline-flex items-center gap-1", className)}>
      {keys.map((k, i) => (
        <Keycap key={`${k}-${i}`} tone={tone} size={size}>{k}</Keycap>
      ))}
    </span>
  );
}

export function hintKeys(hint: string): string[] {
  const parts = hint.trim().split(/\s+/);
  if (parts.length > 1) return parts;
  const mods = hint.match(/^([⌘⌥⇧⌃]+)(.+)$/);
  return mods ? [...mods[1].split(""), mods[2]] : [hint];
}

export function isMac(): boolean {
  return typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
}

const KEY_NAMES: Record<string, string> = {
  cmd: "⌘",
  command: "⌘",
  "⌘": "⌘",
  ctrl: "Ctrl",
  control: "Ctrl",
  shift: "⇧",
  "⇧": "⇧",
  alt: "⌥",
  option: "⌥",
  opt: "⌥",
  "⌥": "⌥",
  esc: "Esc",
  escape: "Esc",
  enter: "Enter",
  return: "Enter",
  tab: "Tab",
  space: "Space",
  delete: "Delete",
  backspace: "⌫",
  up: "↑",
  down: "↓",
  left: "←",
  right: "→",
};

export function shortcutKeys(text: string): string[] | null {
  const parts = text.trim().split(/\s*\+\s*|\s+/).filter(Boolean);
  if (!parts.length || parts.length > 4) return null;
  const keys: string[] = [];
  for (const part of parts) {
    const mods = part.match(/^([⌘⌥⇧⌃]+)(.+)$/);
    if (mods) {
      keys.push(...mods[1].split(""));
      const rest = shortcutKeys(mods[2]);
      if (!rest) return null;
      keys.push(...rest);
      continue;
    }
    const named = KEY_NAMES[part.toLowerCase()];
    if (named) keys.push(named === "⌘" && !isMac() ? "Ctrl" : named);
    else if (/^(?:[A-Za-z0-9?\/\\\[\],.;'`=\-]|[↑↓←→⌫]|F\d{1,2})$/.test(part)) keys.push(part.length === 1 ? part.toUpperCase() : part);
    else return null;
  }
  if (keys.every((k) => /^\d$/.test(k))) return null;
  return keys;
}

export function KeyHints({ hints, className }: { hints: { keys: string[]; label: string }[]; className?: string }) {
  return (
    <span className={cn("inline-flex flex-wrap items-center gap-x-3 gap-y-1 text-w-2xs font-medium text-w-muted", COARSE_HIDE, className)}>
      {hints.map((h) => (
        <span key={h.label} className="inline-flex items-center gap-1.5 whitespace-nowrap">
          <Keys keys={h.keys} size="sm" className="gap-0.5" />
          <span>{h.label}</span>
        </span>
      ))}
    </span>
  );
}
