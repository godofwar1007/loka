"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ArrowClockwise, ArrowLeft, ArrowRight, ArrowSquareOut, CaretDown, ChatsCircle, Check, ClockCounterClockwise, Globe, HandPointing, LockSimple, MagnifyingGlass, Plus, PushPin, Quotes, SquareSplitHorizontal, UsersThree, WarningCircle, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { InlineError } from "./error-ui";
import { SiteIcon } from "./site-icon";
import { BROWSER_EVENT, browserApi, isDesktopApp, type BrowserBox, type BrowserPage } from "@/lib/desktop";
import { worldApi, type WorldAgent, type WorldEvent } from "@/lib/world";
import {
  addressFor,
  addressParts,
  BROWSER_HOME,
  browserLastKey,
  browserShowFrom,
  canGoBack,
  canGoForward,
  crewChannelName,
  DEFAULT_PROFILE,
  freshHistory,
  handOffMessage,
  landHistory,
  loadPanes,
  loadProfiles,
  loadRecent,
  pageQuote,
  PANE_TITLE_MAX,
  paneLastKey,
  paneTitle,
  rememberRecent,
  saveProfiles,
  stepHistory,
  type BrowserPane,
  type BrowserShow,
  type PaneHistory,
} from "@/lib/in-app-browser";
import { EMBED_DRAG, embedDragData, parseWebTarget, pinTargetId, pinToWorkspace, watchPinTargets } from "@/lib/canvas-embeds";
import { CloseButton, EmptyStage, EmptyState, GHOST_ICON_BTN, WindowHeader } from "./settings-shell";
import { AgentFace } from "./channel-ui";
import { BrowserTile } from "./browser-view";
import { saveDraft } from "./drafts";
import { useWorldEvent } from "./loka-client";
import { MAIN_TARGET, sendQuote } from "./quote";
import { FOCUS, INPUT, PIXEL } from "./styles";
import { REVEAL_MOTION } from "./motion";
import { WSelect, Checkbox } from "./controls";
import { Keycap } from "./keycap";
import { Shimmer } from "./shimmer";

const LAST_KEY = "world.browser.last";
const LAST_MIGRATION_KEY = "world.browser.last.profiles";
const PROFILE_KEY = "world.browser.profile";
const PROFILES_KEY = "world.browser.profiles";
const PANES_KEY = "world.browser.panes";
const RECENT_KEY = "world.browser.recent";
const PANE_KEY = "loka:browser-pane";
const SETTLE_MS = 600;
const NO_LOGINS = "__none__";

type PaneAction = "focus" | "reload" | "back" | "forward";
const CHIP = "h-8 max-w-36 truncate rounded-lg border-2 px-2.5 text-w-xs font-semibold";
const CHIP_ON = "border-w-ink bg-w-lemon text-w-ink";
const CHIP_OFF = "border-w-line2 text-w-text2 hover:bg-w-sand";

function read(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {}
}

function storedPage(profile: string, slot: number, legacy: boolean): BrowserPage | null {
  const url = read(paneLastKey(profile, slot)) || (legacy && slot === 0 && !read(LAST_MIGRATION_KEY) ? read(LAST_KEY) : null);
  return url ? { url, loading: false, profile, pane: slot } : null;
}

export const OPEN_BROWSER = "world:open-browser";

export function openBrowser(url?: string) {
  window.dispatchEvent(new CustomEvent(OPEN_BROWSER, { detail: { url } }));
}

export function useBrowserShow(meId: string | null) {
  useWorldEvent(
    useCallback(
      (ev: WorldEvent) => {
        if (ev.type !== "browser.show" || ev.replayed || !meId || ev.payload.owner_user_id !== meId || !isDesktopApp()) return;
        const show = browserShowFrom(ev.seq, ev.payload);
        if (show) window.dispatchEvent(new CustomEvent(OPEN_BROWSER, { detail: { show, offer: true } }));
      },
      [meId],
    ),
  );
}

