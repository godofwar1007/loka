"use client";

import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type InputHTMLAttributes, type ReactNode, type Ref, type TextareaHTMLAttributes } from "react";
import { AnimatePresence, LayoutGroup, motion, useAnimate, useReducedMotion, type Transition } from "motion/react";
import * as SelectPrimitive from "@radix-ui/react-select";
import { CaretRight, CaretUpDown, Check, Trash } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { CHUNKY, BTN_DANGER, BTN_DANGER_SM, FIELD, FIELD_FOCUS, FOCUS, MENU, SEGMENT, SEGMENT_ITEM, SEGMENT_OFF } from "./styles";
import { Shimmer } from "./shimmer";
import { COLLAPSIBLE_CLOSE, COLLAPSIBLE_OPEN, EASE_COLLAPSIBLE, SEGMENT_SPRING } from "./motion";
import Glide from "./glide";
import { SearchPicker, type SearchPickerGroup } from "./search-picker";

export { MENU } from "./styles";

const CHECK_FILL = {
  teal: "checked:border-w-teal checked:bg-w-teal",
  alert: "checked:border-w-alert checked:bg-w-alert",
  danger: "checked:border-w-danger checked:bg-w-danger",
};

export function Checkbox({
  tone = "teal",
  size = "md",
  className,
  ref,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "size"> & { tone?: keyof typeof CHECK_FILL; size?: "sm" | "md"; ref?: Ref<HTMLInputElement> }) {
  return (
    <span className={cn("relative inline-grid shrink-0 place-items-center *:col-start-1 *:row-start-1", size === "sm" ? "size-3.5" : "size-4", className)}>
      <input
        ref={ref}
        type="checkbox"
        {...rest}
        className={cn(
          "peer m-0 size-full cursor-pointer appearance-none rounded-[0.3125rem] border-[1.5px] border-w-line2 bg-w-field shadow-[inset_0_1px_1px_rgb(var(--w-ink)/0.05)] transition-[background-color,border-color] duration-150 ease-w-out hover:border-w-faint disabled:cursor-not-allowed disabled:opacity-50 motion-reduce:transition-none",
          CHECK_FILL[tone],
          FOCUS,
        )}
      />
      <Check
        aria-hidden
        weight="bold"
        className={cn(
          "pointer-events-none scale-50 opacity-0 transition-[opacity,scale] duration-150 ease-w-out peer-checked:scale-100 peer-checked:opacity-100 motion-reduce:transition-none",
          size === "sm" ? "size-2.5" : "size-3",
          tone === "teal" ? "text-w-strong" : "text-w-paper",
        )}
      />
    </span>
  );
}

export function Slider({
  value,
  min = 0,
  max = 100,
  step = 1,
  onChange,
  className,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "value" | "onChange" | "min" | "max" | "step"> & {
  value: number;
  min?: number;
  max?: number;
  step?: number;
  onChange: (value: number) => void;
}) {
  const pct = max > min ? Math.min(100, Math.max(0, ((value - min) / (max - min)) * 100)) : 0;
  return (
    <input
      type="range"
      {...rest}
      min={min}
      max={max}
      step={step}
      value={value}
      onChange={(e) => onChange(Number(e.target.value))}
      style={{ "--fill": `${pct}%` } as React.CSSProperties}
      className={cn(
        "h-4 min-w-0 cursor-pointer appearance-none bg-transparent outline-hidden disabled:cursor-not-allowed disabled:opacity-50",
        "[&::-webkit-slider-runnable-track]:h-1.5 [&::-webkit-slider-runnable-track]:rounded-sm [&::-webkit-slider-runnable-track]:bg-[linear-gradient(to_right,rgb(var(--w-teal))_var(--fill),rgb(var(--w-line2))_var(--fill))]",
        "[&::-moz-range-track]:h-1.5 [&::-moz-range-track]:rounded-sm [&::-moz-range-track]:bg-w-line2 [&::-moz-range-progress]:h-1.5 [&::-moz-range-progress]:rounded-sm [&::-moz-range-progress]:bg-w-teal",
        "[&::-webkit-slider-thumb]:-mt-1.25 [&::-webkit-slider-thumb]:size-4 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-[0.3125rem] [&::-webkit-slider-thumb]:border-2 [&::-webkit-slider-thumb]:border-w-ink [&::-webkit-slider-thumb]:bg-w-paper [&::-webkit-slider-thumb]:shadow-[0_2px_0_rgb(var(--w-ink))] [&::-webkit-slider-thumb]:transition-transform [&::-webkit-slider-thumb]:duration-150 active:[&::-webkit-slider-thumb]:scale-110 focus-visible:[&::-webkit-slider-thumb]:shadow-[0_0_0_3px_rgb(var(--w-teal)/0.35)]",
        "[&::-moz-range-thumb]:size-3 [&::-moz-range-thumb]:rounded-[0.3125rem] [&::-moz-range-thumb]:border-2 [&::-moz-range-thumb]:border-w-ink [&::-moz-range-thumb]:bg-w-paper",
        className,
      )}
    />
  );
}

export function TextArea({
  minRows = 3,
  maxRows = 14,
  className,
  ref,
  onInput,
  ...rest
}: Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, "rows"> & { minRows?: number; maxRows?: number; ref?: Ref<HTMLTextAreaElement> }) {
  const own = useRef<HTMLTextAreaElement | null>(null);
  const fit = useCallback(() => {
    const el = own.current;
    if (!el) return;
    const style = getComputedStyle(el);
    const line = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.4 || 20;
    const chrome = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom) + parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth);
    const min = line * minRows + chrome;
    const max = line * maxRows + chrome;
    el.style.height = "auto";
    const full = el.scrollHeight + parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth);
    el.style.height = `${Math.min(max, Math.max(min, full))}px`;
    el.style.overflowY = full > max + 1 ? "auto" : "hidden";
  }, [minRows, maxRows]);
  useLayoutEffect(fit, [fit, rest.value]);
  useEffect(() => {
    const el = own.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let width = el.clientWidth;
    const ro = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fit();
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [fit]);
  const setRef = (el: HTMLTextAreaElement | null) => {
    own.current = el;
    if (typeof ref === "function") ref(el);
    else if (ref) ref.current = el;
  };
  return (
    <textarea
      ref={setRef}
      rows={minRows}
      onInput={(e) => {
        fit();
        onInput?.(e);
      }}
      {...rest}
      className={cn("resize-none", className)}
    />
  );
}

