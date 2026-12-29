"use client";

import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { useQuery } from "@tanstack/react-query";
import { ArrowCounterClockwise, ArrowRight, Brain, CaretDown, Check, Desktop, Lightning, Plug, Terminal, Warning } from "@phosphor-icons/react";
import { effortLabel, effortOptionsFor, effortsForModel } from "@/lib/effort";
import { takeEscape } from "@/lib/escape";
import { cliName, modelName, runtimeName } from "@/lib/model-names";
import { qk } from "@/lib/query-keys";
import { cn } from "@/lib/utils";
import { OPENCODE_DISABLED_NOTE, cliOptions, worldApi, type BackendModels, type RunnerView } from "@/lib/world";
import { ConnectionMark, deviceConnection } from "./connection-mark";
import { MENU_ITEM, WSelect } from "./controls";
import Glide from "./glide";
import { EASE_SMOOTH } from "./motion";
import { SearchPicker, type SearchPickerGroup } from "./search-picker";
import { requestSetup, useReadiness } from "./setup-hint";
import { Shimmer } from "./shimmer";
import { CHUNKY, FOCUS, MENU, PILL_NEUTRAL } from "./styles";

const EMPTY_BACKENDS: Record<string, BackendModels> = {};

export const CLI_EFFORTS: Record<string, readonly { value: string; label: string; short: string }[]> = {
  claude: effortOptionsFor(["low", "medium", "high", "xhigh", "max"]),
  codex: effortOptionsFor(["minimal", "low", "medium", "high", "xhigh"]),
  omp: effortOptionsFor(["minimal", "low", "medium", "high", "xhigh"]),
};

export function useAgentEfforts(
  agentId: string | null | undefined,
  cli: string,
  model: string | null | undefined,
  backends: Record<string, BackendModels> = EMPTY_BACKENDS,
) {
  const trimmedModel = (model ?? "").trim();
  const supportedCli = cli !== "cursor" && cli !== "opencode";
  const query = useQuery({
    queryKey: qk.agent.efforts(agentId ?? "", cli, trimmedModel),
    queryFn: () => worldApi.agentEfforts(agentId!, { cli, model: trimmedModel || undefined }),
    enabled: Boolean(agentId && cli && supportedCli),
    staleTime: 60_000,
  });
  const fallback = effortsForModel(cli, trimmedModel, backends);
  const levels = !supportedCli ? [] : (query.data?.levels ?? fallback);
  return {
    levels,
    loading: supportedCli && Boolean(agentId) && query.isPending,
  };
}

export function useBackendCatalog() {
  const query = useQuery({
    queryKey: qk.backends(),
    queryFn: () => worldApi.backends(),
    staleTime: 5 * 60_000,
  });
  return {
    backends: query.data ?? EMPTY_BACKENDS,
    loading: query.isPending,
    known: query.data !== undefined || query.isError,
  };
}

export function cliModelsFor(
  cli: string,
  backends: Record<string, BackendModels>,
  extra: readonly string[] = [],
): string[] {
  const builtin = cli === "claude" ? ["opus", "sonnet", "haiku"] : [];
  return Array.from(new Set([...extra, ...(backends[cli]?.models ?? []), ...builtin].filter(Boolean)));
}

const CLI_ACCENT: Record<string, string> = {
  claude: "text-w-alert",
  codex: "text-w-ok",
  cursor: "text-w-strong",
  omp: "text-w-warn",
  opencode: "text-w-link",
};

