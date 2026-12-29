"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ArrowRight, ArrowSquareOut, CalendarDots, CaretRight, Check, CheckCircle, ChatCircleDots, Eye, FileText, Heartbeat, Scroll, WarningCircle } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Shimmer } from "./shimmer";
import { worldApi, type WorldAgent } from "@/lib/world";
import { AWAY_AFTER_MS, LAST_SEEN_PREFIX, awayFor, awaySince, awayWorthShowing, questLine, routineLine, suggestedTodos, type AwaySummary, type SuggestedTodo } from "@/lib/away";
import { BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FOCUS, MODAL, PIXEL, SCRIM } from "./styles";
import { StatusBadge } from "./quest-ui";
import { AgentFace } from "./channel-ui";
import { CloseButton } from "./settings-shell";
import { escapeTaken, takeEscape } from "@/lib/escape";
import { EASE_SMOOTH, MODAL_MOTION, SCRIM_MOTION } from "./motion";

const SEEN_EVERY_MS = 60_000;
export const AWAY_DECIDED = "world:away-decided";

function readSeen(key: string): number | null {
  try {
    const raw = window.localStorage.getItem(key);
    return raw ? Number(raw) : null;
  } catch {
    return null;
  }
}

function writeSeen(key: string) {
  try {
    window.localStorage.setItem(key, String(Date.now()));
  } catch {}
}

export type AwayState = { since: number; summary: AwaySummary | null; todos: SuggestedTodo[] };

