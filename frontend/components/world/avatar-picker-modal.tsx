"use client";

import { useEffect, useId, useRef, useState } from "react";
import { AnimatePresence, LayoutGroup, MotionConfig, motion } from "motion/react";
import { Check, ShuffleSimple, Trash, UploadSimple, UserCircle } from "@phosphor-icons/react";
import {
  AVATAR_BACKDROPS,
  cropAvatarFile,
  FIRST_PARTY_AVATARS,
  notifyMeAvatar,
  renderPresetAvatar,
  useAvatar,
  type AvatarCrop,
  type HumanAvatarPreset,
} from "@/lib/avatars";
import { takeEscape } from "@/lib/escape";
import { cn } from "@/lib/utils";
import { worldApi } from "@/lib/world";
import { AvatarCropper } from "./avatar-cropper";
import { AvatarLattice } from "./avatar-lattice";
import { lookPortrait } from "./channel-ui";
import type { Me } from "./hud";
import { EASE_SMOOTH, MODAL_MOTION, POPOVER_MOTION, SCRIM_MOTION, SEGMENT_SPRING, SWAP_MOTION } from "./motion";
import { CloseButton } from "./settings-shell";
import { Shimmer } from "./shimmer";
import { BTN_DANGER_GHOST, BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, FOCUS, MODAL, SCRIM, SEGMENT, SEGMENT_ITEM, SEGMENT_OFF, SEGMENT_ON } from "./styles";

type TabMode = "presets" | "upload";

const SUPPORTED_FORMATS = "PNG, JPG, WebP, GIF, AVIF, SVG";
const PASTE_KEY = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform) ? "Cmd+V" : "Ctrl+V";

const PANEL_ON = { opacity: 1, scale: 1, transition: { duration: 0.2, delay: 0.06, ease: EASE_SMOOTH } };
const PANEL_OFF = { opacity: 0, scale: 0.985, transition: { duration: 0.12, ease: EASE_SMOOTH } };

function pastedImage(data: DataTransfer | null) {
  if (!data) return null;
  for (const item of Array.from(data.items)) {
    if (item.kind === "file" && item.type.startsWith("image/")) {
      const blob = item.getAsFile();
      if (!blob) continue;
      const ext = item.type.split("/")[1]?.replace("svg+xml", "svg") || "png";
      return blob.name && blob.name !== "image.png" ? blob : new File([blob], `pasted-image.${ext}`, { type: item.type });
    }
  }
  return null;
}

