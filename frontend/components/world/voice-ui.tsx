"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { Microphone, Phone, SpeakerHigh, WarningCircle, X } from "@phosphor-icons/react";
import { escapeTaken, takeEscape } from "@/lib/escape";
import { cn } from "@/lib/utils";
import { BOTTOM_TOAST_MOTION, SWAP_MOTION } from "./motion";
import { Keycap, isMac } from "./keycap";
import { anchorAt, shouldCut, splice, spokenText, type DictationAnchor, type Spliced } from "@/lib/dictation";
import { MODEL_PROBLEM, capture, downsample, joinFrames, micProblem, record, resample, speech, type Capture, type Recording, type SpeechStatus } from "./speech";
import { BTN_GHOST, BTN_SECONDARY_SM, FOCUS, FIELD, FIELD_FOCUS } from "./styles";
import { Shimmer } from "./work-ui";
import { ComposerEditor, type ComposerDictationHandle } from "./composer-editor";
import type { MentionPickerHandle } from "./mention-picker";
import { ProgressCircle } from "./context-control";
import { TOAST_CARD, TOAST_INNER, TOAST_TILE, ToastDismissButton } from "./toast-kit";
import { DictationProblem, dictationEngine, transcribeWithWispr, type DictationContext, type DictationEngine } from "./dictation-engine";

export function useSpeechStatus(): SpeechStatus {
  const [status, setStatus] = useState<SpeechStatus>(speech().status);
  useEffect(() => speech().subscribe(setStatus), []);
  return status;
}

export type TalkState = "idle" | "starting" | "listening" | "transcribing";

const MIC_START_MS = 10000;
const MIC_STUCK = "The microphone did not start. Close other apps using it and try again";

function transcribeWith(engine: DictationEngine, pcm: Float32Array, context?: DictationContext): Promise<string> {
  return engine === "wispr" ? transcribeWithWispr(pcm, context) : speech().transcribe(pcm);
}

function problemOf(e: unknown): string {
  return e instanceof DictationProblem ? e.message : MODEL_PROBLEM;
}

function prepare(engine: DictationEngine) {
  speech().unlock();
  if (engine === "device") speech().warm("stt");
}

function startMic<T>(open: () => Promise<T>, release: (value: T) => void): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let settled = false;
    const timer = window.setTimeout(() => {
      settled = true;
      reject(new DictationProblem(MIC_STUCK));
    }, MIC_START_MS);
    open().then(
      (value) => {
        window.clearTimeout(timer);
        if (settled) release(value);
        else resolve(value);
        settled = true;
      },
      (e: unknown) => {
        window.clearTimeout(timer);
        if (!settled) reject(e);
        settled = true;
      },
    );
  });
}

function micError(e: unknown): string {
  return e instanceof DictationProblem ? e.message : micProblem(e);
}

const NOISE = /^[\s.,!?-]*$/;

function cleanTranscript(text: string): string {
  const out = text.replace(/\[[^\]]*\]|\([^)]*(?:music|silence|blank|inaudible)[^)]*\)/gi, " ").replace(/\s+/g, " ").trim();
  return NOISE.test(out) ? "" : out;
}

export function useHoldToTalk(onText: (text: string) => void) {
  const rec = useRef<Recording | null>(null);
  const starting = useRef<Promise<void> | null>(null);
  const cancelled = useRef(false);
  const deliver = useRef(onText);
  deliver.current = onText;
  const [state, setState] = useState<TalkState>("idle");
  const [error, setError] = useState<string | null>(null);

  const engine = useRef<DictationEngine>("device");

  const start = useCallback(() => {
    if (rec.current || starting.current) return;
    setError(null);
    cancelled.current = false;
    engine.current = dictationEngine();
    prepare(engine.current);
    setState("starting");
    starting.current = startMic(record, (r) => r.cancel())
      .then((r) => {
        if (cancelled.current) {
          r.cancel();
          setState("idle");
          return;
        }
        rec.current = r;
        setState("listening");
      })
      .catch((e: unknown) => {
        setState("idle");
        setError(micError(e));
      })
      .finally(() => {
        starting.current = null;
      });
  }, []);

  const stop = useCallback(async () => {
    if (starting.current) await starting.current;
    const r = rec.current;
    rec.current = null;
    if (!r) return;
    setState("transcribing");
    try {
      const audio = await r.stop();
      if (cancelled.current || audio.length < 16000 * 0.3) {
        setState("idle");
        return;
      }
      const text = cleanTranscript(await transcribeWith(engine.current, audio));
      setState("idle");
      if (cancelled.current) return;
      if (text) deliver.current(text);
      else setError("Didn't catch that. Try again");
    } catch (e) {
      setState("idle");
      if (!cancelled.current) setError(problemOf(e));
    }
  }, []);

  const cancel = useCallback(() => {
    cancelled.current = true;
    const r = rec.current;
    rec.current = null;
    r?.cancel();
    setState("idle");
  }, []);

  useEffect(() => () => {
    cancelled.current = true;
    rec.current?.cancel();
    rec.current = null;
  }, []);

  return { state, error, start, stop, cancel, clearError: () => setError(null) };
}