export function CliMark({
  cli,
  size = 14,
  className,
}: {
  cli: string | null | undefined;
  size?: number;
  className?: string;
}) {
  const id = (cli ?? "").toLowerCase();
  const tone = CLI_ACCENT[id] ?? "text-w-muted";
  const box = cn("inline-grid shrink-0 place-items-center", tone, className);
  if (id === "claude") {
    return (
      <span className={box} aria-hidden>
        <svg viewBox="0 0 24 24" width={size} height={size} fill="currentColor">
          <path d="m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z" />
        </svg>
      </span>
    );
  }
  if (id === "codex") {
    return (
      <span className={box} aria-hidden>
        <svg viewBox="0 0 24 24" width={size} height={size} fill="currentColor">
          <path fillRule="evenodd" clipRule="evenodd" d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z" />
        </svg>
      </span>
    );
  }
  if (id === "cursor") {
    return (
      <span className={box} aria-hidden>
        <svg viewBox="0 0 24 24" width={size} height={size} fill="currentColor">
          <path d="M11.503.131 1.891 5.678a.84.84 0 0 0-.42.726v11.188c0 .3.162.575.42.724l9.609 5.55a1 1 0 0 0 .998 0l9.61-5.55a.84.84 0 0 0 .42-.724V6.404a.84.84 0 0 0-.42-.726L12.497.131a1.01 1.01 0 0 0-.996 0M2.657 6.338h18.55c.263 0 .43.287.297.515L12.23 22.918c-.062.107-.229.064-.229-.06V12.335a.59.59 0 0 0-.295-.51l-9.11-5.257c-.109-.063-.064-.23.061-.23" />
        </svg>
      </span>
    );
  }
  if (id === "omp") {
    return (
      <span className={box} aria-hidden>
        <svg viewBox="0 0 64 64" width={size} height={size} fill="currentColor">
          <path d="M10 14h45v9h-9v33h-9V23h-9v22h-9V23h-9z" />
        </svg>
      </span>
    );
  }
  if (id === "opencode") {
    return (
      <span className={box} aria-hidden>
        <svg viewBox="0 0 24 24" width={size} height={size} fill="currentColor" fillRule="evenodd">
          <path d="M16 6H8v12h8V6zm4 16H4V2h16v20z" />
        </svg>
      </span>
    );
  }
  return (
    <span className={box} aria-hidden>
      <Terminal size={size} weight="bold" />
    </span>
  );
}

export function RuntimeBadge({
  cli,
  model,
  className,
}: {
  cli: string | null | undefined;
  model?: string | null;
  className?: string;
}) {
  const label = model ? runtimeName(cli, model) : cliName(cli);
  if (!label) return null;
  return (
    <span title={`Runs on ${label}`} className={cn(PILL_NEUTRAL, "min-w-0 max-w-52 gap-1.5", className)}>
      <CliMark cli={cli} size={11} />
      <span className="truncate">{label}</span>
    </span>
  );
}

export interface CliChoiceOption {
  value: string;
  label: string;
  hint?: string;
  status?: "ready" | "needs_setup" | "disabled";
}

const PICKER_TRIGGER =
  "group inline-flex min-w-0 items-center justify-between gap-2 border-2 border-w-ink bg-w-field text-left text-w-text outline-hidden transition-[background-color,box-shadow] duration-150 ease-w-press hover:bg-w-paper focus-visible:ring-2 focus-visible:ring-w-teal data-[state=open]:bg-w-paper data-[state=open]:ring-2 data-[state=open]:ring-w-teal/60 disabled:pointer-events-none disabled:opacity-50";
const PICKER_CARET =
  "shrink-0 text-w-muted transition-transform duration-200 ease-w-out group-data-[state=open]:rotate-180 motion-reduce:transition-none";
const PICKER_OPTION = `${MENU_ITEM} w-full text-left hover:bg-transparent touch:py-2.5`;

interface OptionMenuItem {
  value: string;
  label: string;
  hint?: string;
  hintTone?: "warn" | "danger" | "muted";
  disabled?: boolean;
  icon: ReactNode;
}