function Reveal({ show, children }: { show: boolean; children: ReactNode }) {
  return (
    <AnimatePresence initial={false}>
      {show && (
        <motion.div
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0, transition: { duration: 0.12 } }}
          transition={{ type: "spring", bounce: 0, duration: 0.24 }}
          className="shrink-0 overflow-hidden"
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function Notice({ text, onRetry }: { text: string; onRetry?: () => void }) {
  return (
    <InlineError onRetry={onRetry} retryLabel="Try again" className="mx-3 my-2 shrink-0">
      {text}
    </InlineError>
  );
}

function settled(el: HTMLElement | null): Promise<void> {
  return new Promise((resolve) => {
    if (!el) return resolve();
    const start = performance.now();
    let last = "";
    let same = 0;
    const tick = () => {
      const r = el.getBoundingClientRect();
      const now = `${r.left}:${r.top}:${r.width}:${r.height}`;
      same = now === last ? same + 1 : 0;
      last = now;
      if (same >= 2 || performance.now() - start > SETTLE_MS) resolve();
      else requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
}

type Talk = (channelId: string) => void | Promise<void>;

export async function openCrewChannel(crew: WorldAgent[], onTalk: Talk) {
  const name = crewChannelName(crew.map((a) => a.name));
  const ids = crew.map((a) => a.id);
  let channelId: string | null = null;
  try {
    channelId = (await worldApi.createChannel(name, "Agents browsing side by side", ids)).id;
  } catch {
    const existing = (await worldApi.channels()).find((c) => c.name === name);
    if (existing) {
      channelId = existing.id;
      await Promise.all(ids.map((id) => worldApi.addMember(existing.id, "agent", id).catch(() => null)));
    }
  }
  if (!channelId) throw new Error("no channel");
  saveDraft(`channel:${channelId}`, "@channel ");
  await onTalk(channelId);
}

function useProfiles() {
  const [profiles, setProfiles] = useState<string[]>(() => (typeof window === "undefined" ? [DEFAULT_PROFILE] : loadProfiles(read(PROFILES_KEY))));
  const newProfile = (name: string): string | null => {
    const clean = name.trim();
    if (!clean || clean.length > 40) return null;
    const next = profiles.includes(clean) ? profiles : [...profiles, clean];
    setProfiles(next);
    write(PROFILES_KEY, saveProfiles(next));
    return clean;
  };
  return { profiles, newProfile };
}

function useGrants(desktop: boolean) {
  const [grants, setGrants] = useState<Record<string, string>>({});
  const [granting, setGranting] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => {
    if (!desktop) return;
    browserApi.grants().then(setGrants, () => {});
  }, [desktop]);
  const grant = async (agentId: string, profile: string | null): Promise<boolean> => {
    setGranting(agentId);
    try {
      setGrants(await browserApi.grant(agentId, profile));
      setProblem(null);
      return true;
    } catch (e) {
      setProblem(e instanceof Error && e.message ? e.message : "That did not save. Try again.");
      return false;
    } finally {
      setGranting(null);
    }
  };
  return { grants, granting, grant, problem, setProblem };
}

function LoginConsent({ ask, agents, onAllow, onDismiss }: { ask: BrowserShow; agents: WorldAgent[]; onAllow: () => void; onDismiss: () => void }) {
  const byId = new Map(agents.map((a) => [a.id, a]));
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-w-line bg-w-lemon/40 px-3 py-2 text-w-sm">
      <span className="min-w-0 flex-1 text-w-text">
        {ask.by ?? "Your agent"} asks to let {ask.panes.map((p) => byId.get(p.agent)?.name ?? "an agent").join(", ")} use your {ask.logins} logins.
      </span>
      <button type="button" onClick={onDismiss} className={cn(CHIP, CHIP_OFF)}>
        Not now
      </button>
      <button type="button" onClick={onAllow} className={cn(CHIP, CHIP_ON)}>
        Allow
      </button>
    </div>
  );
}

export function InAppBrowser({
  visible,
  onClose,
  startUrl,
  agents = [],
  onSplit,
  onWatch,
  onStartConsumed,
  inTab = false,
}: {
  visible: boolean;
  onClose: () => void;
  startUrl?: string | null;
  onStartConsumed?: () => void;
  agents?: WorldAgent[];
  onSplit?: () => void;
  onWatch?: (agentId: string) => void;
  inTab?: boolean;
}) {
  const desktop = isDesktopApp();
  const { profiles, newProfile } = useProfiles();
  const [pane, setPane] = useState<BrowserPane>(() => {
    const saved = typeof window === "undefined" ? [] : loadPanes(read(PANES_KEY), loadProfiles(read(PROFILES_KEY)), read(PROFILE_KEY) ?? DEFAULT_PROFILE);
    const first = saved.find((p) => p.kind === "web") ?? null;
    return first ? { ...first, slot: 0 } : { slot: 0, kind: "web", profile: read(PROFILE_KEY) ?? DEFAULT_PROFILE };
  });
  const { grants, granting, grant, problem } = useGrants(desktop);
  const [sharing, setSharing] = useState(false);

  useEffect(() => {
    if (!desktop || !visible) return;
    const send = (action: PaneAction) => window.dispatchEvent(new CustomEvent(PANE_KEY, { detail: { slot: pane.slot, action } }));
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.defaultPrevented) return;
      const key = e.key.toLowerCase();
      if (key === "t" && !e.shiftKey && onSplit) {
        e.preventDefault();
        onSplit();
        return;
      }
      const action: PaneAction | null = key === "l" ? "focus" : key === "r" && !e.shiftKey ? "reload" : e.key === "[" ? "back" : e.key === "]" ? "forward" : null;
      if (!action) return;
      e.preventDefault();
      send(action);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [desktop, visible, pane.slot, onSplit]);

  useLayoutEffect(() => {
    if (read(LAST_MIGRATION_KEY)) return;
    const legacy = read(LAST_KEY);
    const first = read(PROFILE_KEY) ?? DEFAULT_PROFILE;
    if (!read(browserLastKey(first)) && legacy) write(browserLastKey(first), legacy);
    write(LAST_MIGRATION_KEY, "1");
  }, []);

  useEffect(() => {
    write(PANES_KEY, JSON.stringify([pane]));
  }, [pane]);

  const change = (next: BrowserPane) => {
    if (next.kind === "agent") {
      onWatch?.(next.agent);
      return;
    }
    write(PROFILE_KEY, next.profile);
    setPane({ ...next, slot: 0 });
  };

  const controls = (
    <>
      {onSplit && (
        <button type="button" aria-label="Open a page beside this one" title="Open a page beside this one (Cmd T)" onClick={onSplit} className={GHOST_ICON_BTN}>
          <SquareSplitHorizontal size={16} weight="bold" />
        </button>
      )}
      <button
        type="button"
        aria-pressed={sharing}
        aria-label="Which logins your agents use"
        title="Which logins your agents use"
        onClick={() => setSharing((on) => !on)}
        className={cn(GHOST_ICON_BTN, sharing && "bg-w-sand")}
      >
        <UsersThree size={16} weight="bold" />
      </button>
      {!inTab && <CloseButton onClose={onClose} label="Close the browser" />}
    </>
  );

  if (!desktop) {
    return (
      <section className="flex h-full min-h-0 w-full flex-col">
        <WindowHeader title="Browser" onClose={inTab ? undefined : onClose} />
        <EmptyStage>
          <EmptyState size="lg" icon={Globe} title="The browser lives in the Loka Mac app" description="Open Loka on your Mac to browse here with your agents and channels beside you." />
        </EmptyStage>
      </section>
    );
  }

  return (
    <section className="flex h-full min-h-0 w-full flex-col">
      <Reveal show={sharing}>
        <div className="border-b border-w-line bg-w-paper px-3 py-3">
          <p className="text-w-sm font-semibold text-w-strong">Which logins your agents use</p>
          <p className="mt-0.5 text-w-xs text-w-text2">An agent gets the cookies of the profile you pick, kept up to date as you browse. Sign-ins kept only in page storage do not carry over.</p>
          <div className="mt-2.5 grid gap-1.5 sm:grid-cols-2">
            {agents.length === 0 && <span className="text-w-sm text-w-text2">You have no agents yet.</span>}
            {agents.map((agent) => (
              <div key={agent.id} className="flex items-center gap-2.5 rounded-lg border-2 border-w-line bg-w-card py-1.5 pl-2 pr-1.5">
                <AgentFace agent={agent} size={24} rounded="rounded-md" />
                <span className="min-w-0 flex-1 truncate text-w-sm font-semibold text-w-strong">{agent.name}</span>
                <LoginPicker profiles={profiles} value={grants[agent.id] ?? null} busy={granting === agent.id} onPick={(p) => void grant(agent.id, p)} />
              </div>
            ))}
          </div>
        </div>
      </Reveal>
      {problem && <Notice text={problem} />}
      <div className="flex min-h-0 flex-1 flex-col bg-w-paper">
        <WebPane
          pane={pane}
          profiles={profiles}
          agents={onWatch ? agents : []}
          removable={false}
          active={false}
          trailing={controls}
          grants={grants}
          onGrant={grant}
          onChange={change}
          onRemove={() => {}}
          onNewProfile={newProfile}
          profile={pane.kind === "web" ? pane.profile : DEFAULT_PROFILE}
          visible={visible}
          startUrl={startUrl ?? null}
          onStartConsumed={onStartConsumed}
        />
      </div>
    </section>
  );
}

export function AgentBrowserTab({ agent, agents, visible, consent, crew, onConsentDone, onTalk }: { agent: WorldAgent | null; agents: WorldAgent[]; visible: boolean; consent?: BrowserShow | null; crew?: WorldAgent[]; onConsentDone?: () => void; onTalk?: Talk }) {
  const desktop = isDesktopApp();
  const { profiles, newProfile } = useProfiles();
  const { grants, granting, grant, problem, setProblem } = useGrants(desktop);
  const [talking, setTalking] = useState(false);
  const login = agent ? grants[agent.id] ?? null : null;
  const allow = async (ask: BrowserShow) => {
    onConsentDone?.();
    if (!ask.logins) return;
    if (!profiles.includes(ask.logins)) newProfile(ask.logins);
    for (const p of ask.panes) await grant(p.agent, ask.logins);
  };
  const talk = async () => {
    if (!crew?.length || !onTalk) return;
    setTalking(true);
    try {
      await openCrewChannel(crew, onTalk);
      setProblem(null);
    } catch {
      setProblem("The channel could not open. Try again.");
    } finally {
      setTalking(false);
    }
  };
  if (!agent) return <p className="m-4 text-w-sm text-w-text2">This agent is not here anymore.</p>;
  return (
    <section aria-label={`${agent.name}'s browser`} className="flex min-h-0 min-w-0 flex-1 flex-col bg-w-paper">
      <div className="flex h-12 shrink-0 items-center gap-2 border-b border-w-line px-3 text-w-xs">
        <AgentFace agent={agent} size={18} />
        <span className="min-w-0 flex-1 truncate font-semibold text-w-text">{agent.status === "thinking" ? <Shimmer>{`${agent.name} is browsing`}</Shimmer> : agent.name}</span>
        {crew && crew.length > 1 && onTalk && (
          <button type="button" disabled={talking} onClick={() => void talk()} title="Open a channel with these agents" className={cn(GHOST_ICON_BTN, "w-auto gap-1.5 px-2.5 text-w-xs font-semibold")}>
            <ChatsCircle size={16} weight="bold" />
            Talk to these {crew.length}
          </button>
        )}
        {desktop && <LoginPicker profiles={profiles} value={login} busy={granting === agent.id} onPick={(p) => void grant(agent.id, p)} />}
      </div>
      {consent?.logins && <LoginConsent ask={consent} agents={agents} onAllow={() => void allow(consent)} onDismiss={() => onConsentDone?.()} />}
      {problem && <Notice text={problem} />}
      <div className="min-h-0 flex-1">
        <BrowserTile key={agent.id} agentId={agent.id} questId={null} name={agent.name} hidden={!visible} />
      </div>
    </section>
  );
}

function LoginPicker({ profiles, value, busy, onPick }: { profiles: string[]; value: string | null; busy: boolean; onPick: (profile: string | null) => void }) {
  return (
    <WSelect
      ariaLabel="Logins this agent uses"
      size="sm"
      disabled={busy}
      value={value ?? NO_LOGINS}
      onChange={(v) => onPick(v === NO_LOGINS ? null : v)}
      className="w-36 shrink-0"
      options={[{ value: NO_LOGINS, label: "Its own logins" }, ...profiles.map((name) => ({ value: name, label: `${name} logins` }))]}
    />
  );
}

type PaneProps = {
  pane: BrowserPane;
  profiles: string[];
  agents: WorldAgent[];
  grants: Record<string, string>;
  onGrant: (agentId: string, profile: string | null) => Promise<boolean>;
  removable: boolean;
  active: boolean;
  trailing: ReactNode;
  onChange: (next: BrowserPane) => void;
  onRemove: () => void;
  onNewProfile: (name: string) => string | null;
};

function PaneBar({
  pane,
  removable,
  active,
  trailing,
  onRemove,
  label,
  icon,
  choosing,
  onChoose,
  loading,
  children,
}: PaneProps & { label: string; icon: ReactNode; choosing: boolean; onChoose: () => void; loading?: boolean; children: ReactNode }) {
  return (
    <div className={cn("@container/bar relative flex shrink-0 items-center gap-0.5 border-b border-w-line bg-w-paper px-2", trailing ? "h-15" : "h-12")}>
      <button
        type="button"
        aria-expanded={choosing}
        onClick={onChoose}
        title={pane.kind === "web" ? "Pick a profile or an agent for this page" : "Pick who this page shows"}
        className={cn("mr-1 flex h-8 max-w-44 shrink-0 items-center gap-1.5 rounded-md border px-2 text-w-xs font-semibold transition-colors duration-150", choosing ? CHIP_ON : CHIP_OFF, FOCUS)}
      >
        {icon}
        <span className="hidden truncate @[34rem]/bar:inline">{label}</span>
        <CaretDown size={12} weight="bold" className={cn("shrink-0 transition-transform duration-200 ease-w-out", choosing && "rotate-180")} />
      </button>
      {children}
      {removable && (
        <button type="button" aria-label="Close this page" title="Close this page" onClick={onRemove} className={GHOST_ICON_BTN}>
          <X size={15} weight="bold" />
        </button>
      )}
      {trailing}
      <span aria-hidden className={cn("pointer-events-none absolute inset-x-0 -bottom-0.5 h-0.5 origin-left bg-w-teal transition-transform duration-200 ease-w-out", active ? "scale-x-100" : "scale-x-0")} />
      {loading && (
        <span aria-hidden className="pointer-events-none absolute inset-x-0 -bottom-0.5 h-0.5 overflow-hidden">
          <span className="block h-full w-1/3 bg-w-teal motion-safe:animate-w-load motion-reduce:w-full motion-reduce:opacity-60" />
        </span>
      )}
    </div>
  );
}

function PaneChooser({ pane, profiles, agents, onChange, onNewProfile, onDone, extra }: Omit<PaneProps, "active"> & { onDone: () => void; extra?: ReactNode }) {
  const [adding, setAdding] = useState<string | null>(null);
  const [name, setName] = useState(pane.title ?? "");
  const pick = (next: BrowserPane) => {
    onChange({ ...next, title: pane.title });
    onDone();
  };
  const rename = (e?: React.FormEvent) => {
    e?.preventDefault();
    const title = paneTitle(name);
    if (title === pane.title) return;
    onChange({ ...pane, title });
  };
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const name = onNewProfile(adding ?? "");
    if (!name) return;
    setAdding(null);
    pick({ slot: pane.slot, kind: "web", profile: name });
  };
  return (
    <div className="flex flex-col gap-2.5 border-b border-w-line bg-w-paper px-3 py-3 text-w-xs">
      <form onSubmit={rename} className="flex items-center gap-1.5">
        <span className="w-24 shrink-0 font-semibold text-w-text2">Name</span>
        <input value={name} onChange={(e) => setName(e.target.value)} onBlur={() => rename()} aria-label="Name this page" placeholder="Name this page" maxLength={PANE_TITLE_MAX} className={cn(INPUT, "h-8 w-48")} />
      </form>
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="w-24 shrink-0 font-semibold text-w-text2">You browse</span>
        {profiles.map((name) => {
          const on = pane.kind === "web" && pane.profile === name;
          return (
            <button key={name} type="button" aria-pressed={on} onClick={() => pick({ slot: pane.slot, kind: "web", profile: name })} className={cn(CHIP, on ? CHIP_ON : CHIP_OFF)}>
              {name}
            </button>
          );
        })}
        {adding === null ? (
          <button type="button" onClick={() => setAdding("")} className={cn(CHIP, CHIP_OFF, "inline-flex items-center gap-1")}>
            <Plus size={12} weight="bold" />
            New profile
          </button>
        ) : (
          <form onSubmit={submit}>
            <input autoFocus value={adding} onChange={(e) => setAdding(e.target.value)} onBlur={() => !adding.trim() && setAdding(null)} aria-label="Profile name" placeholder="Profile name" maxLength={40} className={cn(INPUT, "h-8 w-32")} />
          </form>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="w-24 shrink-0 font-semibold text-w-text2">Watch agent</span>
        {agents.length === 0 && <span className="text-w-text2">You have no agents yet.</span>}
        {agents.map((agent) => {
          const on = pane.kind === "agent" && pane.agent === agent.id;
          return (
            <button key={agent.id} type="button" aria-pressed={on} onClick={() => pick({ slot: pane.slot, kind: "agent", agent: agent.id })} className={cn(CHIP, "inline-flex items-center gap-1.5", on ? CHIP_ON : CHIP_OFF)}>
              <AgentFace agent={agent} size={16} />
              {agent.name}
            </button>
          );
        })}
      </div>
      {extra}
    </div>
  );
}

function WebPane(props: PaneProps & { profile: string; visible: boolean; startUrl: string | null; onStartConsumed?: () => void }) {
  const { pane, profile, visible, startUrl } = props;
  const slot = pane.slot;
  const desktop = isDesktopApp();
  const host = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState<BrowserPage | null>(() => (typeof window === "undefined" ? null : storedPage(profile, slot, true)));
  const [address, setAddress] = useState(() => page?.url ?? "");
  const [editing, setEditing] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const [blank, setBlank] = useState(() => typeof window !== "undefined" && !startUrl && !read(paneLastKey(profile, slot)));
  const [recent, setRecent] = useState<string[]>(() => (typeof window === "undefined" ? [] : loadRecent(read(RECENT_KEY))));
  const [history, setHistory] = useState<PaneHistory>(() => freshHistory(page?.url ?? null, false));
  const [retry, setRetry] = useState(0);
  const field = useRef<HTMLInputElement>(null);
  const profileRef = useRef(profile);
  const shown = visible;
  const visibleRef = useRef(shown);
  const pages = useRef(new Map<string, BrowserPage>(page ? [[profile, page]] : []));
  const readyProfile = useRef<string | null>(null);
  const lifecycle = useRef(0);
  const lastPlaced = useRef<string | null>(null);
  const startIntent = useRef({ value: startUrl, consumed: false });
  const clearedStart = useRef(false);

  if (profileRef.current !== profile) {
    profileRef.current = profile;
    readyProfile.current = null;
    const next = pages.current.get(profile) ?? storedPage(profile, slot, false);
    if (next) pages.current.set(profile, next);
    if ((page?.profile ?? null) !== profile) setPage(next);
  }
  visibleRef.current = shown;
  if (startIntent.current.value !== startUrl) startIntent.current = { value: startUrl, consumed: false };

  useEffect(() => {
    if (startUrl) setBlank(false);
  }, [startUrl]);

  useLayoutEffect(() => {
    const onPage = (e: Event) => {
      const next = (e as CustomEvent<BrowserPage>).detail;
      if (!next?.url || (next.pane ?? 0) !== slot || next.profile !== profileRef.current) return;
      readyProfile.current = next.profile;
      pages.current.set(next.profile, next);
      setPage(next);
      setReady(true);
      if (!next.loading) {
        write(paneLastKey(next.profile, slot), next.url);
        setHistory((h) => landHistory(h, next.url));
        setRecent((list) => {
          const updated = rememberRecent(list, next.url);
          write(RECENT_KEY, JSON.stringify(updated));
          return updated;
        });
      }
    };
    window.addEventListener(BROWSER_EVENT, onPage);
    return () => window.removeEventListener(BROWSER_EVENT, onPage);
  }, [slot]);

  const box = useCallback((): BrowserBox | null => {
    const rect = host.current?.getBoundingClientRect();
    if (!rect || rect.width < 2 || rect.height < 2) return null;
    return { x: rect.left, y: rect.top, width: rect.width, height: rect.height, viewport: window.innerHeight };
  }, []);

  useLayoutEffect(() => {
    if (!desktop || !shown || blank) return;
    if (!startUrl && clearedStart.current) {
      clearedStart.current = false;
      return;
    }
    let frame = 0;
    let gone = false;
    if (readyProfile.current !== profile) setReady(false);
    const open = () => {
      if (gone) return;
      const at = box();
      if (!at) {
        frame = requestAnimationFrame(open);
        return;
      }
      const explicit = startIntent.current.value && !startIntent.current.consumed ? startIntent.current.value : null;
      if (explicit) startIntent.current.consumed = true;
      const wanted = explicit || read(paneLastKey(profile, slot)) || BROWSER_HOME;
      const request = ++lifecycle.current;
      readyProfile.current = null;
      lastPlaced.current = `${profile}:${at.x}:${at.y}:${at.width}:${at.height}:${at.viewport}`;
      browserApi.open(profile, wanted, at, !explicit, slot).then(
        () => {
          if (explicit) {
            clearedStart.current = true;
            props.onStartConsumed?.();
          }
          if (request === lifecycle.current && profileRef.current === profile && visibleRef.current) {
            readyProfile.current = profile;
            setReady(true);
            setProblem(null);
          } else if (profileRef.current === profile && !visibleRef.current) {
            void browserApi.hide(slot).catch(() => {});
          }
        },
        (e: unknown) => {
          if (explicit && startIntent.current.value === explicit) startIntent.current.consumed = false;
          if (request === lifecycle.current && profileRef.current === profile && visibleRef.current) {
            setProblem(e instanceof Error && e.message === "desktop_unavailable" ? null : "The browser could not open. Update the Loka app and try again.");
          }
        },
      );
    };
    void settled(host.current).then(open);
    return () => {
      gone = true;
      cancelAnimationFrame(frame);
    };
  }, [desktop, shown, profile, slot, startUrl, box, blank, retry]);

  useLayoutEffect(() => {
    if (!desktop) return;
    if (!shown || blank) {
      lifecycle.current += 1;
      lastPlaced.current = null;
      readyProfile.current = null;
      void browserApi.hide(slot).catch(() => {});
      return;
    }
    let frame = 0;
    let until = 0;
    let still = 0;
    const step = () => {
      const at = box();
      if (at) {
        const placed = `${profile}:${at.x}:${at.y}:${at.width}:${at.height}:${at.viewport}`;
        if (lastPlaced.current === placed) still += 1;
        else {
          still = 0;
          lastPlaced.current = placed;
          void browserApi.place(at, slot).catch(() => {});
        }
      }
      frame = still < 4 && performance.now() < until ? requestAnimationFrame(step) : 0;
    };
    const follow = () => {
      until = performance.now() + 900;
      still = 0;
      if (!frame) frame = requestAnimationFrame(step);
    };
    const moves = (e: Event) => {
      const target = e.target;
      if (target instanceof Element && host.current && target.contains(host.current)) follow();
    };
    const observer = new ResizeObserver(follow);
    if (host.current) observer.observe(host.current);
    window.addEventListener("resize", follow);
    window.addEventListener("transitionrun", moves, true);
    window.addEventListener("animationstart", moves, true);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("resize", follow);
      window.removeEventListener("transitionrun", moves, true);
      window.removeEventListener("animationstart", moves, true);
    };
  }, [desktop, shown, profile, slot, box, blank]);

  useLayoutEffect(() => () => void browserApi.hide(slot).catch(() => {}), [slot]);

  useEffect(() => {
    const onAction = (e: Event) => {
      const { slot: target, action } = (e as CustomEvent<{ slot: number; action: PaneAction }>).detail ?? {};
      if (target !== slot) return;
      if (action === "focus") {
        field.current?.focus();
        return;
      }
      step(action);
    };
    window.addEventListener(PANE_KEY, onAction);
    return () => window.removeEventListener(PANE_KEY, onAction);
  });

  useEffect(() => {
    if (!editing) setAddress(page?.url ?? "");
  }, [page?.url, editing]);

  const visit = (target: string) => {
    setEditing(false);
    field.current?.blur();
    if (blank) {
      write(paneLastKey(profile, slot), target);
      setHistory(freshHistory(null, true));
      setBlank(false);
      return;
    }
    if (readyProfile.current !== profile) return;
    void browserApi.go(profile, target, slot).catch(() => setProblem("That page could not open."));
  };

  const go = (e: React.FormEvent) => {
    e.preventDefault();
    const target = addressFor(address);
    if (target) visit(target);
  };

  const [handing, setHanding] = useState(false);
  const [asking, setAsking] = useState(false);
  const [pinned, setPinned] = useState<string | null>(null);
  const pinTarget = useSyncExternalStore(watchPinTargets, () => pinTargetId("web"), () => null);
  const safeWeb = !blank && page?.url ? parseWebTarget(page.url) : null;
  const readPage = async () => {
    if (readyProfile.current !== profile) throw new Error("not ready");
    return browserApi.page(profile, slot);
  };

  const ask = async () => {
    setAsking(true);
    try {
      sendQuote(MAIN_TARGET, pageQuote(await readPage()));
      setProblem(null);
    } catch (e) {
      setProblem(e instanceof Error && e.message && e.message !== "not ready" ? e.message : "This page could not be read yet. Try again once it loads.");
    } finally {
      setAsking(false);
    }
  };
  const step = (which: "back" | "forward" | "reload" | "stop") => {
    if (readyProfile.current !== profile) return;
    if (which !== "stop") setHistory((h) => stepHistory(h, which));
    void browserApi.step(profile, which, slot).catch(() => {});
  };

  const loading = !!page?.loading && !blank;

  return (
    <>
      <PaneBar {...props} loading={loading} label={pane.title ?? profile} icon={<Globe size={14} weight="bold" className="shrink-0" />} choosing={choosing} onChoose={() => setChoosing((on) => !on)}>
        <button type="button" aria-label="Back" title="Back" disabled={blank || !canGoBack(history)} onClick={() => step("back")} className={GHOST_ICON_BTN}>
          <ArrowLeft size={16} weight="bold" />
        </button>
        <button type="button" aria-label="Forward" title="Forward" disabled={blank || !canGoForward(history)} onClick={() => step("forward")} className={cn(GHOST_ICON_BTN, "hidden @[30rem]/bar:grid")}>
          <ArrowRight size={16} weight="bold" />
        </button>
        <button type="button" aria-label={loading ? "Stop loading" : "Reload"} title={loading ? "Stop loading" : "Reload"} disabled={blank} onClick={() => step(loading ? "stop" : "reload")} className={GHOST_ICON_BTN}>
          {loading ? <X size={16} weight="bold" /> : <ArrowClockwise size={16} weight="bold" />}
        </button>
        <AddressField
          inputRef={field}
          value={address}
          shown={blank ? "" : page?.url ?? ""}
          editing={editing}
          onChange={setAddress}
          onSubmit={go}
          onFocus={() => setEditing(true)}
          onBlur={() => setEditing(false)}
          onCancel={() => {
            setAddress(page?.url ?? "");
            setEditing(false);
            field.current?.blur();
          }}
        />
        <button type="button" aria-label="Ask about this page" title="Ask about this page" disabled={asking || blank} onClick={() => void ask()} className={cn(GHOST_ICON_BTN, "hidden @[26rem]/bar:grid")}>
          <Quotes size={16} weight="bold" />
        </button>
        <button
          type="button"
          aria-expanded={handing}
          aria-label="Hand this page to an agent"
          title="Hand this page to an agent"
          disabled={blank}
          onClick={() => {
            setChoosing(false);
            setHanding((on) => !on);
          }}
          className={cn(GHOST_ICON_BTN, handing && "bg-w-sand")}
        >
          <HandPointing size={16} weight="bold" />
        </button>
        {safeWeb && pinTarget && (
          <button
            type="button"
            draggable
            onDragStart={(e) => {
              e.dataTransfer.effectAllowed = "copy";
              e.dataTransfer.setData(EMBED_DRAG, embedDragData({ kind: "web", target: safeWeb.url }, pane.title?.trim() || safeWeb.host));
            }}
            onClick={() => {
              if (pinToWorkspace({ embed: { kind: "web", target: safeWeb.url }, caption: pane.title?.trim() || safeWeb.host })) {
                setPinned(pinTarget);
              }
            }}
            aria-label={pinned === pinTarget ? "Pinned to the workspace" : "Pin to workspace"}
            title="Pin or drag onto the open workspace"
            className={cn(GHOST_ICON_BTN, pinned === pinTarget && "text-w-accent")}
          >
            {pinned === pinTarget ? <Check size={16} weight="bold" /> : <PushPin size={16} weight="bold" />}
          </button>
        )}
        {page?.url && !blank && (
          <a href={page.url} target="_blank" rel="noopener noreferrer" aria-label="Open in your default browser" title="Open in your default browser" className={cn(GHOST_ICON_BTN, "hidden @[38rem]/bar:grid")}>
            <ArrowSquareOut size={16} weight="bold" />
          </a>
        )}
      </PaneBar>
      <Reveal show={choosing}>
        <PaneChooser {...props} onDone={() => setChoosing(false)} />
      </Reveal>
      <Reveal show={handing}>
        <HandOff
          {...props}
          profile={profile}
          readPage={readPage}
          onDone={(agent, title) => {
            setHanding(false);
            if (agent) props.onChange({ slot, kind: "agent", agent, ...(title ? { title } : {}) });
          }}
        />
      </Reveal>
      {problem && (
        <Notice
          text={problem}
          onRetry={() => {
            setProblem(null);
            setRetry((n) => n + 1);
          }}
        />
      )}
      <div ref={host} className="relative min-h-0 flex-1 bg-w-card">
        {blank ? (
          <motion.div key="start" {...REVEAL_MOTION} className="h-full">
            <StartPage recent={recent} onOpen={visit} onSearch={() => field.current?.focus()} />
          </motion.div>
        ) : (
          !ready && (
            <div className="absolute inset-0 flex flex-col gap-3 p-6 motion-safe:animate-[w-fade_200ms_ease-out_220ms_both]">
              <p className="text-w-sm font-semibold text-w-text2">
                <Shimmer>Opening the page</Shimmer>
              </p>
              <span aria-hidden className="h-3 w-2/3 rounded-md bg-w-sand/60" />
              <span aria-hidden className="h-3 w-1/2 rounded-md bg-w-sand/50" />
              <span aria-hidden className="mt-2 h-40 w-full rounded-lg bg-w-sand/40" />
            </div>
          )
        )}
      </div>
    </>
  );
}

function HandOff({
  agents,
  grants,
  onGrant,
  profile,
  readPage,
  onDone,
}: PaneProps & { profile: string; readPage: () => Promise<{ url: string; title: string; selection: string; text: string }>; onDone: (agent: string | null, title?: string) => void }) {
  const [picked, setPicked] = useState<string | null>(agents.length === 1 ? agents[0].id : null);
  const [task, setTask] = useState("");
  const [share, setShare] = useState(true);
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const agent = agents.find((a) => a.id === picked) ?? null;
  const has = agent ? grants[agent.id] === profile : false;

  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!agent) return;
    setSending(true);
    try {
      const page = await readPage();
      const shared = has || (share && (await onGrant(agent.id, profile)));
      await worldApi.send(agent.id, handOffMessage(task, page.url, profile, shared), [], undefined, undefined, undefined, undefined, undefined, pageQuote(page));
      onDone(agent.id, paneTitle(task) ?? paneTitle(page.title));
    } catch {
      setProblem(`That did not reach ${agent.name}. Try again once the page loads.`);
    } finally {
      setSending(false);
    }
  };

  return (
    <form onSubmit={send} className="flex flex-col gap-2.5 border-b border-w-line bg-w-paper px-3 py-3 text-w-xs">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="w-24 shrink-0 font-semibold text-w-text2">Hand to</span>
        {agents.length === 0 && <span className="text-w-text2">You have no agents yet.</span>}
        {agents.map((a) => (
          <button key={a.id} type="button" aria-pressed={picked === a.id} onClick={() => setPicked(a.id)} className={cn(CHIP, "inline-flex items-center gap-1.5", picked === a.id ? CHIP_ON : CHIP_OFF)}>
            <AgentFace agent={a} size={16} />
            {a.name}
          </button>
        ))}
      </div>
      <div className="flex items-center gap-1.5">
        <span className="w-24 shrink-0 font-semibold text-w-text2">To do</span>
        <input autoFocus value={task} onChange={(e) => setTask(e.target.value)} aria-label="What the agent should do" placeholder="What should it do from here?" className={cn(INPUT, "h-8 min-w-0 flex-1")} />
        <button type="submit" disabled={!agent || sending} className={cn(CHIP, CHIP_ON, "shrink-0")}>
          {sending ? "Handing off" : "Hand off"}
        </button>
      </div>
      {agent && (
        <label className="flex items-center gap-2 text-w-text2">
          <Checkbox checked={has || share} disabled={has} onChange={(e) => setShare(e.target.checked)} />
          {has ? `${agent.name} already uses your ${profile} logins.` : `Let ${agent.name} use your ${profile} logins for this.`}
        </label>
      )}
      {problem && <p className="text-w-sm text-w-danger">{problem}</p>}
      <span className="text-w-text2">The page turns into {agent ? `${agent.name}'s` : "the agent's"} live browser, so you can watch it and take control at any time.</span>
    </form>
  );
}

function AddressField({
  inputRef,
  value,
  shown,
  editing,
  onChange,
  onSubmit,
  onFocus,
  onBlur,
  onCancel,
}: {
  inputRef: React.RefObject<HTMLInputElement | null>;
  value: string;
  shown: string;
  editing: boolean;
  onChange: (v: string) => void;
  onSubmit: (e: React.FormEvent) => void;
  onFocus: () => void;
  onBlur: () => void;
  onCancel: () => void;
}) {
  const display = addressParts(shown);
  const parts = editing ? null : display;
  return (
    <form onSubmit={onSubmit} className="relative mx-1 min-w-0 flex-1">
      <input
        ref={inputRef}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onFocus={(e) => {
          onFocus();
          const el = e.target;
          requestAnimationFrame(() => el.select());
        }}
        onBlur={onBlur}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          e.preventDefault();
          onCancel();
        }}
        aria-label="Address"
        placeholder="Search or type a web address"
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        className={cn(INPUT, "h-8 w-full pl-8 font-medium transition-[color,box-shadow,background-color] duration-150", parts && "text-transparent! caret-transparent selection:bg-transparent")}
      />
      <span aria-hidden className="pointer-events-none absolute inset-y-0 left-2.5 grid place-items-center text-w-muted">
        {display?.secure === false ? (
          <WarningCircle size={14} weight="bold" className="text-w-warn" />
        ) : display ? (
          <SiteIcon host={display.host} size={14} fallback={<LockSimple size={14} weight="bold" />} />
        ) : (
          <Globe size={14} weight="bold" />
        )}
      </span>
      {display && (
        <span aria-hidden className={cn("pointer-events-none absolute inset-y-0 left-8 right-3 flex items-center truncate text-w-sm transition-opacity duration-150 ease-w-out", parts ? "opacity-100" : "opacity-0")}>
          {!display.secure && <span className="mr-1.5 font-semibold text-w-warn">Not secure</span>}
          <span className="font-semibold text-w-strong">{display.host}</span>
          <span className="truncate text-w-muted">{display.rest}</span>
        </span>
      )}
    </form>
  );
}

