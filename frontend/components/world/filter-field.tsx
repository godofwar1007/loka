"use client";

import { useEffect, useRef } from "react";
import { AnimatePresence, motion } from "motion/react";
import { MagnifyingGlass, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { COARSE_HIDE, Keycap } from "./keycap";
import { EASE_SMOOTH } from "./motion";
import { FIELD, FIELD_FOCUS_WITHIN } from "./styles";

function isVisibleInput(el: HTMLInputElement | null): el is HTMLInputElement {
  if (!el || el.disabled) return false;
  if (el.offsetParent === null) return false;
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return Boolean(target.closest(".cm-editor, .xterm, [contenteditable='true']"));
}

function shouldOwnSlashShortcut(el: HTMLInputElement): boolean {
  if (!isVisibleInput(el)) return false;
  const openModal = document.querySelector('[aria-modal="true"]');
  if (openModal && !openModal.contains(el)) return false;
  const candidates = [...document.querySelectorAll<HTMLInputElement>("input[data-slash-filter]")].filter((node) => {
    if (!isVisibleInput(node)) return false;
    if (openModal) return openModal.contains(node);
    return !node.closest('[aria-modal="true"]');
  });
  if (candidates.length <= 1) return candidates[0] === el;
  const focusedPane = candidates.find((node) => node.closest('[data-pane-focused="true"]'));
  if (focusedPane) return focusedPane === el;
  return candidates[0] === el;
}

export function FilterField({
  value,
  onChange,
  placeholder,
  className,
  onEnter,
  onArrowDown,
  onArrowUp,
  findTarget,
  shortcut = true,
  inputRef,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  className?: string;
  onEnter?: () => void;
  onArrowDown?: () => void;
  onArrowUp?: () => void;
  findTarget?: boolean;
  shortcut?: boolean;
  inputRef?: React.RefObject<HTMLInputElement | null>;
}) {
  const localRef = useRef<HTMLInputElement | null>(null);
  const ref = inputRef ?? localRef;

  useEffect(() => {
    if (!shortcut) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (isEditableTarget(e.target)) return;
      const el = ref.current;
      if (!el || !shouldOwnSlashShortcut(el)) return;
      e.preventDefault();
      el.focus();
      el.select();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [shortcut, ref]);

  return (
    <label
      className={cn(
        "group/filter flex h-8 translate-y-px cursor-text items-center gap-2 px-2.5 transition-[border-color,box-shadow,background-color] duration-200 ease-w-out motion-reduce:transition-none touch:h-10",
        FIELD,
        FIELD_FOCUS_WITHIN,
        value && "border-w-teal/65 bg-w-paper",
        className,
      )}
    >
      <MagnifyingGlass
        size={14}
        weight="bold"
        className={cn(
          "shrink-0 transition-[color,transform] duration-150 ease-w-out group-focus-within/filter:scale-105 group-focus-within/filter:text-w-link motion-reduce:transform-none",
          value ? "text-w-link" : "text-w-muted",
        )}
      />
      <input
        ref={ref}
        type="text"
        data-find-input={findTarget || undefined}
        data-slash-filter={shortcut || undefined}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && value) {
            e.preventDefault();
            e.stopPropagation();
            e.nativeEvent.stopImmediatePropagation();
            onChange("");
          } else if (e.key === "Escape") {
            e.currentTarget.blur();
          } else if (e.key === "Enter" && onEnter && !e.nativeEvent.isComposing) {
            e.preventDefault();
            onEnter();
          } else if (e.key === "ArrowDown" && onArrowDown) {
            e.preventDefault();
            onArrowDown();
          } else if (e.key === "ArrowUp" && onArrowUp) {
            e.preventDefault();
            onArrowUp();
          }
        }}
        placeholder={placeholder}
        aria-label={placeholder}
        className="min-w-0 flex-1 bg-transparent text-w-sm text-w-text outline-hidden placeholder:text-w-faint"
      />
      <AnimatePresence mode="popLayout" initial={false}>
        {value ? (
          <motion.button
            key="clear"
            type="button"
            initial={{ opacity: 0, scale: 0.78 }}
            animate={{ opacity: 1, scale: 1, transition: { duration: 0.14, ease: EASE_SMOOTH } }}
            exit={{ opacity: 0, scale: 0.78, transition: { duration: 0.1, ease: EASE_SMOOTH } }}
            onClick={() => {
              onChange("");
              ref.current?.focus();
            }}
            aria-label="Clear filter"
            className="-mr-1 grid size-5 shrink-0 place-items-center rounded-sm text-w-muted transition-colors duration-150 hover:bg-w-sand hover:text-w-strong active:scale-90"
          >
            <X size={12} weight="bold" />
          </motion.button>
        ) : (
          shortcut && (
            <motion.span
              key="shortcut"
              initial={{ opacity: 0, scale: 0.86 }}
              animate={{ opacity: 1, scale: 1, transition: { duration: 0.14, ease: EASE_SMOOTH } }}
              exit={{ opacity: 0, scale: 0.86, transition: { duration: 0.1, ease: EASE_SMOOTH } }}
              className="inline-flex shrink-0"
            >
              <Keycap size="sm" className={cn(COARSE_HIDE, "-mr-0.5 -translate-y-px transition-opacity duration-150 group-focus-within/filter:opacity-0")}>/</Keycap>
            </motion.span>
          )
        )}
      </AnimatePresence>
    </label>
  );
}
