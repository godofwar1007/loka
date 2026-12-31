"use client";

import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";
import { useEditor, EditorContent, Extension, type Editor } from "@tiptap/react";
import { BubbleMenu } from "@tiptap/react/menus";
import StarterKit from "@tiptap/starter-kit";
import Text from "@tiptap/extension-text";
import Placeholder from "@tiptap/extension-placeholder";
import CodeBlock from "@tiptap/extension-code-block";
import { textblockTypeInputRule, InputRule, Node } from "@tiptap/core";
import { Plugin, PluginKey, type EditorState, type Transaction } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import type { Node as PmNode, Slice } from "@tiptap/pm/model";
import { Markdown } from "tiptap-markdown";
import { cn } from "@/lib/utils";
import { takeEscape } from "@/lib/escape";
import { HUGS_LEFT, joinWords } from "@/lib/dictation";
import {
  closingCodeFence,
  codeFenceCommand,
  findMentionMarks,
  mentionChipLabel,
  mentionCompleted,
  mentionQuery,
  mentionTriggerAction,
  normalizeComposerMarkdown,
  serializePlainText,
  type MentionMarkKind,
} from "@/lib/composer-markdown";
import { MENU } from "./controls";
import { isMac } from "./keycap";
import { useChannelNames } from "./embeds";
import { registerMentionTarget, type MentionRange, type MentionSets } from "./mention-picker";

const MENTION_KEY = new PluginKey("composerMentions");
const MENTION_HYDRATE = "composerMentionHydrate";
const PROVISIONAL_KEY = new PluginKey("composerProvisional");

const ComposerText = Text.extend({
  addStorage() {
    return {
      markdown: {
        serialize(state: { text: (s: string, escape?: boolean) => void }, node: PmNode) {
          serializePlainText(node.text ?? "", (chunk, escape) => state.text(chunk, escape));
        },
        parse: {},
      },
    };
  },
});

const ComposerMention = Node.create({
  name: "composerMention",
  group: "inline",
  inline: true,
  atom: true,
  selectable: false,
  addAttributes() {
    return {
      handle: { default: "" },
      label: { default: "" },
      kind: { default: "mention" },
    };
  },
  parseHTML() {
    return [
      {
        tag: "span[data-composer-mention]",
        getAttrs: (el) => {
          const dom = el as HTMLElement;
          return {
            handle: dom.getAttribute("data-handle") ?? "",
            label: dom.getAttribute("data-label") ?? "",
            kind: dom.getAttribute("data-kind") ?? "mention",
          };
        },
      },
    ];
  },
  renderHTML({ node }) {
    const kind = (node.attrs.kind as MentionMarkKind) || "mention";
    const handle = (node.attrs.handle as string) || "";
    const label = (node.attrs.label as string) || handle;
    const trigger = kind === "channel" ? "#" : "@";
    const cls =
      kind === "broadcast"
        ? "composer-broadcast"
        : kind === "channel"
          ? "composer-channel"
          : "composer-mention";
    return [
      "span",
      {
        "data-composer-mention": "",
        "data-handle": handle,
        "data-label": label,
        "data-kind": kind,
        class: cls,
      },
      `${trigger}${label}`,
    ];
  },
  renderText({ node }) {
    const trigger = node.attrs.kind === "channel" ? "#" : "@";
    return `${trigger}${node.attrs.handle}`;
  },
  addStorage() {
    return {
      markdown: {
        serialize(state: { write: (s: string) => void }, node: PmNode) {
          const trigger = node.attrs.kind === "channel" ? "#" : "@";
          state.write(`${trigger}${node.attrs.handle}`);
        },
        parse: {},
      },
    };
  },
});