export function AvatarPickerModal({
  open,
  me,
  onClose,
}: {
  open: boolean;
  me: Me | null;
  onClose: () => void;
}) {
  const titleId = useId();
  const groupId = useId();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const currentAvatar = useAvatar(me?.id ?? "");
  const [tab, setTab] = useState<TabMode>("presets");
  const [selectedPreset, setSelectedPreset] = useState<HumanAvatarPreset>(FIRST_PARTY_AVATARS[0]);
  const [backdrop, setBackdrop] = useState<string>(FIRST_PARTY_AVATARS[0].tint);
  const [customBackdrop, setCustomBackdrop] = useState(false);
  const [shuffle, setShuffle] = useState(0);

  const [file, setFile] = useState<File | null>(null);
  const [fileUrl, setFileUrl] = useState<string | null>(null);
  const [crop, setCrop] = useState<AvatarCrop>({ zoom: 1, panX: 0, panY: 0 });
  const [draggingOver, setDraggingOver] = useState(false);

  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setSaving(false);
    setDraggingOver(false);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      takeEscape(e);
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  const acceptRef = useRef<(next: File | null) => void>(() => {});

  useEffect(() => {
    if (!open) return;
    const onPaste = (e: ClipboardEvent) => {
      const image = pastedImage(e.clipboardData);
      if (!image) return;
      e.preventDefault();
      acceptRef.current(image);
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [open]);

  useEffect(() => {
    if (!file) {
      setFileUrl(null);
      return;
    }
    const url = URL.createObjectURL(file);
    setFileUrl(url);
    const img = new Image();
    img.onerror = () => {
      setError("That file is not a picture Loka can read.");
      setFile(null);
    };
    img.src = url;
    return () => URL.revokeObjectURL(url);
  }, [file]);

  const acceptFile = (next: File | undefined | null) => {
    if (!next) return;
    if (!next.type.startsWith("image/")) {
      setError(`Choose an image file (${SUPPORTED_FORMATS}).`);
      return;
    }
    setError(null);
    setFile(next);
    setCrop({ zoom: 1, panX: 0, panY: 0 });
    setTab("upload");
  };
  acceptRef.current = acceptFile;

  const canSave = tab === "presets" || Boolean(file);
  const displayName = me ? me.name || me.email?.split("@")[0] || "You" : "You";
  const handle = me ? me.handle || displayName.replace(/[^a-zA-Z0-9]/g, "").toLowerCase() || "you" : "you";

  const save = async () => {
    if (!me || saving || !canSave) return;
    setSaving(true);
    setError(null);
    try {
      const presetSrc = tab === "presets" ? (lookPortrait(selectedPreset.look, 8)?.url ?? selectedPreset.fallbackSrc) : "";
      const blob = tab === "upload" && file ? await cropAvatarFile(file, crop, 256) : await renderPresetAvatar(presetSrc, backdrop, 256);
      const { avatar } = await worldApi.setAvatar(blob);
      notifyMeAvatar(me.id, avatar);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save your picture.");
      setSaving(false);
    }
  };

  const resetToDefault = async () => {
    if (!me || saving) return;
    setSaving(true);
    setError(null);
    try {
      await worldApi.clearAvatar();
      notifyMeAvatar(me.id, null);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not remove your picture.");
      setSaving(false);
    }
  };

  return (
    <MotionConfig reducedMotion="user">
      <AnimatePresence>
        {open && me && (
          <motion.div
            key="avatar-modal"
            {...SCRIM_MOTION}
            onClick={(e) => {
              if (e.target === e.currentTarget && !saving) onClose();
            }}
            className={cn(SCRIM, "z-80")}
          >
            <motion.div
              role="dialog"
              aria-modal="true"
              aria-labelledby={titleId}
              {...MODAL_MOTION}
              onClick={(e) => e.stopPropagation()}
              className={cn(MODAL, "@container/avatar flex max-h-[min(46rem,calc(100dvh-1.5rem))] max-w-152 flex-col overflow-hidden")}
            >
              <header className="flex shrink-0 items-center justify-between gap-3 border-b border-w-line px-4 py-3 sm:px-5 sm:py-3.5">
                <div className="flex min-w-0 items-center gap-2.5">
                  <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-aqua text-w-link">
                    <UserCircle size={18} weight="duotone" />
                  </span>
                  <div className="min-w-0">
                    <h2 id={titleId} className="truncate text-w-lg font-semibold leading-tight text-w-strong">
                      Profile picture
                    </h2>
                    <p className="truncate text-w-xs text-w-muted">Pick a character or upload a picture.</p>
                  </div>
                </div>
                <CloseButton onClose={() => !saving && onClose()} />
              </header>

              <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-4 py-3.5 scrollbar-thin sm:px-5 sm:py-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <LayoutGroup id={groupId}>
                    <div role="tablist" aria-label="Avatar source" className={SEGMENT}>
                      {(
                        [
                          { id: "presets" as const, label: "Loka avatars" },
                          { id: "upload" as const, label: "Upload image" },
                        ]
                      ).map((item) => {
                        const on = tab === item.id;
                        return (
                          <button
                            key={item.id}
                            type="button"
                            role="tab"
                            aria-selected={on}
                            onClick={() => {
                              setError(null);
                              setTab(item.id);
                            }}
                            className={cn(SEGMENT_ITEM, "relative isolate shrink-0 whitespace-nowrap px-3", on ? "text-w-oninvert" : SEGMENT_OFF)}
                          >
                            {on && (
                              <motion.span
                                layoutId="avatar-tab-pill"
                                layoutDependency={item.id}
                                transition={SEGMENT_SPRING}
                                aria-hidden
                                className={cn(SEGMENT_ON, "absolute inset-0 -z-10 rounded-md")}
                              />
                            )}
                            {item.label}
                          </button>
                        );
                      })}
                    </div>
                  </LayoutGroup>
                  <AnimatePresence mode="wait" initial={false}>
                    {tab === "presets" ? (
                      <motion.button
                        key="shuffle"
                        {...SWAP_MOTION}
                        type="button"
                        onClick={() => setShuffle((n) => n + 1)}
                        className={cn(BTN_SECONDARY_SM, "whitespace-nowrap")}
                      >
                        <ShuffleSimple size={14} weight="bold" />
                        Shuffle
                      </motion.button>
                    ) : file ? (
                      <motion.button
                        key="replace"
                        {...SWAP_MOTION}
                        type="button"
                        onClick={() => fileInputRef.current?.click()}
                        className={cn(BTN_SECONDARY_SM, "whitespace-nowrap")}
                      >
                        <UploadSimple size={14} weight="bold" />
                        Replace
                      </motion.button>
                    ) : null}
                  </AnimatePresence>
                </div>

                <div className="grid">
                    <motion.div
                      key="presets"
                      initial={false}
                      animate={tab === "presets" ? PANEL_ON : PANEL_OFF}
                      inert={tab !== "presets"}
                      aria-hidden={tab !== "presets"}
                      className={cn("space-y-3.5 [grid-area:1/1]", tab !== "presets" && "pointer-events-none")}
                    >
                        <AvatarLattice
                          presets={FIRST_PARTY_AVATARS}
                          value={selectedPreset.id}
                          tint={backdrop}
                          shuffleSignal={shuffle}
                          label="Loka avatars"
                          boxClassName="h-44"
                          onChange={(item) => {
                            setSelectedPreset(item);
                            if (!customBackdrop) setBackdrop(item.tint);
                          }}
                        />

                        <div className="flex flex-wrap items-center gap-2 rounded-xl border-2 border-dashed border-w-line2 bg-w-sand/35 px-3 py-2.5">
                          <span className="mr-1 whitespace-nowrap text-w-xs font-semibold text-w-text2">Backdrop</span>
                          <div className="flex flex-wrap items-center gap-1.5" role="radiogroup" aria-label="Avatar backdrop color">
                            {AVATAR_BACKDROPS.map((swatch) => {
                              const active = backdrop === swatch.hex;
                              return (
                                <button
                                  key={swatch.id}
                                  type="button"
                                  role="radio"
                                  aria-checked={active}
                                  aria-label={swatch.label}
                                  title={swatch.label}
                                  onClick={() => {
                                    setBackdrop(swatch.hex);
                                    setCustomBackdrop(true);
                                  }}
                                  style={{ backgroundColor: swatch.hex }}
                                  className={cn(
                                    "grid h-7 w-7 place-items-center rounded-md border-2 transition-[transform,translate,scale,rotate,box-shadow] duration-150 hover:scale-105 active:scale-95 motion-reduce:transform-none",
                                    active ? "border-w-ink shadow-[0_2px_0_rgb(var(--w-ink))]" : "border-w-line2",
                                    FOCUS,
                                  )}
                                >
                                  {active && (
                                    <Check
                                      size={13}
                                      weight="bold"
                                      className={swatch.id === "ink" ? "text-white" : "text-[#261822]"}
                                    />
                                  )}
                                </button>
                              );
                            })}
                          </div>
                        </div>
                    </motion.div>
                    <motion.div
                      key="upload"
                      initial={false}
                      animate={tab === "upload" ? PANEL_ON : PANEL_OFF}
                      inert={tab !== "upload"}
                      aria-hidden={tab !== "upload"}
                      onDragOver={(e) => {
                        e.preventDefault();
                        setDraggingOver(true);
                      }}
                      onDragLeave={(e) => {
                        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDraggingOver(false);
                      }}
                      onDrop={(e) => {
                        e.preventDefault();
                        setDraggingOver(false);
                        acceptFile(e.dataTransfer.files?.[0]);
                      }}
                      className={cn(
                        "flex flex-col rounded-xl border-2 transition-[border-color,background-color] duration-200 ease-w-out [grid-area:1/1]",
                        draggingOver ? "border-solid border-w-teal bg-w-aqua/50" : file ? "border-solid border-w-line2 bg-w-card/70" : "border-dashed border-w-line2 bg-w-card/70 hover:border-w-ink/40",
                        tab !== "upload" && "pointer-events-none",
                      )}
                    >
                        <input
                          ref={fileInputRef}
                          type="file"
                          accept="image/png,image/jpeg,image/webp,image/gif,image/avif,image/svg+xml"
                          className="hidden"
                          onChange={(e) => {
                            acceptFile(e.target.files?.[0]);
                            e.target.value = "";
                          }}
                        />
                        <AnimatePresence mode="wait" initial={false}>
                          {!file || !fileUrl ? (
                            <motion.div key="dropzone" {...SWAP_MOTION} className="flex flex-1 flex-col items-center justify-center gap-3 px-4 py-5 text-center">
                              <span
                                className={cn(
                                  "grid h-12 w-12 place-items-center rounded-xl border-2 border-w-ink shadow-[0_2px_0_rgb(var(--w-ink))] transition-[transform,translate,scale,background-color,color] duration-200 ease-w-out motion-reduce:transform-none",
                                  draggingOver ? "-translate-y-1 scale-110 bg-w-teal text-w-strong" : "bg-w-sand text-w-strong",
                                )}
                              >
                                <UploadSimple size={22} weight="bold" />
                              </span>
                              <div className="space-y-0.5">
                                <p className="text-w-sm font-semibold text-w-strong">{draggingOver ? "Let go to use this picture" : "Drop a picture here"}</p>
                                <p className="text-w-xs text-w-muted">or paste one with {PASTE_KEY}</p>
                              </div>
                              <button type="button" onClick={() => fileInputRef.current?.click()} className={cn(BTN_SECONDARY_SM, "whitespace-nowrap")}>
                                Choose picture
                              </button>
                              <p className="text-w-2xs text-w-faint">{SUPPORTED_FORMATS}</p>
                            </motion.div>
                          ) : (
                            <motion.div key="cropper" {...POPOVER_MOTION} className="flex flex-1 flex-col p-3">
                              <AvatarCropper src={fileUrl} crop={crop} onCrop={setCrop} className="flex-1" stageClassName="flex-1" />
                            </motion.div>
                          )}
                        </AnimatePresence>
                    </motion.div>
                </div>

                {error && (
                  <p role="alert" className="rounded-lg border-2 border-w-danger/40 bg-w-rose px-3 py-2 text-w-xs text-w-danger">
                    {error}
                  </p>
                )}
              </div>

              <footer className="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t-2 border-w-line bg-w-sand/40 px-4 py-3 sm:px-5">
                {currentAvatar && (
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => void resetToDefault()}
                    className={cn(BTN_DANGER_GHOST, "mr-auto whitespace-nowrap")}
                  >
                    <Trash size={14} weight="bold" />
                    Use default look
                  </button>
                )}
                <button type="button" disabled={saving} onClick={onClose} className={cn(BTN_SECONDARY, "whitespace-nowrap")}>
                  Cancel
                </button>
                <button
                  type="button"
                  disabled={saving || !canSave}
                  onClick={() => void save()}
                  style={{ transitionTimingFunction: `cubic-bezier(${EASE_SMOOTH.join(",")})` }}
                  className={cn(BTN_PRIMARY, "whitespace-nowrap")}
                >
                  {saving ? <Shimmer>Saving</Shimmer> : "Save picture"}
                </button>
              </footer>
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
    </MotionConfig>
  );
}
