"use client";

import { useQueryClient } from "@tanstack/react-query";
import { qk } from "@/lib/query-keys";
import { worldScopeTag } from "@/lib/world-cache-guard";
import {
  channelsQueryOptions,
  flushWorldScopeCaches,
  getWorldScopeTag,
  initWorldScope,
  setWorldViewer,
  syncAgentsIntoQueryCache,
  worldCacheGuard,
} from "@/lib/world-queries";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createAgentProgressStore } from "@/lib/agent-chat";
import { ME_AVATAR_EVENT, rememberAvatars } from "@/lib/avatars";
import { guardedDetailLoader } from "@/lib/exact-world-navigation";
import type { Progress, Region, RegionDetail } from "@/lib/loka";
import { navigationDetails } from "@/lib/navigation-details";
import {
  applyInputResolvedToNotifications,
  applyNotificationsSync,
  applyNotificationsSyncToChannels,
  isOwnNotificationsSync,
  unifiedChatUnread,
} from "@/lib/notifications-sync";
import { reachableSideChannels } from "@/lib/side-target";
import { REPORTS_STALE } from "@/lib/reports";
import { TEAMS_CHANGED, TeamRequestError, useTeams, type Team } from "@/lib/teams";
import { pollWhileVisible } from "@/lib/visible-poll";
import { worldApi, tradeFor, type ChannelSummary, type Notifications, type RunnerView, type WorldAgent, type WorldEvent, type WorldItem } from "@/lib/world";
import {
  canCommitAgentRead,
  hasUnmatchedJobPatch,
  mergeLiveAgentSnapshot,
  nextWorldScopeIdentity,
  worldStartupScope,
  type WorldScopeIdentity,
  type WorldStartupSnapshot,
} from "@/lib/world-startup";
import { EMPTY_STORE, layoutKey as workspaceLayoutKey, readStore, remember, type WorkspaceLayout, type WorkspaceStore } from "@/lib/workspace-layout";
import { atLeast, type BeforeBigWork, type Me, type Toast } from "../hud";
import { lokaApi, readVisited, useSharedProgress, useWorldEvent } from "../loka-client";
import { playSound, unlockSounds } from "../sounds";
import { chooseNewArt, newArtOn, retryDelay } from "../sprites";
import { useSpeechStatus } from "../voice-ui";
import { HEARTH } from "../world";
import { keepSameById, notificationSound } from "./helpers";
import { ITEMS_REFRESH_MS, type WorldAgentRead, type WorldLoadEntry } from "./types";

