export type MentionTrigger = "@" | "#";

export interface MentionQueryMatch {
  start: number;
  query: string;
  trigger: MentionTrigger;
}

export type MentionMarkKind = "mention" | "broadcast" | "channel";

export interface MentionSpan {
  start: number;
  end: number;
  kind: MentionMarkKind;
}

const ACTIVE_QUERY = /(^|\s)([@#])([a-zA-Z0-9_-]*)$/;
const MARK_PATTERN = /(^|[\s(])([@#])([A-Za-z0-9_.-]*[A-Za-z0-9_-])/g;
const CODE_FENCE_OPEN = /^```([a-zA-Z0-9_+-]+)?$/;
const CODE_FENCE_CLOSE = /^```[ \t]*$/;
const UNESCAPED_TOKENS = /\[\[[^\]\n]+\]\]|(?:^|[\s(])(?:[@#][A-Za-z0-9_.-]+|(?:msg|todo|quest|report|practice|team|list|place|region|challenge|course|schedule|device):(?:ch\d{1,18}|[0-9a-fA-F][0-9a-fA-F-]{5,35})(?:#[A-Za-z0-9_-]{1,40})?|open:(?:terminal|devices)|setup:[A-Za-z][A-Za-z0-9_-]{1,31})/g;

export function mentionQuery(before: string, caret = before.length): MentionQueryMatch | null {
  const slice = before.slice(0, caret);
  const match = ACTIVE_QUERY.exec(slice);
  if (!match) return null;
  const trigger = match[2] as MentionTrigger;
  if (trigger === "@" && /[_-]/.test(match[3])) return null;
  return {
    start: slice.length - match[3].length - 1,
    query: match[3].toLowerCase(),
    trigger,
  };
}

export function findMentionMarks(
  text: string,
  people: Set<string>,
  channels: Set<string>,
  broadcasts: Set<string> = new Set(),
): MentionSpan[] {
  const out: MentionSpan[] = [];
  for (const match of text.matchAll(MARK_PATTERN)) {
    const name = match[3].toLowerCase();
    const compact = name.replace(/[^a-z0-9]/g, "");
    const trigger = match[2];
    const kind: MentionMarkKind | null =
      trigger === "@"
        ? broadcasts.has(name)
          ? "broadcast"
          : people.has(name) || (compact !== "" && people.has(compact))
            ? "mention"
            : null
        : channels.has(name)
          ? "channel"
          : null;
    if (!kind) continue;
    const start = (match.index ?? 0) + match[1].length;
    out.push({ start, end: start + 1 + match[3].length, kind });
  }
  return out;
}

export function mentionChipLabel(
  handle: string,
  kind: MentionMarkKind,
  labels?: ReadonlyMap<string, string>,
): string {
  if (kind !== "mention" || !labels) return handle;
  const lower = handle.toLowerCase();
  const compact = lower.replace(/[^a-z0-9]/g, "");
  return labels.get(lower) ?? (compact ? labels.get(compact) : undefined) ?? handle;
}

export function mentionCompleted(
  spanStart: number,
  spanEnd: number,
  cursor: number | null,
  hydrate: boolean,
): boolean {
  if (hydrate || cursor === null) return true;
  return !(cursor > spanStart && cursor <= spanEnd);
}

export function codeFenceCommand(before: string): { language: string | null } | null {
  const match = CODE_FENCE_OPEN.exec(before);
  if (!match) return null;
  return { language: match[1] || null };
}

export function closingCodeFence(line: string): boolean {
  return CODE_FENCE_CLOSE.test(line);
}

export function serializePlainText(
  text: string,
  write: (chunk: string, escape?: boolean) => void,
): void {
  if (!text) {
    write("");
    return;
  }
  let last = 0;
  for (const match of text.matchAll(UNESCAPED_TOKENS)) {
    const at = match.index ?? 0;
    const full = match[0];
    const prefix = full.startsWith("[[") ? "" : /^[\s(]/.test(full) ? full[0] : "";
    const tokenStart = at + prefix.length;
    if (tokenStart > last) write(text.slice(last, tokenStart));
    write(full.slice(prefix.length), false);
    last = at + full.length;
  }
  if (last < text.length) write(text.slice(last));
}

export function normalizeComposerMarkdown(raw: string): string {
  return raw.replace(/\r\n/g, "\n").replace(/\n+$/, "");
}

export type MentionTriggerAction =
  | { kind: "remove"; count: number }
  | { kind: "focus" }
  | { kind: "insert"; text: string };

export function mentionTriggerAction(before: string, trigger: MentionTrigger = "@"): MentionTriggerAction {
  const active = mentionQuery(before);
  if (active && active.trigger === trigger) {
    if (active.query === "") return { kind: "remove", count: 1 };
    return { kind: "focus" };
  }
  return { kind: "insert", text: !before || /\s$/.test(before) ? trigger : ` ${trigger}` };
}