function StartPage({ recent, onOpen, onSearch }: { recent: string[]; onOpen: (url: string) => void; onSearch: () => void }) {
  const sites = recent.map((url) => ({ url, parts: addressParts(url) })).filter((site) => site.parts);
  return (
    <div className="relative flex h-full flex-col overflow-y-auto">
      <div className="relative z-1 mx-auto flex w-full max-w-2xl flex-1 flex-col justify-center px-6 pb-40 pt-10 motion-safe:animate-w-rise">
        <h2 className={cn(PIXEL, "text-center text-w-xl leading-tight text-w-strong")}>Where to next?</h2>
        <p className="mt-1.5 text-center text-w-sm text-w-text2">Browse beside your agents. Quote any page into a chat, or hand it to an agent to work on.</p>
        <button
          type="button"
          onClick={onSearch}
          className={cn("mt-6 flex h-12 w-full items-center gap-3 rounded-xl border-2 border-w-ink bg-w-field px-4 text-left text-w-base text-w-faint shadow-[0_3px_0_rgb(var(--w-ink))] transition-[transform,translate,scale,rotate,box-shadow] duration-150 ease-w-out hover:-translate-y-px hover:shadow-[0_4px_0_rgb(var(--w-ink))] active:translate-y-[2px] active:shadow-[0_1px_0_rgb(var(--w-ink))]", FOCUS)}
        >
          <MagnifyingGlass size={18} weight="bold" className="text-w-text2" />
          <span className="flex-1">Search or type a web address</span>
          <span className="flex gap-0.5">
            <Keycap size="sm">{"\u2318"}</Keycap>
            <Keycap size="sm">L</Keycap>
          </span>
        </button>
        {sites.length > 0 ? (
          <section className="mt-8" aria-label="Recent sites">
            <p className="flex items-center gap-1.5 text-w-xs font-medium text-w-muted">
              <ClockCounterClockwise size={13} weight="bold" />
              Recent
            </p>
            <div className="mt-2 grid grid-cols-2 gap-2 @lg:grid-cols-4">
              {sites.map(({ url, parts }) => (
                <button
                  key={url}
                  type="button"
                  onClick={() => onOpen(url)}
                  title={url}
                  className={cn("flex min-w-0 items-center gap-2.5 rounded-xl border-2 border-w-line bg-w-card px-3 py-2.5 text-left transition-[border-color,background-color,transform,translate,scale,rotate] duration-150 ease-w-out hover:border-w-line2 hover:bg-w-paper active:scale-[0.98] motion-reduce:transform-none", FOCUS)}
                >
                  <span className="grid size-8 shrink-0 place-items-center rounded-lg border-2 border-w-line bg-w-paper">
                    <SiteIcon host={parts!.host} size={18} fallback={<span className="text-w-sm font-bold text-w-link">{parts!.host.replace(/^www\./, "").charAt(0).toUpperCase()}</span>} />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-w-sm font-semibold text-w-strong">{parts!.host.replace(/^www\./, "")}</span>
                    {parts!.rest && parts!.rest !== "/" && <span className="block truncate text-w-2xs text-w-muted">{parts!.rest}</span>}
                  </span>
                </button>
              ))}
            </div>
          </section>
        ) : (
          <p className="mt-6 text-center text-w-sm text-w-muted">Sites you open here show up for one click next time.</p>
        )}
      </div>
      <div aria-hidden className="pointer-events-none absolute inset-x-0 bottom-0 h-36 bg-[url('/landing/town-strip.webp')] bg-size-[auto_100%] bg-bottom bg-repeat-x [image-rendering:pixelated] mask-[linear-gradient(to_bottom,transparent,black_45%)]" />
    </div>
  );
}

