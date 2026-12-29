"use client";

import { useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Terminal, Trash } from "@phosphor-icons/react";
import { qk } from "@/lib/query-keys";
import { cn } from "@/lib/utils";
import { worldApi, type CommandRule, type WorldAgent } from "@/lib/world";
import { WSelect } from "./controls";
import { ErrorState, errorText } from "./error-ui";
import { EmptyState, InfoNote } from "./settings-shell";
import { BTN_PRIMARY_SM, INPUT_SM, PILL_DANGER, PILL_OK, PILL_WARN } from "./styles";

const EMPTY_AGENTS: WorldAgent[] = [];
const EVERYONE = "all";

const KIND_LABEL: Record<CommandRule["kind"], string> = { allow: "Allow", deny: "Block" };
const KIND_STYLE: Record<CommandRule["kind"], string> = { allow: PILL_OK, deny: PILL_DANGER };

export function CommandRulesPanel({ ownerId }: { ownerId: string }) {
  const queryClient = useQueryClient();
  const rulesQuery = useQuery({ queryKey: qk.commandRules(ownerId), queryFn: () => worldApi.commandRules() });
  const agents: WorldAgent[] = useQuery({ queryKey: qk.agents(), queryFn: () => worldApi.agents() }).data ?? EMPTY_AGENTS;
  const ownAgents = useMemo(() => agents.filter((agent) => agent.owner_user_id === ownerId), [agents, ownerId]);
  const [kind, setKind] = useState<CommandRule["kind"]>("deny");
  const [scope, setScope] = useState(EVERYONE);
  const [rule, setRule] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const rules = rulesQuery.data?.rules ?? [];
  const nameOf = (id: string | null) => (id ? ownAgents.find((agent) => agent.id === id)?.name ?? "An agent" : "All your agents");
  const allowOnly = new Set(rules.filter((r) => r.kind === "allow").map((r) => r.agent_id ?? EVERYONE));

  const refresh = () => queryClient.invalidateQueries({ queryKey: qk.commandRules(ownerId) });

  const add = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!rule.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await worldApi.addCommandRule({ kind, rule: rule.trim(), agent_id: scope === EVERYONE ? null : scope });
      setRule("");
      await refresh();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "Could not add that rule.");
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: string) => {
    setBusy(true);
    setError(null);
    try {
      await worldApi.deleteCommandRule(id);
      await refresh();
    } catch {
      setError("Could not remove that rule.");
    } finally {
      setBusy(false);
    }
  };

  const groups = [EVERYONE, ...ownAgents.map((agent) => agent.id)]
    .map((id) => ({ id, rules: rules.filter((r) => (r.agent_id ?? EVERYONE) === id) }))
    .filter((group) => group.rules.length > 0);

  return (
    <div className="flex flex-col gap-3">
      <form onSubmit={add} className="flex flex-wrap items-center gap-2 rounded-xl border-2 border-w-line bg-w-card/70 p-3">
        <WSelect
          size="sm"
          className="w-28"
          ariaLabel="Rule kind"
          value={kind}
          onChange={(value) => setKind(value as CommandRule["kind"])}
          options={[
            { value: "deny", label: "Block" },
            { value: "allow", label: "Allow" },
          ]}
        />
        <input
          className={cn(INPUT_SM, "min-w-40 flex-1 font-mono")}
          aria-label="Command"
          placeholder="git push"
          autoComplete="off"
          spellCheck={false}
          maxLength={200}
          value={rule}
          onChange={(event) => setRule(event.target.value)}
        />
        <WSelect
          size="sm"
          className="w-44"
          ariaLabel="Which agents"
          value={scope}
          onChange={setScope}
          options={[{ value: EVERYONE, label: "All your agents" }, ...ownAgents.map((agent) => ({ value: agent.id, label: agent.name }))]}
        />
        <button type="submit" disabled={busy || !rule.trim()} className={BTN_PRIMARY_SM}>
          Add rule
        </button>
        {kind === "allow" && !allowOnly.has(scope) && (
          <p className="w-full text-w-2xs text-w-warn">
            This is the first allow rule for {scope === EVERYONE ? "your agents" : nameOf(scope)}, so they will only be able to run allowed commands from their next run.
          </p>
        )}
      </form>
      {rulesQuery.isError && (
        <ErrorState title="Could not load command rules" description={errorText(rulesQuery.error)} onRetry={() => void rulesQuery.refetch()} />
      )}
      {rules.length === 0 && rulesQuery.isSuccess && (
        <EmptyState icon={Terminal} title="No command rules" description="Block a command like git push, or allow only the ones you list. Until then each CLI follows its own settings." />
      )}
      {groups.map((group) => (
        <div key={group.id} className="rounded-xl border-2 border-w-line bg-w-card/70 p-3">
          <p className="mb-2 flex items-center gap-2 text-w-sm font-semibold text-w-strong">
            <span>{nameOf(group.id === EVERYONE ? null : group.id)}</span>
            {allowOnly.has(group.id) && <span className={PILL_WARN}>Allow only</span>}
          </p>
          <ul className="flex flex-col gap-1.5">
            {group.rules.map((r) => (
              <li key={r.id} className="flex items-center gap-2 text-w-xs">
                <span className={cn(KIND_STYLE[r.kind], "shrink-0")}>{KIND_LABEL[r.kind]}</span>
                <span className="min-w-0 flex-1 truncate font-mono">{r.rule}</span>
                {r.created_by !== "person" && <span className="text-w-2xs text-w-muted">added by {r.created_by.replace(/^agent:/, "")}</span>}
                <button type="button" disabled={busy} onClick={() => void remove(r.id)} title="Remove this rule" aria-label={`Remove ${r.rule}`} className="text-w-muted hover:text-w-strong">
                  <Trash size={13} weight="bold" />
                </button>
              </li>
            ))}
          </ul>
        </div>
      ))}
      <InfoNote>
        Checked for Claude Code and OpenCode quests. Allowing bash, python or make allows anything they run.
      </InfoNote>
      {error && <p role="alert" className="text-w-xs text-w-danger">{error}</p>}
    </div>
  );
}