const TRIGGER =
  `group inline-flex min-w-0 items-center justify-between gap-2 px-2.5 text-left text-w-sm outline-hidden ${FIELD} ${FIELD_FOCUS} data-[state=open]:border-w-teal data-[state=open]:shadow-[0_0_0_3px_rgb(var(--w-teal)/0.2)] data-placeholder:text-w-faint disabled:pointer-events-none disabled:opacity-50`;
const CARET = "shrink-0 text-w-muted transition-transform duration-150 ease-w-out group-hover:text-w-text group-data-[state=open]:rotate-180 motion-reduce:transition-none";

function LokaChevron({ size = 12, className }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 12 12" fill="none" aria-hidden className={className}>
      <path d="M2.25 4.25L6 8L9.75 4.25" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
const CONTENT = `${MENU} max-h-[min(22rem,var(--radix-select-content-available-height))] min-w-(--radix-select-trigger-width) origin-(--radix-select-content-transform-origin)`;
export const MENU_ITEM =
  "relative flex cursor-pointer select-none items-center gap-2.5 rounded-md py-1.5 pl-8 pr-3 text-w-sm font-medium text-w-text2 outline-hidden data-disabled:pointer-events-none data-highlighted:bg-w-sand data-[selected=true]:bg-w-sand data-highlighted:text-w-strong data-[selected=true]:text-w-strong data-[state=checked]:font-semibold data-[state=checked]:text-w-strong data-disabled:opacity-40";
const ITEM = `${MENU_ITEM} data-highlighted:bg-transparent data-[selected=true]:bg-transparent`;
const PILL = "rounded-lg bg-w-sand";

export interface Option {
  value: string;
  label: string;
  hint?: string;
  icon?: ReactNode;
}

export function WSelect({
  value,
  onChange,
  options,
  placeholder,
  className,
  contentClassName,
  size = "md",
  ariaLabel,
  disabled,
  icon,
}: {
  value: string;
  onChange: (value: string) => void;
  options: Option[];
  placeholder?: string;
  className?: string;
  contentClassName?: string;
  size?: "sm" | "md";
  ariaLabel?: string;
  disabled?: boolean;
  icon?: ReactNode;
}) {
  const sentinel = "__none__";
  return (
    <SelectPrimitive.Root disabled={disabled} value={value === "" ? (options.some((o) => o.value === "") ? sentinel : "") : value} onValueChange={(v) => onChange(v === sentinel ? "" : v)}>
      <SelectPrimitive.Trigger disabled={disabled} aria-label={ariaLabel} className={cn(TRIGGER, size === "sm" ? "h-7 px-2 text-w-xs touch:h-9" : "h-8 touch:h-10", className)}>
        <span className={cn("flex min-w-0 items-center", size === "sm" ? "gap-1.5" : "gap-2")}>
          {icon && <span aria-hidden className="grid shrink-0 place-items-center text-w-muted">{icon}</span>}
          <span className="flex min-w-0 items-center truncate leading-none">
            <SelectPrimitive.Value placeholder={placeholder} />
          </span>
        </span>
        <SelectPrimitive.Icon asChild>
          <LokaChevron size={size === "sm" ? 10 : 11} className={CARET} />
        </SelectPrimitive.Icon>
      </SelectPrimitive.Trigger>
      <SelectPrimitive.Portal>
        <SelectPrimitive.Content position="popper" sideOffset={6} className={cn(CONTENT, contentClassName)}>
          <SelectPrimitive.Viewport className="relative">
            <Glide target="[data-highlighted]" className={PILL} />
            {options.map((o) => (
              <SelectPrimitive.Item key={o.value || sentinel} value={o.value || sentinel} className={ITEM}>
                <SelectPrimitive.ItemIndicator className="absolute left-2.5 inline-flex">
                  <Check size={14} weight="bold" className="text-w-link" />
                </SelectPrimitive.ItemIndicator>
                <SelectPrimitive.ItemText>
                  {o.icon ? (
                    <span className="inline-flex items-center gap-1.5 leading-none">
                      <span aria-hidden className="grid shrink-0 place-items-center">{o.icon}</span>
                      <span>{o.label}</span>
                    </span>
                  ) : (
                    o.label
                  )}
                </SelectPrimitive.ItemText>
                {o.hint && <span className="ml-auto pl-3 text-w-xs text-w-muted">{o.hint}</span>}
              </SelectPrimitive.Item>
            ))}
          </SelectPrimitive.Viewport>
        </SelectPrimitive.Content>
      </SelectPrimitive.Portal>
    </SelectPrimitive.Root>
  );
}

export function WCombobox({
  value,
  onChange,
  options,
  placeholder,
  className,
  allowCustom = true,
  ariaLabel,
  placeholderIsValue = false,
}: {
  value: string;
  onChange: (value: string) => void;
  options: Option[];
  placeholder?: string;
  className?: string;
  allowCustom?: boolean;
  ariaLabel?: string;
  placeholderIsValue?: boolean;
}) {
  const current = options.find((o) => o.value === value);
  const groups: SearchPickerGroup[] = [{
    value: "options",
    items: options.map((option) => ({
      value: option.value,
      title: option.label,
      hint: option.hint,
      search: option.value,
      icon: option.icon ? <span aria-hidden className="grid shrink-0 place-items-center">{option.icon}</span> : undefined,
    })),
  }];
  return (
    <SearchPicker
      trigger={(
        <button type="button" aria-label={ariaLabel} className={cn(TRIGGER, "h-8 w-full", className)}>
          <span className={cn("truncate", !value && !placeholderIsValue && "text-w-faint")}>{current?.label ?? (value || placeholder)}</span>
          <CaretUpDown size={13} weight="bold" className="shrink-0 text-w-muted" />
        </button>
      )}
      groups={groups}
      currentValue={value}
      onSelect={onChange}
      ariaLabel={ariaLabel ?? "Choose an option"}
      searchLabel={allowCustom ? "Search or type any name" : "Search"}
      emptyMessage={allowCustom ? "Type a name to use it." : "Nothing is available."}
      noMatchesMessage={allowCustom ? "Type a name to use it." : "Nothing matches."}
      align="start"
      width="trigger"
      filterMode="fuzzy"
      allowCustom={allowCustom}
    />
  );
}

export function ConfirmDelete({ label, onConfirm, className, size = 13 }: { label: string; onConfirm: () => void; className?: string; size?: number }) {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const id = window.setTimeout(() => setArmed(false), 3000);
    return () => window.clearTimeout(id);
  }, [armed]);
  return (
    <button
      type="button"
      aria-label={armed ? `Click again to confirm: ${label}` : label}
      title={armed ? "Click again to confirm" : label}
      onClick={() => {
        if (!armed) return setArmed(true);
        setArmed(false);
        onConfirm();
      }}
      onBlur={() => setArmed(false)}
      className={cn(
        CHUNKY,
        "flex items-center gap-1 p-1 text-w-xs font-semibold",
        armed ? "bg-w-alert px-2 text-w-onalert" : "bg-w-card hover:bg-w-sand",
        className,
      )}
    >
      <Trash size={size} weight="bold" />
      {armed && "Delete?"}
    </button>
  );
}

