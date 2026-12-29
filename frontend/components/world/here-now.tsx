"use client";

import { useEffect, useRef, useState } from "react";
import * as PopoverPrimitive from "@radix-ui/react-popover";
import { CaretDown } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { reportsApi } from "@/lib/reports";
import { cursorActivity } from "@/lib/canvas-cursors";
import { activeAgents, AGENT_HERE_MS, forgetPerson, hearPresence, hereLabel, nextExpiry, presenceSignal, pruneRoster, rosterList, seedRoster, type Roster } from "@/lib/here-now";
import { SIGNAL_EVENT, type WorldAgent, type WorldEvent } from "@/lib/world";
import { AgentFace, PersonAvatar } from "./channel-ui";
import { CHUNKY, MENU } from "./styles";

const SHOWN_PEOPLE = 3;
const SHOWN_AGENTS = 2;

export function HereNow({ reportId, meId, agents }: { reportId: string; meId: string | null; agents: WorldAgent[] }) {
  const [roster, setRoster] = useState<Roster>(() => new Map());
  const [seenAgents, setSeenAgents] = useState<ReadonlyMap<string, number>>(() => new Map());
  const [tick, setTick] = useState(0);
  const [open, setOpen] = useState(false);
  const meRef = useRef(meId);
  meRef.current = meId;

  useEffect(() => {
    setRoster(new Map());
    setSeenAgents(new Map());
    let live = true;
    const seed = () =>
      reportsApi
        .here(reportId)
        .then((r) => live && setRoster((current) => seedRoster(current, r.here, meRef.current, Date.now())))
        .catch(() => undefined);
    void seed();
    const onSignal = (e: Event) => {
      const signal = presenceSignal((e as CustomEvent<WorldEvent>).detail, reportId, meRef.current);
      if (signal) setRoster((current) => hearPresence(current, signal, Date.now()));
    };
    const onEvent = (e: Event) => {
      const ev = (e as CustomEvent<WorldEvent>).detail;
      if (ev.type === "report.unshared" && ev.payload.report_id === reportId && typeof ev.payload.user_id === "string") {
        const gone = ev.payload.user_id;
        setRoster((current) => forgetPerson(current, gone));
        return;
      }
      const hit = cursorActivity(ev, reportId);
      if (hit) setSeenAgents((current) => new Map(current).set(hit.actor, Date.now()));
    };
    window.addEventListener(SIGNAL_EVENT, onSignal);
    window.addEventListener("world-event", onEvent);
    window.addEventListener("world-reconnected", seed);
    return () => {
      live = false;
      window.removeEventListener(SIGNAL_EVENT, onSignal);
      window.removeEventListener("world-event", onEvent);
      window.removeEventListener("world-reconnected", seed);
    };
  }, [reportId]);

  useEffect(() => {
    const now = Date.now();
    const pruned = pruneRoster(roster, now);
    if (pruned !== roster) {
      setRoster(pruned);
      return;
    }
    const waits = [nextExpiry(roster, now), ...[...seenAgents.values()].map((at) => Math.max(0, AGENT_HERE_MS - (now - at)))].filter((n): n is number => n !== null);
    if (!waits.length) return;
    const timer = window.setTimeout(() => setTick((n) => n + 1), Math.min(...waits) + 50);
    return () => window.clearTimeout(timer);
  }, [roster, seenAgents, tick]);

  const people = rosterList(roster);
  const byId = new Map(agents.map((a) => [a.id, a]));
  const working = activeAgents(seenAgents, Date.now()).map((id) => byId.get(id)).filter((a): a is WorldAgent => Boolean(a));
  if (!people.length && !working.length) return null;
  const total = people.length + working.length;
  const shownPeople = people.slice(0, SHOWN_PEOPLE);
  const shownAgents = working.slice(0, people.length > 0 ? SHOWN_AGENTS : SHOWN_PEOPLE);
  const overflow = total - (shownPeople.length + shownAgents.length);
  const label = people.length ? hereLabel(people) : `Agents at work: ${working.map((a) => a.name).join(", ")}`;

  return (
    <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
      <PopoverPrimitive.Trigger asChild>
        <button
          type="button"
          aria-expanded={open}
          aria-label={label}
          title={label}
          className={cn(
            "pointer-events-auto flex h-8 items-center gap-1.5 bg-w-card pl-1.5 pr-2 text-w-text hover:bg-w-sand touch:h-10",
            CHUNKY,
          )}
        >
          <span className="flex items-center -space-x-1.5">
            {shownPeople.map((p) => (
              <PersonAvatar key={p.userId} id={p.userId} name={p.name} size={22} className="ring-2 ring-w-card" />
            ))}
            {shownAgents.map((a) => (
              <AgentFace key={a.id} agent={a} size={20} rounded="rounded-md ring-2 ring-w-card" />
            ))}
          </span>
          {overflow > 0 && (
            <span className="inline-grid h-5 min-w-5 place-items-center rounded bg-w-sand px-1 text-w-3xs font-bold tabular-nums text-w-text2">
              +{overflow}
            </span>
          )}
          <span className="hidden text-w-xs font-semibold tabular-nums text-w-text2 @2xl/board:inline">
            {people.length ? `${total} here` : `${working.length} ${working.length === 1 ? "agent" : "agents"}`}
          </span>
          <CaretDown size={11} weight="bold" className={cn("shrink-0 text-w-muted transition-transform duration-150", open && "rotate-180")} />
        </button>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          side="bottom"
          align="end"
          sideOffset={6}
          collisionPadding={12}
          className={cn(MENU, "w-64 max-w-[calc(100vw-1.5rem)] p-1.5")}
        >
          <div className="max-h-72 overflow-y-auto">
            {people.length > 0 && (
              <div>
                <div className="flex items-center justify-between px-2 py-1 text-w-2xs font-semibold text-w-muted">
                  <span>People here</span>
                  <span className="tabular-nums">{people.length}</span>
                </div>
                <ul className="space-y-0.5">
                  {people.map((p) => (
                    <li key={p.userId} className="flex min-w-0 items-center gap-2 rounded-md px-2 py-1.5">
                      <PersonAvatar id={p.userId} name={p.name} size={24} />
                      <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-strong">{p.name}</span>
                      {p.tabs > 1 && <span className="shrink-0 rounded bg-w-sand px-1.5 py-0.5 text-w-3xs font-semibold tabular-nums text-w-muted">{p.tabs} tabs</span>}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {working.length > 0 && (
              <div className={cn(people.length > 0 && "mt-1.5 border-t border-w-line pt-1.5")}>
                <div className="flex items-center justify-between px-2 py-1 text-w-2xs font-semibold text-w-muted">
                  <span>Agents at work</span>
                  <span className="tabular-nums">{working.length}</span>
                </div>
                <ul className="space-y-0.5">
                  {working.map((a) => (
                    <li key={a.id} className="flex min-w-0 items-center gap-2 rounded-md px-2 py-1.5">
                      <AgentFace agent={a} size={24} rounded="rounded-md" />
                      <span className="min-w-0 flex-1 truncate text-w-sm font-medium text-w-strong">{a.name}</span>
                      <span className="shrink-0 text-w-3xs font-medium text-w-link">Active</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}
