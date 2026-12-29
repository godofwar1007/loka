"use client";

import { memo } from "react";
import { ArrowsIn, Bell, GearSix, House, MagnifyingGlass, MapPin, Microphone, Scroll, Storefront, X } from "@phosphor-icons/react";
import { AnimatePresence, motion } from "motion/react";
import { cn } from "@/lib/utils";
import { AppHeader, AppRail, PHONE_HIDE, TalkButton } from "../app-rail";
import { DesktopStatusButton } from "../desktop-devices";
import { areaName, districtOf } from "../districts";
import { BellButton, ProfileMenu, ProfileMenuBody } from "../hud";
import { Keycap } from "../keycap";
import { openWorldLink, WorldLinkButton } from "../message-links";
import { Minimap } from "../minimap";
import { AppTabBar, useMediaQuery } from "../mobile-shell";
import { BOTTOM_TOAST_MOTION, EASE_SMOOTH } from "../motion";
import { MusicDock } from "../music-ui";
import { LokaMark } from "../loka-mark";
import { BAR_CHIP, BAR_ICON, BTN_SECONDARY, HUD_GROUP, PIXEL } from "../styles";
import { TOAST_CARD, TOAST_INNER, TOAST_TILE } from "../toast-kit";
import { TopSearch } from "../top-search";
import { HelpMenu } from "../help-menu";
import { HEARTH } from "../world";
import { HUD_FADE } from "./types";
import { useWorldChromeSlice, useWorldDataSlice, useWorldEngineSlice, useWorldNavSlice } from "./world-shell-provider";

