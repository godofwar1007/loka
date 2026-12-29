"use client";

import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { qk } from "@/lib/query-keys";
import { getWorldScopeTag, inputTagsQueryOptions, useInputTagsQuery, useWorldScopeTag } from "@/lib/world-queries";
import {
  ArrowCounterClockwise,
  ArrowDown,
  ArrowUp,
  Plus,
  Quotes,
  SlidersHorizontal,
  Trash,
  X,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { worldApi, type ChatInputAnchor, type InputTag, type InputTagTone } from "@/lib/world";
import {
  INPUT_TAG_TONE_LABELS,
  INPUT_TAG_TONE_ORDER,
  INPUT_TAG_TONE_STYLES,
  MAX_RAIL_TICKS,
  anchorRelativeTime,
  cleanAnchorLabel,
  computeAnchorRailTicks,
  resolveInputTag,
  sameAnchorRailTicks,
  sampleAnchorRailTicks,
  type AnchorRailTick,
} from "@/lib/chat-input-anchors";
import { plainExcerpt } from "./message-links";
import { Loaded, SettingsCard, SettingsGroup } from "./settings-shell";
import { SETUP_EVENT } from "./setup-hint";
import { BTN_PRIMARY, BTN_SECONDARY_SM, FOCUS, INPUT, INPUT_SM, LIFT } from "./styles";

export const INPUT_TAGS_CHANGED = "world:input-tags-changed";

export function openInputTagsSettings() {
  window.dispatchEvent(new CustomEvent<string>(SETUP_EVENT, { detail: "world-input-tags" }));
}

export function useInputTags(enabled: boolean): InputTag[] {
  const queryClient = useQueryClient();
  const tags = useInputTagsQuery(enabled);
  useEffect(() => {
    if (!enabled) return;
    const onChanged = () => {
      void queryClient.invalidateQueries({ queryKey: qk.scoped(getWorldScopeTag()).inputTags() });
    };
    window.addEventListener(INPUT_TAGS_CHANGED, onChanged);
    return () => window.removeEventListener(INPUT_TAGS_CHANGED, onChanged);
  }, [enabled, queryClient]);
  return tags;
}

export const ChatAnchorMinimap = memo(function ChatAnchorMinimap({
  anchors,
  tags,
  loadedMessageIds,
  scrollContainer,
  activeId,
  onJump,
  onQuote,
  onDismiss,
}: {
  anchors: readonly ChatInputAnchor[];
  tags: readonly InputTag[];
  loadedMessageIds: readonly string[];
  scrollContainer: React.RefObject<HTMLDivElement | null>;
  activeId: string | null;
  onJump: (anchor: ChatInputAnchor) => void;
  onQuote: (anchor: ChatInputAnchor) => void;
  onDismiss: (anchor: ChatInputAnchor) => void;
}) {
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [measuredTicks, setMeasuredTicks] = useState<AnchorRailTick[] | null>(null);
  const closeTimer = useRef<number | null>(null);

  useEffect(() => () => {
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
  }, []);

  const sampledAnchors = useMemo(
    () => sampleAnchorRailTicks(anchors, MAX_RAIL_TICKS, activeId),
    [anchors, activeId],
  );
  const fallbackTicks = useMemo(
    () => computeAnchorRailTicks(sampledAnchors, loadedMessageIds, undefined, 0, MAX_RAIL_TICKS, activeId),
    [sampledAnchors, loadedMessageIds, activeId],
  );
  const sampledSignature = useMemo(
    () => `${activeId ?? ""}|${sampledAnchors.map((a) => `${a.id}:${a.input_tag ?? ""}:${a.input_label ?? ""}`).join(",")}`,
    [sampledAnchors, activeId],
  );
  const loadedSignature = useMemo(
    () => `${loadedMessageIds.length}:${loadedMessageIds[0] ?? ""}:${loadedMessageIds[loadedMessageIds.length - 1] ?? ""}`,
    [loadedMessageIds],
  );
  const measureInputsRef = useRef({ sampledAnchors, loadedMessageIds, activeId });
  measureInputsRef.current = { sampledAnchors, loadedMessageIds, activeId };

  useEffect(() => {
    if (sampledAnchors.length === 0) {
      setMeasuredTicks(null);
      return;
    }
    let frame = 0;
    const runMeasure = () => {
      frame = 0;
      const el = scrollContainer.current;
      const { sampledAnchors: currentAnchors, loadedMessageIds: currentLoaded, activeId: currentActive } = measureInputsRef.current;
      if (!el || currentAnchors.length === 0) return;
      const totalHeight = el.scrollHeight;
      const offsets = new Map<string, number>();
      if (totalHeight > 0) {
        const boxRect = el.getBoundingClientRect();
        const scrollTop = el.scrollTop;
        for (const anchor of currentAnchors) {
          const node = el.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(anchor.id)}"]`);
          if (node) {
            const rect = node.getBoundingClientRect();
            offsets.set(anchor.id, rect.top - boxRect.top + scrollTop + rect.height * 0.5);
          }
        }
      }
      const next = computeAnchorRailTicks(currentAnchors, currentLoaded, offsets, totalHeight, MAX_RAIL_TICKS, currentActive);
      setMeasuredTicks((prev) => (prev && sameAnchorRailTicks(prev, next) ? prev : next));
    };
    const schedule = () => {
      if (frame) return;
      frame = window.requestAnimationFrame(runMeasure);
    };
    schedule();
    const el = scrollContainer.current;
    const observer = el && typeof ResizeObserver === "function" ? new ResizeObserver(schedule) : null;
    if (el) observer?.observe(el);
    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      observer?.disconnect();
    };
  }, [scrollContainer, sampledSignature, loadedSignature, sampledAnchors.length]);

  const ticks = useMemo(() => {
    if (!measuredTicks || measuredTicks.length !== fallbackTicks.length) return fallbackTicks;
    for (let i = 0; i < measuredTicks.length; i += 1) {
      if (measuredTicks[i].anchor.id !== fallbackTicks[i].anchor.id) return fallbackTicks;
    }
    return measuredTicks;
  }, [measuredTicks, fallbackTicks]);
  if (ticks.length === 0) return null;
  const openHover = (id: string) => {
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
    setHoveredId(id);
  };
  const scheduleClose = () => {
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    closeTimer.current = window.setTimeout(() => {
      closeTimer.current = null;
      setHoveredId(null);
    }, 160);
  };

  const hoveredTick = hoveredId ? ticks.find((t) => t.anchor.id === hoveredId) ?? null : null;
  const hoveredTag = hoveredTick ? resolveInputTag(hoveredTick.anchor.input_tag, tags) : null;
  const hoveredTone = hoveredTag ? INPUT_TAG_TONE_STYLES[hoveredTag.tone] : INPUT_TAG_TONE_STYLES.amber;

  return (
    <aside
      aria-label="Needs-you chat anchor minimap"
      className="pointer-events-none absolute inset-y-4 right-1.5 z-20 hidden w-5 flex-col items-end justify-center @md:flex"
    >
      <div className="pointer-events-auto relative h-[min(22rem,78%)] w-5">
        <span aria-hidden="true" className="absolute inset-y-0 right-1.5 w-0.5 rounded-full bg-w-line/55" />
        {ticks.map((tick) => {
          const current = tick.anchor.id === activeId || tick.anchor.id === hoveredId;
          const resolved = resolveInputTag(tick.anchor.input_tag, tags);
          const tone = resolved ? INPUT_TAG_TONE_STYLES[resolved.tone] : INPUT_TAG_TONE_STYLES.amber;
          return (
            <button
              key={tick.anchor.id}
              type="button"
              aria-label={`Jump to ${resolved ? `${resolved.label}: ` : ""}${cleanAnchorLabel(tick.anchor.input_label)}`}
              style={{ top: `${(tick.position * 100).toFixed(2)}%` }}
              onMouseEnter={() => openHover(tick.anchor.id)}
              onMouseLeave={scheduleClose}
              onFocus={() => openHover(tick.anchor.id)}
              onBlur={scheduleClose}
              onClick={() => onJump(tick.anchor)}
              className={cn(
                "group absolute right-0 flex h-4 w-5 -translate-y-1/2 items-center justify-end pr-0.5 outline-hidden",
                FOCUS,
              )}
            >
              <span
                className={cn(
                  "block h-px w-3.5 origin-right transition-transform duration-150 ease-w-out motion-reduce:transition-none",
                  current ? cn("scale-x-100", tone.tickActive) : cn("scale-x-[0.7] group-hover:scale-x-100", tone.tick),
                )}
              />
            </button>
          );
        })}

        {hoveredTick && (
          <div
            role="dialog"
            aria-label={cleanAnchorLabel(hoveredTick.anchor.input_label)}
            style={{ top: `${(Math.min(0.84, Math.max(0.16, hoveredTick.position)) * 100).toFixed(2)}%` }}
            onMouseEnter={() => openHover(hoveredTick.anchor.id)}
            onMouseLeave={scheduleClose}
            className={cn(LIFT, "absolute right-full mr-2 w-72 -translate-y-1/2 rounded-lg bg-w-paper p-3")}
          >
            <div className="flex items-baseline justify-between gap-2">
              {hoveredTag ? (
                <span className={cn("font-mono text-w-2xs font-medium", hoveredTone.text)}>
                  {hoveredTag.label}
                </span>
              ) : (
                <span className="font-mono text-w-2xs font-medium text-w-warn">Needs you</span>
              )}
              <span className="shrink-0 text-w-2xs text-w-muted">
                {anchorRelativeTime(hoveredTick.anchor.created_at)}
              </span>
            </div>
            <p className="mt-0.5 truncate text-w-xs font-semibold text-w-strong">
              {cleanAnchorLabel(hoveredTick.anchor.input_label)}
            </p>
            {hoveredTick.anchor.excerpt && (
              <p className="mt-1 line-clamp-2 text-w-xs leading-snug text-w-text2">
                {plainExcerpt(hoveredTick.anchor.excerpt)}
              </p>
            )}
            <div className="mt-2.5 flex items-center gap-1.5 border-t border-w-line/60 pt-2">
              <button
                type="button"
                onClick={() => {
                  setHoveredId(null);
                  onJump(hoveredTick.anchor);
                }}
                className={cn(BTN_SECONDARY_SM, "h-6.5! px-2! text-w-2xs!")}
              >
                Jump
              </button>
              <button
                type="button"
                onClick={() => {
                  setHoveredId(null);
                  onQuote(hoveredTick.anchor);
                }}
                className={cn(BTN_SECONDARY_SM, "h-6.5! px-2! text-w-2xs!")}
              >
                <Quotes size={11} weight="bold" />
                Quote & reply
              </button>
              <button
                type="button"
                aria-label="Dismiss input request"
                onClick={() => {
                  setHoveredId(null);
                  onDismiss(hoveredTick.anchor);
                }}
                className={cn(
                  "ml-auto inline-flex h-6.5 items-center gap-1 rounded-md px-2 text-w-2xs font-medium text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong motion-reduce:transition-none",
                  FOCUS,
                )}
              >
                <X size={11} weight="bold" />
                Dismiss
              </button>
            </div>
            <div className="mt-1.5 flex justify-end">
              <button
                type="button"
                onClick={() => {
                  setHoveredId(null);
                  openInputTagsSettings();
                }}
                className={cn(
                  "inline-flex items-center gap-1 rounded text-w-2xs text-w-muted transition-colors duration-150 ease-w-out hover:text-w-strong motion-reduce:transition-none",
                  FOCUS,
                )}
              >
                <SlidersHorizontal size={10} weight="bold" />
                Manage tags
              </button>
            </div>
          </div>
        )}
      </div>
    </aside>
  );
});