export type SegmentOption<T extends string | number> = {
  value: T;
  label: ReactNode | ((on: boolean) => ReactNode);
  title?: string;
  ariaLabel?: string;
  disabled?: boolean;
  className?: string;
};

export function Segmented<T extends string | number>({
  value,
  onChange,
  options,
  ariaLabel,
  kind = "radio",
  disabled,
  className,
  itemClassName,
  knobClassName,
  offClassName = SEGMENT_OFF,
}: {
  value: T;
  onChange: (value: T) => void;
  options: readonly SegmentOption<T>[];
  ariaLabel: string;
  kind?: "radio" | "tab" | "toggle";
  disabled?: boolean;
  className?: string;
  itemClassName?: string;
  knobClassName?: string;
  offClassName?: string;
}) {
  const id = useId();
  return (
    <div role={kind === "tab" ? "tablist" : kind === "radio" ? "radiogroup" : "group"} aria-label={ariaLabel} className={cn(SEGMENT, className)}>
      <LayoutGroup id={id}>
        {options.map((option) => {
          const on = option.value === value;
          const state = kind === "tab" ? { "aria-selected": on } : kind === "radio" ? { "aria-checked": on } : { "aria-pressed": on };
          return (
            <button
              key={String(option.value)}
              type="button"
              role={kind === "toggle" ? undefined : kind}
              {...state}
              title={option.title}
              aria-label={option.ariaLabel}
              disabled={disabled || option.disabled}
              onClick={() => !on && onChange(option.value)}
              className={cn(SEGMENT_ITEM, "relative isolate disabled:opacity-50", on ? "text-w-oninvert" : offClassName, itemClassName, option.className)}
            >
              {on && <motion.span layoutId="knob" layoutDependency={value} transition={SEGMENT_SPRING} aria-hidden className={cn("absolute inset-0 -z-10 rounded-md bg-w-invert", knobClassName)} />}
              {typeof option.label === "function" ? option.label(on) : option.label}
            </button>
          );
        })}
      </LayoutGroup>
    </div>
  );
}

