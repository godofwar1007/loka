"use client";

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { Archive, CaretDown, CaretRight, ChatCircleDots, House, MagnifyingGlass, PawPrint, Plus, Tree, User as UserIcon, UsersFour, UsersThree, X } from "@phosphor-icons/react";
import { runtimeName } from "@/lib/model-names";
import type { Team } from "@/lib/teams";
import { cn } from "@/lib/utils";
import { formatUsage, matchesQuery, tradeFor, TRADES, type TaskBrief, type WorldAgent, type WorldItem } from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import { useWorldPrefetchers } from "@/lib/world-queries";
import { AgentFace, PersonAvatar } from "../channel-ui";
import { CollapsibleContent } from "../controls";
import { FilterField } from "../filter-field";
import { TabUnderline } from "../glide";
import { QuestBoard } from "../panels";
import type { QuestViewer } from "../quest-ui";
import { RelativeTime } from "../relative-time";
import { ownsAgent, ScopeToggle, useEveryone } from "../scope";
import { CLOSE_BTN, EmptyStage, EmptyState, WindowHeader } from "../settings-shell";
import { StarterTeamCard, prefetchStarterPlan } from "../starter-team-ui";
import { BAR_SEARCH, BTN_PRIMARY, BTN_SECONDARY, FOCUS, ICON_BTN_MD, ITEM_CARD, PANEL, PILL_NEUTRAL, SECTION_TITLE, TAB, TAB_COUNT, TAB_LABEL, TAB_OFF, TAB_ON, VIEW_TABS, WINDOW } from "../styles";
import { TeamsView } from "../teams-ui";
import { Shimmer, STATUS_LABEL, StatusMark } from "../work-ui";
import { useEscape } from "./helpers";
import { NOOP, type BoardView } from "./types";

export function TerminalSlot({ node, holder }: { node: HTMLDivElement | null; holder: RefObject<HTMLDivElement | null> }) {
  const slot = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const here = slot.current;
    if (!node || !here) return;
    here.appendChild(node);
    return () => {
      if (node.parentElement === here) holder.current?.appendChild(node);
    };
  }, [node, holder]);
  return <div ref={slot} className="flex min-h-0 min-w-0 flex-1" />;
}

export function SelfAvatar({ id, name }: { id: string; name: string }) {
  if (name !== "You") return <PersonAvatar id={id} name={name} size={36} soft />;
  return (
    <span aria-hidden className="grid h-9 w-9 shrink-0 place-items-center rounded-md bg-w-teal text-w-strong">
      <UserIcon size={18} weight="bold" />
    </span>
  );
}

export function PlotDialog({ hasAssistant, canCreate, onCreate, onAsk, onClose }: { hasAssistant: boolean; canCreate: boolean; onCreate: () => void; onAsk: () => void; onClose: () => void }) {
  useEscape(onClose);
  return (
    <div role="dialog" aria-modal="true" aria-label="Open plot" className={cn(PANEL, "pointer-events-auto w-full p-5 sm:p-6")}>
      <div className="flex items-start justify-between gap-4">
        <div>
          <h2 className="text-w-xl font-semibold leading-tight text-w-strong">An empty plot</h2>
          <p className="mt-1 text-w-sm text-w-muted">It is waiting for a new agent.</p>
        </div>
        <button type="button" onClick={onClose} aria-label="Close" className={CLOSE_BTN}>
          <X size={16} weight="bold" />
        </button>
      </div>
      <p className="mt-3 text-w-md leading-relaxed">Create an agent directly, or ask your main agent to help shape one.</p>
      <div className="mt-5 flex flex-wrap gap-2">
        {canCreate && <button type="button" onClick={onCreate} className={BTN_PRIMARY}>Create agent</button>}
        {canCreate && (
          <button type="button" onClick={onAsk} className={BTN_SECONDARY}>
            {hasAssistant ? "Ask your main agent" : "Summon your main agent"}
          </button>
        )}
      </div>
    </div>
  );
}