type Segment = { frames: Float32Array[]; samples: number; audible: boolean; heard: number; text: string; final: boolean; closed: boolean };

type Dictation = {
  engine: DictationEngine;
  capture: Capture | null;
  rate: number;
  segments: Segment[];
  ended: boolean;
  working: boolean;
  floor: number;
  silentMs: number;
  lastInterim: number;
  total: number;
};

const INTERIM_GAP_MS = 250;
const MIN_SPOKEN_SECONDS = 0.3;
const PREROLL_SECONDS = 0.5;
const QUIET_SPEECH = 0.004;

function newSegment(): Segment {
  return { frames: [], samples: 0, audible: false, heard: 0, text: "", final: false, closed: false };
}

export type DictationHandlers = {
  context?: () => DictationContext;
  onText: (firm: string, provisional: string) => void;
  onDone: (text: string, failed: boolean) => void;
  onCancel: () => void;
};

export function useDictation(handlers: DictationHandlers) {
  const live = useRef<Dictation | null>(null);
  const on = useRef(handlers);
  on.current = handlers;
  const [state, setState] = useState<TalkState>("idle");
  const [error, setError] = useState<string | null>(null);

  const emit = (d: Dictation) => {
    const { firm, provisional } = spokenText(d.segments);
    on.current.onText(firm, provisional);
  };

  const finish = (d: Dictation, problem: string | null) => {
    if (live.current !== d) return;
    live.current = null;
    d.capture?.stop();
    const { firm } = spokenText(d.segments.map((s) => ({ text: s.final ? s.text : "", final: true })));
    const spokenSeconds = d.total / d.rate;
    setState("idle");
    on.current.onDone(firm, problem !== null);
    if (problem) setError(problem);
    else if (!firm && spokenSeconds >= MIN_SPOKEN_SECONDS) setError("Didn't catch that. Try again");
  };

  const pump = (d: Dictation) => {
    if (d.working || live.current !== d) return;
    const pending = d.segments.find((s) => s.closed && !s.final);
    const current = d.segments[d.segments.length - 1];
    if (pending) {
      const audio = joinFrames(pending.frames);
      pending.frames = [];
      if (!pending.audible || audio.length < d.rate * MIN_SPOKEN_SECONDS) {
        pending.text = "";
        pending.final = true;
        emit(d);
        pump(d);
        return;
      }
      d.working = true;
      const context = d.engine === "wispr" ? contextFor(d, pending) : undefined;
      void resample(audio, d.rate)
        .then((pcm) => transcribeWith(d.engine, pcm, context))
        .then(
          (text) => {
            d.working = false;
            if (live.current !== d) return;
            pending.text = cleanTranscript(text);
            pending.final = true;
            emit(d);
            pump(d);
          },
          (e: unknown) => {
            d.working = false;
            finish(d, problemOf(e));
          },
        );
      return;
    }
    if (d.ended) {
      finish(d, null);
      return;
    }
    if (d.engine !== "device" || !current.audible || current.samples - current.heard < d.rate * MIN_SPOKEN_SECONDS || performance.now() - d.lastInterim < INTERIM_GAP_MS) return;
    current.heard = current.samples;
    d.working = true;
    const audio = downsample(joinFrames(current.frames), d.rate, 16000);
    void speech()
      .transcribe(audio)
      .then(
        (text) => {
          d.working = false;
          d.lastInterim = performance.now();
          if (live.current !== d) return;
          if (!current.final) {
            current.text = cleanTranscript(text);
            emit(d);
          }
          pump(d);
        },
        (e: unknown) => {
          d.working = false;
          finish(d, problemOf(e));
        },
      );
  };

  const contextFor = (d: Dictation, segment: Segment): DictationContext => {
    const base = on.current.context?.() ?? {};
    const earlier = spokenText(d.segments.slice(0, d.segments.indexOf(segment)).map((s) => ({ text: s.text, final: true }))).firm;
    return { before: earlier ? `${base.before ?? ""} ${earlier}`.trim() : base.before, after: base.after };
  };

  const hear = (d: Dictation, frame: Float32Array) => {
    if (live.current !== d || d.ended) return;
    let sum = 0;
    for (let i = 0; i < frame.length; i++) sum += frame[i] * frame[i];
    const rms = Math.sqrt(sum / frame.length);
    const frameMs = (frame.length / d.rate) * 1000;
    const threshold = Math.max(0.012, d.floor * 3);
    const current = d.segments[d.segments.length - 1];
    const loud = rms > threshold;
    const audible = loud || rms > Math.max(QUIET_SPEECH, d.floor * 2);
    d.total += frame.length;
    current.frames.push(frame);
    current.samples += frame.length;
    if (audible) current.audible = true;
    while (!current.audible && current.frames.length > 1 && current.samples - current.frames[0].length >= d.rate * PREROLL_SECONDS) {
      current.samples -= current.frames.shift()!.length;
    }
    if (!loud) d.floor = rms < d.floor ? d.floor * 0.9 + rms * 0.1 : d.floor * 0.995 + rms * 0.005;
    d.silentMs = audible ? 0 : d.silentMs + frameMs;
    if (current.audible && shouldCut({ segmentMs: (current.samples / d.rate) * 1000, silentMs: d.silentMs })) {
      current.closed = true;
      d.segments.push(newSegment());
    }
    pump(d);
  };

  const start = useCallback(() => {
    if (live.current) return;
    setError(null);
    const engine = dictationEngine();
    prepare(engine);
    const d: Dictation = { engine, capture: null, rate: 16000, segments: [newSegment()], ended: false, working: false, floor: 0.004, silentMs: 0, lastInterim: 0, total: 0 };
    live.current = d;
    setState("starting");
    startMic(() => capture((frame) => hear(d, frame)), (c) => c.stop())
      .then((c) => {
        if (live.current !== d) {
          c.stop();
          return;
        }
        d.capture = c;
        d.rate = c.rate;
        if (d.ended) {
          finish(d, null);
          return;
        }
        setState("listening");
      })
      .catch((e: unknown) => {
        if (live.current !== d) return;
        live.current = null;
        setState("idle");
        on.current.onCancel();
        setError(micError(e));
      });
  }, []);

  const stop = useCallback(() => {
    const d = live.current;
    if (!d || d.ended) return;
    d.ended = true;
    if (!d.capture) return;
    d.capture.stop();
    const current = d.segments[d.segments.length - 1];
    current.closed = true;
    setState("transcribing");
    pump(d);
  }, []);

  const cancel = useCallback(() => {
    const d = live.current;
    if (!d) return;
    live.current = null;
    d.capture?.stop();
    setState("idle");
    on.current.onCancel();
  }, []);

  useEffect(
    () => () => {
      live.current?.capture?.stop();
      live.current = null;
    },
    [],
  );

  return { state, error, start, stop, cancel, clearError: () => setError(null) };
}