const COLLAPSIBLE_MASK =
  "linear-gradient(to bottom, black max(100% - 1rem, 200% - var(--loka-collapsible-content, 100%)), transparent)";

function CollapsiblePanel({
  className,
  contentClassName,
  transition = COLLAPSIBLE_OPEN,
  exitTransition = COLLAPSIBLE_CLOSE,
  children,
}: {
  className?: string;
  contentClassName?: string;
  transition?: Transition;
  exitTransition?: Transition;
  children: ReactNode;
}) {
  const reduced = useReducedMotion();
  const panelRef = useRef<HTMLDivElement>(null);

  const beginMask = () => {
    const el = panelRef.current;
    if (!el || reduced) return;
    el.style.setProperty("--loka-collapsible-content", `${el.scrollHeight}px`);
    el.style.overflow = "hidden";
    el.style.maskImage = COLLAPSIBLE_MASK;
    el.style.setProperty("-webkit-mask-image", COLLAPSIBLE_MASK);
  };

  const clearMask = () => {
    const el = panelRef.current;
    if (!el) return;
    el.style.maskImage = "";
    el.style.removeProperty("-webkit-mask-image");
  };

  return (
    <motion.div
      ref={panelRef}
      data-slot="collapsible-content"
      initial={{
        height: reduced ? "auto" : 0,
        opacity: 0,
        filter: "blur(2px)",
        overflow: "hidden",
      }}
      animate={{
        height: "auto",
        opacity: 1,
        filter: "blur(0px)",
        transition,
        transitionEnd: { overflow: "visible", filter: "none" },
      }}
      exit={{
        height: reduced ? "auto" : 0,
        opacity: 0,
        filter: "blur(2px)",
        overflow: "hidden",
        transition: exitTransition,
      }}
      onAnimationStart={beginMask}
      onAnimationComplete={clearMask}
      className={className}
    >
      <div className={cn("flow-root", contentClassName)}>{children}</div>
    </motion.div>
  );
}