function AgentPane(props: PaneProps & { agent: WorldAgent | null; visible: boolean; login: string | null; granting: boolean; onLogin: (profile: string | null) => void }) {
  const { pane, agent, visible, login, granting, onLogin, profiles } = props;
  const [choosing, setChoosing] = useState(!agent);
  return (
    <>
      <PaneBar
        {...props}
        label={pane.title ?? agent?.name ?? "Pick an agent"}
        icon={agent ? <AgentFace agent={agent} size={16} /> : <UsersThree size={14} weight="bold" className="shrink-0" />}
        choosing={choosing}
        onChoose={() => setChoosing((on) => !on)}
      >
        <span className="flex min-w-0 flex-1 items-center gap-2 px-1 text-w-xs">
          {agent?.status === "thinking" && (
            <span className="truncate font-semibold text-w-text">
              <Shimmer>{`${agent.name} is browsing`}</Shimmer>
            </span>
          )}
          {agent && (
            <span className={cn("inline-flex shrink-0 items-center gap-1 rounded-md border-[1.5px] px-1.5 py-0.5 text-w-2xs font-semibold", login ? "border-w-teal/55 bg-w-aqua text-w-link" : "border-w-line2 bg-w-field text-w-text2")}>
              <LockSimple size={11} weight="bold" />
              {login ? `${login} logins` : "Own logins"}
            </span>
          )}
        </span>
      </PaneBar>
      <Reveal show={choosing}>
        <PaneChooser
          {...props}
          onDone={() => setChoosing(false)}
          extra={
            agent && (
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="w-24 shrink-0 font-semibold text-w-text2">Its logins</span>
                <LoginPicker profiles={profiles} value={login} busy={granting} onPick={onLogin} />
              </div>
            )
          }
        />
      </Reveal>
      <div className="min-h-0 flex-1">
        {agent ? (
          <BrowserTile key={agent.id} agentId={agent.id} questId={null} name={agent.name} hidden={!visible} />
        ) : (
          <EmptyStage className="h-full">
            <EmptyState size="lg" icon={UsersThree} title="Pick an agent to watch" description="Its browser shows here while it works, and you can take control when it needs you." />
          </EmptyStage>
        )}
      </div>
    </>
  );
}