const TALK_TEXT: Record<Exclude<TalkState, "idle">, string> = {
  starting: "Waking up the microphone",
  listening: "Listening",
  transcribing: "Turning your voice into words",
};

export function TalkStatus({ state, hint, onCancel, className }: { state: TalkState; hint?: React.ReactNode; onCancel: () => void; className?: string }) {
  const model = useSpeechStatus().loading.stt;
  if (state === "idle") return null;
  const preparing = model !== null && state !== "starting";
  return (
    <div role="status" aria-live="polite" className={cn("flex items-center gap-2 text-w-sm", className)}>
      <Microphone size={14} weight="fill" className={cn("shrink-0", state === "listening" ? "text-w-coral" : "text-w-muted")} />
      <Shimmer className={cn("font-semibold leading-none", state === "listening" ? "shrink-0" : "min-w-0 truncate")}>{TALK_TEXT[state]}</Shimmer>
      {preparing && (
        <span className="inline-flex min-w-0 items-center gap-1.5 text-w-xs leading-none text-w-muted" title={`Loading voice model (${Math.round(model)}%) - downloads once, then works offline`}>
          <ProgressCircle value={model / 100} size={14} title={`${Math.round(model)}% ready`} />
          <span className="truncate">Loading voice</span>
        </span>
      )}
      {state === "listening" && hint && !preparing && <span className="hidden min-w-0 items-center gap-1 truncate text-w-xs text-w-muted sm:inline-flex">{hint}</span>}
      <button type="button" onClick={onCancel} className={cn(BTN_GHOST, "ml-auto h-7 shrink-0 px-2! py-0! text-w-xs! font-semibold hover:text-w-strong!")}>
        Cancel <Keycap size="sm">Esc</Keycap>
      </button>
    </div>
  );
}