export function CollapsibleContent({
  open,
  className,
  contentClassName,
  transition,
  exitTransition,
  children,
}: {
  open: boolean;
  className?: string;
  contentClassName?: string;
  transition?: Transition;
  exitTransition?: Transition;
  children: ReactNode;
}) {
  return (
    <AnimatePresence initial={false}>
      {open && (
        <CollapsiblePanel
          key="collapsible"
          className={className}
          contentClassName={contentClassName}
          transition={transition}
          exitTransition={exitTransition}
        >
          {children}
        </CollapsiblePanel>
      )}
    </AnimatePresence>
  );
}

export function CollapsibleSwap({
  activeKey,
  className,
  contentClassName,
  children,
}: {
  activeKey: string | number;
  className?: string;
  contentClassName?: string;
  children: ReactNode;
}) {
  const reduced = useReducedMotion();
  const [scope, animate] = useAnimate<HTMLDivElement>();
  const innerRef = useRef<HTMLDivElement>(null);
  const prevKeyRef = useRef(activeKey);
  const lastHeightRef = useRef<number | null>(null);
  const mountedRef = useRef(false);
  const animatingRef = useRef(false);

  useLayoutEffect(() => {
    const outer = scope.current;
    const inner = innerRef.current;
    if (!outer || !inner) return;
    if (prevKeyRef.current === activeKey) {
      lastHeightRef.current = inner.getBoundingClientRect().height;
      mountedRef.current = true;
      return;
    }
    const fromH = animatingRef.current
      ? outer.getBoundingClientRect().height
      : lastHeightRef.current ?? outer.getBoundingClientRect().height;
    prevKeyRef.current = activeKey;
    mountedRef.current = true;

    if (reduced) {
      outer.style.height = "";
      outer.style.overflow = "";
      lastHeightRef.current = inner.getBoundingClientRect().height;
      return;
    }

    const toH = inner.getBoundingClientRect().height;
    lastHeightRef.current = toH;
    if (Math.abs(toH - fromH) < 1) {
      outer.style.height = "";
      outer.style.overflow = "";
      return;
    }

    animatingRef.current = true;
    outer.style.overflow = "hidden";
    const controls = animate(
      outer,
      { height: [fromH, toH] },
      toH >= fromH ? COLLAPSIBLE_OPEN : COLLAPSIBLE_CLOSE,
    );
    let cancelled = false;
    void controls.then(() => {
      if (cancelled || !scope.current) return;
      animatingRef.current = false;
      scope.current.style.height = "";
      scope.current.style.overflow = "";
      if (innerRef.current) {
        lastHeightRef.current = innerRef.current.getBoundingClientRect().height;
      }
    });
    return () => {
      cancelled = true;
      controls.stop();
    };
  }, [activeKey, animate, reduced, scope]);

  useEffect(() => {
    const inner = innerRef.current;
    if (!inner || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      if (!animatingRef.current) {
        lastHeightRef.current = inner.getBoundingClientRect().height;
      }
    });
    ro.observe(inner);
    return () => ro.disconnect();
  }, []);

  return (
    <div ref={scope} className={cn("-m-1", className)}>
      <div ref={innerRef} className={cn("flow-root p-1", contentClassName)}>
        <motion.div
          key={String(activeKey)}
          initial={mountedRef.current && !reduced ? { opacity: 0, filter: "blur(2px)" } : false}
          animate={{ opacity: 1, filter: "blur(0px)" }}
          transition={{ duration: 0.2, ease: EASE_COLLAPSIBLE }}
        >
          {children}
        </motion.div>
      </div>
    </div>
  );
}