export function ChatAnchorUndoToast({
  label,
  onUndo,
  onClose,
}: {
  label: string;
  onUndo: () => void;
  onClose: () => void;
}) {
  return (
    <div
      role="status"
      className="pointer-events-auto absolute bottom-3 right-4 z-30 flex items-center gap-2 rounded-lg border border-w-line2 bg-w-paper px-3 py-1.5 text-w-xs text-w-text shadow-md"
    >
      <span className="max-w-48 truncate">Dismissed &ldquo;{cleanAnchorLabel(label)}&rdquo;</span>
      <button
        type="button"
        onClick={onUndo}
        className={cn(
          "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-w-xs font-semibold text-w-strong transition-colors duration-150 ease-w-out hover:bg-w-sand motion-reduce:transition-none",
          FOCUS,
        )}
      >
        <ArrowCounterClockwise size={12} weight="bold" />
        Undo
      </button>
      <button
        type="button"
        aria-label="Close notice"
        onClick={onClose}
        className={cn(
          "inline-flex h-5 w-5 items-center justify-center rounded text-w-muted hover:bg-w-sand hover:text-w-strong",
          FOCUS,
        )}
      >
        <X size={11} weight="bold" />
      </button>
    </div>
  );
}

export function InputTagsSettingsSection({ canWrite }: { canWrite: boolean }) {
  const queryClient = useQueryClient();
  const scopeTag = useWorldScopeTag();
  const tagsQuery = useQuery(inputTagsQueryOptions(scopeTag));
  const tags = tagsQuery.data ?? [];
  const [newLabel, setNewLabel] = useState("");
  const [newTone, setNewTone] = useState<InputTagTone>("amber");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editLabel, setEditLabel] = useState("");

  const setCachedTags = useCallback(
    (updater: InputTag[] | ((cur: InputTag[]) => InputTag[])) => {
      queryClient.setQueryData<InputTag[]>(qk.scoped(getWorldScopeTag()).inputTags(), (cur) =>
        typeof updater === "function" ? updater(cur ?? []) : updater,
      );
    },
    [queryClient],
  );

  const notifyChanged = () => window.dispatchEvent(new Event(INPUT_TAGS_CHANGED));

  const load = useCallback(() => {
    void tagsQuery.refetch();
  }, [tagsQuery]);

  const addTag = async (event: React.FormEvent) => {
    event.preventDefault();
    const label = newLabel.trim();
    if (!label || saving) return;
    setSaving(true);
    setError(null);
    try {
      const created = await worldApi.createInputTag({ label, tone: newTone });
      setCachedTags((cur) => [...cur, created]);
      setNewLabel("");
      notifyChanged();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not add that tag.");
    } finally {
      setSaving(false);
    }
  };

  const commitRename = async (tag: InputTag) => {
    const label = editLabel.trim();
    setEditingId(null);
    if (!label || label === tag.label) return;
    setError(null);
    try {
      const updated = await worldApi.updateInputTag(tag.id, { label });
      setCachedTags((cur) => cur.map((t) => (t.id === updated.id ? updated : t)));
      notifyChanged();
    } catch {
      setError("Could not rename that tag.");
    }
  };

  const changeTone = async (tag: InputTag, tone: InputTagTone) => {
    if (tag.tone === tone) return;
    setError(null);
    setCachedTags((cur) => cur.map((t) => (t.id === tag.id ? { ...t, tone } : t)));
    try {
      const updated = await worldApi.updateInputTag(tag.id, { tone });
      setCachedTags((cur) => cur.map((t) => (t.id === updated.id ? updated : t)));
      notifyChanged();
    } catch {
      load();
      setError("Could not update that tag tone.");
    }
  };

  const move = async (index: number, delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= tags.length) return;
    const next = [...tags];
    const [moved] = next.splice(index, 1);
    next.splice(target, 0, moved);
    setCachedTags(next);
    try {
      const saved = await worldApi.reorderInputTags(next.map((t) => t.id));
      setCachedTags(saved);
      notifyChanged();
    } catch {
      load();
    }
  };

  const remove = async (id: string) => {
    setError(null);
    setCachedTags((cur) => cur.filter((t) => t.id !== id));
    try {
      await worldApi.deleteInputTag(id);
      notifyChanged();
    } catch {
      load();
      setError("Could not remove that tag.");
    }
  };

  return (
    <div id="world-input-tags">
      <SettingsGroup
        title="Needs-you tags"
        description="What agents can flag as needing you."
      >
        <Loaded
          ready={tagsQuery.data !== undefined}
          error={tagsQuery.isError ? "Could not load your tags." : null}
          onRetry={load}
          label="Loading tags"
        >
        <SettingsCard rows>
          {tags.length === 0 && (
            <div className="px-4 py-3 text-w-sm text-w-muted">
              No tags yet.
            </div>
          )}
          {tags.map((tag, index) => {
            const tone = INPUT_TAG_TONE_STYLES[tag.tone];
            const editing = editingId === tag.id;
            return (
              <div key={tag.id} className="flex flex-wrap items-center gap-2.5 px-4 py-2.5">
                <span aria-hidden="true" className={cn("h-0.5 w-3 shrink-0 rounded-full", tone.swatch)} />
                {editing ? (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      void commitRename(tag);
                    }}
                    className="flex min-w-0 flex-1 items-center gap-1.5"
                  >
                    <input
                      autoFocus
                      value={editLabel}
                      onChange={(e) => setEditLabel(e.target.value)}
                      onBlur={() => void commitRename(tag)}
                      aria-label={`Rename ${tag.label}`}
                      className={cn(INPUT_SM, "min-w-0 flex-1")}
                    />
                  </form>
                ) : (
                  <button
                    type="button"
                    disabled={!canWrite}
                    onClick={() => {
                      setEditingId(tag.id);
                      setEditLabel(tag.label);
                    }}
                    className={cn(
                      "min-w-0 flex-1 truncate rounded px-1 py-0.5 text-left text-w-sm font-medium text-w-strong transition-colors duration-150 ease-w-out hover:bg-w-sand disabled:hover:bg-transparent motion-reduce:transition-none",
                      FOCUS,
                    )}
                  >
                    {tag.label}
                  </button>
                )}
                <span className="shrink-0 font-mono text-w-2xs text-w-muted">{tag.slug}</span>
                {canWrite && (
                  <div className="flex shrink-0 items-center gap-1">
                    <div role="group" aria-label={`Tone for ${tag.label}`} className="mr-1 flex items-center gap-1">
                      {INPUT_TAG_TONE_ORDER.map((candidate) => {
                        const style = INPUT_TAG_TONE_STYLES[candidate];
                        const active = tag.tone === candidate;
                        return (
                          <button
                            key={candidate}
                            type="button"
                            aria-label={`${INPUT_TAG_TONE_LABELS[candidate]} tone`}
                            aria-pressed={active}
                            title={INPUT_TAG_TONE_LABELS[candidate]}
                            onClick={() => void changeTone(tag, candidate)}
                            className={cn(
                              "flex h-5 w-5 items-center justify-center rounded-md border transition-colors duration-150 ease-w-out motion-reduce:transition-none",
                              active ? "border-w-strong bg-w-sand" : "border-transparent hover:border-w-line2",
                              FOCUS,
                            )}
                          >
                            <span aria-hidden="true" className={cn("h-0.5 w-3 rounded-full", style.swatch)} />
                          </button>
                        );
                      })}
                    </div>
                    <button
                      type="button"
                      disabled={index === 0}
                      aria-label={`Move ${tag.label} up`}
                      onClick={() => void move(index, -1)}
                      className={cn(
                        "inline-flex h-6 w-6 items-center justify-center rounded-md text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong disabled:opacity-30 motion-reduce:transition-none",
                        FOCUS,
                      )}
                    >
                      <ArrowUp size={12} weight="bold" />
                    </button>
                    <button
                      type="button"
                      disabled={index === tags.length - 1}
                      aria-label={`Move ${tag.label} down`}
                      onClick={() => void move(index, 1)}
                      className={cn(
                        "inline-flex h-6 w-6 items-center justify-center rounded-md text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-strong disabled:opacity-30 motion-reduce:transition-none",
                        FOCUS,
                      )}
                    >
                      <ArrowDown size={12} weight="bold" />
                    </button>
                    <button
                      type="button"
                      aria-label={`Remove ${tag.label}`}
                      onClick={() => void remove(tag.id)}
                      className={cn(
                        "inline-flex h-6 w-6 items-center justify-center rounded-md text-w-muted transition-colors duration-150 ease-w-out hover:bg-w-sand hover:text-w-danger motion-reduce:transition-none",
                        FOCUS,
                      )}
                    >
                      <Trash size={12} weight="bold" />
                    </button>
                  </div>
                )}
              </div>
            );
          })}
          {canWrite && (
            <form onSubmit={(e) => void addTag(e)} className="flex flex-wrap items-center gap-2 bg-w-card/40 px-4 py-2.5">
              <input
                value={newLabel}
                onChange={(e) => setNewLabel(e.target.value)}
                placeholder="Add a tag (e.g. Slack reply, PR review)"
                aria-label="New Needs-you tag label"
                className={cn(INPUT, "min-w-44 flex-1")}
              />
              <div role="group" aria-label="New tag tone" className="flex items-center gap-1">
                {INPUT_TAG_TONE_ORDER.map((candidate) => {
                  const style = INPUT_TAG_TONE_STYLES[candidate];
                  const active = newTone === candidate;
                  return (
                    <button
                      key={candidate}
                      type="button"
                      aria-label={`${INPUT_TAG_TONE_LABELS[candidate]} tone`}
                      aria-pressed={active}
                      title={INPUT_TAG_TONE_LABELS[candidate]}
                      onClick={() => setNewTone(candidate)}
                      className={cn(
                        "flex h-6 w-6 items-center justify-center rounded-md border transition-colors duration-150 ease-w-out motion-reduce:transition-none",
                        active ? "border-w-strong bg-w-sand" : "border-transparent hover:border-w-line2",
                        FOCUS,
                      )}
                    >
                      <span aria-hidden="true" className={cn("h-0.5 w-3 rounded-full", style.swatch)} />
                    </button>
                  );
                })}
              </div>
              <button
                type="submit"
                disabled={!newLabel.trim() || saving}
                className={cn(BTN_PRIMARY, "shrink-0")}
              >
                <Plus size={14} weight="bold" />
                Add tag
              </button>
            </form>
          )}
        </SettingsCard>
        </Loaded>
        {error && <p className="mt-1.5 text-w-xs font-medium text-w-danger">{error}</p>}
      </SettingsGroup>
    </div>
  );
}