export function SpokenMark({ call = false, className }: { call?: boolean; className?: string }) {
  return (
    <span title={call ? "Said on a live voice call" : "Sent by voice"} className={cn("inline-flex items-center gap-0.5 text-w-2xs text-w-muted", className)}>
      {call ? <Phone size={11} weight="bold" /> : <Microphone size={11} weight="bold" />}
      {call ? "on a call" : "spoken"}
    </span>
  );
}

export function SpeechPill({ status, talk, onCancel }: { status: SpeechStatus; talk: TalkState; onCancel: () => void }) {
  const load = status.loading.stt ?? status.loading.tts;
  const key = talk !== "idle" ? `talk-${talk}` : load !== null ? "speech-load" : status.speaking ? "speech-speaking" : status.error ? "speech-error" : "idle";
  const show = key !== "idle";
  return (
    <MotionConfig reducedMotion="user">
      <div className="pointer-events-none fixed bottom-[max(5.5rem,calc(5rem+env(safe-area-inset-bottom)))] right-[max(0.75rem,env(safe-area-inset-right))] z-30 flex max-w-[calc(100vw-1.5rem)] justify-end sm:absolute sm:bottom-24 sm:right-4">
        <AnimatePresence>
          {show && (
            <motion.div
              key="speech-pill"
              role={status.error && talk === "idle" && load === null && !status.speaking ? "alert" : "status"}
              {...BOTTOM_TOAST_MOTION}
              className={cn(
                TOAST_CARD,
                "w-full max-w-[min(25rem,calc(100vw-1.5rem))] sm:w-auto",
              )}
            >
              {status.error && talk === "idle" && load === null && !status.speaking && (
                <ToastDismissButton onClick={() => speech().clearError()} />
              )}
              <div className={TOAST_INNER}>
                <AnimatePresence mode="wait" initial={false}>
                  <motion.div key={key} {...SWAP_MOTION} className="flex items-center gap-2.5 p-2">
                    {talk !== "idle" ? (
                      <TalkStatus
                        state={talk}
                        onCancel={onCancel}
                        hint={
                          <>
                            Release <Keycap size="sm">V</Keycap> to add the words
                          </>
                        }
                        className="w-full px-1 py-0.5"
                      />
                    ) : load !== null ? (
                      <>
                        <span className={cn(TOAST_TILE, "bg-w-aqua text-w-link")}>
                          <ProgressCircle value={load / 100} size={18} title={`${Math.round(load)}% ready`} />
                        </span>
                        <span className="min-w-0 flex-1 py-0.5 pr-1 leading-tight">
                          <span className="block truncate text-w-sm font-semibold text-w-strong">On-device voice</span>
                          <Shimmer className="block truncate text-w-xs font-medium">
                            {status.loading.stt !== null ? "Loading listening model" : "Loading speaking model"}
                          </Shimmer>
                        </span>
                      </>
                    ) : status.speaking ? (
                      <>
                        <span className={cn(TOAST_TILE, "bg-w-mint text-w-ok")}>
                          <SpeakerHigh size={15} weight="duotone" />
                        </span>
                        <Shimmer className="text-w-sm font-semibold text-w-strong">Speaking</Shimmer>
                        <button type="button" onClick={() => speech().stop()} className={cn(BTN_SECONDARY_SM, "ml-1 h-7 px-2.5")}>
                          Stop
                        </button>
                      </>
                    ) : status.error ? (
                      <>
                        <span className={cn(TOAST_TILE, "bg-w-rose text-w-danger")}>
                          <WarningCircle size={15} weight="duotone" />
                        </span>
                        <span className="min-w-0 flex-1 pr-1 truncate text-w-sm font-medium text-w-strong">{status.error}</span>
                      </>
                    ) : null}
                  </motion.div>
                </AnimatePresence>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </MotionConfig>
  );
}

type FieldProps = {
  value: string;
  onChange: (value: string) => void;
  onDictated?: () => void;
  multiline?: boolean;
  composer?: boolean;
  className?: string;
  placeholder?: string;
  ariaLabel?: string;
  inputRef?: React.RefObject<HTMLElement | null>;
  onKey?: (e: React.KeyboardEvent<HTMLElement>) => boolean;
  onEscape?: () => void;
  tools?: { start?: React.ReactNode; end?: React.ReactNode };
  mention?: MentionPickerHandle;
};

const COMPOSER_MAX_HEIGHT = 176;
const COMPOSER_MAX_SHARE = 0.36;

export function pushKeys(): string[] {
  return isMac() ? ["\u2303", "V"] : ["Alt", "V"];
}

export function isDictationKey(e: { code: string; altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }): boolean {
  if (e.code !== "KeyV" || e.metaKey || e.shiftKey) return false;
  return isMac() ? e.ctrlKey !== e.altKey : e.altKey && !e.ctrlKey;
}

export function isDictationRelease(e: { code: string; key: string }): boolean {
  return e.code === "KeyV" || e.key === "Control" || e.key === "Alt";
}

export function PushToTalkKeys({ size = "sm" }: { size?: "sm" | "md" }) {
  return (
    <span className="inline-flex items-center gap-0.5">
      {pushKeys().map((k) => (
        <Keycap key={k} size={size}>
          {k}
        </Keycap>
      ))}
    </span>
  );
}

const TAP_MS = 350;

function warmDevice() {
  if (dictationEngine() === "device") speech().warm("stt");
}

export function VoiceField({ value, onChange, onDictated, multiline, composer, className, placeholder, ariaLabel, inputRef, onKey, onEscape, tools, mention }: FieldProps) {
  const stacked = !!composer && (!!tools || !!mention);
  const latest = useRef(value);
  latest.current = value;
  const rootRef = useRef<HTMLDivElement | null>(null);
  const composerHandle = useRef<ComposerDictationHandle | null>(null);
  const box = useRef<HTMLTextAreaElement | HTMLInputElement | null>(null);
  const mirror = useRef<HTMLDivElement | null>(null);
  const anchor = useRef<DictationAnchor | null>(null);
  const composerDictating = useRef(false);
  const original = useRef("");
  const caretTo = useRef<number | null>(null);
  const written = useRef<string | null>(null);
  const sendAfter = useRef(false);
  const [shown, setShown] = useState<Spliced | null>(null);
  const attach = useCallback(
    (el: HTMLTextAreaElement | HTMLInputElement | null) => {
      box.current = el;
      if (inputRef) inputRef.current = el;
    },
    [inputRef],
  );
  const write = (next: Spliced) => {
    caretTo.current = next.end;
    written.current = next.value;
    onChange(next.value);
  };
  const { state, start, stop, cancel, error, clearError } = useDictation({
    context: () => (anchor.current ? { before: anchor.current.before, after: anchor.current.after } : {}),
    onText: (firm, provisional) => {
      if (composerDictating.current) {
        composerHandle.current?.update(firm, provisional);
        return;
      }
      if (!anchor.current) return;
      const next = splice(anchor.current, firm, provisional);
      setShown(next);
      write(next);
    },
    onDone: (text, failed) => {
      if (composerDictating.current) {
        composerDictating.current = false;
        if (failed) sendAfter.current = false;
        composerHandle.current?.finish(text, failed);
        if (text && !failed) onDictated?.();
        return;
      }
      const at = anchor.current;
      anchor.current = null;
      written.current = null;
      if (failed) sendAfter.current = false;
      setShown(null);
      if (!at) return;
      if (!text) {
        caretTo.current = null;
        onChange(original.current);
        return;
      }
      write(splice(at, text, ""));
      onDictated?.();
    },
    onCancel: () => {
      if (composerDictating.current) {
        composerDictating.current = false;
        sendAfter.current = false;
        composerHandle.current?.cancel();
        return;
      }
      const had = anchor.current;
      anchor.current = null;
      written.current = null;
      sendAfter.current = false;
      setShown(null);
      caretTo.current = null;
      if (had) onChange(original.current);
    },
  });
  const begin = () => {
    if (composer) {
      if (composerDictating.current) return;
      composerDictating.current = true;
      composerHandle.current?.begin();
      start();
      return;
    }
    if (anchor.current) return;
    const el = box.current;
    const now = latest.current;
    anchor.current = el && document.activeElement === el ? anchorAt(now, el.selectionStart, el.selectionEnd) : anchorAt(now, null, null);
    original.current = now;
    written.current = now;
    start();
  };
  const busy = state !== "idle";
  const sendWhenDone = () => {
    sendAfter.current = true;
    stop();
  };
  useEffect(() => {
    if (composer) return;
    if (!anchor.current || written.current === null || value === written.current) return;
    anchor.current = null;
    written.current = null;
    sendAfter.current = false;
    setShown(null);
    cancel();
  }, [composer, value, cancel]);
  useEffect(() => {
    const form = composer ? rootRef.current?.closest("form") : box.current?.form;
    if (!busy || !form) return;
    const hold = (e: SubmitEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      sendWhenDone();
    };
    form.addEventListener("submit", hold, true);
    return () => form.removeEventListener("submit", hold, true);
  });
  useEffect(() => {
    if (busy || !sendAfter.current) return;
    sendAfter.current = false;
    if (composer) composerHandle.current?.submitForm();
    else box.current?.form?.requestSubmit();
  }, [busy, value, composer]);
  useLayoutEffect(() => {
    const el = box.current;
    const caret = caretTo.current;
    if (el && caret !== null) {
      caretTo.current = null;
      if (document.activeElement === el) el.setSelectionRange(caret, caret);
      else if (anchor.current && !anchor.current.after) el.scrollTop = el.scrollHeight;
    }
    if (el && mirror.current) {
      const look = getComputedStyle(el);
      for (const side of ["Top", "Right", "Bottom", "Left"] as const) {
        mirror.current.style[`border${side}Width`] = look[`border${side}Width`];
        mirror.current.style[`padding${side}`] = look[`padding${side}`];
      }
      mirror.current.scrollTop = el.scrollTop;
      mirror.current.scrollLeft = el.scrollLeft;
    }
  }, [value, shown]);
  const syncMirror = (e: React.UIEvent<HTMLTextAreaElement | HTMLInputElement>) => {
    if (!mirror.current) return;
    mirror.current.scrollTop = e.currentTarget.scrollTop;
    mirror.current.scrollLeft = e.currentTarget.scrollLeft;
  };
  const fitMirror = (div: HTMLDivElement | null) => {
    mirror.current = div;
    const el = box.current;
    if (!div || !el) return;
    const look = getComputedStyle(el);
    for (const side of ["Top", "Right", "Bottom", "Left"] as const) {
      div.style[`border${side}Width`] = look[`border${side}Width`];
      div.style[`padding${side}`] = look[`padding${side}`];
    }
    div.scrollTop = el.scrollTop;
    div.scrollLeft = el.scrollLeft;
  };
  const provisional = !composer && shown && shown.provisionalStart < shown.end && shown.value === value ? shown : null;
  const pressedAt = useRef(0);
  const latched = useRef(false);
  const viaKeys = useRef(false);
  const live = useRef(state);
  live.current = state;

  useEffect(() => {
    if (!busy) {
      latched.current = false;
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e)) return;
      takeEscape(e);
      e.stopPropagation();
      cancel();
    };
    const onUp = (e: KeyboardEvent) => {
      if (!viaKeys.current || !isDictationRelease(e)) return;
      viaKeys.current = false;
      void stop();
    };
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onUp, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onUp, true);
    };
  }, [busy, cancel, stop]);

  const pushToTalk = (e: { altKey: boolean; code: string; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean; repeat: boolean; preventDefault: () => void }): boolean => {
    if (!isDictationKey(e)) return false;
    e.preventDefault();
    if (e.repeat || busy) return true;
    viaKeys.current = true;
    begin();
    return true;
  };

  const tip = error ?? (state === "transcribing" ? "Finishing the words" : state === "listening" ? "Tap to stop" : `Tap or hold to talk (${pushKeys().join(" ")} while typing)`);
  const field = `block w-full py-1 pl-2.5 pr-10 text-w-sm leading-5 min-h-8 outline-hidden placeholder:text-w-faint ${FIELD} ${FIELD_FOCUS}`;
  const shape = multiline ? "min-h-20 resize-none" : "";
  const look = cn(field, shape, provisional && "text-transparent caret-w-strong");
  const hint = viaKeys.current ? (
    <>
      Release <PushToTalkKeys /> to stop
    </>
  ) : (
    "Tap the mic to stop"
  );
  const shared = {
    "aria-label": ariaLabel,
    placeholder: busy ? `${TALK_TEXT[state]}...` : placeholder,
    value,
    readOnly: busy,
    onChange: (e: React.ChangeEvent<HTMLTextAreaElement | HTMLInputElement>) => onChange(e.target.value),
    onScroll: syncMirror,
  };
  const mic = (
    <button
      type="button"
      title={tip}
      aria-label={state === "listening" ? "Stop dictating" : "Talk"}
      aria-pressed={state === "listening"}
      onPointerEnter={warmDevice}
      onFocus={warmDevice}
      onPointerDown={(e) => {
        e.preventDefault();
        if (state === "transcribing") return;
        if (latched.current) {
          latched.current = false;
          pressedAt.current = 0;
          void stop();
          return;
        }
        e.currentTarget.setPointerCapture(e.pointerId);
        pressedAt.current = Date.now();
        viaKeys.current = false;
        begin();
      }}
      onPointerUp={() => {
        if (!pressedAt.current) return;
        const tapped = Date.now() - pressedAt.current < TAP_MS;
        pressedAt.current = 0;
        if (!tapped) void stop();
        else if (live.current !== "idle") latched.current = true;
      }}
      onPointerCancel={() => {
        pressedAt.current = 0;
        if (!latched.current) void stop();
      }}
      onKeyDown={(e) => {
        if (e.key !== "Enter" && e.key !== " ") return;
        e.preventDefault();
        if (busy) void stop();
        else begin();
      }}
      className={cn(
        "grid shrink-0 place-items-center transition-colors duration-150",
        !stacked && "absolute",
        stacked ? "size-7 rounded-lg touch:size-9" : composer ? "bottom-1 right-1 size-7 rounded-lg touch:size-9" : "right-1.5 h-7 w-7 rounded-md",
        !composer && (multiline ? "top-1.5" : "top-1/2 -translate-y-1/2"),
        state === "listening" ? "bg-w-coral text-w-strong" : busy ? "bg-w-sand text-w-muted" : "text-w-text2 hover:bg-w-sand hover:text-w-strong",
      )}
    >
      <Microphone size={15} weight={busy ? "fill" : "bold"} />
    </button>
  );
  return (
    <div ref={rootRef} data-composer-shell="" className={cn("relative min-w-0 flex-1", stacked && "flex flex-col", className)}>
      <div className={stacked ? "relative" : "contents"}>
      {composer ? (
        <ComposerEditor
          ref={composerHandle}
          value={value}
          onChange={onChange}
          readOnly={busy}
          placeholder={busy ? `${TALK_TEXT[state]}...` : placeholder}
          ariaLabel={ariaLabel}
          inputRef={inputRef}
          onRawKey={pushToTalk}
          onKey={onKey ?? mention?.onKey}
          onEscape={onEscape}
          mentionSets={mention?.sets}
          onMentionQuery={mention?.onQuery}
          onSubmit={() => {
            if (busy) sendWhenDone();
            else composerHandle.current?.submitForm();
          }}
          className={cn(!stacked && "[&_.ProseMirror]:pr-11")}
        />
      ) : multiline ? (
        <textarea {...shared} ref={attach} onKeyDown={(e) => void pushToTalk(e)} className={look} />
      ) : (
        <input {...shared} ref={attach} onKeyDown={(e) => void pushToTalk(e)} className={look} />
      )}
      {provisional && (
        <div
          ref={fitMirror}
          aria-hidden
          className={cn(
            "pointer-events-none absolute inset-0 overflow-hidden rounded-lg border-solid border-transparent text-w-base",
            multiline ? "whitespace-pre-wrap wrap-break-word" : "whitespace-pre",
          )}
        >
          {provisional.value.slice(0, provisional.provisionalStart)}
          <span className="text-w-quiet">{provisional.value.slice(provisional.provisionalStart, provisional.end)}</span>
          {provisional.value.slice(provisional.end)}
          {"\u200b"}
        </div>
      )}
      </div>
      {stacked ? (
        <div data-composer-bar="" className="flex items-center gap-1 px-2 pb-2 pt-0.5">
          {tools?.start}
          {mention && (
            <button
              type="button"
              disabled={busy}
              aria-label="Mention someone"
              aria-pressed={mention.open}
              title={mention.open ? "Close mentions" : "Mention agent or teammate (@)"}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => composerHandle.current?.triggerMention("@")}
              className={cn(
                "grid size-7 shrink-0 place-items-center rounded-lg outline-hidden transition-colors duration-150 disabled:pointer-events-none disabled:opacity-45 touch:size-9",
                mention.open
                  ? "bg-w-sand text-w-strong shadow-[inset_0_0_0_1px_rgb(var(--w-line2))]"
                  : "text-w-text2 hover:bg-w-sand hover:text-w-strong",
                FOCUS,
              )}
            >
              <svg viewBox="0 0 16 16" width={15} height={15} fill="none" stroke="currentColor" strokeWidth={1.65} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                <circle cx="8" cy="8" r="2.65" />
                <path d="M10.65 5.35V8.3a1.75 1.75 0 0 0 3.5 0V8a6.15 6.15 0 1 0-2.65 5.05" />
              </svg>
            </button>
          )}
          <span className="min-w-0 flex-1" />
          {mic}
          {tools?.end}
        </div>
      ) : (
        mic
      )}
      {busy && (
        <TalkStatus
          state={state}
          onCancel={cancel}
          hint={hint}
          className="absolute inset-x-0 bottom-full z-10 mb-1 rounded-lg border-2 border-w-line2 bg-w-paper px-2.5 py-1 shadow-xs"
        />
      )}
      {!busy && error && (
        <p role="alert" className="absolute inset-x-0 bottom-full z-10 mb-1 flex items-start gap-2 rounded-lg border-2 border-w-line2 bg-w-paper px-2.5 py-1.5 text-w-xs text-w-text2 shadow-xs">
          <Microphone size={13} weight="bold" className="mt-0.5 shrink-0 text-w-warn" />
          <span className="min-w-0 flex-1">{error}</span>
          <button type="button" aria-label="Dismiss" onClick={clearError} className="grid h-5 w-5 shrink-0 place-items-center rounded text-w-muted hover:bg-w-sand hover:text-w-strong touch:h-7 touch:w-7">
            <X size={11} weight="bold" />
          </button>
        </p>
      )}
    </div>
  );
}

export function MicCheck() {
  const [state, setState] = useState<"idle" | "checking" | "ok" | string>("idle");
  const check = async () => {
    setState("checking");
    try {
      if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) throw new Error("insecure");
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      stream.getTracks().forEach((t) => t.stop());
      setState("ok");
    } catch (e) {
      setState(micProblem(e));
    }
  };
  return (
    <div className="flex flex-col items-end gap-1">
      <button type="button" onClick={() => void check()} disabled={state === "checking"} className={BTN_SECONDARY_SM}>
        <Microphone size={12} weight="bold" />
        {state === "checking" ? <Shimmer>Checking</Shimmer> : "Check microphone"}
      </button>
      {state === "ok" && <span role="status" className="text-w-xs text-w-teal">The microphone works.</span>}
      {state !== "idle" && state !== "checking" && state !== "ok" && (
        <span role="alert" className="max-w-[18rem] text-right text-w-xs text-w-text2">
          {state}
        </span>
      )}
    </div>
  );
}