function promoteMentions(state: EditorState, sets: MentionSets, hydrate: boolean): Transaction | null {
  const mentionType = state.schema.nodes.composerMention;
  if (!mentionType) return null;
  const cursor = !hydrate && state.selection.empty ? state.selection.from : null;
  const replacements: { from: number; to: number; node: PmNode }[] = [];
  const labelUpdates: { pos: number; label: string }[] = [];
  state.doc.descendants((node, pos) => {
    if (node.type.spec.code) return false;
    if (node.type === mentionType) {
      const kind = (node.attrs.kind as MentionMarkKind) || "mention";
      const handle = (node.attrs.handle as string) || "";
      const nextLabel = mentionChipLabel(handle, kind, sets.labels);
      if (nextLabel && nextLabel !== node.attrs.label) {
        labelUpdates.push({ pos, label: nextLabel });
      }
      return;
    }
    if (!node.isText || !node.text) return;
    if (node.marks.some((m) => m.type.name === "code" || m.type.name === "link")) return;
    for (const span of findMentionMarks(node.text, sets.people, sets.channels, sets.broadcasts)) {
      const absFrom = pos + span.start;
      const absTo = pos + span.end;
      if (!mentionCompleted(absFrom, absTo, cursor, hydrate)) continue;
      const handle = node.text.slice(span.start + 1, span.end);
      const label = mentionChipLabel(handle, span.kind, sets.labels);
      replacements.push({
        from: absFrom,
        to: absTo,
        node: mentionType.create({ handle, label, kind: span.kind }, null, node.marks),
      });
    }
  });
  if (!replacements.length && !labelUpdates.length) return null;
  const tr = state.tr;
  for (const update of labelUpdates) {
    tr.setNodeAttribute(update.pos, "label", update.label);
  }
  for (let i = replacements.length - 1; i >= 0; i--) {
    const rep = replacements[i];
    tr.replaceWith(rep.from, rep.to, rep.node);
  }
  if (hydrate) tr.setMeta("addToHistory", false);
  return tr;
}