export const ShellChrome = memo(function ShellChrome() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const engine = useWorldEngineSlice();
  const { talkSlot, railSlots, railActive, homeFront, bare, chromeHidden } = useWorldChromeSlice();
  const { me, agents, canRead, canWrite, notes, controlPlane, record } = data;
  const mainAgent = me?.main_agent_id ? agents.find((a) => a.id === me.main_agent_id) ?? null : null;
  const helpMenu = (
    <HelpMenu
      agentName={canWrite ? mainAgent?.name ?? null : null}
      onAsk={canWrite && mainAgent ? () => nav.openAgent(mainAgent.id) : null}
      onShortcuts={() => nav.profileAction("shortcuts")}
    />
  );
  const wide = useMediaQuery("(min-width: 1024px)", true);
  const phone = useMediaQuery("(max-width: 767px)", false);
  const compact = canRead && !wide;
  const orgPill = (where: "header" | "rail" | "sheet") => (
    <span className="flex h-9 items-center gap-2 px-1 text-w-strong">
      <LokaMark className="h-6 w-6 shrink-0" />
      {where !== "rail" && <span className={cn(PIXEL, "text-w-lg leading-none")}>Loka</span>}
    </span>
  );

  const bellButton = <BellButton unread={notes.unread} open={nav.notesOpen} onClick={nav.openNotes} />;
  const profileMenu = <ProfileMenu me={me} progress={record} onAction={nav.profileAction} popAvatar={engine.onboardingRevealing} />;
  const marketplaceActive = nav.windowKey === "marketplace" || nav.marketplaceOpen || railActive === "M";
  const marketplaceButton = (className?: string) =>
    canRead ? (
      <button
        type="button"
        onClick={() => nav.openMarketplaceSurface()}
        aria-label="Marketplace"
        aria-current={marketplaceActive ? "page" : undefined}
        title="Marketplace"
        className={cn(BAR_ICON, marketplaceActive && "bg-w-aqua! hover:bg-w-aqua!", className)}
      >
        <Storefront size={17} weight="duotone" className="text-w-link" />
      </button>
    ) : null;
  const settingsButton = (className?: string) => (
    <button type="button" onClick={() => nav.profileAction("settings")} aria-label="Settings" title="Settings (Y)" className={cn(BAR_ICON, className)}>
      <GearSix size={17} weight="bold" className="text-w-violet" />
    </button>
  );
  const railTop =
    compact && !phone ? (
      <>
        {orgPill("rail")}
        <button type="button" onClick={nav.openPalette} aria-label="Search everything" title="Search everything" className={BAR_ICON}>
          <MagnifyingGlass size={17} weight="bold" className="text-w-link" />
        </button>
      </>
    ) : null;
  const railBottom =
    compact && !phone ? (
      <>
        {talkSlot?.tone === "live" && <TalkButton slot={talkSlot} />}
        {bellButton}
        <ProfileMenu
          me={me}
          progress={record}
          onAction={nav.profileAction}
          popAvatar={engine.onboardingRevealing}
          side="right"
          align="end"
          quick={[
            ...(talkSlot
              ? [{ id: "talk", label: talkSlot.label === "Call" ? "Call your agent" : "Voice chat", icon: Microphone, iconClass: "text-w-link", keys: talkSlot.key, onSelect: () => talkSlot.onClick?.() }]
              : []),
            ...(canRead ? [{ id: "marketplace", label: "Marketplace", icon: Storefront, iconClass: "text-w-link", onSelect: () => nav.openMarketplaceSurface() }] : []),
            { id: "settings", label: "Settings", icon: GearSix, iconClass: "text-w-violet", keys: "Y", onSelect: () => nav.profileAction("settings") },
          ]}
        />
      </>
    ) : null;

  return (
    <>
      <div aria-hidden className="fixed inset-0 bg-w-paper">
        <div className="absolute inset-0 bg-w-sand/50" />
      </div>
      <div className="pointer-events-none fixed inset-0 z-20 text-w-text *:pointer-events-auto">
        <AppHeader hidden={chromeHidden} floating={bare} boot={engine.shellBoot} collapse={canRead} org={compact ? null : orgPill("header")} search={<TopSearch onSearch={nav.openPalette} />}>
          {nav.worldLink?.kind === "place" && nav.linkedPlaceName && (
            <div className={cn(HUD_GROUP, "h-8")} role="group" aria-label={`Linked place ${nav.linkedPlaceName}`}>
              <button type="button" onClick={() => openWorldLink("place", nav.worldLink!.id)} className="flex max-w-48 items-center gap-1.5 px-2 text-w-sm font-semibold hover:bg-w-field">
                <MapPin size={14} weight="fill" />
                <span className="truncate">{nav.linkedPlaceName}</span>
              </button>
              <WorldLinkButton kind="place" id={nav.worldLink.id} label={nav.linkedPlaceName} className="grid w-8 place-items-center rounded-none p-0 hover:bg-w-field" />
              <button type="button" aria-label={`Close ${nav.linkedPlaceName} link`} onClick={nav.clearWorldLink} className="grid w-8 place-items-center hover:bg-w-field">
                <X size={13} weight="bold" />
              </button>
            </div>
          )}
          <div className={cn("flex items-center gap-1.5", PHONE_HIDE)}>
            {talkSlot && <TalkButton slot={talkSlot} />}
            {canWrite && <DesktopStatusButton key={me?.id ?? "guest"} controlPlane={controlPlane} onOpen={nav.openDevices} />}
            <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-w-line" />
          </div>
          {bellButton}
          {marketplaceButton(PHONE_HIDE)}
          {settingsButton(PHONE_HIDE)}
          {profileMenu}
        </AppHeader>
        {canRead && (
          <AppRail
            slots={railSlots}
            hidden={chromeHidden}
            floating={bare}
            boot={engine.shellBoot}
            active={nav.windowOpen || nav.benchOver ? railActive : null}
            home={canWrite ? homeFront : !nav.windowOpen && !nav.benchOver}
            homeLabel={canWrite ? "Home" : "Loka"}
            homeIcon={canWrite ? House : undefined}
            onHome={canWrite ? () => nav.openHome(homeFront) : () => nav.shellHome(true)}
            utility={railTop}
            footer={railBottom}
            help={helpMenu}
          />
        )}
        {canRead && (
          <AppTabBar
            slots={railSlots}
            active={nav.windowOpen || nav.benchOver ? railActive : null}
            home={canWrite ? homeFront : !nav.windowOpen && !nav.benchOver}
            homeLabel={canWrite ? "Home" : "Loka"}
            homeIcon={canWrite ? House : undefined}
            onHome={canWrite ? () => nav.openHome(homeFront) : () => nav.shellHome(false)}
            hidden={chromeHidden}
            extra={[
              { key: "notes", label: "Notifications", icon: Bell, badge: notes.unread, active: nav.notesOpen, onClick: nav.openNotes },
              ...(canRead ? [{ key: "marketplace", label: "Marketplace", icon: Storefront, active: marketplaceActive, onClick: () => nav.openMarketplaceSurface() }] : []),
              { key: "settings", label: "Settings", icon: GearSix, active: nav.windowKey === "you", onClick: () => nav.profileAction("settings") },
            ]}
            head={(close) => (
              <div className="flex items-center gap-2">
                {compact && phone && <div className="min-w-0 flex-1 empty:hidden">{orgPill("sheet")}</div>}
                <div className="min-w-0 flex-1">
                  <TopSearch
                    onSearch={() => {
                      close();
                      nav.openPalette();
                    }}
                  />
                </div>
              </div>
            )}
            foot={(close) => <ProfileMenuBody me={me} progress={record} onAction={nav.profileAction} onDone={close} />}
          />
        )}
      </div>
    </>
  );
});