export function AwayCard({ meId, agents, ready, hold, onAway, openRequest = 0 }: { meId: string | null; agents: WorldAgent[]; ready: boolean; hold?: () => boolean; onAway?: (away: AwayState) => void; openRequest?: number }) {
  const [away, setAway] = useState<AwayState | null>(null);
  const holdRef = useRef(hold);
  holdRef.current = hold;
  const onAwayRef = useRef(onAway);
  onAwayRef.current = onAway;
  const [open, setOpen] = useState(false);
  const [decided, setDecided] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const measured = useRef<{ key: string; since: number | null } | null>(null);

  useEffect(() => {
    if (!meId || !ready) return;
    const key = `${LAST_SEEN_PREFIX}${meId}`;
    if (measured.current?.key !== key) measured.current = { key, since: awaySince(readSeen(key), Date.now()) };
    const since = measured.current.since;
    writeSeen(key);
    let live = true;
    if (since !== null) {
      void Promise.all([worldApi.away(new Date(since).toISOString()).catch(() => null), worldApi.todos().catch(() => [])]).then(([summary, todos]) => {
        if (!live) return;
        const offered = suggestedTodos(todos);
        if (!awayWorthShowing(summary, offered)) return;
        const found = { since, summary, todos: offered };
        setAway(found);
        onAwayRef.current?.(found);
        if (!holdRef.current?.()) setOpen(true);
      });
    }
    const beat = window.setInterval(() => {
      if (!document.hidden) writeSeen(key);
    }, SEEN_EVERY_MS);
    const onHide = () => writeSeen(key);
    document.addEventListener("visibilitychange", onHide);
    window.addEventListener("pagehide", onHide);
    return () => {
      live = false;
      window.clearInterval(beat);
      document.removeEventListener("visibilitychange", onHide);
      window.removeEventListener("pagehide", onHide);
    };
  }, [meId, ready]);

  useEffect(() => {
    if (openRequest > 0) setOpen(true);
  }, [openRequest]);

  useEffect(() => {
    const onDecided = (e: Event) => {
      const id = (e as CustomEvent<{ id?: string }>).detail?.id;
      if (id) setDecided((cur) => (cur.has(id) ? cur : new Set(cur).add(id)));
    };
    window.addEventListener(AWAY_DECIDED, onDecided);
    return () => window.removeEventListener(AWAY_DECIDED, onDecided);
  }, []);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || escapeTaken(e)) return;
      takeEscape(e);
      setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  const agentOf = (id: string | null) => agents.find((a) => a.id === id) ?? null;
  const name = (id: string | null) => agentOf(id)?.name ?? "An agent";
  const close = () => setOpen(false);
  const go = (event: string, detail: unknown) => {
    close();
    window.dispatchEvent(new CustomEvent(event, { detail }));
  };
  const approve = async (todo: SuggestedTodo) => {
    setBusy(todo.id);
    setFailed(null);
    try {
      await worldApi.decideTodo(todo.id, 0);
      setDecided((cur) => new Set(cur).add(todo.id));
      window.dispatchEvent(new CustomEvent(AWAY_DECIDED, { detail: { id: todo.id } }));
    } catch {
      setFailed(todo.id);
    } finally {
      setBusy(null);
    }
  };
  const summary = away?.summary ?? null;
  const gone = away ? awayFor(Math.max(AWAY_AFTER_MS, Date.now() - away.since)) : "";
  const quests = summary?.quests ?? [];
  const waiting = (away?.todos.length ?? 0) - decided.size;
  const stats = [
    { label: "done", value: quests.filter((q) => q.status === "done").length },
    { label: "to review", value: quests.filter((q) => q.status === "review" || q.status === "failed").length },
    { label: summary?.reports.length === 1 ? "new page" : "new pages", value: summary?.reports.length ?? 0 },
    { label: "messages", value: summary?.messages.reduce((n, m) => n + m.messages, 0) ?? 0 },
    { label: "need you", value: Math.max(0, waiting), warm: true },
  ].filter((s) => s.value > 0 || s.warm);
  const order = [...quests].sort((a, b) => questRank(a.status) - questRank(b.status));
  const anyPr = order.some((q) => q.pr_url);
  const side = summary ? summary.reports.length + summary.messages.length + summary.routines.length : 0;
  const split = side > 0 && (away?.todos.length ?? 0) + order.length > 0;
  let index = 0;
  const next = () => index++;

  return (
    <AnimatePresence>
      {open && away && (
        <motion.div key="away" {...SCRIM_MOTION} className={cn(SCRIM, "z-60 md:pb-6! md:pt-[calc(var(--shell-top,3.25rem)+1.5rem)]!")} onPointerDown={(e) => e.target === e.currentTarget && close()}>
          <motion.section {...MODAL_MOTION} role="dialog" aria-modal aria-labelledby="away-title" className={cn(MODAL, "@container/away flex max-h-[min(86vh,40rem)] max-w-xl flex-col overflow-hidden sm:max-w-2xl md:max-h-[min(calc(100dvh-6.25rem),40rem)]", split && "lg:max-w-[52rem]")}>
            <header className="flex shrink-0 items-start gap-3 px-4 pb-3 pt-4 @sm/away:px-5">
              <span aria-hidden className="mt-0.5 grid size-10 shrink-0 place-items-center rounded-lg border-2 border-w-ink bg-w-lemon text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))]">
                <Eye size={20} weight="duotone" />
              </span>
              <div className="min-w-0 flex-1">
                <h2 id="away-title" className={cn(PIXEL, "text-w-xl leading-tight text-w-strong")}>
                  While you were away
                </h2>
                <p className="mt-1 text-w-sm font-medium text-w-text2">What your agents did in the last {gone}.</p>
              </div>
              <CloseButton onClose={close} className="-mr-1.5 -mt-0.5" />
            </header>

            <dl className="mx-4 flex shrink-0 flex-wrap gap-0.5 overflow-hidden rounded-xl border-2 border-w-line bg-w-line @sm/away:mx-5">
              {stats.map((s) => (
                <div key={s.label} className={cn("flex min-w-[4.25rem] flex-1 flex-col-reverse justify-end px-2 py-2.5 @md/away:px-3", s.warm && s.value > 0 ? "bg-w-lemon" : "bg-w-card")}>
                  <dt className={cn("mt-1.5 text-w-2xs font-semibold leading-tight @md/away:truncate", s.warm && s.value > 0 ? "text-w-warn" : "text-w-muted")}>{s.label}</dt>
                  <dd className={cn(PIXEL, "text-w-xl tabular-nums leading-none", s.warm && s.value > 0 ? "text-w-warn" : "text-w-strong")}>{s.value}</dd>
                </div>
              ))}
            </dl>

            <div className={cn("mt-3 min-h-0 flex-1 overflow-y-auto border-t-2 border-w-line px-4 pb-4 scrollbar-thin @sm/away:px-5", split && "@[44rem]/away:grid @[44rem]/away:grid-cols-[minmax(0,1.5fr)_minmax(0,1fr)] @[44rem]/away:items-start @[44rem]/away:gap-x-7")}>
              <div className="min-w-0">
              {away.todos.length > 0 && (
                <Section index={next()} title="Waiting for your okay" count={Math.max(0, waiting)}>
                  {away.todos.map((todo) => {
                    const done = decided.has(todo.id);
                    return (
                      <li key={todo.id} className={cn("flex items-center gap-3 rounded-lg border-2 py-1.5 pl-3 pr-1.5 transition-colors duration-200", done ? "border-w-ok/40 bg-w-mint/60" : "border-w-line bg-w-card")}>
                        <span className={cn("min-w-0 flex-1 text-w-sm font-medium leading-snug", done ? "text-w-text2" : "text-w-strong")}>{todo.text}</span>
                        <AnimatePresence mode="popLayout" initial={false}>
                          {done ? (
                            <motion.span key="done" initial={{ opacity: 0, transform: "scale(0.8)" }} animate={{ opacity: 1, transform: "scale(1)" }} transition={{ type: "spring", duration: 0.3, bounce: 0.3 }} className="inline-flex max-w-[45%] shrink-0 items-center gap-1 pr-1.5 text-w-xs font-semibold text-w-ok">
                              <Check size={13} weight="bold" className="shrink-0" />
                              <span className="truncate">{todo.action}</span>
                            </motion.span>
                          ) : (
                            <motion.button key="act" exit={{ opacity: 0, transform: "scale(0.9)", transition: { duration: 0.1 } }} type="button" disabled={busy === todo.id} onClick={() => void approve(todo)} className={cn(BTN_SECONDARY_SM, "max-w-[45%] shrink-0")}>
                              <span className="truncate">{busy === todo.id ? <Shimmer>Sending</Shimmer> : failed === todo.id ? "Try again" : todo.action}</span>
                            </motion.button>
                          )}
                        </AnimatePresence>
                      </li>
                    );
                  })}
                </Section>
              )}

              {order.length > 0 && (
                <Section index={next()} title="Tasks" count={order.length} rows>
                  {order.map((q) => (
                    <Row
                      key={q.id}
                      onClick={() => go("world:open-quest", { taskId: q.id, agentId: q.agent_id })}
                      lead={<QuestMark status={q.status} />}
                      title={q.title}
                      tag={<span className="hidden @md/away:flex"><StatusBadge status={q.status} label={questLabel(q.status)} size={11} /></span>}
                      sub={<span className={cn("@md/away:hidden", q.status === "failed" ? "text-w-danger" : q.status === "done" ? "text-w-ok" : "text-w-link")}>{questLabel(q.status)}</span>}
                      action={q.pr_url ? <a href={q.pr_url} target="_blank" rel="noopener noreferrer" className={cn(BTN_PRIMARY_SM, "h-7! w-14! gap-1 px-0!")}>PR<ArrowSquareOut size={12} weight="bold" /></a> : anyPr ? <span aria-hidden className="block w-14" /> : undefined}
                    />
                  ))}
                </Section>
              )}

              </div>

              {split && (
              <div className="min-w-0">
              {summary && summary.reports.length > 0 && (
                <Section index={next()} title="New pages" count={summary.reports.length} rows>
                  {summary.reports.map((r) => {
                    const by = agentOf(r.author_agent_id);
                    return (
                      <Row
                        key={r.id}
                        onClick={() => go("world:open-report", { id: r.id })}
                        lead={by ? <AgentFace agent={by} size={28} rounded="rounded-lg" /> : <Tile><FileText size={15} weight="duotone" /></Tile>}
                        title={r.title}
                        sub={by ? `By ${by.name}` : undefined}
                      />
                    );
                  })}
                </Section>
              )}

              {summary && summary.messages.length > 0 && (
                <Section index={next()} title="Messages" rows>
                  {summary.messages.map((m) => {
                    const who = agentOf(m.agent_id);
                    return (
                      <Row
                        key={m.agent_id}
                        onClick={() => go("world:open-agent", { id: m.agent_id })}
                        lead={who ? <AgentFace agent={who} size={28} rounded="rounded-lg" /> : <Tile><ChatCircleDots size={15} weight="duotone" /></Tile>}
                        title={name(m.agent_id)}
                        sub={m.messages === 1 ? "1 new message" : `${m.messages} new messages`}
                      />
                    );
                  })}
                </Section>
              )}

              {summary && summary.routines.length > 0 && (
                <Section index={next()} title="Schedules and check-ins" rows>
                  {summary.routines.map((r) => (
                    <li key={`${r.agent_id}:${r.name}`} className="flex items-center gap-3 rounded-lg px-2 py-1.5 text-w-sm font-medium text-w-text2">
                      <Tile>{r.heartbeat ? <Heartbeat size={15} weight="duotone" /> : <CalendarDots size={15} weight="duotone" />}</Tile>
                      <span className="min-w-0 flex-1 truncate">{routineLine(r, name(r.agent_id))}</span>
                    </li>
                  ))}
                </Section>
              )}
              </div>
              )}
            </div>

            <footer className="flex shrink-0 items-center gap-3 border-t-2 border-w-line bg-w-sand/40 px-4 py-3 @sm/away:px-5">
              {away.todos.length > 0 && (
                <button type="button" onClick={() => go("world:open-lists", undefined)} className={cn("rounded-md text-w-sm font-medium text-w-text2 underline decoration-w-text2/30 underline-offset-4 transition-[text-decoration-color] hover:decoration-w-text2", FOCUS, "focus-visible:ring-offset-0")}>
                  See all your to-dos
                </button>
              )}
              <button type="button" onClick={close} className={cn(BTN_PRIMARY, "ml-auto")}>
                Got it <ArrowRight size={14} weight="bold" />
              </button>
            </footer>
          </motion.section>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function questRank(status: string): number {
  return status === "review" ? 0 : status === "failed" ? 1 : status === "done" ? 2 : 3;
}

function questLabel(status: string): string {
  return status === "review" ? "Ready for review" : status === "failed" ? "Needs a look" : status === "done" ? "Finished" : questLine(status);
}

function Section({ index, title, count, rows, children }: { index: number; title: string; count?: number; rows?: boolean; children: ReactNode }) {
  return (
    <motion.section initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: 0.2, ease: EASE_SMOOTH, delay: 0.08 + Math.min(index, 4) * 0.04 }} className="mt-4">
      <h3 className="flex items-center gap-2 text-w-sm font-semibold text-w-strong">
        {title}
        {count !== undefined && count > 0 && <span className="grid h-4.5 min-w-4.5 place-items-center rounded-[0.3rem] bg-w-sand px-1.5 text-w-3xs font-semibold tabular-nums text-w-text2">{count}</span>}
      </h3>
      <ul className={cn("mt-1.5", rows ? "-mx-2" : "space-y-1.5")}>{children}</ul>
    </motion.section>
  );
}

function Tile({ children }: { children: ReactNode }) {
  return (
    <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-lg bg-w-sand text-w-text2">
      {children}
    </span>
  );
}

function QuestMark({ status }: { status: string }) {
  if (status === "done")
    return (
      <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-lg bg-w-mint text-w-ok">
        <CheckCircle size={15} weight="duotone" />
      </span>
    );
  if (status === "failed")
    return (
      <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-lg bg-w-rose text-w-danger">
        <WarningCircle size={15} weight="duotone" />
      </span>
    );
  return (
    <span aria-hidden className="grid size-7 shrink-0 place-items-center rounded-lg bg-w-aqua text-w-link">
      <Scroll size={15} weight="duotone" />
    </span>
  );
}

function Row({ onClick, lead, title, sub, tag, action }: { onClick: () => void; lead: ReactNode; title: string; sub?: ReactNode; tag?: ReactNode; action?: ReactNode }) {
  return (
    <li className="group/row flex items-center gap-1 rounded-lg transition-colors duration-150 hover:bg-w-sand/70">
      <button type="button" onClick={onClick} title={title} className={cn("relative flex min-w-0 flex-1 items-center gap-3 rounded-lg py-1.5 pl-2 pr-7 text-left", FOCUS, "focus-visible:ring-offset-0")}>
        {lead}
        <span className="min-w-0 flex-1">
          <span className="block truncate text-w-sm font-semibold text-w-strong">{title}</span>
          {sub && <span className="mt-0.5 block truncate text-w-2xs font-medium text-w-muted">{sub}</span>}
        </span>
        {tag}
        <CaretRight size={13} weight="bold" className="absolute right-2 top-1/2 -translate-y-1/2 text-w-muted opacity-0 transition-opacity duration-150 group-hover/row:opacity-100 group-focus-visible/row:opacity-100" />
      </button>
      {action && <span className="shrink-0 pr-1.5">{action}</span>}
    </li>
  );
}