export function CollapsibleDisclosure({
  summary,
  defaultOpen = false,
  className,
  summaryClassName,
  contentClassName,
  caretSize = 11,
  showCaret = true,
  children,
}: {
  summary: ReactNode;
  defaultOpen?: boolean;
  className?: string;
  summaryClassName?: string;
  contentClassName?: string;
  caretSize?: number;
  showCaret?: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className={className}>
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        className={cn("group flex items-center gap-1.5 text-left", summaryClassName)}
      >
        {showCaret && (
          <CaretRight
            aria-hidden
            size={caretSize}
            weight="bold"
            className={cn("shrink-0 transition-transform duration-200 ease-w-out motion-reduce:transition-none", open && "rotate-90")}
          />
        )}
        <span className="min-w-0 flex-1">{summary}</span>
      </button>
      <CollapsibleContent open={open} contentClassName={contentClassName}>
        {children}
      </CollapsibleContent>
    </div>
  );
}

const BAR_TRACK = "relative overflow-hidden rounded-[0.1875rem] bg-w-line/75";
const BAR_FILL = "absolute inset-0 rounded-[inherit] transition-transform duration-500 ease-w-out motion-reduce:transition-none";
const BAR_STEPS_MAX = 12;

export function ProgressBar({
  value,
  max = 1,
  steps,
  label,
  valueText,
  size = "md",
  fill = "bg-w-teal",
  className,
}: {
  value: number;
  max?: number;
  steps?: number;
  label: string;
  valueText?: string;
  size?: "sm" | "md";
  fill?: string;
  className?: string;
}) {
  const ratio = max > 0 ? Math.min(1, Math.max(0, value / max)) : 0;
  const height = size === "sm" ? "h-1" : "h-1.5";
  const aria = {
    role: "progressbar" as const,
    "aria-label": label,
    "aria-valuemin": 0,
    "aria-valuemax": max,
    "aria-valuenow": Math.min(max, Math.max(0, value)),
    "aria-valuetext": valueText,
  };
  if (steps && steps > 1 && steps <= BAR_STEPS_MAX) {
    const filled = Math.round(ratio * steps);
    return (
      <div {...aria} className={cn("flex w-full gap-1", className)}>
        {Array.from({ length: steps }, (_, i) => (
          <span key={i} className={cn(BAR_TRACK, height, "flex-1")}>
            <span className={cn(BAR_FILL, fill)} style={{ transform: i < filled ? "translateX(0)" : "translateX(-101%)" }} />
          </span>
        ))}
      </div>
    );
  }
  return (
    <div {...aria} className={cn(BAR_TRACK, height, "w-full", className)}>
      <span className={cn(BAR_FILL, fill)} style={{ transform: `translateX(${(ratio - 1) * 100}%)` }} />
    </div>
  );
}