function ArchivedResidents({ items, onOpen }: { items: WorldAgent[]; onOpen: (id: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-lg border-2 border-dashed border-w-line2">
      <button type="button" onClick={() => setOpen((v) => !v)} aria-expanded={open} className="flex w-full items-center gap-2 px-3 py-2.5 text-left text-w-sm font-medium text-w-muted transition-colors hover:text-w-text">
        <Archive size={15} weight="duotone" className="shrink-0" />
        Archived
        <span className="tabular-nums text-w-faint">{items.length}</span>
        <CaretDown size={13} weight="bold" className={cn("ml-auto transition-transform duration-200 ease-w-out motion-reduce:transition-none", open && "rotate-180")} />
      </button>
      <CollapsibleContent open={open}>
        <ul className="divide-y divide-w-line border-t border-w-line">
          {items.map((a) => (
            <li key={a.id}>
              <button type="button" onClick={() => onOpen(a.id)} className="flex w-full items-center gap-3 px-3 py-2.5 text-left transition-colors hover:bg-w-sand/40">
                <AgentFace agent={a} size="2rem" tall rounded="rounded-md" />
                <span className="min-w-0 flex-1 truncate text-w-sm text-w-text2">{a.name}</span>
                <span className="shrink-0 text-w-2xs text-w-muted">
                  {a.archive_delete_at ? (
                    <>
                      Deleted <RelativeTime at={a.archive_delete_at} />
                    </>
                  ) : (
                    "Kept"
                  )}
                </span>
              </button>
            </li>
          ))}
        </ul>
      </CollapsibleContent>
    </div>
  );
}

export function Board({
  active,
  agents: allAgents,
  archived = [],
  viewer,
  places,
  onVisitPlace,
  onOpen,
  onOpenQuest,
  onCreate,
  onNewQuest,
  canCreate,
  onClose,
  view,
  onViewChange,
  teamFocus = null,
  focusedTeam = null,
  onTeamFocus,
  teams,
}: {
  active: boolean;
  teams: Team[];
  view: BoardView;
  onViewChange: (view: BoardView) => void;
  teamFocus?: string | null;
  focusedTeam?: Team | null;
  onTeamFocus?: (id: string | null) => void;
  agents: WorldAgent[];
  archived?: WorldAgent[];
  viewer: QuestViewer | null;
  places: WorldItem[];
  onVisit: (id: string) => void;
  onVisitPlace: (id: string) => void;
  onOpen: (id: string) => void;
  onOpenQuest: (task: TaskBrief) => void;
  onCreate: () => void;
  onNewQuest?: () => void;
  canCreate: boolean;
  onClose: () => void;
}) {
  useEscape(active ? onClose : NOOP);
  const prefetchers = useWorldPrefetchers();
  const everyone = useEveryone("agents");
  const othersAgents = allAgents.filter((a) => !ownsAgent(a, viewer?.id)).length;
  const agents = everyone ? allAgents : allAgents.filter((a) => ownsAgent(a, viewer?.id));
  const myArchived = archived.filter((a) => a.owner_user_id === viewer?.id);
  const ownAgents = allAgents.filter((a) => ownsAgent(a, viewer?.id)).length;
  const effectiveTeams = useMemo(() => {
    if (!teamFocus) return teams;
    const otherTeams = teams.filter((team) => team.id !== teamFocus);
    return focusedTeam ? [...otherTeams, focusedTeam] : otherTeams;
  }, [focusedTeam, teamFocus, teams]);
  const startingOut = ownAgents <= 1 && !effectiveTeams.some((t) => t.owner_user_id === viewer?.id);
  useEffect(() => {
    if (canCreate) prefetchStarterPlan();
  }, [canCreate]);
  const total = agents.reduce((s, a) => s + a.cost_usd, 0);
  const tokens = agents.reduce((sum, agent) => sum + agent.tokens, 0);
  const partialCost = agents.some((a) => !(a.cost_usd > 0));
  const measured = agents.filter((agent) => agent.input_tokens != null && agent.cached_input_tokens != null);
  const usage = formatUsage(
    total,
    tokens,
    partialCost,
    measured.length > 0
      ? {
          inputTokens: measured.reduce((sum, agent) => sum + (agent.input_tokens ?? 0), 0),
          cachedInputTokens: measured.reduce((sum, agent) => sum + (agent.cached_input_tokens ?? 0), 0),
        }
      : undefined,
  );
  const [agentFilter, setAgentFilter] = useState("");
  const [createTeamSignal, setCreateTeamSignal] = useState(0);
  const [questCreate, setQuestCreate] = useState(0);
  const [questHeaderCreate, setQuestHeaderCreate] = useState(false);
  const filteredAgents = useMemo(
    () =>
      agentFilter.trim()
        ? agents.filter((a) =>
            matchesQuery(agentFilter, a.name, a.slug, runtimeName(a.cli, a.model), STATUS_LABEL[a.status], a.status_detail, ...(a.tags ?? [])),
          )
        : agents,
    [agents, agentFilter],
  );
  const filteredTeamGroups = useMemo(() => {
    const ids = new Set(filteredAgents.map((a) => a.id));
    const placed = new Set<string>();
    const groups: { key: string; label: string; agents: WorldAgent[] }[] = [];
    for (const t of effectiveTeams) {
      const members = t.members.filter((m) => m.member_kind === "agent" && ids.has(m.member_id) && !placed.has(m.member_id)).map((m) => m.member_id);
      if (members.length === 0) continue;
      members.forEach((id) => placed.add(id));
      groups.push({ key: t.id, label: t.name, agents: filteredAgents.filter((a) => members.includes(a.id)) });
    }
    const rest = filteredAgents.filter((a) => !placed.has(a.id));
    if (groups.length > 0 && rest.length > 0) groups.push({ key: "none", label: "Not on a team", agents: rest });
    return groups.length > 0 ? groups : [{ key: "all", label: "", agents: filteredAgents }];
  }, [filteredAgents, effectiveTeams]);

  if (view === "quests") {
    return (
      <div role="dialog" aria-modal="true" aria-label="Tasks" className={cn(WINDOW, "@container pointer-events-auto flex h-full w-full flex-col overflow-hidden")}>
        <WindowHeader
          title="Tasks"
          className="group-data-tabs/app:hidden"
          subtitle="Track agent and teammate tasks from brief to shipped."
          onClose={onClose}
          actions={
            questHeaderCreate && (
              <button type="button" onClick={() => setQuestCreate((n) => n + 1)} aria-label="New task" title="New task" className={cn(BTN_PRIMARY, "w-8 px-0! touch:w-10 @lg:w-auto @lg:px-3!")}>
                <Plus size={14} weight="bold" />
                <span className="sr-only @lg:not-sr-only">New task</span>
              </button>
            )
          }
        />
        <QuestBoard active={active} agents={allAgents} viewer={viewer} onOpenAgent={onOpen} onOpenQuest={onOpenQuest} createSignal={questCreate} createInHeader onHeaderCreateChange={setQuestHeaderCreate} />
      </div>
    );
  }

  const triggerAgentsCreate = view === "teams" ? () => setCreateTeamSignal((n) => n + 1) : onCreate;
  const showHeaderCreate = canCreate && (view === "teams" ? effectiveTeams.length > 0 : agents.length > 0);
  return (
    <div role="dialog" aria-modal="true" aria-label="Agents" className={cn(WINDOW, "@container pointer-events-auto flex h-full w-full flex-col overflow-hidden")}>
      <WindowHeader
        title="Agents"
        className="group-data-tabs/app:hidden"
        subtitle={`${agents.length} ${agents.length === 1 ? "agent" : "agents"}, ${agents.filter((a) => a.jobs?.length).length} on a task${usage ? ` · ${usage} so far` : ""}`}
        onClose={onClose}
        actions={
          showHeaderCreate && (
            <button
              type="button"
              onClick={triggerAgentsCreate}
              aria-label={view === "teams" ? "New team" : "New agent"}
              title={view === "teams" ? "New team" : "New agent"}
              className={cn(BTN_PRIMARY, "w-8 px-0! touch:w-10 @lg:w-auto @lg:px-3!")}
            >
              <Plus size={14} weight="bold" />
              <span className="sr-only @lg:not-sr-only">{view === "teams" ? "New team" : "New agent"}</span>
            </button>
          )
        }
      />
      <div className={VIEW_TABS} role="tablist">
        <TabUnderline />
        {(
          [
            ["residents", "Agents", UsersThree, agents.length],
            ["teams", "Teams", UsersFour, effectiveTeams.length],
          ] as const
        ).map(([v, label, TabIcon, count]) => (
          <button
            key={v}
            type="button"
            role="tab"
            aria-selected={view === v}
            onClick={() => {
              onViewChange(v);
            }}
            title={label}
            className={cn(TAB, view === v ? TAB_ON : TAB_OFF)}
          >
            <TabIcon size={15} weight={view === v ? "fill" : "regular"} />
            <span className={TAB_LABEL}>{label}</span>
            {count > 0 && <span className={cn(TAB_COUNT, "@max-xl:hidden!")}>{count}</span>}
          </button>
        ))}
        <div className="ml-auto flex min-w-0 flex-1 items-center justify-end gap-2 self-center pl-2">
          {view === "residents" && agents.length > 0 && (
            <>
              {agentFilter && (
                <span className="hidden shrink-0 text-w-xs tabular-nums text-w-muted @4xl:inline">
                  {filteredAgents.length} of {agents.length}
                </span>
              )}
              <ScopeToggle view="agents" others={othersAgents} labelClassName="sr-only @4xl:not-sr-only" />
              <FilterField value={agentFilter} onChange={setAgentFilter} placeholder="Filter agents" className={BAR_SEARCH} />
            </>
          )}
          {showHeaderCreate && (
            <button
              type="button"
              onClick={triggerAgentsCreate}
              aria-label={view === "teams" ? "New team" : "New agent"}
              title={view === "teams" ? "New team" : "New agent"}
              className={cn(BTN_PRIMARY, "hidden! w-8 shrink-0 px-0! touch:w-10 @lg:w-auto @lg:px-3! group-data-tabs/app:inline-flex!")}
            >
              <Plus size={14} weight="bold" />
              <span className="sr-only @lg:not-sr-only">{view === "teams" ? "New team" : "New agent"}</span>
            </button>
          )}
        </div>
      </div>
      <div key={view} className="flex min-h-0 flex-1 flex-col motion-safe:animate-w-view-in">
        {view === "teams" ? (
          <TeamsView
            teams={effectiveTeams}
            agents={allAgents}
            meId={viewer?.id ?? null}
            canWrite={canCreate}
            focusId={teamFocus}
            onFocusChange={onTeamFocus}
            createSignal={createTeamSignal}
            hideCreateButton
          />
        ) : (
          <div className="@container/agents min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable]">
            <div className="mx-auto flex min-h-full w-full max-w-7xl flex-col space-y-5 px-4 py-5 @lg/agents:px-6">
              {canCreate && viewer && startingOut && <StarterTeamCard agentCount={allAgents.length} />}
              {places.length > 0 && (
                <section className="space-y-2">
                  <h3 className={SECTION_TITLE}>Places</h3>
                  <div className="flex flex-wrap gap-2">
                    {places.map((p) => {
                      const PlaceIcon = p.kind === "building" ? House : p.kind === "critter" ? PawPrint : Tree;
                      return (
                        <button
                          key={p.id}
                          type="button"
                          onClick={() => onVisitPlace(p.id)}
                          className={cn(ITEM_CARD, "flex items-center gap-2 px-3 py-1.5 text-w-sm text-w-text", FOCUS)}
                          title={typeof p.data.note === "string" ? p.data.note : undefined}
                          aria-label={`Visit ${p.name}`}
                        >
                          <PlaceIcon size={15} weight="duotone" className="text-w-link" />
                          {p.name}
                        </button>
                      );
                    })}
                  </div>
                </section>
              )}
              {agents.length === 0 ? (
                <EmptyStage>
                  <EmptyState
                    size="lg"
                    icon={UsersThree}
                    title="Your agents will live here"
                    description="Each agent has its own memory, notes, and workspace. Create one to get started."
                    action={
                      canCreate ? (
                        <button type="button" onClick={onCreate} className={BTN_PRIMARY}>
                          <Plus size={14} weight="bold" />
                          New agent
                        </button>
                      ) : undefined
                    }
                  />
                </EmptyStage>
              ) : filteredAgents.length === 0 ? (
                <EmptyStage>
                  <EmptyState
                    size="lg"
                    icon={MagnifyingGlass}
                    title="No agents match your search"
                    description={`Nothing matched "${agentFilter.trim()}". Try another name, model, or tag.`}
                    action={
                      <button type="button" onClick={() => setAgentFilter("")} className={BTN_SECONDARY}>
                        Clear filter
                      </button>
                    }
                  />
                </EmptyStage>
              ) : (
                <div className="space-y-6">
                  {filteredTeamGroups.map((group) => (
                    <section key={group.key} className="space-y-2">
                      {group.label && (
                        <h3 className="flex items-center gap-2 text-w-xs font-semibold text-w-muted">
                          {group.key === "none" ? (
                            <span className="flex items-center gap-2 px-1">{group.label}</span>
                          ) : (
                            <button
                              type="button"
                              onClick={() => {
                                onViewChange("teams");
                                onTeamFocus?.(group.key);
                              }}
                              title={`Open ${group.label}`}
                              className={cn(FOCUS, "group/team -mx-1 flex min-w-0 items-center gap-2 rounded-md px-1 py-0.5 transition-colors hover:bg-w-sand/70 hover:text-w-strong")}
                            >
                              <UsersFour size={14} weight="duotone" className="shrink-0 text-w-link" />
                              <span className="truncate">{group.label}</span>
                              <CaretRight size={11} weight="bold" className="shrink-0 text-w-faint opacity-0 transition-opacity group-hover/team:opacity-100 group-focus-visible/team:opacity-100" />
                            </button>
                          )}
                          <span className="rounded-[0.25rem] bg-w-sand px-1.5 py-px text-w-3xs font-semibold tabular-nums text-w-text2">{group.agents.length}</span>
                        </h3>
                      )}
                      <ul className="grid grid-cols-1 gap-3 @lg/agents:grid-cols-2 @4xl/agents:grid-cols-3 @7xl/agents:grid-cols-4">
                        {group.agents.map((a) => {
                          const agentJobs = dedupeAgentJobs(a.jobs);
                          const agentSpend = a.cost_usd > 0 ? formatUsage(a.cost_usd, a.tokens, false) : "";
                          return (
                            <li key={`${group.key}:${a.id}`} className="flex">
                              <article className="flex w-full flex-col gap-2 rounded-xl border border-w-line2 bg-w-card/85 p-3 text-left shadow-[0_1px_2px_rgb(var(--w-ink)/0.06)] transition-colors duration-150 hover:border-w-faint/60 hover:bg-w-card">
                                <div className="flex items-center gap-2.5">
                                  <AgentFace agent={a} size="2.25rem" tall rounded="rounded-lg" />
                                  <div className="min-w-0 flex-1">
                                    <div className="flex items-center gap-1.5">
                                      <span className="truncate text-w-sm font-semibold text-w-strong">{a.name}</span>
                                      <StatusMark status={a.status} working={agentJobs.length > 0} size={12} />
                                    </div>
                                    <p className="mt-0.5 truncate text-w-xs text-w-muted">{runtimeName(a.cli, a.model)}</p>
                                  </div>
                                </div>
                                <div className="text-w-xs leading-snug text-w-text2">
                                  {agentJobs.length > 0 && a.status === "idle" ? (
                                    <Shimmer className="block line-clamp-2 font-medium wrap-break-word">
                                      {TRADES.find((t) => t.id === tradeFor(a))?.verb}: {agentJobs[0].title ?? "a task"}
                                      {agentJobs.length > 1 ? ` +${agentJobs.length - 1}` : ""}
                                    </Shimmer>
                                  ) : (
                                    <p className="line-clamp-2 wrap-break-word">
                                      {STATUS_LABEL[a.status]}
                                      {a.status_detail ? `: ${a.status_detail}` : ""}
                                    </p>
                                  )}
                                </div>
                                {agentSpend && (
                                  <p className="inline-flex w-fit max-w-full flex-wrap items-center gap-x-1.5 gap-y-0.5 rounded-md bg-w-sand/55 px-2 py-0.5 font-mono text-w-3xs tabular-nums text-w-muted">
                                    {agentSpend}
                                  </p>
                                )}
                                <div className="mt-auto flex items-end justify-between gap-2 pt-0.5">
                                  <div className="flex min-w-0 flex-1 flex-wrap gap-1">
                                    {a.tags?.slice(0, 5).map((t) => (
                                      <span key={t} className={PILL_NEUTRAL}>#{t}</span>
                                    ))}
                                  </div>
                                  <button
                                    type="button"
                                    onClick={() => onOpen(a.id)}
                                    {...prefetchers.agentProps(a)}
                                    aria-label={`Message ${a.name}`}
                                    title={`Message ${a.name}`}
                                    className={cn(ICON_BTN_MD, "shrink-0")}
                                  >
                                    <ChatCircleDots size={15} weight="bold" />
                                  </button>
                                </div>
                              </article>
                            </li>
                          );
                        })}
                      </ul>
                    </section>
                  ))}
                </div>
              )}
              {myArchived.length > 0 && <ArchivedResidents items={myArchived} onOpen={onOpen} />}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