const ComposerCodeBlock = CodeBlock.extend({
  addInputRules() {
    return [
      textblockTypeInputRule({
        find: /^```([a-zA-Z0-9_+-]+)?[\s\n]$/,
        type: this.type,
        getAttributes: (match) => ({ language: match[1] || null }),
      }),
      textblockTypeInputRule({
        find: /^~~~([a-zA-Z0-9_+-]+)?[\s\n]$/,
        type: this.type,
        getAttributes: (match) => ({ language: match[1] || null }),
      }),
    ];
  },
});

const LINK_PROTOCOLS = [
  "todo",
  "quest",
  "report",
  "msg",
  "practice",
  "team",
  "list",
  "place",
  "region",
  "challenge",
  "course",
  "schedule",
  "open",
  "setup",
];

function mentionDecorations(doc: PmNode, sets: MentionSets): DecorationSet {
  const marks: Decoration[] = [];
  doc.descendants((node, pos) => {
    if (node.type.spec.code) return false;
    if (!node.isText || !node.text) return;
    if (node.marks.some((m) => m.type.name === "code" || m.type.name === "link")) return;
    for (const span of findMentionMarks(node.text, sets.people, sets.channels, sets.broadcasts)) {
      const cls =
        span.kind === "broadcast"
          ? "composer-broadcast"
          : span.kind === "channel"
            ? "composer-channel"
            : "composer-mention";
      marks.push(Decoration.inline(pos + span.start, pos + span.end, { class: cls }));
    }
  });
  return DecorationSet.create(doc, marks);
}

function createExtensions(
  placeholderRef: RefObject<string>,
  setsRef: RefObject<MentionSets>,
) {
  const BoldItalic = Extension.create({
    name: "composerBoldItalic",
    addInputRules() {
      const rule = (find: RegExp) =>
        new InputRule({
          find,
          handler: ({ state, range, match }) => {
            const inner = match[2];
            if (!inner) return;
            const bold = state.schema.marks.bold;
            const italic = state.schema.marks.italic;
            if (!bold || !italic) return;
            const start = range.from + (match[0].length - match[1].length);
            state.tr.replaceWith(start, range.to, state.schema.text(inner, [bold.create(), italic.create()]));
          },
        });
      return [
        rule(/(?:^|\s)(\*\*\*(?!\s+\*\*\*)((?:[^*]+))\*\*\*(?!\s+\*\*\*))$/),
        rule(/(?:^|\s)(___(?!\s+___)((?:[^_]+))___(?!\s+___))$/),
      ];
    },
  });

  const MentionHighlight = Extension.create({
    name: "composerMentionHighlight",
    addProseMirrorPlugins() {
      return [
        new Plugin({
          key: MENTION_KEY,
          state: {
            init: (_, { doc }) => mentionDecorations(doc, setsRef.current),
            apply: (tr, old) =>
              tr.docChanged || tr.getMeta(MENTION_KEY)
                ? mentionDecorations(tr.doc, setsRef.current)
                : old,
          },
          props: {
            decorations(state) {
              return this.getState(state);
            },
          },
          appendTransaction(transactions, _oldState, newState) {
            const changed = transactions.some((tr) => tr.docChanged || tr.selectionSet || Boolean(tr.getMeta(MENTION_KEY)));
            if (!changed) return null;
            const hydrate = transactions.some((tr) => Boolean(tr.getMeta(MENTION_HYDRATE)));
            return promoteMentions(newState, setsRef.current, hydrate);
          },
        }),
        new Plugin({
          key: PROVISIONAL_KEY,
          state: {
            init: () => DecorationSet.empty,
            apply: (tr, old) => {
              const meta = tr.getMeta(PROVISIONAL_KEY) as { from: number; to: number } | null | undefined;
              if (meta === null) return DecorationSet.empty;
              if (meta && meta.to > meta.from) {
                return DecorationSet.create(tr.doc, [
                  Decoration.inline(meta.from, meta.to, { class: "composer-provisional" }),
                ]);
              }
              return old.map(tr.mapping, tr.doc);
            },
          },
          props: {
            decorations(state) {
              return this.getState(state);
            },
          },
          appendTransaction(transactions, _oldState, newState) {
            const changed = transactions.some((tr) => tr.docChanged || tr.selectionSet || Boolean(tr.getMeta(MENTION_KEY)));
            if (!changed) return null;
            const hydrate = transactions.some((tr) => Boolean(tr.getMeta(MENTION_HYDRATE)));
            return promoteMentions(newState, setsRef.current, hydrate);
          },
        }),
      ];
    },
  });

  return [
    StarterKit.configure({
      text: false,
      underline: false,
      codeBlock: false,
      dropcursor: false,
      gapcursor: false,
      trailingNode: false,
      heading: { levels: [1, 2, 3] },
      link: {
        openOnClick: false,
        autolink: true,
        linkOnPaste: true,
        markdownLinks: true,
        protocols: LINK_PROTOCOLS,
        HTMLAttributes: { rel: "noopener noreferrer nofollow", target: null },
      },
    }),
    ComposerText,
    ComposerMention,
    BoldItalic,
    ComposerCodeBlock.configure({
      enableTabIndentation: true,
      exitOnTripleEnter: true,
      exitOnArrowDown: true,
      exitOnArrowUp: true,
    }),
    MentionHighlight,
    Placeholder.configure({
      showOnlyCurrent: false,
      emptyEditorClass: "is-editor-empty",
      placeholder: ({ node }) => {
        if (node.type.name === "paragraph") return placeholderRef.current;
        return "";
      },
    }),
    Markdown.configure({
      html: false,
      tightLists: true,
      bulletListMarker: "-",
      linkify: false,
      breaks: false,
      transformPastedText: true,
      transformCopiedText: true,
    }),
  ];
}

function markdownOf(editor: Editor): string {
  if (editor.isEmpty) return "";
  const raw = (editor.storage as unknown as { markdown: { getMarkdown: () => string } }).markdown.getMarkdown() ?? "";
  return normalizeComposerMarkdown(raw);
}

function currentMentionRange(editor: Editor): MentionRange | null {
  const { state } = editor;
  const { selection } = state;
  if (!selection.empty || !editor.isEditable) return null;
  const { $from } = selection;
  if ($from.parent.type.spec.code) return null;
  if (editor.isActive("code") || editor.isActive("link")) return null;
  const before = $from.parent.textBetween(0, $from.parentOffset, undefined, "\ufffc");
  const match = mentionQuery(before, before.length);
  if (!match) return null;
  const from = $from.pos - (match.query.length + 1);
  return { from, to: $from.pos, query: match.query, trigger: match.trigger };
}

function syntheticKeyEvent(event: KeyboardEvent): ReactKeyboardEvent<HTMLElement> {
  return {
    key: event.key,
    code: event.code,
    shiftKey: event.shiftKey,
    ctrlKey: event.ctrlKey,
    altKey: event.altKey,
    metaKey: event.metaKey,
    nativeEvent: event,
    preventDefault: () => event.preventDefault(),
    stopPropagation: () => event.stopPropagation(),
  } as unknown as ReactKeyboardEvent<HTMLElement>;
}

const COMPOSER_STYLES = cn(
  "max-h-[min(9.5rem,28dvh)] w-full overflow-y-auto rounded-lg bg-transparent font-sans text-w-md font-normal leading-snug tracking-[-0.01em] text-w-text outline-hidden [@media(max-height:540px)]:max-h-[min(6rem,26dvh)] scroll-pb-3 scrollbar-thin [scrollbar-color:rgb(var(--w-line2))_transparent]",
  "[&_.ProseMirror]:min-h-8.25 [&_.ProseMirror]:min-w-0 [&_.ProseMirror]:px-3 [&_.ProseMirror]:pb-1 [&_.ProseMirror]:pt-1.75 [&_.ProseMirror]:outline-hidden [&_.ProseMirror]:wrap-anywhere! [&_.ProseMirror]:transition-[padding] [&_.ProseMirror]:duration-150 [&_.ProseMirror]:ease-w-out motion-reduce:[&_.ProseMirror]:transition-none",
  "[&_.ProseMirror>*:first-child]:mt-0 [&_.ProseMirror>*:last-child]:mb-0",
  "[&_p]:my-1",
  "[&_h1]:my-1 [&_h1]:origin-left [&_h1]:animate-w-md-heading [&_h1]:text-w-lg [&_h1]:font-semibold [&_h1]:leading-tight [&_h1]:tracking-[-0.01em] [&_h1]:text-w-strong",
  "[&_h2]:my-1 [&_h2]:origin-left [&_h2]:animate-w-md-heading [&_h2]:text-w-md [&_h2]:font-semibold [&_h2]:leading-snug [&_h2]:tracking-[-0.01em] [&_h2]:text-w-strong",
  "[&_h3]:my-1 [&_h3]:origin-left [&_h3]:animate-w-md-heading [&_h3]:text-w-base [&_h3]:font-semibold [&_h3]:text-w-strong",
  "[&_ul]:my-1 [&_ul]:ml-4 [&_ul]:list-disc [&_ul]:space-y-0.5 @[22rem]/composer:[&_ul]:ml-5",
  "[&_ol]:my-1 [&_ol]:ml-4 [&_ol]:list-decimal [&_ol]:space-y-0.5 @[22rem]/composer:[&_ol]:ml-5",
  "[&_li]:animate-w-md-list [&_li>p]:my-0",
  "[&_blockquote]:my-1 [&_blockquote]:animate-w-md-block [&_blockquote]:border-l-4 [&_blockquote]:border-w-line2 [&_blockquote]:pl-2 [&_blockquote]:text-w-text2 @[22rem]/composer:[&_blockquote]:pl-2.5",
  "[&_strong]:rounded-[0.1875rem] [&_strong]:animate-w-md-mark",
  "[&_em]:rounded-[0.1875rem] [&_em]:animate-w-md-mark",
  "[&_s]:rounded-[0.1875rem] [&_s]:animate-w-md-mark",
  "[&_code]:animate-w-md-mark [&_code]:rounded-[0.25rem] [&_code]:border [&_code]:border-w-line/70 [&_code]:bg-w-sand/75 [&_code]:px-1 [&_code]:py-px [&_code]:font-mono [&_code]:text-[0.82em] [&_code]:text-w-text2",
  "[&_pre]:my-1.5 [&_pre]:max-w-full [&_pre]:animate-w-md-block [&_pre]:overflow-x-auto [&_pre]:rounded-lg [&_pre]:border [&_pre]:border-w-line2 [&_pre]:bg-w-sand/60 [&_pre]:px-2.5 [&_pre]:py-2 [&_pre]:font-mono [&_pre]:text-w-xs [&_pre]:leading-relaxed [&_pre]:text-w-strong",
  "[&_pre_code]:animate-none [&_pre_code]:bg-transparent [&_pre_code]:p-0 [&_pre_code]:text-inherit",
  "[&_a]:animate-w-md-mark [&_a]:cursor-text [&_a]:rounded-[0.1875rem] [&_a]:text-w-link [&_a]:underline [&_a]:decoration-w-teal/50",
  "[&_hr]:my-2 [&_hr]:origin-left [&_hr]:animate-w-grow-x [&_hr]:border-dashed [&_hr]:border-w-line2",
  "[&_.composer-mention]:animate-[w-md-pill_150ms_cubic-bezier(0.22,1,0.36,1)_both] [&_.composer-mention]:rounded-md [&_.composer-mention]:bg-w-teal/15 [&_.composer-mention]:px-0.5 [&_.composer-mention]:font-medium [&_.composer-mention]:text-w-link [&_.composer-mention]:transition-colors [&_.composer-mention]:duration-150",
  "[&_.composer-broadcast]:animate-[w-md-pill_150ms_cubic-bezier(0.22,1,0.36,1)_both] [&_.composer-broadcast]:rounded-md [&_.composer-broadcast]:bg-w-gold/25 [&_.composer-broadcast]:px-0.5 [&_.composer-broadcast]:font-semibold [&_.composer-broadcast]:text-w-warn [&_.composer-broadcast]:transition-colors [&_.composer-broadcast]:duration-150",
  "[&_.composer-channel]:animate-[w-md-pill_150ms_cubic-bezier(0.22,1,0.36,1)_both] [&_.composer-channel]:rounded-md [&_.composer-channel]:bg-w-sand [&_.composer-channel]:px-0.5 [&_.composer-channel]:font-medium [&_.composer-channel]:text-w-warn [&_.composer-channel]:transition-colors [&_.composer-channel]:duration-150",
  "[&_.composer-provisional]:text-w-quiet",
  "motion-reduce:[&_h1]:animate-none motion-reduce:[&_h2]:animate-none motion-reduce:[&_h3]:animate-none motion-reduce:[&_li]:animate-none motion-reduce:[&_blockquote]:animate-none motion-reduce:[&_pre]:animate-none motion-reduce:[&_hr]:animate-none motion-reduce:[&_strong]:animate-none motion-reduce:[&_em]:animate-none motion-reduce:[&_s]:animate-none motion-reduce:[&_code]:animate-none motion-reduce:[&_a]:animate-none motion-reduce:[&_.composer-mention]:animate-none motion-reduce:[&_.composer-broadcast]:animate-none motion-reduce:[&_.composer-channel]:animate-none",
  "[&_.ProseMirror>p.is-empty:only-child]:relative [&_.ProseMirror>p.is-empty:only-child::before]:pointer-events-none [&_.ProseMirror>p.is-empty:only-child::before]:absolute [&_.ProseMirror>p.is-empty:only-child::before]:inset-x-0 [&_.ProseMirror>p.is-empty:only-child::before]:top-0 [&_.ProseMirror>p.is-empty:only-child::before]:select-none [&_.ProseMirror>p.is-empty:only-child::before]:truncate [&_.ProseMirror>p.is-empty:only-child::before]:font-normal [&_.ProseMirror>p.is-empty:only-child::before]:text-w-muted [&_.ProseMirror>p.is-empty:only-child::before]:content-[attr(data-placeholder)]",
);

export interface ComposerDictationHandle {
  begin: () => void;
  update: (firm: string, provisional: string) => void;
  finish: (text: string, failed: boolean) => void;
  cancel: () => void;
  focus: (options?: FocusOptions) => void;
  submitForm: () => void;
  triggerMention: (trigger?: "@" | "#") => void;
}

type DictationSession = {
  from: number;
  to: number;
  original: Slice;
  beforeChar: string;
  afterChar: string;
};

export const ComposerEditor = forwardRef<
  ComposerDictationHandle,
  {
    value: string;
    onChange: (value: string) => void;
    readOnly?: boolean;
    placeholder?: string;
    ariaLabel?: string;
    className?: string;
    inputRef?: RefObject<HTMLElement | null>;
    onKey?: (e: ReactKeyboardEvent<HTMLElement>) => boolean;
    onRawKey?: (e: KeyboardEvent) => boolean;
    onSubmit?: () => void;
    onEscape?: () => void;
    mentionSets?: MentionSets;
    onMentionQuery?: (range: MentionRange | null) => void;
    autoFocus?: boolean;
  }
>(function ComposerEditor(
  {
    value,
    onChange,
    readOnly = false,
    placeholder = "",
    ariaLabel = "Message",
    className,
    inputRef,
    onKey,
    onRawKey,
    onSubmit,
    onEscape,
    mentionSets,
    onMentionQuery,
    autoFocus = false,
  },
  ref,
) {
  const hostRef = useRef<HTMLDivElement>(null);
  const channelNames = useChannelNames();
  const mergedSets = useMemo<MentionSets>(
    () =>
      mentionSets ?? {
        people: new Set(),
        broadcasts: new Set(["here", "channel"]),
        channels: new Set(channelNames.keys()),
      },
    [mentionSets, channelNames],
  );
  const setsRef = useRef(mergedSets);
  setsRef.current = mergedSets;
  const placeholderRef = useRef(placeholder);
  placeholderRef.current = placeholder;
  const changeRef = useRef(onChange);
  changeRef.current = onChange;
  const onKeyRef = useRef(onKey);
  onKeyRef.current = onKey;
  const onRawKeyRef = useRef(onRawKey);
  onRawKeyRef.current = onRawKey;
  const submitRef = useRef(onSubmit);
  submitRef.current = onSubmit;
  const escapeRef = useRef(onEscape);
  escapeRef.current = onEscape;
  const queryRef = useRef(onMentionQuery);
  queryRef.current = onMentionQuery;
  const readOnlyRef = useRef(readOnly);
  readOnlyRef.current = readOnly;
  const lastRef = useRef(value);
  const dictationRef = useRef<DictationSession | null>(null);
  const [linking, setLinking] = useState<string | null>(null);

  const extensions = useMemo(() => createExtensions(placeholderRef, setsRef), []);

  const editor = useEditor({
    immediatelyRender: false,
    editable: !readOnly,
    extensions,
    content: value,
    autofocus: autoFocus ? "end" : false,
    editorProps: {
      attributes: {
        spellcheck: "true",
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": ariaLabel,
        "data-find-skip": "true",
      },
      handlePaste: (_view, event) => {
        const data = event.clipboardData;
        const hasFiles = !!data && (data.files.length > 0 || Array.from(data.items ?? []).some((i) => i.kind === "file"));
        if (hasFiles && !data.getData("text/plain")) {
          return true;
        }
        return false;
      },
      handleKeyDown: (view, event) => {
        if (onRawKeyRef.current?.(event)) return true;
        if (onKeyRef.current?.(syntheticKeyEvent(event))) return true;
        const mod = event.metaKey || event.ctrlKey;
        if (mod && event.key.toLowerCase() === "k" && !view.state.selection.empty) {
          event.preventDefault();
          event.stopPropagation();
          setLinking((editorRef.current?.getAttributes("link").href as string | undefined) ?? "");
          return true;
        }
        if (event.key === "Escape" && !event.isComposing && escapeRef.current) {
          takeEscape(event);
          event.preventDefault();
          event.stopPropagation();
          escapeRef.current();
          return true;
        }
        if (event.key !== "Enter" || event.isComposing) return false;
        const ed = editorRef.current;
        if (!ed) return false;
        const sendShortcut = isMac()
          ? event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey
          : event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey;
        if (sendShortcut) {
          event.preventDefault();
          submitRef.current?.();
          return true;
        }
        const newlineShortcut = event.shiftKey || event.altKey || (isMac() && event.ctrlKey);
        if (newlineShortcut) {
          event.preventDefault();
          if (ed.isActive("codeBlock")) return ed.commands.insertContent("\n");
          if (ed.isActive("listItem")) return ed.commands.setHardBreak();
          return ed.commands.splitBlock();
        }
        if (readOnlyRef.current) {
          event.preventDefault();
          submitRef.current?.();
          return true;
        }
        const { $from, empty } = view.state.selection;
        if (empty && !ed.isActive("codeBlock")) {
          const before = $from.parent.textBetween(0, $from.parentOffset, undefined, "\ufffc");
          const fence = codeFenceCommand(before);
          if (fence) {
            event.preventDefault();
            return ed
              .chain()
              .deleteRange({ from: $from.pos - before.length, to: $from.pos })
              .setCodeBlock(fence.language ? { language: fence.language } : undefined)
              .run();
          }
        }
        if (empty && ed.isActive("codeBlock")) {
          const text = $from.parent.textContent;
          const atEnd = $from.parentOffset === $from.parent.content.size;
          const lastNl = text.lastIndexOf("\n");
          const currentLine = lastNl >= 0 ? text.slice(lastNl + 1) : text;
          if (atEnd && closingCodeFence(currentLine)) {
            event.preventDefault();
            const delFrom = $from.pos - currentLine.length - (lastNl >= 0 ? 1 : 0);
            return ed
              .chain()
              .command(({ tr }) => {
                tr.delete(delFrom, $from.pos);
                return true;
              })
              .exitCode()
              .run();
          }
          return false;
        }
        if (ed.isActive("listItem")) return false;
        event.preventDefault();
        submitRef.current?.();
        return true;
      },
    },
    onUpdate: ({ editor: ed }) => {
      const md = markdownOf(ed);
      if (md !== lastRef.current) {
        lastRef.current = md;
        changeRef.current(md);
      }
      queryRef.current?.(currentMentionRange(ed));
    },
    onSelectionUpdate: ({ editor: ed }) => {
      if (ed.state.selection.empty) setLinking(null);
      queryRef.current?.(currentMentionRange(ed));
    },
    onFocus: ({ editor: ed }) => {
      queryRef.current?.(currentMentionRange(ed));
    },
    onBlur: ({ editor: ed }) => {
      window.setTimeout(() => {
        queryRef.current?.(null);
        if (ed.isDestroyed || ed.view.hasFocus()) return;
        ed.view.dispatch(ed.state.tr.setMeta(MENTION_KEY, true).setMeta(MENTION_HYDRATE, true));
        const sel = window.getSelection();
        if (sel && sel.anchorNode && ed.view.dom.contains(sel.anchorNode)) {
          sel.removeAllRanges();
        }
      }, 120);
    },
  });

  const editorRef = useRef<Editor | null>(null);
  editorRef.current = editor;

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    const dom = editor.view.dom;
    if (inputRef) inputRef.current = dom;
    registerMentionTarget(dom, (from, to, item) => {
      const ed = editorRef.current;
      if (!ed || ed.isDestroyed) return;
      const docSize = ed.state.doc.content.size;
      const clampedTo = Math.min(to, docSize);
      const after = ed.state.doc.textBetween(clampedTo, Math.min(clampedTo + 1, docSize), undefined, "\ufffc");
      const replaceTo = after === " " ? clampedTo + 1 : clampedTo;
      ed.chain()
        .focus()
        .insertContentAt({ from, to: replaceTo }, [
          {
            type: "composerMention",
            attrs: { handle: item.handle, label: item.label, kind: item.kind },
          },
          { type: "text", text: " " },
        ])
        .run();
    });
    return () => {
      if (inputRef && inputRef.current === dom) inputRef.current = null;
    };
  }, [editor, inputRef]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(MENTION_KEY, true).setMeta(MENTION_HYDRATE, true));
  }, [editor]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.setEditable(!readOnly);
  }, [editor, readOnly]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(MENTION_KEY, true));
  }, [editor, mergedSets]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta("placeholder", true));
  }, [editor, placeholder]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    if (value === lastRef.current) return;
    lastRef.current = value;
    dictationRef.current = null;
    editor.commands.setContent(value, { emitUpdate: false });
    editor.view.dispatch(editor.state.tr.setMeta(MENTION_KEY, true).setMeta(MENTION_HYDRATE, true));
    if (value && editor.view.hasFocus()) {
      editor.commands.setTextSelection(editor.state.doc.content.size);
    }
    queryRef.current?.(null);
  }, [editor, value]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dom.setAttribute("aria-label", ariaLabel);
  }, [editor, ariaLabel]);

  const submitForm = useCallback(() => {
    hostRef.current?.closest("form")?.requestSubmit();
  }, []);

  const applyDictation = useCallback((firm: string, provisional: string, final: boolean) => {
    const ed = editorRef.current;
    const session = dictationRef.current;
    if (!ed || ed.isDestroyed || !session) return;
    const spoken = joinWords(firm, provisional);
    const lead = session.beforeChar && spoken && !/\s$/.test(session.beforeChar) ? " " : "";
    const trail = session.afterChar && spoken && !HUGS_LEFT.test(session.afterChar) ? " " : "";
    const text = `${lead}${spoken}${trail}`;
    const tr = ed.state.tr;
    tr.replaceWith(session.from, session.to, text ? ed.state.schema.text(text) : []);
    const nextTo = session.from + text.length;
    session.to = nextTo;
    if (!final && provisional) {
      const spokenEnd = session.from + lead.length + spoken.length;
      const provFrom = Math.max(session.from + lead.length, spokenEnd - provisional.length);
      tr.setMeta(PROVISIONAL_KEY, { from: provFrom, to: spokenEnd });
    } else {
      tr.setMeta(PROVISIONAL_KEY, null);
    }
    ed.view.dispatch(tr);
    if (!final) {
      const box = hostRef.current;
      if (box && !session.afterChar) box.scrollTop = box.scrollHeight;
    }
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      begin: () => {
        const ed = editorRef.current;
        if (!ed || ed.isDestroyed) return;
        const focused = ed.view.hasFocus();
        const docSize = ed.state.doc.content.size;
        const endPos = Math.max(1, docSize - 1);
        const from = focused ? ed.state.selection.from : endPos;
        const to = focused ? ed.state.selection.to : endPos;
        const beforeChar = ed.state.doc.textBetween(Math.max(0, from - 1), from, "\n", "\ufffc");
        const afterChar = ed.state.doc.textBetween(to, Math.min(docSize, to + 1), "\n", "\ufffc");
        dictationRef.current = {
          from,
          to,
          original: ed.state.doc.slice(from, to),
          beforeChar,
          afterChar,
        };
      },
      update: (firm: string, provisional: string) => {
        applyDictation(firm, provisional, false);
      },
      finish: (text: string, failed: boolean) => {
        const ed = editorRef.current;
        const session = dictationRef.current;
        dictationRef.current = null;
        if (!ed || ed.isDestroyed || !session) return;
        if (failed || !text) {
          const tr = ed.state.tr.replace(session.from, session.to, session.original).setMeta(PROVISIONAL_KEY, null);
          ed.view.dispatch(tr);
          return;
        }
        const lead = session.beforeChar && !/\s$/.test(session.beforeChar) ? " " : "";
        const trail = session.afterChar && !HUGS_LEFT.test(session.afterChar) ? " " : "";
        const full = `${lead}${text}${trail}`;
        const tr = ed.state.tr
          .replaceWith(session.from, session.to, ed.state.schema.text(full))
          .setMeta(PROVISIONAL_KEY, null);
        ed.view.dispatch(tr);
        ed.commands.setTextSelection(session.from + lead.length + text.length);
      },
      cancel: () => {
        const ed = editorRef.current;
        const session = dictationRef.current;
        dictationRef.current = null;
        if (!ed || ed.isDestroyed || !session) return;
        const tr = ed.state.tr.replace(session.from, session.to, session.original).setMeta(PROVISIONAL_KEY, null);
        ed.view.dispatch(tr);
      },
      focus: (options?: FocusOptions) => {
        editorRef.current?.view.dom.focus(options);
      },
      submitForm,
      triggerMention: (trigger = "@") => {
        const ed = editorRef.current;
        if (!ed || ed.isDestroyed || !ed.isEditable) return;
        const { from } = ed.state.selection;
        const $from = ed.state.selection.$from;
        const before = $from.parent.textBetween(0, $from.parentOffset, undefined, "\ufffc");
        const action = mentionTriggerAction(before, trigger);
        if (action.kind === "remove") {
          ed.chain().focus().deleteRange({ from: Math.max(0, from - action.count), to: from }).run();
        } else if (action.kind === "insert") {
          ed.chain().focus().insertContent(action.text).run();
        } else {
          ed.commands.focus();
        }
      },
    }),
    [applyDictation, submitForm],
  );

  const applyLink = useCallback(
    (href: string) => {
      const ed = editorRef.current;
      if (!ed) return;
      const url = href.trim();
      if (!url) ed.chain().focus().extendMarkRange("link").unsetLink().run();
      else {
        const safe = /^[a-z][a-z0-9+.-]*:|^[/#]/i.test(url) ? url : `https://${url}`;
        ed.chain().focus().extendMarkRange("link").setLink({ href: safe }).run();
      }
      setLinking(null);
    },
    [],
  );

  return (
    <div ref={hostRef} className={cn(COMPOSER_STYLES, className)}>
      {editor && (
        <BubbleMenu
          editor={editor}
          appendTo={() => document.body}
          options={{ strategy: "fixed", placement: "top", offset: 8, flip: true, shift: { padding: 8 }, inline: true }}
          shouldShow={({ editor: ed, state }) => linking !== null && !state.selection.empty && ed.isEditable && !ed.isActive("codeBlock")}
          className={cn(MENU, "z-50 flex max-w-[calc(100vw-1rem)] origin-bottom items-center gap-1 p-1 shadow-[0_3px_0_rgb(var(--w-ink)),0_12px_28px_-12px_rgb(0_0_0/0.45)] animate-w-menu-in motion-reduce:animate-none!")}
        >
          <input
            autoFocus
            value={linking ?? ""}
            onChange={(e) => setLinking(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
                applyLink(linking ?? "");
              } else if (e.key === "Escape") {
                takeEscape(e);
                e.stopPropagation();
                setLinking(null);
                editor.commands.focus();
              }
            }}
            placeholder="Paste a link, Enter to apply"
            aria-label="Link address"
            className="h-7 w-[min(14rem,calc(100vw-2.5rem))] max-w-full rounded-md bg-w-field px-2 text-w-sm outline-hidden ring-1 ring-inset ring-w-line transition-shadow focus:ring-w-ink"
          />
        </BubbleMenu>
      )}
      <EditorContent editor={editor} />
    </div>
  );
});