export function useWorldData({
  initialMe,
  initialWorld,
}: {
  initialMe: Me | null;
  initialWorld?: Promise<WorldStartupSnapshot | null>;
}) {
  const [allAgents, setAgents] = useState<WorldAgent[]>([]);
  const agents = useMemo(() => allAgents.filter((a) => !a.archived_at), [allAgents]);
  const archivedAgents = useMemo(() => allAgents.filter((a) => a.archived_at), [allAgents]);
  const [loaded, setLoaded] = useState(false);
  const [rosterIdentity, setRosterIdentity] = useState<WorldScopeIdentity | null>(null);
  const roster = useMemo(
    () => agents.map((a) => `${a.id}:${a.name}:${JSON.stringify(a.look)}:${JSON.stringify(a.gear)}:${tradeFor(a)}`).sort().join("|"),
    [agents],
  );
  const agentsRef = useRef<WorldAgent[]>([]);
  agentsRef.current = agents;
  const allAgentsRef = useRef(allAgents);
  allAgentsRef.current = allAgents;

  const [controlPlane, setControlPlane] = useState<"connecting" | "online" | "offline">("connecting");
  const [feed, setFeed] = useState<{ id: number; text: string; count: number }[]>([]);
  const [asides, setAsides] = useState<Set<string>>(new Set());
  const [notes, setNotes] = useState<Notifications>({ events: [], unread: 0 });
  const [progress] = useState(createAgentProgressStore);
  const [me, setMe] = useState<Me | null>(initialMe);
  const [bannerHeight, setBannerHeight] = useState(0);

  useEffect(() => {
    if (me) rememberAvatars([{ id: me.id, avatar: me.avatar ?? null }]);
  }, [me?.id, me?.avatar]);

  useEffect(() => {
    const onAvatar = (e: Event) => {
      const detail = (e as CustomEvent<{ id: string; avatar: string | null }>).detail;
      if (!detail) return;
      setMe((prev) => (prev && prev.id === detail.id ? { ...prev, avatar: detail.avatar } : prev));
    };
    window.addEventListener(ME_AVATAR_EVENT, onAvatar);
    return () => window.removeEventListener(ME_AVATAR_EVENT, onAvatar);
  }, []);

  const queryClient = useQueryClient();
  const activeScope = worldStartupScope(me);
  const meRef = useRef<Me | null>(null);
  meRef.current = me;
  const scopeIdentityRef = useRef<WorldScopeIdentity>({ scope: activeScope, generation: 0 });
  scopeIdentityRef.current = nextWorldScopeIdentity(scopeIdentityRef.current, activeScope);
  const scopeIdentity = scopeIdentityRef.current;
  const accessScope = activeScope ? `${activeScope}:${me?.role ?? ""}` : null;
  const currentScopeTag = worldScopeTag(accessScope, scopeIdentity.generation);
  const mountedScopeRef = useRef<string | null>(null);
  setWorldViewer(me ? { id: me.id, role: me.role } : null);
  if (mountedScopeRef.current === null) {
    initWorldScope(accessScope, scopeIdentity.generation);
  }
  useEffect(() => {
    setWorldViewer(me ? { id: me.id, role: me.role } : null);
  }, [me]);

  useEffect(() => {
    if (!loaded && allAgents.length === 0) return;
    syncAgentsIntoQueryCache(queryClient, getWorldScopeTag(), allAgents);
  }, [queryClient, loaded, allAgents, currentScopeTag]);
  const wantsNewArt = !!me?.new_art;
  const [art, setArt] = useState<"classic" | "new">(() => (wantsNewArt && newArtOn() ? "new" : "classic"));
  const [artTries, setArtTries] = useState(0);
  useEffect(() => {
    let live = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    void chooseNewArt(wantsNewArt).then((on) => {
      if (!live) return;
      setArt(on ? "new" : "classic");
      if (on) setArtTries(0);
      else if (wantsNewArt) retry = setTimeout(() => setArtTries((n) => n + 1), retryDelay(artTries));
    });
    return () => {
      live = false;
      clearTimeout(retry);
    };
  }, [wantsNewArt, artTries]);

  const { teams: worldTeams, reload: reloadTeams } = useTeams(me ? me.id : null);
  const activeTeams = useRef(worldTeams);
  activeTeams.current = worldTeams;

  const [toasts, setToasts] = useState<Toast[]>([]);
  const openTargetsRef = useRef<Set<string>>(new Set());
  const pushToast = useCallback((toast: Toast) => {
    if (toast.target && openTargetsRef.current.has(toast.target)) return;
    setToasts((prev) => [...prev.filter((t) => !(t.target && t.target === toast.target && t.kind === toast.kind) && t.text !== toast.text).slice(-2), { ...toast, at: Date.now() }]);
  }, []);
  const dismissToasts = useCallback((gone: (toast: Toast) => boolean) => {
    setToasts((prev) => (prev.some(gone) ? prev.filter((t) => !gone(t)) : prev));
  }, []);
  const dismissToast = useCallback((id: number) => dismissToasts((t) => t.id === id), [dismissToasts]);

  const [voiceReplies, setVoiceReplies] = useState(true);
  const voiceRepliesRef = useRef(true);
  voiceRepliesRef.current = voiceReplies;
  const speechStatus = useSpeechStatus();
  useEffect(() => {
    try {
      setVoiceReplies(window.localStorage.getItem("world.voiceReplies") !== "off");
    } catch {}
  }, []);
  const toggleVoiceReplies = () => {
    setVoiceReplies((v) => {
      try {
        window.localStorage.setItem("world.voiceReplies", v ? "off" : "on");
      } catch {}
      return !v;
    });
  };

  useEffect(() => {
    if (initialMe) return;
    fetch("/api/world/me", { cache: "no-store" })
      .then((r) => (r.ok ? (r.json() as Promise<Me>) : null))
      .then(setMe)
      .catch(() => {});
  }, [initialMe]);

  const reloadMe = useCallback(async () => {
    const res = await fetch("/api/world/me", { cache: "no-store" });
    if (res.ok) setMe((await res.json()) as Me);
  }, []);
  const makeMain = useCallback(async (agentId: string) => {
    const res = await fetch("/api/world/me", {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ main_agent_id: agentId }),
    });
    if (!res.ok) throw new Error(`${res.status}`);
    setMe((await res.json()) as Me);
  }, []);
  const rename = useCallback(async (name: string) => {
    if (!name) return false;
    const res = await fetch("/api/world/me", {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name }),
    });
    if (!res.ok) return false;
    setMe((await res.json()) as Me);
    return true;
  }, []);
  const setNewArt = useCallback(async (on: boolean) => {
    const res = await fetch("/api/world/me", {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ new_art: on }),
    });
    if (!res.ok) return false;
    setMe((await res.json()) as Me);
    return true;
  }, []);
  const setBeforeBigWork = useCallback(async (value: BeforeBigWork) => {
    try {
      const res = await fetch("/api/world/me", {
        method: "PATCH",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ before_big_work: value }),
      });
      if (!res.ok) return false;
      const updated = (await res.json()) as Me;
      setMe((current) => (current?.id === updated.id ? { ...current, before_big_work: updated.before_big_work } : current));
      return true;
    } catch {
      return false;
    }
  }, []);
  const setStatus = useCallback(async (emoji: string, text: string) => {
    const res = await fetch("/api/world/me", {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ status: { emoji, text } }),
    });
    if (!res.ok) return false;
    setMe((await res.json()) as Me);
    return true;
  }, []);
  const dismissTeachMe = useCallback(() => {
    setMe((current) =>
      current
        ? {
            ...current,
            progress: {
              tried: current.progress?.tried ?? [],
              untried: current.progress?.untried ?? [],
              offers_seen: current.progress?.offers_seen ?? [],
              teach_me_dismissed: true,
            },
          }
        : current,
    );
    void worldApi.setTeachMeDismissed(true).catch(() => {});
  }, []);

  const [channelList, setChannelList] = useState<ChannelSummary[]>([]);
  const sideChannels = useMemo(() => reachableSideChannels(channelList), [channelList]);
  const channelUnread = useMemo(
    () => channelList.filter((c) => c.kind !== "room" && (c.member || c.kind === "dm")).reduce((n, c) => n + c.unread, 0),
    [channelList],
  );
  const loadChatUnread = useCallback(() => {
    const scopeTag = getWorldScopeTag();
    return queryClient
      .fetchQuery({ ...channelsQueryOptions(scopeTag), staleTime: 0 })
      .then((list) => {
        if (getWorldScopeTag() !== scopeTag) return;
        setChannelList(list);
      })
      .catch(() => {});
  }, [queryClient]);
  useEffect(() => {
    if (!channelList.length) return;
    queryClient.setQueryData<ChannelSummary[]>(qk.scoped(getWorldScopeTag()).channels(), channelList);
  }, [queryClient, channelList]);
  useEffect(() => {
    void loadChatUnread();
  }, [loadChatUnread]);
  const unreadTimer = useRef<number | null>(null);
  const scheduleChatUnread = useCallback(() => {
    if (unreadTimer.current !== null) return;
    unreadTimer.current = window.setTimeout(() => {
      unreadTimer.current = null;
      loadChatUnread();
    }, 800);
  }, [loadChatUnread]);

  const talkingToRef = useRef<string | null>(null);
  const notesSeen = useRef<number | null>(null);
  const notesAsked = useRef(0);
  useEffect(() => unlockSounds(), []);
  const loadNotes = useCallback(() => {
    const asked = ++notesAsked.current;
    worldApi
      .notifications()
      .then((n) => {
        if (asked !== notesAsked.current) return;
        const prev = notesSeen.current;
        notesSeen.current = Math.max(prev ?? 0, ...n.events.map((e) => e.seq));
        if (prev !== null) {
          const unread = n.unread_seqs ? new Set(n.unread_seqs) : null;
          const kinds = new Set(
            n.events
              .filter((e) => e.seq > prev && (!unread || unread.has(e.seq)) && Date.now() - Date.parse(e.created_at) < 300_000)
              .map((e) => notificationSound(e, talkingToRef.current)),
          );
          const kind = (["failed", "done", "notify"] as const).find((k) => kinds.has(k));
          if (kind) playSound(kind);
        }
        setNotes(n);
      })
      .catch(() => {});
  }, []);
  useEffect(() => {
    loadNotes();
    window.addEventListener("world:notes-stale", loadNotes);
    return () => window.removeEventListener("world:notes-stale", loadNotes);
  }, [loadNotes]);
  useEffect(() => {
    const onWorldEvent = (event: Event) => {
      const ev = (event as CustomEvent<WorldEvent>).detail;
      if (!ev) return;
      if (ev.type === "notifications.sync") {
        const viewerId = meRef.current?.id ?? null;
        if (!isOwnNotificationsSync(ev, viewerId)) return;
        setNotes((cur) => {
          const patched = applyNotificationsSync(cur, ev, viewerId);
          return patched.changed ? patched.next : cur;
        });
        if (ev.payload.scope === "channel") {
          setChannelList((cur) => applyNotificationsSyncToChannels(cur, ev, viewerId) ?? cur);
        }
        return;
      }
      if (ev.type === "message.input_updated" || ev.type === "messages.input_cleared") {
        setNotes((cur) => applyInputResolvedToNotifications(cur, ev));
      }
    };
    window.addEventListener("world-event", onWorldEvent);
    return () => window.removeEventListener("world-event", onWorldEvent);
  }, []);
  const { total: chatUnread } = useMemo(
    () => unifiedChatUnread(notes, channelUnread, allAgents),
    [notes, channelUnread, allAgents],
  );
  const titleUnread = notes.unread + channelUnread;
  const [items, setItems] = useState<WorldItem[]>([]);
  const [mapKey, setMapKey] = useState("");
  const itemsRef = useRef<WorldItem[]>([]);
  itemsRef.current = items;
  const loadItems = useCallback(async (expectedScope?: string | null, current?: () => boolean, prefetched?: Promise<WorldItem[] | null>) => {
    let list = prefetched ? await prefetched : await worldApi.items().catch(() => [] as WorldItem[]);
    if ((expectedScope !== undefined && worldStartupScope(meRef.current) !== expectedScope) || (current && !current())) return;
    if (list === null) list = await worldApi.items().catch(() => [] as WorldItem[]);
    if ((expectedScope !== undefined && worldStartupScope(meRef.current) !== expectedScope) || (current && !current())) return;
    setItems((cur) => keepSameById(cur, list));
    setMapKey(
      list
        .filter((i) => i.kind === "building" || i.kind === "decoration" || i.kind === "critter" || i.kind === "portal" || i.kind === "npc")
        .map((i) => `${i.id}:${i.name}:${JSON.stringify(i.data)}`)
        .join("|"),
    );
  }, []);
  const refreshItems = useCallback(() => {
    const identity = scopeIdentityRef.current;
    return loadItems(identity.scope, () => scopeIdentityRef.current === identity);
  }, [loadItems]);
  const itemsTimer = useRef<number | null>(null);
  const scheduleItems = useCallback(() => {
    if (itemsTimer.current !== null) return;
    const identity = scopeIdentityRef.current;
    itemsTimer.current = window.setTimeout(() => {
      itemsTimer.current = null;
      void loadItems(identity.scope, () => scopeIdentityRef.current === identity);
    }, ITEMS_REFRESH_MS);
  }, [loadItems]);

  const initialWorldRef = useRef(initialWorld);
  const loadInFlight = useRef<WorldLoadEntry | null>(null);
  const agentRefreshInFlight = useRef<WorldAgentRead | null>(null);
  const agentReadSeqRef = useRef(0);
  const latestAgentCommitSeqRef = useRef(0);
  const invalidateAgentReads = useCallback(() => {
    for (const pending of [loadInFlight.current, agentRefreshInFlight.current]) {
      if (pending?.identity === scopeIdentityRef.current) pending.invalidated = true;
    }
  }, []);
  const scheduleAgentsRef = useRef<() => void>(() => {});
  const load = useCallback(() => {
    const identity = scopeIdentityRef.current;
    const scope = identity.scope;
    const current = loadInFlight.current;
    if (current?.identity === identity && !current.invalidated) return current.request;
    const bootstrap = initialWorldRef.current;
    initialWorldRef.current = undefined;
    const seq = ++agentReadSeqRef.current;
    const entry: WorldLoadEntry = {
      identity,
      seq,
      request: Promise.resolve(null),
      patches: { status: new Map(), jobs: new Map() },
      invalidated: false,
    };
    const isCurrent = () => loadInFlight.current === entry && scopeIdentityRef.current === identity;
    const isFresh = () => isCurrent() && !entry.invalidated;
    const canCommitAgents = () => isCurrent() && canCommitAgentRead(entry, latestAgentCommitSeqRef.current);
    loadInFlight.current = entry;
    const request = (async () => {
      const snapshot = bootstrap ? await bootstrap : null;
      if (!isCurrent()) return null;
      const prefetched = snapshot?.scope === scope ? snapshot : null;
      const guardTicket = worldCacheGuard.beginRead("agents");
      const agentsRequest = (prefetched ? prefetched.agents : worldApi.agents())
        .then((list) => (list === null ? worldApi.agents() : list))
        .then((list) => {
          if (canCommitAgents()) {
            const merged = mergeLiveAgentSnapshot(list, entry.patches);
            const reconciled = worldCacheGuard.reconcileAgents(guardTicket, merged);
            if (!reconciled.commit) return list;
            latestAgentCommitSeqRef.current = entry.seq;
            setAgents((currentAgents) => keepSameById(currentAgents, reconciled.data));
            setRosterIdentity(identity);
            if (hasUnmatchedJobPatch(list, entry.patches) || reconciled.unmatchedJobPatch) {
              scheduleAgentsRef.current();
            }
          } else {
            worldCacheGuard.canCommit(guardTicket);
          }
          return list;
        })
        .catch((error) => {
          worldCacheGuard.canCommit(guardTicket);
          console.warn("world load failed", error);
          return null;
        });
      const [list] = await Promise.all([agentsRequest, loadItems(scope, isFresh, prefetched?.items)]);
      if (isCurrent()) setLoaded(true);
      return list;
    })();
    entry.request = request;
    void request.finally(() => {
      if (loadInFlight.current === entry) loadInFlight.current = null;
    });
    return request;
  }, [loadItems]);

  const snapshotQueued = useRef(false);
  const snapshotRefresh = useRef<Promise<WorldAgent[] | null> | null>(null);
  const refreshSnapshot = useCallback(() => {
    snapshotQueued.current = true;
    if (snapshotRefresh.current) return snapshotRefresh.current;
    const request = (async () => {
      let result: WorldAgent[] | null = null;
      while (snapshotQueued.current) {
        const pending = loadInFlight.current?.request;
        if (pending) await pending;
        snapshotQueued.current = false;
        result = await load();
      }
      return result;
    })();
    snapshotRefresh.current = request;
    void request.finally(() => {
      if (snapshotRefresh.current === request) snapshotRefresh.current = null;
    });
    return request;
  }, [load]);

  const storeAgent = useCallback((agent: WorldAgent) => {
    invalidateAgentReads();
    worldCacheGuard.invalidateResource("agents");
    latestAgentCommitSeqRef.current = ++agentReadSeqRef.current;
    setAgents((current) => {
      const found = current.some((item) => item.id === agent.id);
      return found ? current.map((item) => (item.id === agent.id ? agent : item)) : [...current, agent];
    });
  }, [invalidateAgentReads]);

  const refreshTimer = useRef<number | null>(null);
  const agentRefreshQueued = useRef(false);
  const agentRefreshRunning = useRef<Promise<void> | null>(null);
  const refreshAgents = useCallback(() => {
    if (refreshTimer.current !== null) return;
    refreshTimer.current = window.setTimeout(() => {
      refreshTimer.current = null;
      agentRefreshQueued.current = true;
      if (agentRefreshRunning.current) return;
      const running = (async () => {
        while (agentRefreshQueued.current) {
          agentRefreshQueued.current = false;
          const identity = scopeIdentityRef.current;
          const seq = ++agentReadSeqRef.current;
          const read: WorldAgentRead = { identity, seq, patches: { status: new Map(), jobs: new Map() }, invalidated: false };
          const guardTicket = worldCacheGuard.beginRead("agents");
          agentRefreshInFlight.current = read;
          await worldApi
            .agents()
            .then((list) => {
              if (agentRefreshInFlight.current !== read || scopeIdentityRef.current !== identity || !canCommitAgentRead(read, latestAgentCommitSeqRef.current)) {
                worldCacheGuard.canCommit(guardTicket);
                return;
              }
              const merged = mergeLiveAgentSnapshot(list, read.patches);
              const reconciled = worldCacheGuard.reconcileAgents(guardTicket, merged);
              if (!reconciled.commit) return;
              latestAgentCommitSeqRef.current = read.seq;
              setAgents((current) => keepSameById(current, reconciled.data));
              setRosterIdentity(identity);
              if (hasUnmatchedJobPatch(list, read.patches) || reconciled.unmatchedJobPatch) {
                agentRefreshQueued.current = true;
              }
            })
            .catch(() => {
              worldCacheGuard.canCommit(guardTicket);
            });
          if (agentRefreshInFlight.current === read) agentRefreshInFlight.current = null;
        }
      })();
      agentRefreshRunning.current = running;
      void running.finally(() => {
        if (agentRefreshRunning.current === running) agentRefreshRunning.current = null;
      });
    }, 400);
  }, []);
  scheduleAgentsRef.current = refreshAgents;

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (scopeIdentity.scope && rosterIdentity !== scopeIdentity) void load();
  }, [load, rosterIdentity, scopeIdentity]);

  const mainId = me?.main_agent_id ?? null;
  const [workspaceStore, setWorkspaceStore] = useState<WorkspaceStore>(EMPTY_STORE);
  const workspaceStoreRef = useRef(workspaceStore);
  workspaceStoreRef.current = workspaceStore;
  const workspaceKey = workspaceLayoutKey(me?.id ?? null, me?.org?.id ?? null);
  useEffect(() => {
    try {
      setWorkspaceStore(readStore(window.localStorage.getItem(workspaceKey)));
    } catch {
      setWorkspaceStore(EMPTY_STORE);
    }
  }, [workspaceKey]);
  const rememberWorkspace = useCallback(
    (canvas: string | null | undefined, change: Partial<WorkspaceLayout>) =>
      setWorkspaceStore((current) => {
        const next = remember(current, canvas, change, Date.now());
        if (next !== current) {
          try {
            window.localStorage.setItem(workspaceKey, JSON.stringify(next));
          } catch {}
        }
        return next;
      }),
    [workspaceKey],
  );
  const rememberWorkspaceRef = useRef(rememberWorkspace);
  rememberWorkspaceRef.current = rememberWorkspace;

  const [regionId, setRegionId] = useState<string>(HEARTH);
  const regionRef = useRef<string>(HEARTH);
  regionRef.current = regionId;
  const [regions, setRegions] = useState<Region[]>([]);
  const [regionDetail, setRegionDetail] = useState<RegionDetail | null>(null);
  const regionDetailRef = useRef<RegionDetail | null>(null);
  regionDetailRef.current = regionDetail;
  const [visited, setVisited] = useState<string[]>([]);
  const regionDetailLoader = useRef(guardedDetailLoader()).current;
  const loadRegions = useCallback(() => {
    void lokaApi.regions().then(setRegions).catch(() => {});
  }, []);
  useEffect(() => loadRegions(), [loadRegions]);
  useEffect(() => setVisited(readVisited(me?.id ?? null, me?.org?.id ?? null)), [me?.id, me?.org?.id]);
  const loadRegion = useCallback((id: string) => {
    if (id === HEARTH) return;
    const intent = regionDetailLoader.begin(() => regionRef.current === id);
    void navigationDetails
      .region(intent, id)
      .then((d) => {
        if (d && intent.current()) setRegionDetail(d);
      })
      .catch(() => {});
  }, [regionDetailLoader]);

  const [runners, setRunners] = useState<RunnerView[]>([]);
  const [sightingAt, setSightingAt] = useState(0);
  const [budgetAlarmAt, setBudgetAlarmAt] = useState(0);

  const canRead = atLeast(me, "read");
  const canWrite = atLeast(me, "write");
  const isAdmin = atLeast(me, "admin");

  useEffect(() => {
    if (!canWrite) return;
    let stopped = false;
    const loadRunners = () => {
      void worldApi.runners().then((list) => !stopped && setRunners(list)).catch(() => {});
    };
    loadRunners();
    const stop = pollWhileVisible(loadRunners, 60_000);
    window.addEventListener("world-reconnected", loadRunners);
    return () => {
      stopped = true;
      stop();
      window.removeEventListener("world-reconnected", loadRunners);
    };
  }, [canWrite]);

  useEffect(() => {
    if (!feed.length) return;
    const id = window.setTimeout(() => setFeed((prev) => prev.slice(1)), 9000);
    return () => window.clearTimeout(id);
  }, [feed]);

  useEffect(() => {
    const onDownloaded = (e: Event) => {
      const name = (e as CustomEvent<{ name?: string }>).detail?.name;
      const text = name ? `Saved ${name} to Downloads` : "Saved to Downloads";
      pushToast({ id: Date.now(), text, kind: "download" });
    };
    window.addEventListener("world:downloaded", onDownloaded);
    return () => window.removeEventListener("world:downloaded", onDownloaded);
  }, [pushToast]);

  const [record, setRecord] = useState<Progress | null>(null);
  const academyOn = useRef(false);
  academyOn.current = record?.academy_on === true;
  const refreshProgress = useCallback(() => {
    lokaApi.progress().then(setRecord).catch(() => {});
  }, []);
  useEffect(refreshProgress, [refreshProgress, me?.id]);
  useSharedProgress(setRecord);
  useWorldEvent(
    useCallback(
      (ev: WorldEvent) => {
        if (ev.type === "challenge.graded" || ev.type === "academy.unlocked") refreshProgress();
      },
      [refreshProgress],
    ),
  );

  const [focusedTeam, setFocusedTeam] = useState<{ team: Team; access: number } | null>(null);
  const focusedTeamRef = useRef(focusedTeam);
  focusedTeamRef.current = focusedTeam;
  const teamDetailLoader = useRef(guardedDetailLoader()).current;
  const teamAccess = useRef(0);
  const teamListTrusted = useRef(true);
  const rejectedTeam = useRef<{ id: string; denied: boolean } | null>(null);

  useEffect(() => {
    if (mountedScopeRef.current === null) {
      mountedScopeRef.current = currentScopeTag;
      initWorldScope(accessScope, scopeIdentity.generation);
      return;
    }
    if (mountedScopeRef.current === currentScopeTag) return;
    mountedScopeRef.current = currentScopeTag;
    flushWorldScopeCaches(queryClient, accessScope, scopeIdentity.generation);
    notesSeen.current = null;
    notesAsked.current += 1;
    invalidateAgentReads();
    setNotes({ events: [], unread: 0 });
    setAgents([]);
    setLoaded(false);
    setChannelList([]);
    setItems([]);
    setMapKey("");
    setFeed([]);
    setAsides(new Set());
    setToasts([]);
    setFocusedTeam(null);
    setRegionId(HEARTH);
    setRegionDetail(null);
    void load();
    void loadChatUnread();
    loadNotes();
    loadRegions();
    refreshProgress();
    window.dispatchEvent(new Event("world:todos-stale"));
    window.dispatchEvent(new CustomEvent(REPORTS_STALE, { detail: {} }));
  }, [queryClient, currentScopeTag, accessScope, scopeIdentity.generation, invalidateAgentReads, load, loadChatUnread, loadNotes, loadRegions, refreshProgress]);

  const syncTeamReauthorization = useCallback(
    (worldLinkRef: React.RefObject<{ kind: string; id: string } | null>, updateWorldLink: (kind: "team" | "list" | "place" | "region", id: string | null) => void) => {
      const reauthorize = (event: Event) => {
        if (event.type === "world-event" && !(event as CustomEvent<{ type?: string }>).detail?.type?.startsWith("team.")) return;
        const access = ++teamAccess.current;
        teamListTrusted.current = false;
        rejectedTeam.current = null;
        setFocusedTeam(null);
        const link = worldLinkRef.current;
        if (link?.kind !== "team") return;
        const intent = teamDetailLoader.begin(() => teamAccess.current === access && worldLinkRef.current?.kind === "team" && worldLinkRef.current.id === link.id);
        void navigationDetails.team(intent, link.id).then((team) => {
          if (team && intent.current() && worldLinkRef.current?.kind === "team" && worldLinkRef.current.id === team.id) setFocusedTeam({ team, access });
        }).catch((error) => {
          if (intent.current()) {
            rejectedTeam.current = { id: link.id, denied: error instanceof TeamRequestError && (error.status === 403 || error.status === 404) };
            reloadTeams();
          }
        });
      };
      window.addEventListener("world-event", reauthorize);
      window.addEventListener(TEAMS_CHANGED, reauthorize);
      window.addEventListener("world-reconnected", reauthorize);
      return () => {
        window.removeEventListener("world-event", reauthorize);
        window.removeEventListener(TEAMS_CHANGED, reauthorize);
        window.removeEventListener("world-reconnected", reauthorize);
      };
    },
    [reloadTeams, teamDetailLoader],
  );

  const assistant = useMemo(() => agents.find((a) => a.id === mainId) ?? null, [agents, mainId]);
  const myAgents = useMemo(() => agents.filter((a) => a.owner_user_id === me?.id).sort((a, b) => Number(b.id === mainId) - Number(a.id === mainId)), [agents, me?.id, mainId]);

  return useMemo(
    () => ({
      allAgents,
      setAgents,
      agents,
      archivedAgents,
      agentsRef,
      allAgentsRef,
      loaded,
      rosterIdentity,
      roster,
      controlPlane,
      setControlPlane,
      feed,
      setFeed,
      asides,
      setAsides,
      notes,
      setNotes,
      progress,
      me,
      setMe,
      meRef,
      bannerHeight,
      setBannerHeight,
      activeScope,
      scopeIdentity,
      scopeIdentityRef,
      art,
      worldTeams,
      reloadTeams,
      activeTeams,
      toasts,
      openTargetsRef,
      pushToast,
      dismissToasts,
      dismissToast,
      voiceReplies,
      voiceRepliesRef,
      speechStatus,
      toggleVoiceReplies,
      reloadMe,
      makeMain,
      rename,
      setNewArt,
      setBeforeBigWork,
      setStatus,
      dismissTeachMe,
      chatUnread,
      channelList,
      setChannelList,
      sideChannels,
      loadChatUnread,
      scheduleChatUnread,
      talkingToRef,
      loadNotes,
      titleUnread,
      items,
      mapKey,
      itemsRef,
      loadItems,
      refreshItems,
      scheduleItems,
      loadInFlight,
      agentRefreshInFlight,
      invalidateAgentReads,
      load,
      refreshSnapshot,
      storeAgent,
      refreshAgents,
      mainId,
      workspaceStore,
      workspaceStoreRef,
      rememberWorkspace,
      rememberWorkspaceRef,
      regionId,
      setRegionId,
      regionRef,
      regions,
      regionDetail,
      setRegionDetail,
      regionDetailRef,
      visited,
      setVisited,
      loadRegions,
      loadRegion,
      runners,
      sightingAt,
      setSightingAt,
      budgetAlarmAt,
      setBudgetAlarmAt,
      canRead,
      canWrite,
      isAdmin,
      record,
      academyOn,
      focusedTeam,
      setFocusedTeam,
      focusedTeamRef,
      teamAccess,
      teamListTrusted,
      rejectedTeam,
      syncTeamReauthorization,
      assistant,
      myAgents,
    }),
    [
      allAgents,
      agents,
      archivedAgents,
      loaded,
      rosterIdentity,
      roster,
      controlPlane,
      feed,
      asides,
      notes,
      progress,
      me,
      bannerHeight,
      activeScope,
      scopeIdentity,
      art,
      worldTeams,
      reloadTeams,
      activeTeams,
      toasts,
      pushToast,
      dismissToasts,
      dismissToast,
      voiceReplies,
      speechStatus,
      toggleVoiceReplies,
      reloadMe,
      makeMain,
      rename,
      setNewArt,
      setBeforeBigWork,
      setStatus,
      dismissTeachMe,
      chatUnread,
      channelList,
      sideChannels,
      loadChatUnread,
      scheduleChatUnread,
      loadNotes,
      titleUnread,
      items,
      mapKey,
      loadItems,
      refreshItems,
      scheduleItems,
      invalidateAgentReads,
      load,
      refreshSnapshot,
      storeAgent,
      refreshAgents,
      mainId,
      workspaceStore,
      rememberWorkspace,
      regionId,
      regions,
      regionDetail,
      visited,
      loadRegions,
      loadRegion,
      runners,
      sightingAt,
      budgetAlarmAt,
      canRead,
      canWrite,
      isAdmin,
      record,
      academyOn,
      focusedTeam,
      teamAccess,
      teamListTrusted,
      rejectedTeam,
      syncTeamReauthorization,
      assistant,
      myAgents,
    ],
  );
}

export type WorldData = ReturnType<typeof useWorldData>;
