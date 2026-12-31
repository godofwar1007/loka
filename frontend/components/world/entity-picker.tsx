"use client";

import { Plus } from "@phosphor-icons/react";
import { type Person, type WorldAgent } from "@/lib/world";
import { cn } from "@/lib/utils";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { SearchPicker, type SearchPickerGroup } from "./search-picker";
import { BTN_SECONDARY, BTN_SECONDARY_SM } from "./styles";

export interface EntityPickerAgent {
  value: string;
  agent: WorldAgent;
  detail?: string;
}

export interface EntityPickerPerson {
  value: string;
  person: Pick<Person, "id">;
  label: string;
}

export function EntityPicker({
  agents,
  people,
  onSelect,
  disabled = false,
  ariaLabel,
  emptyMessage = "No one is available.",
  triggerLabel = "Add",
  size = "sm",
  className,
  agentsOnly = false,
}: {
  agents: EntityPickerAgent[];
  people: EntityPickerPerson[];
  onSelect: (value: string) => void;
  disabled?: boolean;
  ariaLabel: string;
  emptyMessage?: string;
  triggerLabel?: string;
  size?: "sm" | "md";
  className?: string;
  agentsOnly?: boolean;
}) {
  const groups: SearchPickerGroup[] = [
    {
      label: "Agents",
      items: agents.map(({ value, agent, detail }) => ({
        value,
        title: agent.name,
        detail: [agent.slug ? `@${agent.slug}` : null, detail].filter(Boolean).join(" · ") || undefined,
        search: agent.slug ? `@${agent.slug}` : undefined,
        icon: <AgentFace agent={agent} size={28} />,
      })),
    },
    {
      label: "People",
      items: people.map(({ value, person, label }) => ({
        value,
        title: label,
        icon: <PersonAvatar id={person.id} name={label} size={28} soft />,
      })),
    },
  ];

  return (
    <SearchPicker
      trigger={(
        <button type="button" aria-label={ariaLabel} disabled={disabled} className={cn(size === "md" ? BTN_SECONDARY : BTN_SECONDARY_SM, className)}>
          <Plus size={size === "md" ? 14 : 12} weight="bold" aria-hidden />
          {triggerLabel}
        </button>
      )}
      groups={groups}
      onSelect={onSelect}
      ariaLabel={ariaLabel}
      searchLabel={agentsOnly ? "Search agents" : "Search agents and people"}
      emptyMessage={emptyMessage}
      noMatchesMessage={agentsOnly ? "No agents match." : "No agents or people match."}
    />
  );
}
