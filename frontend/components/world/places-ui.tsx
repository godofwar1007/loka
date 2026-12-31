"use client";

import { useCallback, useEffect, useId, useMemo, useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { LayoutGroup, motion } from "motion/react";
import {
  ArrowLeft,
  BookOpen,
  CalendarBlank,
  Coins,
  Notebook,
  Rss,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { qk } from "@/lib/query-keys";
import { formatUsage, matchesQuery, worldApi, type FeatureKey, type Skill, type WorldAgent } from "@/lib/world";
import { runtimeName } from "@/lib/model-names";
import { FeedsSection, KitSection, SchedulesSection, UsageSection } from "./agent-manage";
import { RichText, useAgentHandles } from "./chat-kit";
import { AgentFace } from "./channel-ui";
import { WSelect } from "./controls";
import { FilterField } from "./filter-field";
import Glide from "./glide";
import { SEGMENT_SPRING } from "./motion";
import { Shimmer } from "./shimmer";
import { SetupHint, useFeature } from "./setup-hint";
import { BTN_GHOST, COUNT, EASE, FOCUS, ITEM_CARD, PILL_NEUTRAL, PILL_WARN, SIDEBAR, SIDEBAR_BAR, VIEW_BAR, WINDOW } from "./styles";
import { EmptyStage, EmptyState, InfoNote, ListEmpty, Loaded, SettingsCard, WindowHeader } from "./settings-shell";
import { useTabTitle } from "./tab-title";
import { escapeTaken } from "@/lib/escape";

export type PlaceSheet =
  | { kind: "agents"; surface: "schedules" | "usage" | "feeds"; agentId?: string; focusId?: string }
  | { kind: "setup"; feature: FeatureKey; title: string }
  | { kind: "skills"; agentId: string }
  | { kind: "notes"; agentId: string }
  | { kind: "notes-all" }
  | { kind: "kit"; agentId: string; focus?: { id?: string; kind?: "skill" | "mcp"; catalogSlug?: string } };

const AGENT_META = {
  schedules: { title: "Schedules", subtitle: "Heartbeats, routines and pull request actions", icon: CalendarBlank },
  usage: { title: "Usage", subtitle: "Token use, API list spend and daily budgets", icon: Coins },
  feeds: { title: "Feeds", subtitle: "RSS feeds and webhooks that wake your agents", icon: Rss },
} as const;

export function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !escapeTaken(e)) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

const NOOP = () => {};

export function Shell({
  subtitle,
  eyebrow,
  title,
  onClose,
  onBack,
  pane = false,
  sideToggle,
  actions,
  hideHeaderInTabs = false,
  children,
}: {
  subtitle?: string;
  eyebrow?: string;
  title: string;
  onClose: () => void;
  onBack?: () => void;
  pane?: boolean;
  sideToggle?: ReactNode;
  actions?: ReactNode;
  hideHeaderInTabs?: boolean;
  children: ReactNode;
}) {
  useTabTitle(pane ? undefined : title);
  const noop = useCallback(NOOP, []);
  useEscape(pane ? noop : onClose);
  return (
    <div
      role={pane ? "region" : "dialog"}
      aria-modal={pane ? undefined : true}
      aria-label={title}
      className={cn(WINDOW, "@container pointer-events-auto flex w-full flex-col overflow-hidden", pane ? "h-full rounded-none border-0 shadow-none ring-0" : "max-h-full flex-1")}
    >
      <WindowHeader
        title={title}
        subtitle={subtitle ?? eyebrow}
        onClose={onClose}
        className={hideHeaderInTabs && !onBack ? "group-data-tabs/app:hidden" : undefined}
        leading={
          onBack ? (
            <button type="button" onClick={onBack} className={BTN_GHOST}>
              <ArrowLeft size={14} weight="bold" />
              Back
            </button>
          ) : undefined
        }
        actions={
          actions || sideToggle ? (
            <>
              {actions}
              {sideToggle}
            </>
          ) : undefined
        }
      />
      {children}
    </div>
  );
}

function useKit(agentId: string) {
  const [kit, setKit] = useState<{ skills: Skill[]; failed: boolean } | null>(null);
  useEffect(() => {
    let live = true;
    setKit(null);
    worldApi
      .kit(agentId)
      .then((k) => live && setKit({ skills: k.skills, failed: false }))
      .catch(() => live && setKit({ skills: [], failed: true }));
    return () => {
      live = false;
    };
  }, [agentId]);
  return kit;
}

export function notesName(agent: WorldAgent): string {
  return `${agent.slug}-notes`;
}

function SkillBody({ skill, agents, onOpenAgent }: { skill: Skill; agents: WorldAgent[]; onOpenAgent: (id: string) => void }) {
  const handles = useAgentHandles(agents);
  const body = (skill.body ?? "").replace(/^---[\s\S]*?\n---\s*\n?/, "").trim();
  return (
    <div className="space-y-4">
      {skill.description && <p className="text-w-sm leading-relaxed text-w-text2">{skill.description}</p>}
      {body ? (
        <RichText text={body} handles={handles} onOpenAgent={onOpenAgent} className="select-text text-w-base leading-relaxed!" />
      ) : (
        <p className="text-w-sm text-w-muted">This page is blank.</p>
      )}
      {skill.source_url && (
        <a href={skill.source_url} target="_blank" rel="noopener noreferrer" className="inline-block text-w-sm font-medium text-w-link underline underline-offset-4 decoration-w-link/30 hover:decoration-w-link">
          Source
        </a>
      )}
    </div>
  );
}

function SkillsSheet({ agent, agents, onClose, onOpenAgent }: { agent: WorldAgent; agents: WorldAgent[]; onClose: () => void; onOpenAgent: (id: string) => void }) {
  const kit = useKit(agent.id);
  const [open, setOpen] = useState<string | null>(null);
  const skills = useMemo(() => (kit?.skills ?? []).filter((k) => k.name !== notesName(agent)), [kit, agent]);
  const current = skills.find((k) => k.id === open) ?? null;
  return (
    <Shell subtitle={`${agent.name}'s bookshelf`} title={current ? current.name : "Skills"} onClose={onClose} onBack={current ? () => setOpen(null) : undefined}>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
        <div className="mx-auto w-full max-w-4xl">
          <Loaded ready={kit !== null && !kit.failed} label="Dusting off the shelf" error={kit?.failed ? "The shelf could not be read right now." : null}>
            {current ? (
              <SkillBody skill={current} agents={agents} onOpenAgent={onOpenAgent} />
            ) : skills.length ? (
              <ul className="grid gap-2.5 @lg:grid-cols-2">
                {skills.map((k) => (
                  <li key={k.id}>
                    <button type="button" onClick={() => setOpen(k.id)} className={cn(ITEM_CARD, "flex w-full items-start gap-3 p-3.5 text-left hover:bg-w-sand/50")}>
                      <span className="grid size-8 shrink-0 place-items-center rounded-lg border border-w-line2 bg-w-paper text-w-warn">
                        <BookOpen size={16} weight="duotone" />
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-w-sm font-semibold text-w-strong">{k.name}</span>
                        {k.description && <span className="mt-0.5 line-clamp-2 block text-w-xs leading-relaxed text-w-muted">{k.description}</span>}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <EmptyState icon={BookOpen} title="No skills on the shelf yet" description={`Add skills from ${agent.name}'s Settings or at the machines in town.`} />
            )}
          </Loaded>
        </div>
      </div>
    </Shell>
  );
}

function NotesSheet({ agent, agents, onClose, onBack, onOpenAgent }: { agent: WorldAgent; agents: WorldAgent[]; onClose: () => void; onBack?: () => void; onOpenAgent: (id: string) => void }) {
  const kit = useKit(agent.id);
  const notes = kit?.skills.find((k) => k.name === notesName(agent)) ?? null;
  return (
    <Shell subtitle={`${agent.name}'s desk`} title="Notes" onClose={onClose} onBack={onBack}>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
        <div className="mx-auto w-full max-w-4xl">
          <Loaded ready={kit !== null} label="Finding the notebook">
            {notes ? (
              <SkillBody skill={notes} agents={agents} onOpenAgent={onOpenAgent} />
            ) : (
              <EmptyState icon={Notebook} title={`${agent.name} has not written any notes yet`} description="Agents keep their notes up to date on their own." />
            )}
          </Loaded>
        </div>
      </div>
    </Shell>
  );
}

function AgentsSheet({
  surface,
  initialAgent,
  focusId,
  agents,
  meId,
  isAdmin,
  pane = false,
  sideToggle,
  onClose,
  onUpdated,
}: {
  surface: "schedules" | "usage" | "feeds";
  initialAgent?: string;
  focusId?: string;
  agents: WorldAgent[];
  meId: string | null;
  isAdmin: boolean;
  pane?: boolean;
  sideToggle?: ReactNode;
  onClose: () => void;
  onUpdated: (agent: WorldAgent) => void;
}) {
  const queryClient = useQueryClient();
  const mine = useMemo(() => agents.filter((a) => isAdmin || a.owner_user_id === meId), [agents, isAdmin, meId]);
  const [picked, setPicked] = useState<string | null>(initialAgent ?? null);
  const [filter, setFilter] = useState("");
  const railLayoutId = useId();
  useEffect(() => {
    if (initialAgent) setPicked(initialAgent);
  }, [initialAgent]);
  useEffect(() => {
    for (const a of mine.slice(0, 6)) {
      if (surface === "schedules") {
        void queryClient.prefetchQuery({ queryKey: qk.agent.schedules(a.id), queryFn: () => worldApi.schedules(a.id), staleTime: 30_000 });
      } else if (surface === "feeds") {
        void queryClient.prefetchQuery({ queryKey: qk.agent.feeds(a.id), queryFn: () => worldApi.feeds(a.id), staleTime: 30_000 });
      } else {
        void queryClient.prefetchQuery({ queryKey: qk.agent.usage(a.id), queryFn: () => worldApi.usage(a.id), staleTime: 30_000 });
      }
    }
  }, [mine, surface, queryClient]);

  const agent = picked ? mine.find((a) => a.id === picked) : mine[0];
  const filteredAgents = useMemo(
    () => (filter.trim() ? mine.filter((a) => matchesQuery(filter, a.name, a.slug, runtimeName(a.cli, a.model))) : mine),
    [mine, filter],
  );
  const recordId = agent?.id === initialAgent ? focusId : undefined;
  const total = mine.reduce((n, a) => n + (a.cost_usd ?? 0), 0);
  const tokens = mine.reduce((n, a) => n + (a.tokens ?? 0), 0);
  const measured = mine.filter((a) => a.input_tokens != null && a.cached_input_tokens != null);
  const usage = formatUsage(
    total,
    tokens,
    false,
    measured.length > 0
      ? {
          inputTokens: measured.reduce((n, a) => n + (a.input_tokens ?? 0), 0),
          cachedInputTokens: measured.reduce((n, a) => n + (a.cached_input_tokens ?? 0), 0),
        }
      : undefined,
  );
  const paused = mine.filter((a) => (a.paused_reason ?? "").startsWith("Daily budget of"));
  const meta = AGENT_META[surface];
  const MetaIcon = meta.icon;
  const hasAgents = mine.length > 0;
  return (
    <Shell
      title={meta.title}
      subtitle={meta.subtitle}
      pane={pane}
      sideToggle={sideToggle}
      hideHeaderInTabs={hasAgents}
      onClose={onClose}
    >
      <div className="flex min-h-0 flex-1 flex-col @3xl:flex-row">
        {hasAgents && (
          <>
            <aside aria-label="Agents" className={cn(SIDEBAR, "hidden w-60 shrink-0 flex-col border-r border-w-line @3xl:flex @5xl:w-64")}>
              <div className={SIDEBAR_BAR}>
                {mine.length > 4 ? (
                  <FilterField value={filter} onChange={setFilter} placeholder="Filter agents" className="min-w-0 flex-1" />
                ) : (
                  <>
                    <MetaIcon size={15} weight="duotone" className="shrink-0 text-w-link" />
                    <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">{meta.title}</span>
                    <span className={COUNT}>{mine.length}</span>
                  </>
                )}
              </div>
              <div className="relative min-h-0 flex-1 overflow-y-auto px-2 py-2">
                <Glide hover=".nav-off" className="rounded-md bg-w-paper/70" />
                {filteredAgents.length === 0 ? (
                  <ListEmpty search className="m-1">No agents match.</ListEmpty>
                ) : (
                  <LayoutGroup id={railLayoutId}>
                    <ul className="space-y-0.5">
                      {filteredAgents.map((a) => {
                        const selected = a.id === agent?.id;
                        return (
                          <li key={a.id}>
                            <button
                              type="button"
                              aria-current={selected ? "page" : undefined}
                              onClick={() => setPicked(a.id)}
                              className={cn(
                                "relative isolate flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left transition-colors",
                                EASE,
                                FOCUS,
                                "focus-visible:ring-offset-0",
                                selected ? "font-semibold text-w-strong" : "nav-off font-medium text-w-text2 hover:text-w-text",
                              )}
                            >
                              {selected && (
                                <motion.span
                                  layoutId="agents-sheet-pill"
                                  layoutDependency={a.id}
                                  transition={SEGMENT_SPRING}
                                  aria-hidden
                                  className="pointer-events-none absolute inset-0 -z-10 rounded-md bg-w-paper ring-1 ring-inset ring-w-line2"
                                />
                              )}
                              <AgentFace agent={a} size={24} rounded="rounded-md" />
                              <span className="min-w-0 flex-1">
                                <span className="block truncate text-w-sm leading-tight">{a.name}</span>
                                <span className="mt-0.5 block truncate text-w-2xs font-normal text-w-muted">{runtimeName(a.cli, a.model)}</span>
                              </span>
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </LayoutGroup>
                )}
              </div>
            </aside>
            <div className={cn(VIEW_BAR, "@3xl:hidden")}>
              <MetaIcon size={15} weight="duotone" className="shrink-0 text-w-link" />
              <WSelect
                ariaLabel="Choose agent"
                size="sm"
                className="w-56 min-w-0 max-w-full shrink"
                value={agent?.id ?? ""}
                onChange={setPicked}
                options={mine.map((a) => ({
                  value: a.id,
                  label: a.name,
                  hint: runtimeName(a.cli, a.model),
                  icon: <AgentFace agent={a} size={16} rounded="rounded-[0.25rem]" />,
                }))}
              />
              {sideToggle && <div className="ml-auto shrink-0">{sideToggle}</div>}
            </div>
          </>
        )}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {agent && (
            <div className={cn(VIEW_BAR, "hidden px-4 @3xl:flex")}>
              <AgentFace agent={agent} size={24} rounded="rounded-md" />
              <h3 className="min-w-0 truncate text-w-sm font-semibold text-w-strong">{agent.name}</h3>
              <span className={cn(PILL_NEUTRAL, "shrink-0")}>{runtimeName(agent.cli, agent.model)}</span>
              <span className="flex-1" />
              {sideToggle && <div className="shrink-0">{sideToggle}</div>}
            </div>
          )}
          <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
            <div className="mx-auto w-full max-w-4xl space-y-6">
              {surface === "usage" && mine.length > 0 && (
                <SettingsCard className="space-y-2.5">
                  <div className="flex flex-wrap items-baseline justify-between gap-2">
                    <p className="text-w-base font-medium text-w-strong">
                      Total API list spend: <span className="font-semibold tabular-nums">{usage || "$0.00"}</span>
                    </p>
                    {paused.length > 0 && (
                      <span className={PILL_WARN}>Paused by budget: {paused.map((a) => a.name).join(", ")}</span>
                    )}
                  </div>
                  <InfoNote>
                    API list price. With a Claude or ChatGPT plan, you pay the plan instead.
                  </InfoNote>
                </SettingsCard>
              )}
              {!agent ? (
                <EmptyStage className="min-h-72">
                  <EmptyState
                    size="lg"
                    icon={meta.icon}
                    title={picked ? "This agent is not around any more" : "You have no agents of your own yet"}
                    description={picked ? "Pick another agent to continue." : "Create an agent in Agents to set up schedules, usage, and feeds."}
                  />
                </EmptyStage>
              ) : (
                <div key={`${surface}:${agent.id}`} className="motion-safe:animate-w-fade">
                    {surface === "schedules" ? (
                      <SchedulesSection key={agent.id} agentId={agent.id} agentName={agent.name} focusId={recordId} />
                    ) : surface === "feeds" ? (
                      <FeedsSection key={agent.id} agentId={agent.id} agentName={agent.name} focusId={recordId} canChange />
                    ) : (
                      <UsageSection key={agent.id} agent={agent} canChange onUpdated={onUpdated} />
                    )}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </Shell>
  );
}

function SetupSheet({ feature, title, onClose }: { feature: FeatureKey; title: string; onClose: () => void }) {
  const ready = useFeature(feature);
  return (
    <Shell title={title} onClose={onClose}>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
        <div className="mx-auto w-full max-w-4xl">
          {ready ? <SetupHint feature={ready} onAction={onClose} /> : <p className="text-w-sm text-w-muted"><Shimmer>Checking what is set up</Shimmer></p>}
        </div>
      </div>
    </Shell>
  );
}

export function PlaceSheetView({
  sheet,
  agents,
  meId,
  isAdmin,
  canInstall,
  pane = false,
  sideToggle,
  onSheet,
  onClose,
  onOpenAgent,
  onAgentUpdated,
}: {
  sheet: PlaceSheet;
  agents: WorldAgent[];
  meId: string | null;
  isAdmin: boolean;
  canInstall: boolean;
  pane?: boolean;
  sideToggle?: ReactNode;
  onSheet: (sheet: PlaceSheet) => void;
  onClose: () => void;
  onOpenAgent: (id: string) => void;
  onAgentUpdated: (agent: WorldAgent) => void;
}) {
  const agentOf = (id: string) => agents.find((a) => a.id === id) ?? null;
  if (sheet.kind === "agents") {
    return (
      <AgentsSheet
        key={`${sheet.surface}:${sheet.agentId ?? ""}:${sheet.focusId ?? ""}`}
        surface={sheet.surface}
        initialAgent={sheet.agentId}
        focusId={sheet.focusId}
        agents={agents}
        meId={meId}
        isAdmin={isAdmin}
        pane={pane}
        sideToggle={sideToggle}
        onClose={onClose}
        onUpdated={onAgentUpdated}
      />
    );
  }
  if (sheet.kind === "setup") return <SetupSheet feature={sheet.feature} title={sheet.title} onClose={onClose} />;
  if (sheet.kind === "notes-all") {
    const mine = agents.filter((a) => isAdmin || a.owner_user_id === meId);
    return (
      <Shell title="Agents' notes" subtitle="Notes agents keep as they learn how you work" onClose={onClose} pane={pane} sideToggle={sideToggle}>
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
          <div className="mx-auto w-full max-w-4xl">
            {mine.length ? (
              <ul className="grid gap-2.5 @lg:grid-cols-2">
                {mine.map((a) => (
                  <li key={a.id}>
                    <button type="button" onClick={() => onSheet({ kind: "notes", agentId: a.id })} className={cn(ITEM_CARD, "flex w-full items-center gap-3 p-3.5 text-left hover:bg-w-sand/50")}>
                      <AgentFace agent={a} size={24} rounded="rounded-md" />
                      <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">{a.name}</span>
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <EmptyState size="lg" icon={Notebook} title="Your agents' notes will live here" description="As agents learn how you work, they write it down here so they remember next time." />
            )}
          </div>
        </div>
      </Shell>
    );
  }
  const agent = agentOf(sheet.agentId);
  if (!agent) {
    return (
      <Shell title="Nobody home" onClose={onClose} pane={pane} sideToggle={sideToggle}>
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
          <div className="mx-auto w-full max-w-4xl">
            <EmptyState icon={Notebook} title="This agent is not around any more" />
          </div>
        </div>
      </Shell>
    );
  }
  if (sheet.kind === "skills") return <SkillsSheet agent={agent} agents={agents} onClose={onClose} onOpenAgent={onOpenAgent} />;
  if (sheet.kind === "notes") return <NotesSheet agent={agent} agents={agents} onClose={onClose} onOpenAgent={onOpenAgent} />;
  return (
    <Shell subtitle={`${agent.name}'s machines`} title="Tools and skills" onClose={onClose} pane={pane} sideToggle={sideToggle}>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5 @lg:px-6">
        <div className="mx-auto w-full max-w-4xl">
          <KitSection agentId={agent.id} agentName={agent.name} focus={sheet.focus} canInstall={canInstall} />
        </div>
      </div>
    </Shell>
  );
}