function OptionMenu({
  value,
  options,
  onChange,
  trigger,
  ariaLabel,
  align = "start",
  statusNote,
  footerAction,
  warningNote,
}: {
  value: string;
  options: OptionMenuItem[];
  onChange: (value: string) => void;
  trigger: ReactNode;
  ariaLabel: string;
  align?: "start" | "end";
  statusNote?: ReactNode;
  footerAction?: { label: string; onClick: () => void };
  warningNote?: string;
}) {
  const [open, setOpen] = useState(false);
  const selectedIndex = Math.max(0, options.findIndex((o) => o.value === value));
  const [activeIndex, setActiveIndex] = useState(selectedIndex);
  const listboxRef = useRef<HTMLDivElement>(null);

  const handleOpenChange = (next: boolean) => {
    setOpen(next);
    if (next) setActiveIndex(selectedIndex);
  };

  const choose = (item: OptionMenuItem) => {
    setOpen(false);
    onChange(item.value);
  };

  const onListboxKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (options.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((i) => (i + 1) % options.length);
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((i) => (i - 1 + options.length) % options.length);
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(options.length - 1);
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      const target = options[activeIndex];
      if (target) choose(target);
      return;
    }
    if (event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey) {
      const q = event.key.toLowerCase();
      const hit = options.findIndex((o, idx) => idx > activeIndex && o.label.toLowerCase().startsWith(q));
      const wrapHit = hit >= 0 ? hit : options.findIndex((o) => o.label.toLowerCase().startsWith(q));
      if (wrapHit >= 0) setActiveIndex(wrapHit);
    }
  };

  return (
    <PopoverPrimitive.Root open={open} onOpenChange={handleOpenChange}>
      <PopoverPrimitive.Trigger asChild>{trigger}</PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          align={align}
          sideOffset={6}
          collisionPadding={8}
          onKeyDown={(event) => {
            if (event.key === "Escape") event.stopPropagation();
          }}
          onEscapeKeyDown={(event) => {
            takeEscape(event);
            setOpen(false);
          }}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            listboxRef.current?.focus();
          }}
          className={cn(
            MENU,
            "w-[min(max(var(--radix-popover-trigger-width),16rem),calc(100vw-1rem),var(--radix-popover-content-available-width))]",
          )}
        >
          <div
            ref={listboxRef}
            role="listbox"
            tabIndex={0}
            aria-label={ariaLabel}
            onKeyDown={onListboxKeyDown}
            className="relative max-h-[min(22rem,calc(var(--radix-popover-content-available-height)-4rem))] overflow-y-auto overscroll-contain outline-hidden"
          >
            <Glide target='[role="option"][data-highlighted="true"]' className="rounded-lg bg-w-sand" />
            {options.map((option, idx) => {
              const selected = option.value === value;
              const highlighted = activeIndex === idx;
              return (
                <button
                  key={option.value || "__empty__"}
                  type="button"
                  role="option"
                  tabIndex={-1}
                  aria-selected={selected}
                  data-state={selected ? "checked" : "unchecked"}
                  data-highlighted={highlighted ? "true" : undefined}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onFocus={() => setActiveIndex(idx)}
                  onClick={() => choose(option)}
                  className={cn(PICKER_OPTION, option.disabled && "opacity-60")}
                >
                  {selected && (
                    <span className="absolute left-2.5 inline-flex">
                      <Check size={14} weight="bold" className="text-w-link" aria-hidden />
                    </span>
                  )}
                  <span className="grid shrink-0 place-items-center" aria-hidden>
                    {option.icon}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{option.label}</span>
                  {option.hint && (
                    <span
                      className={cn(
                        "ml-auto shrink-0 pl-2 text-w-2xs",
                        option.hintTone === "warn" ? "font-medium text-w-warn" : option.hintTone === "danger" ? "text-w-danger" : "text-w-muted",
                      )}
                    >
                      {option.hint}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
          {statusNote}
          {footerAction && (
            <div className="mt-1.5 border-t-2 border-dashed border-w-line2 pt-1.5">
              <button
                type="button"
                onClick={() => {
                  setOpen(false);
                  footerAction.onClick();
                }}
                className={cn(
                  "flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-w-xs font-medium text-w-link transition-colors hover:bg-w-sand touch:py-2.5",
                  FOCUS,
                  "focus-visible:ring-offset-0",
                )}
              >
                <span className="inline-flex min-w-0 items-center gap-2">
                  <Plug size={14} weight="bold" className="shrink-0" aria-hidden />
                  <span className="truncate">{footerAction.label}</span>
                </span>
                <ArrowRight size={12} weight="bold" className="shrink-0" aria-hidden />
              </button>
            </div>
          )}
          {warningNote && (
            <p className="mt-1 border-t-2 border-dashed border-w-line2 px-2.5 pt-1.5 text-w-2xs text-w-danger">{warningNote}</p>
          )}
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

function PickerSwap({ swapKey, className, children }: { swapKey: string; className?: string; children: ReactNode }) {
  const reduced = useReducedMotion();
  return (
    <span className={cn("relative inline-grid min-w-0 overflow-hidden align-middle", className)}>
      <AnimatePresence initial={false}>
        <motion.span
          key={swapKey}
          initial={reduced ? { opacity: 0 } : { opacity: 0, y: 4 }}
          animate={reduced ? { opacity: 1 } : { opacity: 1, y: 0 }}
          exit={reduced ? { opacity: 0 } : { opacity: 0, y: -4 }}
          transition={{ duration: 0.18, ease: EASE_SMOOTH }}
          className="col-start-1 row-start-1 flex min-w-0 items-center gap-1.5"
        >
          {children}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

export function CliPicker({
  value,
  onChange,
  options,
  size = "md",
  ariaLabel = "CLI",
  disabled,
  loading,
  currentCli,
  pendingCli,
  className,
  labelClassName,
}: {
  labelClassName?: string;
  value: string;
  onChange: (value: string) => void;
  options?: CliChoiceOption[];
  size?: "sm" | "md";
  ariaLabel?: string;
  disabled?: boolean;
  loading?: boolean;
  currentCli?: string;
  pendingCli?: string;
  className?: string;
}) {
  const readiness = useReadiness();
  const { backends, loading: catalogLoading } = useBackendCatalog();
  const isLoading = loading ?? catalogLoading;
  const readySet = new Set((readiness?.clis ?? []).map((c) => c.toLowerCase()));
  const clisFeature = readiness?.features.find((f) => f.key === "clis");
  const opencodeFeature = readiness?.features.find((f) => f.key === "opencode");

  const resolvedOptions: CliChoiceOption[] =
    options ??
    cliOptions("opencode" in backends, value).map((c) => {
      const disabledOpencode = c.value === "opencode" && (!("opencode" in backends) || opencodeFeature?.state === "unavailable");
      const notSignedIn =
        c.value !== "opencode" &&
        readiness !== null &&
        readiness.clis.length > 0 &&
        !readySet.has(c.value) &&
        !backends[c.value];
      const status: CliChoiceOption["status"] = disabledOpencode
        ? "disabled"
        : notSignedIn
          ? "needs_setup"
          : readySet.has(c.value) || backends[c.value]
            ? "ready"
            : undefined;
      return {
        value: c.value,
        label: c.label,
        hint:
          c.value === currentCli
            ? "now"
            : c.value === pendingCli
              ? "next"
              : disabledOpencode
                ? "disabled"
                : notSignedIn
                  ? "needs setup"
                  : undefined,
        status,
      };
    });

  const active = resolvedOptions.find((o) => o.value === value);
  const needsSetup = resolvedOptions.some((o) => o.status === "needs_setup") || clisFeature?.state === "needs_setup";
  const sm = size === "sm";

  return (
    <OptionMenu
      value={value}
      onChange={onChange}
      ariaLabel={ariaLabel}
      options={resolvedOptions.map((option) => ({
        value: option.value,
        label: option.label,
        hint: option.hint,
        hintTone: option.status === "needs_setup" ? "warn" : option.status === "disabled" ? "danger" : "muted",
        disabled: option.status === "disabled",
        icon: option.value ? <CliMark cli={option.value} size={15} /> : <Terminal size={15} weight="bold" className="text-w-muted" />,
      }))}
      statusNote={
        isLoading ? (
          <p className="mt-1 border-t-2 border-dashed border-w-line2 px-2.5 pt-1.5 text-w-2xs text-w-muted">
            <Shimmer>Checking installed CLIs</Shimmer>
          </p>
        ) : undefined
      }
      footerAction={needsSetup ? { label: "Sign in or manage CLIs", onClick: () => requestSetup("devices") } : undefined}
      warningNote={value === "opencode" && !("opencode" in backends) ? OPENCODE_DISABLED_NOTE : undefined}
      trigger={
        <button
          type="button"
          disabled={disabled}
          aria-label={ariaLabel}
          className={cn(
            PICKER_TRIGGER,
            sm ? "h-8 rounded-md px-2 text-w-xs touch:h-9" : "h-10 rounded-lg px-3 text-w-sm touch:h-11",
            className,
          )}
        >
          <PickerSwap swapKey={`${value}:${active?.label ?? ""}`}>
            {value ? <CliMark cli={value} size={sm ? 13 : 15} /> : <Terminal size={sm ? 13 : 15} weight="bold" className="shrink-0 text-w-muted" />}
            {isLoading && !active ? (
              <Shimmer className="truncate font-medium">Loading</Shimmer>
            ) : (
              <span className={cn("truncate font-medium text-w-strong", labelClassName)}>{active?.label ?? (value ? cliName(value) : "Pick CLI")}</span>
            )}
            {active?.status === "needs_setup" && (
              <Warning size={12} weight="bold" className="shrink-0 text-w-warn" aria-hidden />
            )}
          </PickerSwap>
          <CaretDown size={sm ? 12 : 14} weight="bold" className={PICKER_CARET} />
        </button>
      }
    />
  );
}

export function ModelPicker({
  cli,
  value,
  onChange,
  options,
  placeholder,
  placeholderIsValue = false,
  size = "md",
  loading = false,
  allowCustom = true,
  ariaLabel = "Model",
  defaultModel,
  usualModel,
  labels,
  menuWidth,
  mark = true,
  className,
}: {
  cli: string;
  value: string;
  onChange: (value: string) => void;
  options: string[];
  placeholder?: string;
  placeholderIsValue?: boolean;
  size?: "sm" | "md";
  loading?: boolean;
  allowCustom?: boolean;
  ariaLabel?: string;
  defaultModel?: string;
  usualModel?: string;
  labels?: Record<string, string>;
  menuWidth?: "trigger" | "menu";
  mark?: boolean;
  className?: string;
}) {
  const sm = size === "sm";
  const autoWidth = Boolean(className && /\bw-auto\b/.test(className));
  const activeValue = value || (placeholderIsValue ? placeholder ?? "" : "");
  const display = activeValue ? modelName(activeValue) : placeholder ?? "Pick or type a model";
  const groups: SearchPickerGroup[] = [
    {
      value: "models",
      items: options.map((m) => ({
        value: m,
        title: modelName(m),
        hint: m === usualModel ? "their usual" : m === defaultModel ? "default" : extraLabel(modelName(m), labels?.[m]),
        search: `${modelName(m)} ${m} ${labels?.[m] ?? ""}`,
        icon: <CliMark cli={cli} size={14} />,
      })),
    },
  ];
  return (
    <SearchPicker
      trigger={
        <button
          type="button"
          aria-label={ariaLabel}
          className={cn(
            PICKER_TRIGGER,
            !autoWidth && "w-full",
            sm ? "h-8 rounded-md px-2 text-w-xs touch:h-9" : "h-10 rounded-lg px-3 text-w-sm touch:h-11",
            className,
          )}
        >
          <PickerSwap swapKey={`${cli}:${display}`}>
            {mark && <CliMark cli={cli} size={sm ? 13 : 15} />}
            {loading && !activeValue ? (
              <Shimmer className="truncate font-medium">Loading models</Shimmer>
            ) : (
              <span className={cn("truncate", activeValue ? "font-medium text-w-strong" : "text-w-faint")}>{display}</span>
            )}
          </PickerSwap>
          <CaretDown size={sm ? 12 : 14} weight="bold" className={PICKER_CARET} />
        </button>
      }
      groups={groups}
      currentValue={value}
      onSelect={onChange}
      ariaLabel={ariaLabel}
      searchLabel={allowCustom ? `Search ${cliName(cli) || "CLI"} models or type any name` : `Search ${cliName(cli) || "CLI"} models`}
      emptyMessage={loading ? "Loading models..." : allowCustom ? "Type any model name to use it." : "No models available."}
      noMatchesMessage={allowCustom ? "Type any model name to use it." : "No models match."}
      align="start"
      width={menuWidth ?? (autoWidth ? "menu" : "trigger")}
      filterMode="fuzzy"
      allowCustom={allowCustom}
    />
  );
}

function extraLabel(title: string, label: string | undefined): string | undefined {
  if (!label) return undefined;
  const plain = (text: string) => text.toLowerCase().replace(/^claude\s+/, "").replace(/[^a-z0-9.]+/g, " ").trim();
  return plain(title).includes(plain(label)) ? undefined : label;
}

export function EffortControl({
  cli,
  levels: explicitLevels,
  defaultEffort,
  defaultLabel = "Auto",
  value,
  onChange,
  className,
}: {
  cli: string;
  levels?: readonly string[];
  defaultEffort?: string | null;
  defaultLabel?: string;
  value: string;
  onChange: (value: string) => void;
  className?: string;
}) {
  const levels = explicitLevels ? effortOptionsFor(explicitLevels) : CLI_EFFORTS[cli];
  if (!levels || levels.length === 0) return null;
  const activeDefault = defaultEffort && levels.some((l) => l.value === defaultEffort) ? defaultEffort : null;
  const autoSelectLabel = activeDefault ? `Default (${effortLabel(activeDefault)})` : defaultLabel;
  const effectiveValue = value && levels.some((l) => l.value === value) ? value : "";
  const selectOptions = [{ value: "", label: autoSelectLabel }, ...levels.map((l) => ({ value: l.value, label: l.label }))];
  return (
    <span className={cn("flex shrink-0", className)}>
      <WSelect size="sm" icon={<Brain size={13} weight="bold" />} ariaLabel="Reasoning effort" className="w-auto max-w-44 whitespace-nowrap font-medium text-w-strong touch:h-9 [&>svg:last-child_path]:[stroke-width:1.5]" value={effectiveValue} onChange={onChange} options={selectOptions} />
    </span>
  );
}

export function ResetOverridesButton({
  visible,
  onClick,
  label = "Reset to defaults",
  className,
}: {
  visible: boolean;
  onClick: () => void;
  label?: string;
  className?: string;
}) {
  return (
    <AnimatePresence initial={false}>
      {visible && (
        <motion.button
          key="reset-overrides"
          type="button"
          onClick={onClick}
          aria-label={label}
          title={label}
          initial={{ opacity: 0, scale: 0.86, rotate: -24 }}
          animate={{ opacity: 1, scale: 1, rotate: 0, transition: { duration: 0.16, ease: EASE_SMOOTH } }}
          exit={{ opacity: 0, scale: 0.86, rotate: 18, transition: { duration: 0.12, ease: EASE_SMOOTH } }}
          className={cn(
            CHUNKY,
            "group grid h-8 w-8 shrink-0 place-items-center rounded-md bg-w-card text-w-text2 hover:bg-w-sand hover:text-w-strong touch:h-9 touch:w-9",
            className,
          )}
        >
          <ArrowCounterClockwise
            size={14}
            weight="bold"
            aria-hidden
            className="transition-transform duration-200 ease-w-out group-hover:-rotate-45 group-active:-rotate-90 motion-reduce:transition-none motion-reduce:group-hover:rotate-0"
          />
        </motion.button>
      )}
    </AnimatePresence>
  );
}

export function FastToggle({
  checked,
  onChange,
  className,
  labelClassName,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  className?: string;
  labelClassName?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label="Fast"
      onClick={() => onChange(!checked)}
      title="Faster answers, higher cost"
      className={cn(
        "inline-flex h-8 shrink-0 items-center gap-1 rounded-md border-2 border-w-ink px-2.5 text-w-xs font-medium transition-[background-color,box-shadow,transform,translate,scale,rotate] duration-150 ease-w-press active:translate-y-[2px] active:shadow-none motion-reduce:transform-none touch:h-9",
        FOCUS,
        "focus-visible:ring-offset-0",
        checked ? "bg-w-honey text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))]" : "bg-w-field text-w-text hover:bg-w-paper",
        className,
      )}
    >
      <Lightning size={13} weight={checked ? "fill" : "bold"} className="shrink-0" />
      <span className={labelClassName}>Fast</span>
    </button>
  );
}

export function DevicePicker({
  value,
  runners,
  ownIds,
  onChange,
  disabled,
  loading,
  ariaLabel = "Execution device",
  className,
}: {
  value: string;
  runners: RunnerView[];
  ownIds: string[];
  onChange: (runnerId: string) => void;
  disabled?: boolean;
  loading?: boolean;
  ariaLabel?: string;
  className?: string;
}) {
  const current = runners.find((r) => r.id === value) ?? null;
  const isShared = (runner: RunnerView) => !ownIds.includes(runner.id);
  const label = (runner: RunnerView) => (isShared(runner) ? `Shared: ${runner.name}` : runner.name);

  const items: OptionMenuItem[] = [
    {
      value: "",
      label: "Not assigned",
      hint: "Auto",
      icon: <Desktop size={15} weight="bold" className="text-w-muted" />,
    },
    ...runners.map((runner) => ({
      value: runner.id,
      label: label(runner),
      hint: isShared(runner) ? `shared · ${runner.status}` : runner.status,
      icon: <ConnectionMark state={deviceConnection(runner.status)} size={14} label={runner.status} />,
    })),
  ];

  return (
    <OptionMenu
      value={value}
      onChange={onChange}
      ariaLabel={ariaLabel}
      align="end"
      options={items}
      footerAction={
        runners.length === 0 && !loading ? { label: "Connect a device in Settings", onClick: () => requestSetup("devices") } : undefined
      }
      trigger={
        <button
          type="button"
          disabled={disabled}
          aria-label={ariaLabel}
          className={cn(
            PICKER_TRIGGER,
            "h-10 rounded-lg px-3 text-w-sm touch:h-11",
            className,
          )}
        >
          <span className="flex min-w-0 items-center gap-2">
            <Desktop size={15} weight="bold" className="shrink-0 text-w-muted" />
            {loading && !current ? (
              <Shimmer className="truncate font-medium">Loading devices</Shimmer>
            ) : current ? (
              <>
                <span className="truncate font-medium text-w-strong">{label(current)}</span>
                <ConnectionMark state={deviceConnection(current.status)} size={14} label={current.status} />
              </>
            ) : (
              <span className="truncate text-w-muted">Not assigned</span>
            )}
          </span>
          <CaretDown size={14} weight="bold" className={PICKER_CARET} />
        </button>
      }
    />
  );
}

export function useOmpAgentModels(agentId: string, cli: string) {
  const [models, setModels] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  useEffect(() => {
    if (cli !== "omp") {
      setModels([]);
      return;
    }
    let live = true;
    setLoading(true);
    worldApi
      .ompConfig(agentId)
      .then((c) => live && setModels(c.models.map((m) => m.id)))
      .catch(() => {})
      .finally(() => live && setLoading(false));
    return () => {
      live = false;
    };
  }, [agentId, cli]);
  return { models, loading };
}