export function HoldToDeleteButton({
  onConfirm,
  label = "Hold to delete",
  holdingLabel = "Keep holding",
  busyLabel = "Deleting",
  busy = false,
  disabled = false,
  holdMs = 1500,
  size = "md",
  className,
}: {
  onConfirm: () => void;
  label?: string;
  holdingLabel?: string;
  busyLabel?: string;
  busy?: boolean;
  disabled?: boolean;
  holdMs?: number;
  size?: "sm" | "md";
  className?: string;
}) {
  const [holding, setHolding] = useState(false);
  const timerRef = useRef<number | null>(null);
  const firedRef = useRef(false);
  const blocked = disabled || busy;

  const cancel = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    setHolding(false);
  }, []);

  const start = useCallback(() => {
    if (blocked || timerRef.current !== null) return;
    firedRef.current = false;
    setHolding(true);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      firedRef.current = true;
      setHolding(false);
      onConfirm();
    }, holdMs);
  }, [blocked, holdMs, onConfirm]);

  useEffect(() => {
    if (blocked) cancel();
  }, [blocked, cancel]);

  useEffect(() => () => cancel(), [cancel]);

  const iconSize = size === "sm" ? 13 : 14;
  const text = busy ? <Shimmer>{busyLabel}</Shimmer> : holding ? holdingLabel : label;

  return (
    <button
      type="button"
      disabled={blocked}
      aria-busy={busy}
      aria-label={`${label}. Press and hold to confirm.`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture?.(e.pointerId);
        start();
      }}
      onPointerUp={cancel}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onKeyDown={(e) => {
        if ((e.key === " " || e.key === "Enter") && !e.repeat) {
          e.preventDefault();
          start();
        }
      }}
      onKeyUp={(e) => {
        if (e.key === " " || e.key === "Enter") {
          e.preventDefault();
          cancel();
        }
      }}
      onBlur={cancel}
      className={cn(
        size === "sm" ? BTN_DANGER_SM : BTN_DANGER,
        "relative overflow-hidden select-none touch-none",
        holding && "translate-y-0.5 shadow-[inset_0_1px_0_var(--w-lift-pressed-highlight)]",
        className,
      )}
    >
      <span className="relative z-1 inline-flex items-center gap-1.5">
        <Trash size={iconSize} weight="bold" aria-hidden />
        <span>{text}</span>
      </span>
      <span
        aria-hidden
        style={{
          clipPath: holding ? "inset(0 0% 0 0)" : "inset(0 100% 0 0)",
          transitionProperty: "clip-path",
          transitionDuration: holding ? `${holdMs}ms` : "180ms",
          transitionTimingFunction: holding ? "linear" : "cubic-bezier(0.22, 1, 0.36, 1)",
        }}
        className="pointer-events-none absolute inset-0 z-2 inline-flex items-center justify-center gap-1.5 bg-w-danger font-semibold text-w-paper motion-reduce:transition-none"
      >
        <Trash size={iconSize} weight="bold" />
        <span>{holdingLabel}</span>
      </span>
    </button>
  );
}
