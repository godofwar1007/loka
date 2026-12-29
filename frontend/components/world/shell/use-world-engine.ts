"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { guardedDetailLoader, revealExactMap, type ExactMapDestination } from "@/lib/exact-world-navigation";
import type { RegionDetail } from "@/lib/loka";
import { navigationDetails } from "@/lib/navigation-details";
import { pinClippedScroll } from "@/lib/scroll";
import type { Team } from "@/lib/teams";
import { pollWhileVisible } from "@/lib/visible-poll";
import { residentFor, worldApi, type RunnerView, type WorldAgent, type WorldEvent, type WorldItem } from "@/lib/world";
import { dedupeAgentJobs } from "@/lib/world-jobs";
import { campusRoom, classDoor, hallRoom, skillSlug, type CampusData } from "../campus";
import { districtOf, districtRegion } from "../districts";
import { LokaEngine, type Target, type TimeOfDay } from "../engine";
import { atLeast, type Me, type Toast } from "../hud";
import { buildRoom } from "../interior";
import { LokaFailure, lokaApi, playerLookWith, saveVisited, useCosmetics } from "../loka-client";
import type { LokaSheet } from "../loka-ui";
import { civicRoom, houseRoom, parseOpens, type CivicContext, type CivicId, type PlaceAction, type PlaceRoom } from "../places";
import { notesName } from "../places-ui";
import { buildRegionWorld, lookOfNpc, mapItemOf } from "../regions";
import { buildRegionWorld as buildClassicRegionWorld } from "../regions-classic";
import { showNewArt } from "../sprites";
import type { MapItem } from "../types";
import { arrivalFor, buildWorld, HEARTH, type World } from "../world";
import { buildWorld as buildClassicWorld } from "../world-classic";
import { budgetPaused, jobKinds } from "./helpers";
import { WELCOMED_KEY, type NavigationRequest, type ShellBoot } from "./types";

const HANDOFF_MS = 200;

function reducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export interface WorldEngineDeps {
  loaded: boolean;
  restoreSettled: boolean;
  art: "classic" | "new";
  roster: string;
  mapKey: string;
  mainId: string | null;
  me: Me | null;
  meRef: RefObject<Me | null>;
  agents: WorldAgent[];
  agentsRef: RefObject<WorldAgent[]>;
  items: WorldItem[];
  itemsRef: RefObject<WorldItem[]>;
  regionId: string;
  setRegionId: React.Dispatch<React.SetStateAction<string>>;
  regionRef: RefObject<string>;
  regionDetail: RegionDetail | null;
  setRegionDetail: React.Dispatch<React.SetStateAction<RegionDetail | null>>;
  regionDetailRef: RefObject<RegionDetail | null>;
  setVisited: React.Dispatch<React.SetStateAction<string[]>>;
  runners: RunnerView[];
  notesUnread: number;
  chatUnread: number;
  totalUnread: number;
  sightingAt: number;
  budgetAlarmAt: number;
  worldTeams: Team[];
  myAgents: WorldAgent[];
  canWrite: boolean;
  agentAccess: (agent: WorldAgent) => { read: boolean; use: boolean; manage: boolean };
  documentVisible: boolean;
  overlay: boolean;
  menu: boolean;
  benchOver: unknown;
  loka: LokaSheet | null;
  lokaRef: RefObject<LokaSheet | null>;
  linkedMap: { destination: ExactMapDestination; request: number } | null;
  setLinkedMap: React.Dispatch<React.SetStateAction<{ destination: ExactMapDestination; request: number } | null>>;
  worldLinkRequest: RefObject<number>;
  linkedTravelPending: RefObject<number | null>;
  traveling: RefObject<boolean>;
  travelRun: RefObject<number>;
  navigationRequest: { current: (request: number) => boolean };
  clearWorldLink: () => void;
  onOpenNpc: (item: WorldItem, navigation: NavigationRequest) => void;
  pushToast: (toast: Toast) => void;
  windowOpenRef: RefObject<boolean>;
}