export function webTabTitle(url: string): string | null {
  try {
    const host = new URL(url).hostname.replace(/^www\./, "");
    return host || null;
  } catch {
    return null;
  }
}

export function WebTab({ slot, visible, startUrl = null, onStartConsumed, onTitle, onUrl }: { slot: number; visible: boolean; startUrl?: string | null; onStartConsumed?: () => void; onTitle?: (title: string) => void; onUrl?: (url: string) => void }) {
  const [profiles, setProfiles] = useState<string[]>(() => (typeof window === "undefined" ? [DEFAULT_PROFILE] : loadProfiles(read(PROFILES_KEY))));
  const [profile, setProfile] = useState(() => (typeof window === "undefined" ? DEFAULT_PROFILE : read(PROFILE_KEY) ?? DEFAULT_PROFILE));
  const titled = useRef(onTitle);
  titled.current = onTitle;
  const urlChanged = useRef(onUrl);
  urlChanged.current = onUrl;
  useEffect(() => {
    if (startUrl) urlChanged.current?.(startUrl);
  }, [startUrl]);
  useEffect(() => {
    const onPage = (e: Event) => {
      const page = (e as CustomEvent<BrowserPage>).detail;
      if (!page?.url || (page.pane ?? 0) !== slot) return;
      urlChanged.current?.(page.url);
      if (page.loading) return;
      const title = webTabTitle(page.url);
      if (title) titled.current?.(title);
    };
    window.addEventListener(BROWSER_EVENT, onPage);
    return () => window.removeEventListener(BROWSER_EVENT, onPage);
  }, [slot]);
  const newProfile = (name: string): string | null => {
    const clean = name.trim();
    if (!clean || clean.length > 40) return null;
    const next = profiles.includes(clean) ? profiles : [...profiles, clean];
    setProfiles(next);
    write(PROFILES_KEY, saveProfiles(next));
    return clean;
  };
  return (
    <section aria-label="Browser tab" className="flex min-h-0 min-w-0 flex-1 flex-col bg-w-paper">
      <WebPane
        pane={{ slot, kind: "web", profile }}
        profiles={profiles}
        agents={[]}
        grants={{}}
        onGrant={async () => false}
        removable={false}
        active={false}
        trailing={null}
        onChange={(next) => {
          if (next.kind !== "web") return;
          write(PROFILE_KEY, next.profile);
          setProfile(next.profile);
        }}
        onRemove={() => {}}
        onNewProfile={newProfile}
        profile={profile}
        visible={visible}
        startUrl={startUrl}
        onStartConsumed={onStartConsumed}
      />
    </section>
  );
}
