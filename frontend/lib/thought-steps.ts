export interface ParsedThoughtStep {
  id: string;
  title: string;
  detail: string;
  sources: string[];
}

const HEADING_ONLY = /^(?:\*\*([^*\n]{2,110})\*\*|#{1,4}\s+([^\n]{2,110}))$/;
const FILE_OR_SYMBOL = /(?:^|[\s(`"'[])([A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)*\.(?:tsx?|jsx?|mjs|cjs|rs|swift|css|sql|json|md|yml|yaml|toml|sh|py|go))\b/g;

function cleanHeading(raw: string): string {
  return raw.replace(/^\*\*|\*\*$/g, "").replace(/^#{1,4}\s+/, "").replace(/`/g, "").replace(/:\s*$/, "").trim();
}

function summarizeLine(text: string, maxLen = 110): string {
  const flat = text
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  if (!flat) return "";
  if (flat.length <= maxLen) return flat;
  const cut = flat.slice(0, maxLen);
  const space = cut.lastIndexOf(" ");
  return `${(space > maxLen * 0.55 ? cut.slice(0, space) : cut).trimEnd()}...`;
}

export function extractSourceChips(text: string, limit = 8): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const match of text.matchAll(FILE_OR_SYMBOL)) {
    const raw = match[1];
    if (!raw) continue;
    const base = raw.split("/").pop() ?? raw;
    if (seen.has(base)) continue;
    seen.add(base);
    out.push(base);
    if (out.length >= limit) break;
  }
  return out;
}

export function parseThoughtSteps(raw: string): ParsedThoughtStep[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const paragraphs = trimmed
    .split(/\n{2,}/)
    .map((part) => part.trim())
    .filter(Boolean);
  if (paragraphs.length === 0) return [];

  const steps: ParsedThoughtStep[] = [];
  let pendingHeading: string | null = null;

  const pushStep = (title: string, body: string) => {
    const cleanTitle = cleanHeading(title) || "Reasoning";
    const cleanBody = body.trim();
    steps.push({
      id: `step-${steps.length}`,
      title: cleanTitle,
      detail: cleanBody,
      sources: extractSourceChips(`${cleanTitle}\n${cleanBody}`, 4),
    });
  };

  for (const para of paragraphs) {
    const standalone = para.match(HEADING_ONLY);
    if (standalone) {
      if (pendingHeading) pushStep(pendingHeading, "");
      pendingHeading = (standalone[1] ?? standalone[2] ?? "").trim();
      continue;
    }

    const lines = para.split("\n");
    const firstLineHeading = lines.length > 1 ? lines[0].trim().match(HEADING_ONLY) : null;
    if (firstLineHeading) {
      if (pendingHeading) {
        pushStep(pendingHeading, "");
        pendingHeading = null;
      }
      const title = (firstLineHeading[1] ?? firstLineHeading[2] ?? "").trim();
      pushStep(title, lines.slice(1).join("\n").trim());
      continue;
    }

    if (pendingHeading) {
      pushStep(pendingHeading, para);
      pendingHeading = null;
      continue;
    }

    if (steps.length > 0 && para.length < 240 && !steps[steps.length - 1].detail) {
      steps[steps.length - 1].detail = para;
      steps[steps.length - 1].sources = extractSourceChips(`${steps[steps.length - 1].title}\n${para}`, 4);
      continue;
    }

    const firstSentence = para.split(/(?<=[.!?])\s+/)[0] ?? para;
    const title = summarizeLine(firstSentence, 68);
    const rest = para.slice(firstSentence.length).trim();
    pushStep(title, rest || para);
  }

  if (pendingHeading) pushStep(pendingHeading, "");

  return steps.slice(0, 12);
}

function hashSeed(seed: string): number {
  let h = 2166136261;
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function buildThoughtProfile(seed: string, weights?: readonly number[], buckets = 20): number[] {
  const count = Math.max(8, buckets);
  const baseHash = hashSeed(seed || "loka");
  const out: number[] = [];

  for (let i = 0; i < count; i += 1) {
    const t = i / (count - 1);
    const envelope = Math.sin(t * Math.PI);
    const phaseA = ((baseHash & 255) / 255) * Math.PI * 2;
    const phaseB = (((baseHash >>> 8) & 255) / 255) * Math.PI * 2;
    const wave =
      0.52 +
      0.24 * Math.sin(t * Math.PI * 3.1 + phaseA) +
      0.16 * Math.cos(t * Math.PI * 5.7 + phaseB);
    let value = 0.18 + (0.28 + 0.72 * envelope) * Math.max(0.15, Math.min(1, wave));

    if (weights && weights.length > 0) {
      const wIdx = Math.min(weights.length - 1, Math.floor(t * weights.length));
      const w = Math.max(0.15, Math.min(1, weights[wIdx]));
      value = value * 0.45 + w * 0.55;
    }

    out.push(Math.max(0.16, Math.min(0.98, Math.round(value * 100) / 100)));
  }

  return out;
}