export function useWorldEngine(deps: WorldEngineDeps) {
  const {
    loaded,
    restoreSettled,
    art,
    roster,
    mapKey,
    mainId,
    me,
    meRef,
    agents,
    agentsRef,
    items,
    itemsRef,
    regionId,
    setRegionId,
    regionRef,
    regionDetail,
    setRegionDetail,
    regionDetailRef,
    setVisited,
    runners,
    notesUnread,
    chatUnread,
    totalUnread,
    sightingAt,
    budgetAlarmAt,
    worldTeams,
    myAgents,
    canWrite,
    agentAccess,
    documentVisible,
    overlay,
    menu,
    benchOver,
    loka,
    lokaRef,
    linkedMap,
    setLinkedMap,
    worldLinkRequest,
    linkedTravelPending,
    traveling,
    travelRun,
    navigationRequest,
    clearWorldLink,
    onOpenNpc,
    pushToast,
    windowOpenRef,
  } = deps;

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = rootRef.current;
    return root ? pinClippedScroll(root) : undefined;
  }, []);
  const engineRef = useRef<LokaEngine | null>(null);
  const [started, setStarted] = useState(false);
  const [entered, setEntered] = useState(false);
  const inside = started || entered;
  const startedRef = useRef(false);
  startedRef.current = started;

  const [immersive, setImmersive] = useState(false);
  const [townHandoff, setTownHandoff] = useState<"enter" | "leave" | null>(null);
  const handoffTimer = useRef(0);
  useEffect(() => () => window.clearTimeout(handoffTimer.current), []);

  const [focus, setFocus] = useState<Target | null>(null);
  const [touch, setTouch] = useState(false);
  const [scene, setScene] = useState<{ placeId: string; title: string; room?: string; at?: { x: number; y: number } } | null>(null);
  const [campusCards, setCampusCards] = useState<Pick<CampusData, "cards" | "adventures">>({ cards: [], adventures: [] });
  const campusRef = useRef<CampusData>({ cards: [], adventures: [], mentors: [] });
  const exitRef = useRef<(to: string) => void>(() => {});
  const [kits, setKits] = useState<Record<string, { skills: { id: string; name: string }[]; servers: { id: string; name: string; enabled: boolean }[]; notes: boolean }>>({});
  const [engineGen, setEngineGen] = useState(0);
  const engineReady = engineGen > 0;
  const [onboardingDone, setOnboardingDone] = useState(false);
  const [onboardingRevealing, setOnboardingRevealing] = useState(false);
  const [onboardingStageIn, setOnboardingStageIn] = useState(false);
  const onboardingFinishing = useRef(false);
  const onboardingSyncRef = useRef<Promise<[WorldAgent[] | null | undefined, unknown]> | null>(null);
  const onboardingActive = !started && (Boolean(me?.onboarding) || onboardingRevealing) && atLeast(me, "write") && !onboardingDone;
  const onboardingFull = onboardingActive && !onboardingRevealing;
  const onboardingStageHidden = onboardingActive && !onboardingStageIn;
  const [shellBoot, setShellBoot] = useState<ShellBoot>("out");
  const [splashGone, setSplashGone] = useState(false);

  const roomActions = useRef<Record<string, PlaceAction>>({});
  const sceneRoomRef = useRef<PlaceRoom | null>(null);
  const interactRef = useRef<(t: Target) => void>(() => {});
  const open = useCallback((t: Target) => interactRef.current(t), []);
  const onLeave = useCallback(() => {
    setScene(null);
    roomActions.current = {};
    sceneRoomRef.current = null;
    canvasRef.current?.focus();
  }, []);

  const cameFrom = useRef<string>(HEARTH);
  const [travelSettled, setTravelSettled] = useState(0);
  const handoff = useRef<{ region: string; pos: { x: number; y: number } } | null>(null);
  const ambientRef = useRef<World["ambientTime"]>(null);
  const [cosmetics] = useCosmetics(me?.id ?? null);
  const playerLookKey = cosmetics.gear.join(",");
  const decorKey = cosmetics.decor.join(",");
  const [offer, setOffer] = useState<{ id: string; challengeId: string; title: string; minutes: number } | null>(null);
  const offerRef = useRef(offer);
  offerRef.current = offer;

  const travelDetailLoader = useRef(guardedDetailLoader()).current;
  const regionKey = regionDetail
    ? `${regionDetail.region.id}:${regionDetail.region.updated_at}:${regionDetail.items.map((i) => `${i.id}:${i.updated_at}`).join(",")}`
    : "";

  const timeFor = (t: TimeOfDay): TimeOfDay => {
    const a = ambientRef.current;
    if (t !== "clock" || !a) return t;
    return a === "day" ? "day" : a === "night" ? "night" : "dusk";
  };
  const timeForRef = useRef(timeFor);
  timeForRef.current = timeFor;

  const teamGroupsRef = useRef<string[][]>([]);
  useEffect(() => {
    teamGroupsRef.current = worldTeams.map((t) => t.members.filter((m) => m.member_kind === "agent").map((m) => m.member_id));
    engineRef.current?.setTeams(teamGroupsRef.current);
  }, [worldTeams]);

  const travel = useCallback(
    async (to: string, label?: string, destination?: ExactMapDestination) => {
      const linked = destination !== undefined;
      if (!linked) clearWorldLink();
      if (traveling.current) {
        if (linked) linkedTravelPending.current = worldLinkRequest.current;
        return;
      }
      if (to === regionRef.current) return;
      const linkRequest = linked ? worldLinkRequest.current : null;
      if (linkedTravelPending.current === linkRequest) linkedTravelPending.current = null;
      const run = ++travelRun.current;
      const intent = travelDetailLoader.begin(() => run === travelRun.current && (linkRequest === null || linkRequest === worldLinkRequest.current));
      traveling.current = true;
      const settle = (invalidate = false) => {
        if (run !== travelRun.current) return;
        if (invalidate) travelRun.current += 1;
        traveling.current = false;
        if (linkedTravelPending.current !== worldLinkRequest.current) return;
        linkedTravelPending.current = null;
        setTravelSettled((value) => value + 1);
      };
      const release = window.setTimeout(() => {
        settle(true);
      }, 4000);
      try {
        const detail = to === HEARTH || districtOf(to) ? null : destination ? destination.region : await navigationDetails.region(intent, to);
        if (detail === undefined) {
          window.clearTimeout(release);
          settle();
          return;
        }
        if (run !== travelRun.current || (linkRequest !== null && linkRequest !== worldLinkRequest.current)) {
          window.clearTimeout(release);
          settle();
          return;
        }
        const go = () => {
          if (run !== travelRun.current || (linkRequest !== null && linkRequest !== worldLinkRequest.current)) {
            settle();
            return;
          }
          cameFrom.current = regionRef.current;
          setRegionDetail(detail);
          setRegionId(to);
          setVisited((v) => {
            if (to === HEARTH || v.includes(to)) return v;
            const next = [...v, to];
            saveVisited(meRef.current?.id ?? null, next, meRef.current?.org?.id ?? null);
            return next;
          });
        };
        const engine = engineRef.current;
        if (engine?.currentPlace()) engine.leaveRoom(true);
        if (engine) engine.travelOut(go);
        else go();
      } catch (err) {
        window.clearTimeout(release);
        if (run !== travelRun.current) return;
        settle();
        if (linkRequest !== null && linkRequest !== worldLinkRequest.current) return;
        const text = err instanceof LokaFailure && err.status === 404 ? `${label ?? "Region"} unavailable` : `Couldn't reach ${label ?? "region"}`;
        if (linked) clearWorldLink();
        pushToast({ id: Date.now(), text, kind: "travel" });
      }
    },
    [clearWorldLink, travelDetailLoader, pushToast],
  );
  const travelRef = useRef(travel);
  travelRef.current = travel;

  const townHidden = (menu && !onboardingStageHidden) || Boolean(benchOver) || !documentVisible;
  const townHiddenRef = useRef(townHidden);
  townHiddenRef.current = townHidden;
  const [townRevealed, setTownRevealed] = useState(false);
  const beginPending = useRef(false);

  useEffect(() => {
    if (restoreSettled && !townHidden && !townRevealed) setTownRevealed(true);
  }, [restoreSettled, townHidden, townRevealed]);

  useEffect(() => {
    if ((townRevealed && !engineReady) || !restoreSettled || !splashGone || onboardingFull) return;
    setShellBoot((phase) => (phase === "out" ? "in" : phase));
    const id = window.setTimeout(() => setShellBoot("done"), 1100);
    return () => window.clearTimeout(id);
  }, [engineReady, townRevealed, restoreSettled, splashGone, onboardingFull]);

  useEffect(() => {
    showNewArt(art === "new");
  }, [art]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !loaded || !townRevealed) return;
    const district = districtOf(regionId);
    const inRegion = regionId !== HEARTH && !district;
    const detail = regionDetailRef.current;
    if (inRegion && detail?.region.id !== regionId) return;
    const list = agentsRef.current;
    const isTouch = window.matchMedia("(pointer: coarse)").matches;
    const isReduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    setTouch(isTouch);
    const guide = list.find((a) => a.id === mainId);
    const residents = list.filter((a) => a.id !== mainId).map((a) => residentFor(a));
    showNewArt(art === "new");
    const regionWorld = art === "new" ? buildRegionWorld : buildClassicRegionWorld;
    const homeWorld = art === "new" ? buildWorld : buildClassicWorld;
    const world: World = district
      ? regionWorld(districtRegion(district), [], cameFrom.current, { district, decor: decorKey ? decorKey.split(",") : [] })
      : inRegion && detail
        ? regionWorld(detail.region, detail.items.map((i) => mapItemOf(i, list)).filter((m): m is MapItem => m !== null), cameFrom.current)
        : homeWorld(guide ? residentFor(guide, true) : null, residents, itemsRef.current.map((i) => mapItemOf(i, list)).filter((m): m is MapItem => m !== null));
    const previous = engineRef.current;
    const prior = handoff.current;
    const sameRegion = prior?.region === world.region;
    const pos = sameRegion && startedRef.current ? prior.pos : null;
    previous?.destroy();
    ambientRef.current = world.ambientTime;
    const engine = new LokaEngine(canvas, world, {
      fadeIn: Boolean(prior) && !sameRegion,
      hidden: townHiddenRef.current,
      playerLook: playerLookWith(playerLookKey ? playerLookKey.split(",") : []),
      fontFamily: getComputedStyle(canvas).fontFamily || "monospace",
      reducedMotion: isReduced,
      touch: isTouch,
      onFocus: setFocus,
      onInteract: open,
      onStart: () => {
        setStarted(true);
        setImmersive(true);
      },
      onLeave,
      onExit: (to) => exitRef.current(to),
    });
    const roomPos = previous?.roomPosition() ?? null;
    if (pos) {
      engine.placePlayer(pos);
      engine.begin();
    } else if (prior && startedRef.current) {
      const arrival = arrivalFor(world, cameFrom.current);
      if (arrival) engine.placePlayer(arrival, arrival.dir);
      else engine.placePlayer(world.gate);
      engine.begin();
    }
    traveling.current = false;
    const insideRoom = previous?.currentPlace() ?? null;
    if (insideRoom && sceneRoomRef.current && engine.placeOf(insideRoom)) engine.enterRoom(buildRoom(sceneRoomRef.current.spec), insideRoom, { instant: true, at: roomPos ?? undefined });
    else if (insideRoom) onLeave();
    for (const a of list) {
      engine.setAgentState(a.id, a.status, a.status_detail);
      engine.setAgentJobs(a.id, jobKinds(a), true);
    }
    engine.setBudgetPaused(list.some(budgetPaused));
    engine.setTeams(teamGroupsRef.current);
    engine.setTime(timeForRef.current("clock"));
    engineRef.current = engine;
    if (beginPending.current) {
      beginPending.current = false;
      engine.begin();
    }
    setEngineGen((n) => n + 1);
    return () => {
      handoff.current = { region: world.region, pos: engine.playerPosition() };
      engine.destroy();
      if (engineRef.current === engine) engineRef.current = null;
    };
  }, [loaded, townRevealed, art, roster, mapKey, open, onLeave, mainId, regionId, regionKey, decorKey]);

  useEffect(() => {
    if (!linkedMap || linkedMap.request !== worldLinkRequest.current) return;
    const engine = engineRef.current;
    revealExactMap(
      linkedMap.destination,
      regionId,
      engine,
      (destination) => {
        void travel(destination.regionId, destination.label, destination);
      },
      (place) => {
        if (!engine) return;
        setLinkedMap(null);
        if (place?.kind === "npc") {
          const navigation = { request: linkedMap.request, current: () => navigationRequest.current(linkedMap.request) };
          onOpenNpc(place, navigation);
        } else if (place && parseOpens(place.data.opens)) engine.walkTo({ kind: "place", id: `item:${place.id}` });
        else if (place && !engine.walkToPlacement(place.id)) pushToast({ id: Date.now(), text: "No space on the map" });
        canvasRef.current?.focus();
      },
    );
  }, [linkedMap, navigationRequest, regionId, engineGen, travel, travelSettled, onOpenNpc, pushToast]);

  useEffect(() => {
    engineRef.current?.setPlayerLook(playerLookWith(playerLookKey ? playerLookKey.split(",") : []));
  }, [playerLookKey, engineGen]);

  useEffect(() => {
    engineRef.current?.setPaused(overlay || onboardingActive);
  }, [overlay, onboardingActive, engineGen]);

  useEffect(() => {
    engineRef.current?.setHidden(townHidden);
  }, [townHidden, engineGen]);

  useEffect(() => {
    const refreshTime = () => engineRef.current?.setTime(timeForRef.current("clock"));
    refreshTime();
    return pollWhileVisible(refreshTime, 60_000);
  }, []);

  useEffect(() => {
    const engine = engineRef.current;
    if (!engine) return;
    for (const a of agents) engine.setAgentJobs(a.id, jobKinds(a));
    engine.setBudgetPaused(agents.some(budgetPaused));
  }, [agents]);

  const devices = useMemo(
    () =>
      runners.map((r) => ({
        id: r.id,
        name: r.name,
        state: (r.status !== "online" ? "offline" : agents.some((a) => a.runner_id === r.id && a.jobs?.length) ? "busy" : "online") as "busy" | "online" | "offline",
      })),
    [runners, agents],
  );
  const activeTimers = items.filter((i) => i.kind === "timer" && i.status === "active" && i.owner_user_id === me?.id);
  const nextTimer = activeTimers.reduce<{ label: string; at: number } | null>((best, i) => {
    const at = i.fires_at ? Date.parse(i.fires_at) : NaN;
    return Number.isFinite(at) && (!best || at < best.at) ? { label: i.name, at } : best;
  }, null);
  const runCount = agents.reduce((n, a) => n + dedupeAgentJobs(a.jobs).length, 0);
  const reading = agents.some((a) => a.jobs?.some((j) => j.kind === "review"));
  const signsKey = JSON.stringify([nextTimer, totalUnread, runCount, devices, sightingAt, reading]);
  useEffect(() => {
    engineRef.current?.setSigns({ nextTimer, unread: totalUnread, runs: runCount, devices, sightingAt, reading });
  }, [signsKey, engineGen]);

  const civicCtx: CivicContext = {
    agents: myAgents.map((a) => ({ id: a.id, name: a.name })),
    devices,
    unread: notesUnread,
    chatUnread,
    timers: activeTimers.length,
    budgetAlarm: agents.some(budgetPaused) || Date.now() - budgetAlarmAt < 600_000,
    runs: runCount,
  };

  const roomForImpl = useRef<(placeId: string) => PlaceRoom | null>(() => null);
  roomForImpl.current = (placeId: string): PlaceRoom | null => {
    const place = engineRef.current?.placeOf(placeId);
    if (!place) return null;
    if (place.kind === "civic") return civicRoom(place.ref as CivicId, civicCtx);
    if (place.kind === "campus") return campusRoom(scene?.placeId === placeId ? scene.room : undefined, campusRef.current);
    if (place.kind !== "house") return null;
    const agent = agents.find((a) => a.id === place.ref);
    if (!agent) return null;
    const kit = kits[agent.id];
    return houseRoom({
      agentId: agent.id,
      name: agent.name,
      skills: kit?.skills ?? [],
      servers: kit?.servers ?? [],
      hasNotes: kit?.notes ?? false,
      workshops: canWrite && agentAccess(agent).use,
      busy: Boolean(agent.jobs?.length),
    });
  };
  const roomFor = useCallback((placeId: string) => roomForImpl.current(placeId), []);
  const mentors = useMemo(
    () =>
      [...items, ...(regionDetail?.items ?? [])]
        .filter((i) => i.kind === "npc" && (typeof i.data.skill === "string" || typeof i.data.classroom === "string"))
        .map((i) => ({ id: i.id, name: i.name, skill: skillSlug(String(i.data.classroom ?? i.data.skill)), look: lookOfNpc(i, agents) })),
    [items, regionDetail, agents],
  );
  campusRef.current = { ...campusCards, mentors };
  const inCampus = scene?.placeId === "campus";
  const loadCampus = useCallback(() => {
    void Promise.all([lokaApi.challenges(), lokaApi.adventures()])
      .then(([cards, adventures]) => setCampusCards({ cards, adventures }))
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (!inCampus) return;
    loadCampus();
    const on = (e: Event) => {
      const type = (e as CustomEvent<WorldEvent>).detail.type;
      if (type.startsWith("challenge.") || type.startsWith("adventure.")) loadCampus();
    };
    window.addEventListener("world-event", on);
    return () => window.removeEventListener("world-event", on);
  }, [inCampus, loadCampus, loka]);

  exitRef.current = (to: string) => {
    setScene((s) => {
      if (!s) return s;
      const from = s.room?.startsWith("class:") ? s.room.slice(6) : null;
      const door = from && to === "hall" ? buildRoom(hallRoom(campusRef.current).spec).things.find((th) => th.id === classDoor(from)) : null;
      return { ...s, room: to, at: door ? { x: door.x, y: door.y + 4 } : undefined };
    });
  };

  const sceneRoom = useMemo(() => (scene ? roomForImpl.current(scene.placeId) : null), [scene, agents, kits, canWrite, agentAccess, engineGen, signsKey, campusCards, mentors]);
  sceneRoomRef.current = sceneRoom;
  const sceneKey = sceneRoom ? JSON.stringify(sceneRoom.spec) : "";
  useEffect(() => {
    const room = sceneRoomRef.current;
    const engine = engineRef.current;
    if (!room || !scene || !engine) return;
    roomActions.current = room.actions;
    engine.enterRoom(buildRoom(room.spec), scene.placeId, { at: scene.at });
  }, [sceneKey, scene, engineGen]);

  const loadKit = (agent: WorldAgent) => {
    void worldApi
      .kit(agent.id)
      .then((k) =>
        setKits((prev) => ({
          ...prev,
          [agent.id]: {
            skills: k.skills.filter((x) => x.name !== notesName(agent)).map((x) => ({ id: x.id, name: x.name })),
            servers: k.mcp_servers.map((m) => ({ id: m.id, name: m.name, enabled: m.enabled })),
            notes: k.skills.some((x) => x.name === notesName(agent)),
          },
        })),
      )
      .catch(() => {});
  };

  const showOffer = useCallback((next: { id: string; challengeId: string; title: string; minutes: number }) => {
    if (lokaRef.current?.kind === "academy") return;
    setOffer(next);
    const main = meRef.current?.main_agent_id;
    if (main && regionRef.current === HEARTH) engineRef.current?.approach(main, "Puzzle while you wait?");
  }, []);
  const dismissOffer = useCallback(() => {
    setOffer(null);
    const main = meRef.current?.main_agent_id;
    if (main) engineRef.current?.hush(main);
  }, []);

  const welcomed = useCallback(() => {
    try {
      window.localStorage.setItem(WELCOMED_KEY, "1");
    } catch {}
  }, []);
  const begin = useCallback(() => {
    welcomed();
    setImmersive(true);
    setTownRevealed(true);
    window.clearTimeout(handoffTimer.current);
    const go = () => {
      setTownHandoff(null);
      if (engineRef.current) engineRef.current.begin();
      else beginPending.current = true;
      canvasRef.current?.focus();
    };
    if (!windowOpenRef.current || reducedMotion()) return go();
    setTownHandoff("enter");
    handoffTimer.current = window.setTimeout(go, HANDOFF_MS);
  }, [welcomed, windowOpenRef]);
  const enterLoka = useCallback((then?: () => void) => {
    welcomed();
    setEntered(true);
    then?.();
  }, [welcomed]);
  const stopExploring = useCallback(() => {
    window.clearTimeout(handoffTimer.current);
    engineRef.current?.rest();
    const stop = () => {
      setImmersive(false);
      setStarted(false);
    };
    if (!startedRef.current || windowOpenRef.current || reducedMotion()) {
      setTownHandoff(null);
      return stop();
    }
    setTownHandoff("leave");
    handoffTimer.current = window.setTimeout(() => {
      stop();
      handoffTimer.current = window.setTimeout(() => setTownHandoff(null), HANDOFF_MS);
    }, HANDOFF_MS);
  }, [windowOpenRef]);

  const focusAgent = useMemo(() => (focus?.kind === "resident" ? agents.find((a) => a.id === focus.id) ?? null : null), [focus, agents]);

  return useMemo(
    () => ({
      canvasRef,
      rootRef,
      engineRef,
      myAgents,
      started,
      setStarted,
      entered,
      setEntered,
      inside,
      immersive,
      setImmersive,
      townHandoff,
      focus,
      focusAgent,
      setFocus,
      touch,
      scene,
      sceneRoom,
      setScene,
      engineGen,
      engineReady,
      townMounted: townRevealed,
      onboardingDone,
      setOnboardingDone,
      onboardingRevealing,
      setOnboardingRevealing,
      onboardingStageHidden,
      setOnboardingStageIn,
      onboardingFinishing,
      onboardingSyncRef,
      onboardingActive,
      onboardingFull,
      shellBoot,
      splashGone,
      setSplashGone,
      roomActions,
      interactRef,
      offer,
      offerRef,
      showOffer,
      dismissOffer,
      travel,
      travelRef,
      roomFor,
      loadKit,
      begin,
      enterLoka,
      stopExploring,
    }),
    [
      myAgents,
      started,
      entered,
      inside,
      immersive,
      townHandoff,
      focus,
      focusAgent,
      touch,
      scene,
      sceneRoom,
      engineGen,
      engineReady,
      townRevealed,
      onboardingDone,
      onboardingRevealing,
      onboardingStageHidden,
      onboardingActive,
      onboardingFull,
      shellBoot,
      splashGone,
      offer,
      showOffer,
      dismissOffer,
      travel,
      roomFor,
      loadKit,
      begin,
      enterLoka,
      stopExploring,
    ],
  );
}

export type WorldEngine = ReturnType<typeof useWorldEngine>;
