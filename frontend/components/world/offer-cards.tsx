"use client";

import { useState } from "react";
import { cn } from "@/lib/utils";
import {
  worldApi,
  type AgentMessage,
  type CardState,
  type OutcomeOfferAnswer,
  type OutcomeOfferMeta,
  type RuleOfferAnswer,
  type RuleOfferMeta,
} from "@/lib/world";
import { TextArea } from "./controls";
import { HoldConfirmButton, LiveActionCard } from "./live-action-card";
import { SETUP_EVENT } from "./setup-hint";
import { Shimmer } from "./shimmer";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS, INPUT } from "./styles";
import { SOLO } from "@/lib/edition";

const RULE_SCOPES: { value: "all" | "talk" | "work"; label: string }[] = [
  { value: "all", label: "Always" },
  { value: "talk", label: "Chat" },
  { value: "work", label: "Tasks" },
];

export function RuleOfferCard({
  agentId,
  agentName,
  messageId,
  offer,
  answered,
  canAct,
  isAdmin,
  highlighted = false,
  stacked = false,
  onUpdated,
}: {
  agentId: string;
  agentName: string;
  messageId: string;
  offer: RuleOfferMeta;
  answered?: RuleOfferAnswer | null;
  canAct: boolean;
  isAdmin: boolean;
  highlighted?: boolean;
  stacked?: boolean;
  onUpdated: (message: AgentMessage) => void;
}) {
  const defaultTarget: "agent" | "all" | "org" =
    offer.target === "org" && isAdmin && !SOLO ? "org" : offer.target === "all" || offer.target === "org" ? "all" : "agent";
  const [body, setBody] = useState(offer.body);
  const [scope, setScope] = useState<"all" | "talk" | "work">(offer.scope ?? "all");
  const [target, setTarget] = useState<"agent" | "all" | "org">(defaultTarget);
  const [busy, setBusy] = useState<"save" | "dismiss" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const broadTarget: "all" | "org" = isAdmin && !SOLO ? "org" : "all";
  const broadLabel = isAdmin && !SOLO ? "Whole org" : "All agents";

  const submit = async (action: "save" | "dismiss") => {
    if (busy || !canAct) return;
    if (action === "save" && !body.trim()) {
      setError("Write the rule text before saving.");
      return;
    }
    setBusy(action);
    setError(null);
    try {
      const res = await worldApi.answerRuleOffer(
        agentId,
        messageId,
        action === "save" ? { action, body: body.trim(), scope, target } : { action },
      );
      onUpdated(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save that rule. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const targetLabel =
    answered?.target === "agent"
      ? `just ${agentName}`
      : answered?.target === "org"
        ? "everyone in this organization"
        : "all your agents";

  const broad = target !== "agent";
  const cardState: CardState = {
    status: answered ? (answered.status === "dismissed" ? "dismissed" : "settled") : busy ? "running" : error ? "failed" : "waiting",
    risk: broad ? "high" : "low",
    policy_note: broad
      ? target === "org"
        ? "Applies across your organization"
        : "Applies to all your agents"
      : null,
    steps: [
      {
        id: "rule-offer",
        label: "Save standing rule",
        service: "rules",
        detail: (answered?.body ?? body).slice(0, 88),
        status: answered
          ? answered.status === "dismissed"
            ? "pending"
            : "done"
          : busy === "save"
            ? "running"
            : error
              ? "failed"
              : "pending",
        error: error ?? null,
      },
    ],
  };

  return (
    <LiveActionCard
      state={cardState}
      title="Save as rule"
      runningTitle={busy === "dismiss" ? "Dismissing" : "Saving rule"}
      rationale={offer.reason}
      receiptTitle={answered?.status === "dismissed" ? "Rule suggestion dismissed" : `Saved as rule for ${targetLabel}`}
      receiptExtra={
        answered && answered.status !== "dismissed" ? (
          <button
            type="button"
            onClick={() => window.dispatchEvent(new CustomEvent(SETUP_EVENT, { detail: "page:rules" }))}
            className={cn("shrink-0 rounded-md text-w-xs font-semibold text-w-link underline underline-offset-4 hover:text-w-strong", FOCUS)}
          >
            View in Rules
          </button>
        ) : null
      }
      highlighted={highlighted}
      stacked={stacked}
      running={busy !== null}
      error={error}
      onRetry={error ? () => void submit("save") : undefined}
      collapsedDetail={<p className="mt-2 text-w-xs text-w-text">{answered?.body ?? offer.body}</p>}
      footer={
        canAct ? (
          <>
            <button type="button" disabled={busy !== null} onClick={() => void submit("dismiss")} className={BTN_SECONDARY_SM}>
              {busy === "dismiss" ? <Shimmer>Dismissing</Shimmer> : "Not now"}
            </button>
            {broad ? (
              <HoldConfirmButton
                label="Hold to save rule"
                confirmLabel="Click again to save rule"
                busyLabel="Saving"
                busy={busy === "save"}
                disabled={busy !== null || !body.trim()}
                onConfirm={() => void submit("save")}
              />
            ) : (
              <button type="button" disabled={busy !== null || !body.trim()} onClick={() => void submit("save")} className={BTN_PRIMARY_SM}>
                {busy === "save" ? <Shimmer>Saving</Shimmer> : "Save as rule"}
              </button>
            )}
          </>
        ) : null
      }
    >
      {offer.domain && (
        <p className="mt-1 text-w-xs text-w-muted">
          Domain: <span className="font-mono text-w-text2">{offer.domain}</span>
        </p>
      )}
      {canAct ? (
        <>
          <label htmlFor={`rule-offer-${messageId}`} className="sr-only">
            Rule text
          </label>
          <TextArea
            minRows={2}
            maxRows={8}
            id={`rule-offer-${messageId}`}
            value={body}
            disabled={busy !== null}
            onChange={(e) => {
              setBody(e.target.value);
              if (error) setError(null);
            }}
            className={cn(INPUT, "mt-2 w-full py-2 text-w-sm leading-snug")}
          />

          <div className="mt-2 flex flex-wrap items-center gap-2">
            <div role="radiogroup" aria-label="Who follows this rule" className="inline-flex max-w-full flex-wrap rounded-lg border-2 border-w-line bg-w-paper p-0.5">
              <button
                type="button"
                role="radio"
                aria-checked={target === "agent"}
                disabled={busy !== null}
                onClick={() => setTarget("agent")}
                className={cn(
                  "rounded-md px-2.5 py-1 text-w-xs font-semibold transition-colors",
                  FOCUS,
                  target === "agent" ? "bg-w-card text-w-strong shadow-xs" : "text-w-muted hover:text-w-strong",
                )}
              >
                Just {agentName}
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={target !== "agent"}
                disabled={busy !== null}
                onClick={() => setTarget(broadTarget)}
                className={cn(
                  "rounded-md px-2.5 py-1 text-w-xs font-semibold transition-colors",
                  FOCUS,
                  target !== "agent" ? "bg-w-card text-w-strong shadow-xs" : "text-w-muted hover:text-w-strong",
                )}
              >
                {broadLabel}
              </button>
            </div>

            <div role="radiogroup" aria-label="When it applies" className="inline-flex max-w-full flex-wrap rounded-lg border-2 border-w-line bg-w-paper p-0.5">
              {RULE_SCOPES.map((item) => (
                <button
                  key={item.value}
                  type="button"
                  role="radio"
                  aria-checked={scope === item.value}
                  disabled={busy !== null}
                  onClick={() => setScope(item.value)}
                  className={cn(
                    "rounded-md px-2 py-1 text-w-xs font-semibold transition-colors",
                    FOCUS,
                    scope === item.value ? "bg-w-card text-w-strong shadow-xs" : "text-w-muted hover:text-w-strong",
                  )}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>
        </>
      ) : (
        <p className="mt-2 text-w-sm text-w-text">{offer.body}</p>
      )}
    </LiveActionCard>
  );
}

export function OutcomeOfferCard({
  agentId,
  messageId,
  offer,
  answered,
  canAct,
  highlighted = false,
  stacked = false,
  onUpdated,
}: {
  agentId: string;
  messageId: string;
  offer: OutcomeOfferMeta;
  answered?: OutcomeOfferAnswer | null;
  canAct: boolean;
  highlighted?: boolean;
  stacked?: boolean;
  onUpdated: (message: AgentMessage, reply?: AgentMessage | null) => void;
}) {
  const [busy, setBusy] = useState<"accept" | "dismiss" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const respond = async (action: "accept" | "dismiss") => {
    if (busy || !canAct) return;
    setBusy(action);
    setError(null);
    try {
      const res = await worldApi.answerOutcomeOffer(agentId, messageId, action);
      onUpdated(res.message, res.reply);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not send that choice. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const cardState: CardState = {
    status: answered ? (answered.status === "dismissed" ? "dismissed" : "settled") : busy ? "running" : error ? "failed" : "waiting",
    risk: "low",
    steps: [
      {
        id: "outcome-offer",
        label: offer.title,
        service: "task",
        status: answered
          ? answered.status === "dismissed"
            ? "pending"
            : "done"
          : busy === "accept"
            ? "running"
            : error
              ? "failed"
              : "pending",
        error: error ?? null,
      },
    ],
  };

  return (
    <LiveActionCard
      state={cardState}
      title={offer.title}
      runningTitle={busy === "dismiss" ? "Dismissing" : "Starting"}
      rationale={offer.summary}
      receiptTitle={answered?.status === "dismissed" ? `${offer.title} - dismissed` : offer.title}
      highlighted={highlighted}
      stacked={stacked}
      running={busy !== null}
      error={error}
      onRetry={error ? () => void respond("accept") : undefined}
      collapsedDetail={<p className="mt-1.5 text-w-xs text-w-text2">{offer.summary}</p>}
      footer={
        canAct ? (
          <>
            <button type="button" disabled={busy !== null} onClick={() => void respond("dismiss")} className={BTN_SECONDARY_SM}>
              {busy === "dismiss" ? <Shimmer>Dismissing</Shimmer> : "Not now"}
            </button>
            <button type="button" disabled={busy !== null} onClick={() => void respond("accept")} className={BTN_PRIMARY_SM}>
              {busy === "accept" ? <Shimmer>Starting</Shimmer> : offer.accept_label}
            </button>
          </>
        ) : null
      }
    >
      {canAct && (
        <p className="mt-2 wrap-break-word rounded-lg border border-w-line bg-w-paper px-2.5 py-1.5 text-w-xs text-w-muted">
          Sends as you: <span className="text-w-text">&ldquo;{offer.accept_message}&rdquo;</span>
        </p>
      )}
    </LiveActionCard>
  );
}
