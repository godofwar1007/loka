import { cleanAnchorLabel, messageApprovalChoice } from "./chat-input-anchors.ts";
import type { AgentMessage, ChatInputAnchor } from "./generated/world-contracts";
import type { MessageMeta } from "./world";

export function askAllowsReply(meta: MessageMeta | null | undefined): boolean {
  return !!(meta?.clarify_request || meta?.clarification || meta?.t3_runtime_request?.allow_reply);
}
export interface NeedsYouItem {
  id: string;
  label: string;
  tag: string | null;
  createdAt: string;
  body: string;
  context: string;
  choices: string[];
  replies: Record<string, string>;
  recommended: string | null;
  ask: boolean;
  review: boolean;
  approval: { label: string; answer: string } | null;
}

const LABEL_MAX = 96;
const GENERIC_LABEL = "Needs your input";

const DECLINE = /^(?:no\b|deny|reject|decline|cancel|skip|dismiss|not now|stop\b)/i;

export function isDeclineChoice(choice: string): boolean {
  return DECLINE.test(choice.trim());
}

function plainLines(body: string): string[] {
  const lines: string[] = [];
  let fenced = false;
  for (const raw of body.split("\n")) {
    if (/^\s*```/.test(raw)) {
      fenced = !fenced;
      continue;
    }
    const line = fenced
      ? raw.trim()
      : raw
          .replace(/^[ \t]{0,3}(>[ \t]?)+/, "")
          .replace(/^[ \t]{0,3}#{1,6}[ \t]+/, "")
          .replace(/^[ \t]*([-*+]|\d+[.)])[ \t]+/, "")
          .replace(/(\*\*|__)(.+?)\1/g, "$2")
          .replace(/`([^`\n]+)`/g, "$1")
          .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
          .trim();
    if (line) lines.push(line);
  }
  return lines;
}

function clip(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max - 3).trimEnd()}...` : text;
}

export function questionLabel(body: string): string {
  const lines = plainLines(body);
  const asking = lines.find((line) => line.includes("?"));
  if (asking) {
    if (asking.length <= LABEL_MAX) return asking;
    const sentence = asking.match(/[^.!?]*\?/)?.[0]?.trim();
    return clip(sentence && sentence.length >= 12 ? sentence : asking, LABEL_MAX);
  }
  return clip((lines[0] ?? "").replace(/:$/, ""), LABEL_MAX);
}

export function questionContext(body: string, label: string): string {
  const bare = label.replace(/\.\.\.$/, "");
  return plainLines(body)
    .filter((line) => !line.startsWith(bare) && line.replace(/:$/, "") !== bare)
    .join(" ")
    .slice(0, 400);
}

type UiElement = { type?: unknown; props?: Record<string, unknown>; children?: unknown; on?: Record<string, unknown> };
type UiSpecLike = { root: string; elements: Record<string, UiElement> };

const UI_INPUTS = new Set(["TextInput", "Select", "Checkbox"]);

function uiSpecOf(raw: unknown): UiSpecLike | null {
  if (!raw || typeof raw !== "object") return null;
  const spec = raw as Partial<UiSpecLike>;
  if (typeof spec.root !== "string" || !spec.elements || typeof spec.elements !== "object" || Array.isArray(spec.elements)) return null;
  return spec as UiSpecLike;
}

function replyText(el: UiElement): string | null {
  const press = el.on?.press as { action?: unknown; params?: { text?: unknown } } | undefined;
  if (press?.action !== "reply" || typeof press.params?.text !== "string") return null;
  return press.params.text.trim() || null;
}

export interface UiReplyChoice {
  key: string;
  label: string;
  reply: string;
}

export function uiReplyChoices(raw: unknown): UiReplyChoice[] {
  const spec = uiSpecOf(raw);
  if (!spec) return [];
  const out: UiReplyChoice[] = [];
  for (const [key, el] of Object.entries(spec.elements)) {
    if (!el || typeof el !== "object") return [];
    if (typeof el.type === "string" && UI_INPUTS.has(el.type)) return [];
    if (el.type !== "Button") continue;
    const reply = replyText(el);
    if (!reply) return [];
    const label = typeof el.props?.label === "string" ? el.props.label.trim() : "";
    if (!label || out.some((choice) => choice.label === label)) return [];
    out.push({ key, label, reply });
  }
  return out.length > 9 ? [] : out;
}

export function withoutReplyButtons<T>(raw: T): T {
  const spec = uiSpecOf(raw);
  const choices = uiReplyChoices(raw);
  if (!spec || !choices.length) return raw;
  const gone = new Set(choices.map((choice) => choice.key));
  let changed = true;
  while (changed) {
    changed = false;
    for (const [key, el] of Object.entries(spec.elements)) {
      if (gone.has(key) || key === spec.root || el.type !== "Stack" || !Array.isArray(el.children)) continue;
      if (el.children.length && el.children.every((child) => gone.has(child as string))) {
        gone.add(key);
        changed = true;
      }
    }
  }
  const elements: Record<string, UiElement> = {};
  for (const [key, el] of Object.entries(spec.elements)) {
    if (gone.has(key)) continue;
    elements[key] = Array.isArray(el.children) ? { ...el, children: el.children.filter((child) => !gone.has(child as string)) } : el;
  }
  return { ...(raw as object), elements } as T;
}

function itemFor(id: string, message: AgentMessage | undefined, anchor: ChatInputAnchor | null): NeedsYouItem {
  const meta = message?.meta ?? null;
  const ask = meta?.kind === "ask";
  const card = meta?.kind === "ui" ? uiReplyChoices(meta.ui) : [];
  const replies: Record<string, string> = {};
  for (const choice of card) if (choice.reply !== choice.label) replies[choice.label] = choice.reply;
  const choices = (card.length ? card.map((choice) => choice.label) : ((ask ? meta?.choices : meta?.next) ?? []).map((choice) => choice.trim())).filter(Boolean);
  const review = !!(meta?.drafts?.length || meta?.browser_help || meta?.host_access);
  const suggestion = meta?.suggestion?.trim() || null;
  const body = message?.body ?? anchor?.excerpt ?? "";
  const rawLabel = message?.input_label ?? anchor?.input_label ?? null;
  const given = cleanAnchorLabel(rawLabel, "");
  const spec = meta?.kind === "ui" ? uiSpecOf(meta.ui) : null;
  const title = spec?.elements[spec.root]?.props?.title;
  const cardTitle = card.length && typeof title === "string" && !plainLines(body).some((line) => line.includes("?")) ? title.trim() : "";
  const label = given && given !== GENERIC_LABEL ? given : cardTitle || questionLabel(body) || GENERIC_LABEL;
  return {
    id,
    label,
    context: questionContext(body, label),
    tag: message?.input_tag ?? anchor?.input_tag ?? null,
    createdAt: message?.created_at ?? anchor?.created_at ?? "",
    body,
    choices: review ? [] : choices,
    replies,
    recommended: suggestion && choices.includes(suggestion) ? suggestion : null,
    ask: ask || card.length > 0,
    review,
    approval: message ? messageApprovalChoice(message) : null,
  };
}

export function needsYouItems(
  anchors: readonly ChatInputAnchor[],
  messages: readonly AgentMessage[],
  pending: ReadonlySet<string>,
  answered: { has: (id: string) => boolean } = new Set<string>(),
): NeedsYouItem[] {
  const byId = new Map(messages.map((message) => [message.id, message]));
  const items = new Map<string, NeedsYouItem>();
  for (const anchor of anchors) {
    if (!pending.has(anchor.id)) items.set(anchor.id, itemFor(anchor.id, byId.get(anchor.id), anchor));
  }
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const message = messages[i];
    if (message.author_kind === "user") break;
    const asks = message.meta?.kind === "ask" ? (!!message.meta.choices?.length || askAllowsReply(message.meta)) : message.meta?.kind === "ui" && message.author_kind === "agent" && uiReplyChoices(message.meta.ui).length > 0;
    if (!asks || message.reply_to) continue;
    if (message.session_role === "quick" || message.session_role === "aside") continue;
    if (
      items.has(message.id) ||
      pending.has(message.id) ||
      answered.has(message.id) ||
      message.input_resolved_at ||
      message.meta?.card_state?.status === "settled" ||
      message.meta?.card_state?.status === "dismissed"
    ) {
      continue;
    }
    items.set(message.id, itemFor(message.id, message, null));
  }
  return [...items.values()].sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id));
}

export interface ChoiceAnswers {
  byAsk: Map<string, string>;
  folded: Set<string>;
}

export function choiceAnswers(messages: readonly AgentMessage[]): ChoiceAnswers {
  const asks = new Map<string, Map<string, string>>();
  const byAsk = new Map<string, string>();
  const folded = new Set<string>();
  for (const message of messages) {
    if (message.meta?.kind === "ask" && message.author_kind !== "user") {
      asks.set(message.id, new Map((message.meta.choices ?? []).map((choice) => [choice.trim().toLowerCase(), choice.trim()])));
      continue;
    }
    if (message.meta?.kind === "ui" && message.author_kind === "agent") {
      const card = uiReplyChoices(message.meta.ui);
      if (card.length) asks.set(message.id, new Map(card.map((choice) => [choice.reply.toLowerCase(), choice.label])));
      continue;
    }
    if (message.author_kind !== "user") continue;
    const target = message.meta?.answers;
    if (!target || byAsk.has(target)) continue;
    const choices = asks.get(target);
    if (!choices) continue;
    const text = message.body.trim();
    const picked = text ? choices.get(text.toLowerCase()) : undefined;
    if (!picked) continue;
    if (message.meta?.attachments?.length || message.meta?.quote || (message.reply_count ?? 0) > 0) continue;
    byAsk.set(target, picked);
    folded.add(message.id);
  }
  return { byAsk, folded };
}