const HUD_TOP = {
  initial: { opacity: 0, y: -8 },
  animate: { opacity: 1, y: 0, transition: { type: "spring", bounce: 0, visualDuration: 0.36, delay: 0.16, opacity: { duration: 0.2, delay: 0.16 } } },
  exit: { opacity: 0, y: -4, transition: { duration: 0.12, ease: EASE_SMOOTH } },
} as const;
const HUD_BOTTOM = {
  initial: { opacity: 0, y: 8 },
  animate: { opacity: 1, y: 0, transition: { type: "spring", bounce: 0, visualDuration: 0.36, delay: 0.22, opacity: { duration: 0.2, delay: 0.22 } } },
  exit: { opacity: 0, y: 4, transition: { duration: 0.12, ease: EASE_SMOOTH } },
} as const;

export const ShellStageHud = memo(function ShellStageHud() {
  const data = useWorldDataSlice();
  const nav = useWorldNavSlice();
  const engine = useWorldEngineSlice();
  const { bare, hudHide } = useWorldChromeSlice();
  const { me, notes, regionId, regionDetail, feed } = data;
  const { started, touch, focus, focusAgent, scene, sceneRoom, engineRef } = engine;
  const playing = started && engine.townHandoff !== "leave";
  const hudOn = bare && playing;
  const linkedPlace = nav.worldLink?.kind === "place" ? nav.linkedPlaceName : null;

  return (
    <>
      <div className={cn("pointer-events-none absolute left-[max(0.75rem,env(safe-area-inset-left))] top-[max(0.75rem,env(safe-area-inset-top))] z-30", HUD_FADE, hudHide)}>
        <AnimatePresence>
          {hudOn && (
            <motion.div key="explore-hud" {...HUD_TOP} className="pointer-events-auto flex items-center gap-1.5">
              <button
                type="button"
                onClick={engine.stopExploring}
                aria-label="Stop exploring"
                title={"Stop exploring (Cmd \\)"}
                className={cn(BAR_CHIP, "flex h-8 shrink-0 items-center gap-1.5 px-2.5 text-w-sm font-semibold text-w-text")}
              >
                <ArrowsIn size={16} weight="bold" />
                Exit
              </button>
              <BellButton unread={notes.unread} open={nav.notesOpen} onClick={nav.openNotes} />
              {linkedPlace && (
                <div className={cn(HUD_GROUP, "h-8 min-w-0")} role="group" aria-label={`Linked place ${linkedPlace}`}>
                  <button type="button" onClick={() => openWorldLink("place", nav.worldLink!.id)} className="flex min-w-0 max-w-40 items-center gap-1.5 px-2 text-w-sm font-semibold hover:bg-w-field">
                    <MapPin size={14} weight="fill" className="shrink-0" />
                    <span className="truncate">{linkedPlace}</span>
                  </button>
                  <button type="button" aria-label={`Close ${linkedPlace} link`} onClick={nav.clearWorldLink} className="grid w-8 shrink-0 place-items-center hover:bg-w-field">
                    <X size={13} weight="bold" />
                  </button>
                </div>
              )}
            </motion.div>
          )}
        </AnimatePresence>
      </div>

      <div aria-hidden={nav.overlay || undefined} className={cn("pointer-events-none absolute inset-x-0 bottom-0 z-20 flex px-[max(0.75rem,env(safe-area-inset-left))] pb-[max(0.75rem,env(safe-area-inset-bottom))] sm:px-4 sm:pb-4", HUD_FADE, hudHide, touch && focus ? "justify-center" : "justify-start")}>
        <AnimatePresence mode="popLayout">
          {playing &&
            (touch && focus ? (
              <motion.button
                key="talk"
                {...HUD_BOTTOM}
                type="button"
                onClick={() => focus && engineRef.current?.interact(focus)}
                className={cn(PIXEL, "pointer-events-auto mb-20 rounded-lg border border-w-line2 bg-w-paper px-6 py-3 text-w-lg shadow-[0_8px_24px_-18px_rgb(var(--w-ink)/0.45)] active:scale-[0.98] sm:mb-24")}
              >
                {focusAgent ? `Talk to ${focusAgent.name}` : engineRef.current?.labelOf(focus) ?? "Take a look"}
              </motion.button>
            ) : scene ? null : touch ? (
              <motion.p key="touch-hint" {...HUD_BOTTOM} className={cn(PIXEL, "rounded-lg bg-w-scrim/70 px-3 py-1.5 text-w-xs text-w-onscrim/85")}>
                Tap to walk. Tap someone to talk.
              </motion.p>
            ) : (
              <motion.p key="key-hint" {...HUD_BOTTOM} className="hidden items-center gap-3 rounded-md bg-w-scrim/78 px-2.5 py-1.5 text-w-xs text-w-onscrim/85 xl:flex">
                <span className="flex items-center gap-1.5">
                  <span className="flex gap-0.5">
                    {["W", "A", "S", "D"].map((k) => (
                      <Keycap key={k} tone="scrim" size="sm">
                        {k}
                      </Keycap>
                    ))}
                  </span>
                  walk
                </span>
                <span className="flex items-center gap-1.5">
                  <Keycap tone="scrim" size="sm">E</Keycap>
                  talk
                </span>
                <span className="flex items-center gap-1.5">
                  <Keycap tone="scrim" size="sm">?</Keycap>
                  shortcuts
                </span>
              </motion.p>
            ))}
        </AnimatePresence>
      </div>

      <div className="pointer-events-none absolute right-[max(0.75rem,env(safe-area-inset-right))] top-[max(0.75rem,env(safe-area-inset-top))] z-40 flex flex-col items-end gap-2">
        <MusicDock open={nav.musicOpen && engine.inside} meId={me?.id ?? null} onClose={() => nav.setMusicOpen(false)} />
        <AnimatePresence>
          {nav.mapShown && playing && !scene && (
            <motion.div key="minimap" {...HUD_TOP} aria-hidden={nav.overlay || undefined} className={cn(HUD_FADE, hudHide)}>
              <Minimap
                engine={engineRef}
                area={regionId === HEARTH || districtOf(regionId) ? areaName(regionId) : regionDetail?.region.name ?? "Loka"}
                open={nav.mapOpen}
                onToggle={() => nav.setMapOpen((o) => !o)}
                onTravel={nav.openTravelFromMap}
              />
            </motion.div>
          )}
        </AnimatePresence>
      </div>

      {playing && scene && (
        <div aria-hidden={nav.overlay || undefined} className={cn("pointer-events-none absolute inset-x-0 top-[max(0.75rem,env(safe-area-inset-top))] z-20 flex justify-center px-3 max-sm:top-[calc(max(0.75rem,env(safe-area-inset-top))+2.75rem)]", HUD_FADE, hudHide)}>
          <div className="pointer-events-auto flex items-center gap-2 rounded-lg border-2 border-w-ink bg-w-paper/95 py-1 pl-3 pr-1 text-w-sm shadow-[0_3px_0_rgb(var(--w-ink))]">
            <span className={cn(PIXEL, "max-w-48 truncate")}>{sceneRoom?.spec.title ?? scene.title}</span>
            {!touch && <span className="hidden text-w-muted sm:inline">Esc or the door to leave</span>}
            <button type="button" onClick={() => engineRef.current?.leaveRoom()} className={BTN_SECONDARY}>
              Leave
            </button>
          </div>
        </div>
      )}

      <ul
        aria-hidden={nav.overlay || undefined}
        className={cn(
          "pointer-events-none fixed left-[max(0.75rem,env(safe-area-inset-left))] z-20 flex max-w-[calc(100vw-1.5rem)] flex-col items-start gap-2 sm:absolute sm:bottom-14 sm:left-4",
          bare ? "bottom-[calc(3.75rem+env(safe-area-inset-bottom))]" : "bottom-[max(5rem,calc(4.75rem+env(safe-area-inset-bottom)))]",
          HUD_FADE,
          hudHide,
        )}
      >
        <AnimatePresence mode="popLayout" initial={false}>
          {feed.map((f) => (
            <motion.li key={f.id} layout="position" {...BOTTOM_TOAST_MOTION} className={cn(TOAST_CARD, "w-auto max-w-full")}>
              <div className={cn(TOAST_INNER, "flex items-center gap-2.5 p-2 pr-3 text-w-sm font-medium text-w-strong")}>
                <span aria-hidden className={cn(TOAST_TILE, "bg-w-lemon text-w-warn")}>
                  <Scroll size={15} weight="duotone" />
                </span>
                <span className="min-w-0 wrap-break-word">{f.text}</span>
                {f.count > 1 && <span className="shrink-0 whitespace-nowrap rounded-md bg-w-sand px-1.5 py-0.5 text-w-2xs font-semibold tabular-nums text-w-warn">x{f.count}</span>}
              </div>
            </motion.li>
          ))}
        </AnimatePresence>
      </ul>
    </>
  );
});
