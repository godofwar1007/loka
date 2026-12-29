export type OutcomeTone = "ok" | "quiet" | "warn" | "danger";
export type OutcomePattern = "full" | "cut" | "ceiling" | "gap" | "flat" | "wall";

export interface ReplyFailure {
  kind: string | null;
  timedOut: boolean;
  resetsAt: string | null;
}

export interface ReplyOutcome {
  label: string;
  hint: string | null;
  tone: OutcomeTone;
  pattern: OutcomePattern;
}

export const FINISHED: ReplyOutcome = { label: "Done", hint: null, tone: "ok", pattern: "full" };
export const STOPPED: ReplyOutcome = { label: "Stopped", hint: null, tone: "quiet", pattern: "cut" };

export const QUIET_AFTER_SECS = 90;

const warn = (label: string, hint: string, pattern: OutcomePattern): ReplyOutcome => ({ label, hint, tone: "warn", pattern });
const danger = (label: string, hint: string, pattern: OutcomePattern = "wall"): ReplyOutcome => ({ label, hint, tone: "danger", pattern });

export const FAILURE_OUTCOMES: Readonly<Record<string, ReplyOutcome>> = {
  usage_limit: warn("Usage limit reached", "Switch models, or wait for the reset", "ceiling"),
  rate_limited: warn("Too many requests", "Send again in a few minutes", "ceiling"),
  overloaded: warn("Provider is busy", "Send again in a moment", "flat"),
  stream_stalled: danger("Reply stalled", "Start a fresh conversation", "flat"),
  network: warn("Connection lost", "Check the device, then send again", "gap"),
  session_missing: danger("Lost the conversation", "Reset context to continue", "gap"),
  auth: danger("Sign-in needed", "Sign in on the device, or check Keys"),
  missing_scope: danger("Sign-in lacks access", "Use a key with full access"),
  billing: danger("Out of credits", "Top up, then send again"),
  context_too_long: danger("Chat is too long", "Reset context to continue"),
  cli_missing: danger("Coding tool not found", "Install it on the device"),
  cli_outdated: danger("Coding tool is outdated", "Update it on the device"),
  permissions: danger("Permission mode refused", "Pick another model, or set Read only"),
  vault: danger("Could not read a key", "Unlock 1Password on your Mac"),
  disk_full: danger("Disk is full", "Free up space on the device"),
};

const TIMED_OUT = warn("Ran out of time", "Try a smaller step", "cut");
const UNKNOWN: ReplyOutcome = { label: "Something went wrong", hint: null, tone: "danger", pattern: "wall" };

export function resetTime(resetsAt: string | null | undefined, now = Date.now()): string | null {
  const at = resetsAt ? Date.parse(resetsAt) : NaN;
  if (!Number.isFinite(at) || at <= now) return null;
  const sameDay = new Date(at).toDateString() === new Date(now).toDateString();
  return new Date(at).toLocaleString(undefined, { ...(sameDay ? {} : { weekday: "short" as const }), hour: "numeric", minute: "2-digit" });
}

export function failureOutcome(failure: ReplyFailure, now = Date.now()): ReplyOutcome {
  const known = failure.kind ? FAILURE_OUTCOMES[failure.kind] : undefined;
  const base = known ?? (failure.timedOut ? TIMED_OUT : UNKNOWN);
  const resets = base.pattern === "ceiling" ? resetTime(failure.resetsAt, now) : null;
  return resets ? { ...base, label: `${base.label.replace(/ reached$/, "")}, resets ${resets}` } : base;
}

export function failureFromPayload(type: string, payload: Record<string, unknown>): ReplyFailure {
  return {
    kind: typeof payload.failure === "string" ? payload.failure : null,
    timedOut: type === "run.timed_out",
    resetsAt: typeof payload.resets_at === "string" ? payload.resets_at : null,
  };
}

export function quietFor(secs: number): string | null {
  if (secs < QUIET_AFTER_SECS) return null;
  const minutes = Math.floor(secs / 60);
  return `quiet for ${minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h`}`;
}
