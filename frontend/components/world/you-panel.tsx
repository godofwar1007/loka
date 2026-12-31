"use client";

import { SOLO } from "@/lib/edition";
import { AgentFace, PlayerAvatar, usePortrait } from "./channel-ui";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { ArrowCounterClockwise, ArrowsClockwise, Broom, Camera, HandPalm, Buildings, ClockCounterClockwise, Code, Crown, Database, Desktop, DeviceMobile, LockKey, Package, Plugs, Star, UserPlus, Key, Keyboard, ListChecks, Microphone, Palette, Play, Plus, Scroll, ShareNetwork, SignOut, SpeakerHigh, TerminalWindow, UserCircle, UsersThree, Check } from "@phosphor-icons/react";
import { GitHubMark } from "../brand-marks";
import { AvatarPickerModal } from "./avatar-picker-modal";
import { useAvatar } from "@/lib/avatars";
import { cn } from "@/lib/utils";
import { ShortcutGroups } from "./shortcuts";
import { worldApi, type RulePatch, type WorldAgent, type WorldRule } from "@/lib/world";
import { teamsApi, type Team } from "@/lib/teams";
import { AgentGrants } from "./agent-grants";
import { HostPermissionsPanel } from "./host-permissions-ui";
import { useQuery } from "@tanstack/react-query";
import { qk } from "@/lib/query-keys";
import { CollapsibleSwap, ConfirmDelete, WSelect, Segmented, Slider } from "./controls";
import { PLAYER_LOOK } from "./engine";
import type { BeforeBigWork, Me } from "./hud";
import { BTN, BTN_DANGER, BTN_MD, BTN_PRIMARY, BTN_PRIMARY_SM, BTN_SECONDARY, BTN_SECONDARY_SM, BTN_SM, FIELD, FIELD_FOCUS_WITHIN, FOCUS, INPUT, INPUT_SM, PILL_NEUTRAL } from "./styles";
import { Shimmer } from "./work-ui";
import { MicCheck, PushToTalkKeys, VoiceField } from "./voice-ui";
import { setDictationEngine, useDictationEngine, wisprConfigured, type DictationEngine } from "./dictation-engine";
import { Keycap } from "./keycap";
import { EnvironmentPanel } from "./environment";
import { CommandRulesPanel } from "./command-rules-ui";
import { SharedKeysPanel } from "./shared-keys";
import { SetupChecklist, SetupHint, useFeature } from "./setup-hint";
import { DevicesPanel } from "./desktop-devices";
import { GithubSection } from "./github-ui";
import { ConnectionsSection } from "./connections-ui";
import { ApiTokensSection } from "./api-tokens";
import { SharedKitsSection } from "./kits-ui";
import { InputTagsSettingsSection } from "./chat-input-anchors";
import { StorageSection } from "./storage-ui";
import { FactoryResetSection } from "./factory-reset-ui";
import { useDarkPalette, useThemeMode, type ThemeMode } from "./theme";
import { DARK_PALETTES } from "@/lib/theme";
import { previewSound, SOUND_KINDS, useSoundPrefs } from "./sounds";
import { newArtStatus, onNewArtStatus } from "./sprites";
import { useChatThinkingPref } from "./live-thinking";
import { UpdatesPage, useUpdates } from "./updates-ui";
import { COUNT_PILL, Disclose, InfoNote, GHOST_ICON_BTN, SEARCH_ROW_FOCUS, SEARCH_ROW_RING, SettingsCard, SettingsGroup, SettingsRow, SettingsShell, Switch, Loaded, type SettingsNavItem, EmptyState } from "./settings-shell";
import { runtimeName } from "@/lib/model-names";
import { escapeTaken } from "@/lib/escape";
import { CLOSE_CHOICES } from "@/lib/terminal-close";
import { useTerminalFont } from "@/lib/terminal-font";
import { desktopApi, isDesktopApp } from "@/lib/desktop";
import { useCloseChoice } from "./terminal-close";

const SCOPES = [
  { value: "all", label: "Always", hint: "talking and working" },
  { value: "talk", label: "When talking", hint: "how they reply to you" },
  { value: "work", label: "When working", hint: "how they do tasks" },
  { value: "allow", label: "Approved action", hint: "tasks may do it without being stopped" },
];

const CARE_LEVELS = [
  { value: "careful", label: "Careful", hint: "reviews, plans first, asks before risky steps" },
  { value: "balanced", label: "Balanced", hint: "the default" },
  { value: "fun", label: "Just for fun", hint: "moves fast, no ceremony" },
];

function promptTokens(rule: WorldRule) {
  return Math.ceil(rule.body.length / 4);
}

const RULE_TASK_KINDS = [
  { value: "task", label: "Tasks" },
  { value: "review", label: "Reviews" },
  { value: "quick", label: "Quick chats" },
  { value: "direct", label: "Folders" },
];

function reachesEveryQuest(rule: WorldRule) {
  const kinds = rule.task_kinds ?? [];
  const coversQuests = kinds.length === 0 || kinds.includes("task");
  return rule.enabled && ["all", "work", "allow"].includes(rule.scope) && coversQuests && !(rule.agent_ids ?? []).length && !(rule.team_ids ?? []).length && !(rule.github_repos ?? []).length && !(rule.domain ?? "").trim();
}

const BEFORE_BIG_WORK = [
  { value: "ask_when_unclear", label: "Ask when unclear", hint: "default" },
  { value: "just_build", label: "Just build", hint: "make reasonable assumptions" },
  { value: "always_show_plan", label: "Always show a plan", hint: "for big work" },
];

const BEFORE_BIG_WORK_HELP: Record<BeforeBigWork, string> = {
  ask_when_unclear: "They ask when a missing detail could change the result.",
  just_build: "They assume and ask only when stuck.",
  always_show_plan: "They show a plan before big work starts.",
};

const STATUS_PRESETS: [string, string][] = [
  ["📅", "In a meeting"],
  ["🎯", "Focusing"],
  ["🚌", "Commuting"],
  ["🍔", "Out for lunch"],
  ["🤒", "Out sick"],
  ["🌴", "On vacation"],
];

function StatusSection({ me, onStatus }: { me: Me | null; onStatus: (emoji: string, text: string) => Promise<boolean> }) {
  const [emoji, setEmoji] = useState(me?.status_emoji ?? "");
  const [text, setText] = useState(me?.status_text ?? "");
  const [note, setNote] = useState<string | null>(null);
  const current = Boolean(me?.status_emoji || me?.status_text);
  const changed = emoji.trim() !== (me?.status_emoji ?? "") || text.trim() !== (me?.status_text ?? "");
  const save = async (nextEmoji: string, nextText: string) => {
    const ok = await onStatus(nextEmoji.trim(), nextText.trim());
    setNote(ok ? (nextEmoji.trim() || nextText.trim() ? "Status set." : "Status cleared.") : "Keep it under 100 characters.");
    if (ok) {
      setEmoji(nextEmoji.trim());
      setText(nextText.trim());
    }
  };
  return (
    <SettingsGroup title="Status">
      <SettingsCard>
        <form
          className="space-y-3"
          onSubmit={(e) => {
            e.preventDefault();
            void save(emoji, text);
          }}
        >
          <div className="flex gap-2">
            <input className={cn(INPUT, "w-14 flex-none text-center")} value={emoji} maxLength={16} placeholder="💬" aria-label="Status emoji" onChange={(e) => setEmoji(e.target.value)} />
            <input className={INPUT} value={text} maxLength={100} placeholder="What's your status?" aria-label="Status text" onChange={(e) => setText(e.target.value)} />
          </div>
          <div className="flex flex-wrap gap-1.5">
            {STATUS_PRESETS.map(([e, t]) => (
              <button key={t} type="button" onClick={() => void save(e, t)} className={cn("h-7 rounded-md border border-w-line2 bg-w-field px-2.5 text-w-xs font-medium text-w-text2 transition-[border-color,background-color,color,scale] duration-150 ease-w-out hover:border-w-faint hover:bg-w-sand/60 hover:text-w-strong active:scale-[0.97] motion-reduce:active:scale-100", FOCUS)}>
                {e} {t}
              </button>
            ))}
          </div>
          <div className="flex items-center gap-2 border-t border-w-line pt-3">
            {note && <p role="status" className="min-w-0 flex-1 text-w-xs text-w-text2">{note}</p>}
            <span className="ml-auto flex gap-2">
              {current && (
                <button type="button" onClick={() => void save("", "")} className={BTN_SECONDARY}>
                  Clear
                </button>
              )}
              <button type="submit" disabled={!changed} className={BTN_PRIMARY}>
                Save status
              </button>
            </span>
          </div>
        </form>
      </SettingsCard>
    </SettingsGroup>
  );
}

const THEMES: { value: ThemeMode; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

function AppearancePage({ newArt, onNewArt }: { newArt: boolean; onNewArt: (on: boolean) => Promise<boolean> }) {
  const [mode, setMode] = useThemeMode();
  const [darkPalette, setDarkPalette] = useDarkPalette();
  const [showChatThinking, setShowChatThinking] = useChatThinkingPref();
  const [art, setArt] = useState(newArt);
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  const artStatus = useSyncExternalStore(onNewArtStatus, newArtStatus, () => "ok" as const);
  useEffect(() => setArt(newArt), [newArt]);
  const toggleArt = async (on: boolean) => {
    setArt(on);
    setSaving(true);
    setSaveFailed(false);
    try {
      if (!(await onNewArt(on))) throw new Error("New art setting was not saved");
    } catch {
      setArt(!on);
      setSaveFailed(true);
    } finally {
      setSaving(false);
    }
  };
  return (
    <>
      <SettingsGroup title="Theme">
        <SettingsCard rows>
          <SettingsRow
            title="Color theme"
            description="System follows your computer."
            control={
              <Segmented ariaLabel="Theme" value={mode} onChange={setMode} options={THEMES} />
            }
          />
          <SettingsRow title="Dark palette">
            <fieldset>
              <legend className="sr-only">Dark palette</legend>
              <div className="grid grid-cols-2 gap-2 @2xl:grid-cols-4">
                {DARK_PALETTES.map((palette) => (
                  <label
                    key={palette.value}
                    className={cn(
                      "flex min-w-0 cursor-pointer flex-col gap-2 rounded-lg border-2 bg-w-field p-2.5 text-w-xs font-semibold text-w-text shadow-[0_2px_0_rgb(var(--w-line))] transition-[transform,border-color,box-shadow] duration-100 ease-w-out has-[input:focus-visible]:outline-2 has-[input:focus-visible]:outline-offset-2 has-[input:focus-visible]:outline-w-action active:translate-y-0.5 active:shadow-none motion-reduce:transition-none",
                      darkPalette === palette.value ? "border-w-action" : "border-w-line hover:border-w-line2",
                    )}
                  >
                    <input
                      type="radio"
                      name="dark-palette"
                      value={palette.value}
                      checked={darkPalette === palette.value}
                      onChange={() => setDarkPalette(palette.value)}
                      className="sr-only"
                    />
                    <span aria-hidden className="flex h-5 overflow-hidden rounded border border-white/15">
                      <span className="flex-1" style={{ backgroundColor: palette.colors[0] }} />
                      <span className="flex-1" style={{ backgroundColor: palette.colors[1] }} />
                      <span className="w-2.5" style={{ backgroundColor: palette.colors[2] }} />
                    </span>
                    <span className="truncate">{palette.label}</span>
                  </label>
                ))}
              </div>
            </fieldset>
          </SettingsRow>
        </SettingsCard>
      </SettingsGroup>
      <div className="space-y-8">
        <SettingsGroup title="Chat">
          <SettingsCard rows>
            <SettingsRow
              title="Show thinking in chat"
              description="Off shows it only on the latest reply."
              control={<Switch label="Show thinking in chat" checked={showChatThinking} onChange={setShowChatThinking} />}
            />
          </SettingsCard>
        </SettingsGroup>
        <SettingsGroup title="Art">
          <SettingsCard rows>
            <SettingsRow
              title="New art (preview)"
              description="Bigger agents and redrawn houses, trees and decorations."
              control={<Switch label="New art (preview)" disabled={saving} checked={art} onChange={(on) => void toggleArt(on)} />}
            >
              {saveFailed ? (
                <p role="status" className="text-w-xs leading-relaxed text-w-danger">Could not save the art setting. Check your connection and try again.</p>
              ) : art && artStatus === "failed" ? (
                <p role="status" className="text-w-xs leading-relaxed text-w-warn">New art could not load, showing classic art. It will retry.</p>
              ) : art && artStatus === "partial" ? (
                <p role="status" className="text-w-xs leading-relaxed text-w-muted">Some figures are still loading and use the classic look for now.</p>
              ) : null}
            </SettingsRow>
          </SettingsCard>
        </SettingsGroup>
      </div>
    </>
  );
}

function TerminalPage({ meId }: { meId: string | null }) {
  const [choice, setChoice] = useCloseChoice(meId);
  const [font, setFont] = useTerminalFont(meId);
  const desktop = isDesktopApp();
  const { data: fonts, isFetching } = useQuery({ queryKey: qk.terminalFonts(), queryFn: desktopApi.terminalFonts, enabled: desktop, retry: false });
  const missing = font && !fonts?.includes(font);
  return (
    <SettingsGroup>
      <SettingsCard rows>
        <SettingsRow
          title="Font family"
          description={fonts ? "Applies to all your terminals." : desktop ? "Installed fonts are unavailable." : "Choose installed fonts in the Mac app."}
          control={isFetching && !fonts ? <Shimmer>Loading fonts</Shimmer> : (
            <WSelect
              ariaLabel="Terminal font family"
              value={font}
              onChange={setFont}
              disabled={!fonts?.length && !font}
              options={[
                { value: "", label: "Default", hint: "JetBrains Mono" },
                ...(missing ? [{ value: font, label: font, hint: fonts ? "Unavailable" : undefined }] : []),
                ...(fonts ?? []).map((family) => ({ value: family, label: family })),
              ]}
            />
          )}
        />
        <SettingsRow
          title="When you close the terminal"
          description="Minimize keeps them running. Close all ends them."
          control={
            <Segmented ariaLabel="When you close the terminal" value={choice} onChange={setChoice} options={CLOSE_CHOICES} />
          }
        />
      </SettingsCard>
    </SettingsGroup>
  );
}

function SoundsPage({ musicOpen = false, onToggleMusic }: { musicOpen?: boolean; onToggleMusic?: () => void }) {
  const [prefs, setPrefs] = useSoundPrefs();
  return (
    <>
      <div className="space-y-8">
        {onToggleMusic && (
          <SettingsGroup title="Music player">
            <SettingsCard rows>
              <SettingsRow
                title="Show music player"
                description="Play YouTube playlists while you work."
                control={<Switch label="Show music player" checked={musicOpen} onChange={() => onToggleMusic()} />}
              />
            </SettingsCard>
          </SettingsGroup>
        )}
        <SettingsGroup title="Sound effects">
          <SettingsCard rows>
            <SettingsRow title="Play sounds for Loka events" description="Quiet during live voice calls." control={<Switch label="Play sounds for Loka events" checked={prefs.on} onChange={(on) => setPrefs({ ...prefs, on })} />} />
            <SettingsRow
              title="Volume"
              control={
                <div className={cn("flex w-full max-w-56 items-center gap-3 @lg:w-56", !prefs.on && "opacity-50")}>
                  <Slider
                    min={0}
                    max={100}
                    step={5}
                    disabled={!prefs.on}
                    value={Math.round(prefs.volume * 100)}
                    onChange={(v) => setPrefs({ ...prefs, volume: v / 100 })}
                    onPointerUp={() => previewSound("notify")}
                    aria-label="Sound volume"
                    className="flex-1"
                  />
                  <span className="w-9 text-right text-w-xs tabular-nums text-w-muted">{Math.round(prefs.volume * 100)}%</span>
                </div>
              }
            />
          </SettingsCard>
        </SettingsGroup>
      </div>
      <SettingsGroup title="Which sounds" description="Press play to hear one.">
        <SettingsCard rows className={cn(!prefs.on && "opacity-50")}>
          {SOUND_KINDS.map(({ kind, label, hint }) => (
            <SettingsRow
              key={kind}
              title={label}
              description={hint.charAt(0).toUpperCase() + hint.slice(1)}
              control={
                <>
                  <button type="button" disabled={!prefs.on} onClick={() => previewSound(kind)} aria-label={`Play the ${label.toLowerCase()} sound`} title="Play" className={GHOST_ICON_BTN}>
                    <Play size={14} weight="fill" />
                  </button>
                  <Switch label={label} disabled={!prefs.on} checked={prefs.kinds[kind]} onChange={(on) => setPrefs({ ...prefs, kinds: { ...prefs.kinds, [kind]: on } })} />
                </>
              }
            />
          ))}
        </SettingsCard>
      </SettingsGroup>
    </>
  );
}

type RuleReach = { agents: WorldAgent[]; teams: Team[] };

function reachLabel(rule: WorldRule, reach: RuleReach) {
  const agents = (rule.agent_ids ?? []).map((id) => reach.agents.find((a) => a.id === id)?.name ?? "a removed agent");
  const teams = (rule.team_ids ?? []).map((id) => reach.teams.find((t) => t.id === id)?.name ?? "a removed team");
  const repos = rule.github_repos ?? [];
  const kinds = (rule.task_kinds ?? []).map((k) => RULE_TASK_KINDS.find((x) => x.value === k)?.label ?? k);
  const who = [...agents, ...teams];
  if (!who.length && !repos.length && !kinds.length) return null;
  return [
    who.length ? who.join(", ") : null,
    repos.length ? `in ${repos.join(", ")}` : null,
    kinds.length ? `on ${kinds.join(", ")}` : null,
  ].filter(Boolean).join(" ");
}

function RuleRow({ rule, editable, onChanged, focused, reach }: { rule: WorldRule; editable: boolean; onChanged: () => void; focused: boolean; reach: RuleReach }) {
  const [body, setBody] = useState(rule.body);
  const savedRepos = (rule.github_repos ?? []).join(", ");
  const [repos, setRepos] = useState(savedRepos);
  const savedDomain = (rule.domain ?? "").trim();
  const [domain, setDomain] = useState(savedDomain);
  const repoList = repos.split(/[\s,]+/).map((r) => r.trim()).filter(Boolean);
  const reposDirty = repoList.join(", ") !== savedRepos;
  const cleanDomain = domain.trim().toLowerCase();
  const domainDirty = cleanDomain !== savedDomain;
  const dirty = body.trim() !== rule.body || reposDirty || domainDirty;
  const [saveError, setSaveError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const agentIds = rule.agent_ids ?? [];
  const teamIds = rule.team_ids ?? [];
  const taskKinds = rule.task_kinds ?? [];
  const only = reachLabel(rule, reach);
  const toggle = (list: string[], id: string, on: boolean) => (on ? [...list.filter((x) => x !== id), id] : list.filter((x) => x !== id));
  const retarget = async (patch: { agent_ids?: string[]; team_ids?: string[]; task_kinds?: string[] }) => {
    setBusy(true);
    await save(patch);
    setBusy(false);
  };
  const save = async (patch: RulePatch) => {
    try {
      await worldApi.updateRule(rule.id, patch);
      setSaveError(null);
    } catch (error) {
      setSaveError(error instanceof Error && error.message && !/^\d{3}\b/.test(error.message) ? error.message : "Could not save this rule. Try again.");
    }
    onChanged();
  };
  const scopeLabel = SCOPES.find((x) => x.value === rule.scope)?.label;
  const close = () => {
    setBody(rule.body);
    setRepos(savedRepos);
    setDomain(savedDomain);
    setEditing(false);
  };
  return (
    <li {...(focused ? SEARCH_ROW_FOCUS : {})} className={cn("group/rule px-4 py-3", SEARCH_ROW_RING)}>
      <div className="flex items-start gap-3">
        <div className={cn("min-w-0 flex-1 transition-opacity duration-200", !rule.enabled && "opacity-55")}>
          <CollapsibleSwap activeKey={editing ? "edit" : "view"}>
            {editing && rule.scope === "care" ? (
              <WSelect size="sm" className="w-52" ariaLabel="How careful" value={body} onChange={setBody} options={CARE_LEVELS} />
            ) : editing ? (
              <VoiceField multiline value={body} onChange={setBody} ariaLabel="Rule" />
            ) : (
              <>
                {editable ? (
                  <button type="button" onClick={() => setEditing(true)} title="Edit this rule" className="-mx-1.5 -my-0.5 block w-[calc(100%+0.75rem)] rounded-md px-1.5 py-0.5 text-left text-w-sm leading-relaxed text-w-text outline-hidden transition-[background-color,color] duration-150 ease-w-out hover:bg-w-sand/60 hover:text-w-strong active:bg-w-sand focus-visible:ring-2 focus-visible:ring-w-teal">
                    {rule.body}
                  </button>
                ) : (
                  <p className="text-w-sm leading-relaxed text-w-text">{rule.body}</p>
                )}
                <p className="mt-1 flex flex-wrap items-center gap-1.5 text-w-xs text-w-muted">
                  <span className={PILL_NEUTRAL}>{rule.scope === "care" ? CARE_LEVELS.find((c) => c.value === rule.body)?.label ?? rule.body : scopeLabel}</span>
                  {rule.domain && <span className={cn(PILL_NEUTRAL, "font-mono")}>{rule.domain}</span>}
                  {rule.default_key && <span className={PILL_NEUTRAL}>{rule.stock ? "Loka default" : "Changed Loka default"}</span>}
                  {!rule.enabled && <span className={PILL_NEUTRAL}>Off</span>}
                  {reachesEveryQuest(rule) && <span title="Roughly what this rule adds to every task's prompt">~{promptTokens(rule)} tokens per task</span>}
                  {only && <span className="truncate">Only for {only}</span>}
                </p>
              </>
            )}
          </CollapsibleSwap>
        </div>
        {editable && !editing && (
          <span className="flex shrink-0 items-center gap-1.5">
            <Switch label={rule.enabled ? "Turn this rule off" : "Turn this rule on"} checked={rule.enabled} onChange={(enabled) => void save({ enabled })} />
            {!rule.stock && (
              <ConfirmDelete label={rule.default_key ? "Reset to Loka default" : "Delete rule"} onConfirm={() => void worldApi.deleteRule(rule.id).then(onChanged)} />
            )}
          </span>
        )}
      </div>
      <Disclose open={editing} className="space-y-3 pt-3">
        <div className="space-y-2">
          <p className="text-w-xs font-medium text-w-text2">Applies to</p>
          <AgentGrants agents={reach.agents} granted={agentIds} busy={busy} label="Limit this rule to agents" onChange={(id, on) => void retarget({ agent_ids: toggle(agentIds, id, on) })} />
          {reach.teams.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              {reach.teams.map((team) => {
                const on = teamIds.includes(team.id);
                return (
                  <button
                    key={team.id}
                    type="button"
                    disabled={busy}
                    aria-pressed={on}
                    onClick={() => void retarget({ team_ids: toggle(teamIds, team.id, !on) })}
                    className={cn(BTN_SECONDARY_SM, on && "border-w-ink text-w-strong")}
                  >
                    {on ? <Check size={12} weight="bold" /> : <UsersThree size={12} weight="bold" />}
                    {team.name}
                  </button>
                );
              })}
            </div>
          )}
          {rule.scope !== "talk" && (
            <div className="flex flex-wrap items-center gap-1.5">
              {RULE_TASK_KINDS.map((kind) => {
                const on = taskKinds.includes(kind.value);
                return (
                  <button
                    key={kind.value}
                    type="button"
                    disabled={busy}
                    aria-pressed={on}
                    onClick={() => void retarget({ task_kinds: toggle(taskKinds, kind.value, !on) })}
                    className={cn(BTN_SECONDARY_SM, on && "border-w-ink text-w-strong")}
                  >
                    {on && <Check size={12} weight="bold" />}
                    {kind.label}
                  </button>
                );
              })}
            </div>
          )}
          <input className={cn(INPUT, "w-full")} placeholder="Only in these repos: owner/repo, owner/*" value={repos} onChange={(e) => setRepos(e.target.value)} aria-label="Repositories this rule applies to" />
          <input className={cn(INPUT, "w-full font-mono")} placeholder="Optional domain (e.g. ops-fleet, loka)" value={domain} onChange={(e) => setDomain(e.target.value)} aria-label="Domain this rule applies to" />
          <p className="text-w-xs text-w-muted">
            Leave all of these empty and every agent follows it everywhere. Limit by agents, teams, repos (including owner/* for an org), work kinds or a domain so every other task stays shorter and cheaper.
            {rule.scope === "allow" && " In exact owner/repo names you list, agents may also merge, close or rerun checks on their task's reviewed pull request."}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {rule.scope !== "care" && <WSelect size="sm" className="w-44" ariaLabel="When it applies" value={rule.scope} onChange={(v) => void save({ scope: v })} options={SCOPES} />}
          <span className="ml-auto flex items-center gap-2">
            <button type="button" onClick={close} className={BTN_SECONDARY_SM}>Cancel</button>
            <button
              type="button"
              disabled={!dirty || !body.trim()}
              onClick={() => void save({ body: body.trim(), ...(reposDirty ? { github_repos: repoList } : {}), ...(domainDirty ? { domain: cleanDomain || null } : {}) }).then(() => setEditing(false))}
              className={BTN_PRIMARY_SM}
            >
              Save
            </button>
          </span>
        </div>
      </Disclose>
      {saveError && (
        <p role="alert" className="mt-2 text-w-xs text-w-danger">
          {saveError}
        </p>
      )}
    </li>
  );
}

const PAGE_KEY = "world.you.page";
const FOCUS_PAGES: Record<string, string> = {
  "world-devices": "devices",
  "world-rules": "rules",
  "world-input-tags": "main-agent",
  "world-environment": "keys",
  "world-shared-keys": "shared-keys",
  "world-connections": "connections",
  "world-tokens": "tokens",
  "world-github": "github",
};

function focusPage(id: string): string | null {
  return id.startsWith("page:") ? id.slice(5) : FOCUS_PAGES[id] ?? null;
}

export function YouPanel({
  me,
  assistant,
  voiceReplies,
  onToggleVoice,
  musicOpen = false,
  onToggleMusic,
  onRename,
  onStatus,
  onNewArt,
  onBeforeBigWork,
  onOpenAssistant,
  onOpenPro,
  controlPlane,
  focusSection,
  wide = false,
  onNavigate,
  onClose,
}: {
  me: Me | null;
  assistant: WorldAgent | null;
  voiceReplies: boolean;
  onToggleVoice: () => void;
  musicOpen?: boolean;
  onToggleMusic?: () => void;
  onRename: (name: string) => Promise<boolean>;
  onStatus: (emoji: string, text: string) => Promise<boolean>;
  onNewArt: (on: boolean) => Promise<boolean>;
  onBeforeBigWork: (value: BeforeBigWork) => Promise<boolean>;
  onOpenAssistant: () => void;
  onOpenPro: () => void;
  controlPlane: "connecting" | "online" | "offline";
  focusSection: { id: string; at: number; recordId?: string } | null;
  wide?: boolean;
  onNavigate: (select: () => void) => void;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !escapeTaken(e) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  const portrait = usePortrait(PLAYER_LOOK, 6);
  const avatarUrl = useAvatar(me?.id ?? "");
  const [avatarOpen, setAvatarOpen] = useState(false);
  const [name, setName] = useState(me?.name ?? "");
  const [nameSaving, setNameSaving] = useState(false);
  const [nameState, setNameState] = useState<{ kind: "saved" | "error"; text: string } | null>(null);
  useEffect(() => {
    setName(me?.name ?? "");
  }, [me?.name]);
  const [rules, setRules] = useState<WorldRule[]>([]);
  const [draft, setDraft] = useState("");
  const [draftDomain, setDraftDomain] = useState("");
  const [domainFilter, setDomainFilter] = useState("all");
  const [addError, setAddError] = useState<string | null>(null);
  const [scope, setScope] = useState("all");
  const [global, setGlobal] = useState(false);
  const [beforeBigWork, setBeforeBigWork] = useState<BeforeBigWork>(me?.before_big_work ?? "ask_when_unclear");
  const [beforeBigWorkSaving, setBeforeBigWorkSaving] = useState(false);
  const [beforeBigWorkNote, setBeforeBigWorkNote] = useState<string | null>(null);
  useEffect(() => {
    setBeforeBigWork(me?.before_big_work ?? "ask_when_unclear");
  }, [me?.before_big_work]);
  const admin = me?.role === "admin";
  const canWrite = me?.role === "write" || admin;
  const live = useFeature("live_voice");

  const updates = useUpdates();
  const items = useMemo<SettingsNavItem[]>(
    () =>
      [
        {
          id: "profile",
          label: "Profile",
          group: "Account",
          icon: UserCircle,
          keywords: "name handle email status avatar photo",
          controls: [
            { label: "Display name", description: "Your @handle is made from it.", keywords: "name handle rename username" },
            { label: "Profile picture", description: "Change or pick your avatar photo.", keywords: "avatar photo image portrait", target: "Change profile picture" },
            { label: "Status", description: "Show what you are up to across Loka.", keywords: "away busy active availability presence" },
          ],
        },
        canWrite && {
          id: "main-agent",
          label: "Main agent",
          group: "Account",
          icon: Star,
          keywords: "assistant juniper crown plan before big work ask clarify unclear just build tags",
          controls: [
            { label: "Before big work", description: "Choose whether agents clarify or jump right in.", keywords: "plan ask clarify build how to begin", target: "How to begin" },
            { label: "Change main agent", description: "Pick which agent acts as your main assistant.", keywords: "assistant switch primary", target: "Change it" },
            { label: "Input tags", description: "Shortcuts and tags for task prompts.", keywords: "tags shortcuts templates" },
          ],
        },
        {
          id: "rules",
          label: "Rules",
          group: "Agents",
          icon: Scroll,
          keywords: "instructions talking working care sandbox defaults",
          controls: [
            { label: "How careful", description: "Reviews, plans and asking first.", keywords: "care review plan balanced careful fun" },
            { label: "Your rules", description: "Custom instructions agents follow every turn.", keywords: "add rule instructions domain" },
            { label: "Loka defaults", description: "Good habits every agent starts with.", keywords: "defaults stock habits" },
            { label: "Allowed outside the sandbox", description: "Commands and folders allowed on your Mac.", keywords: "sandbox permissions folders mac host" },
          ],
        },
        canWrite && {
          id: "kits",
          label: "Shared setups",
          group: "Agents",
          icon: Package,
          keywords: "share kit kits setup tools skills agent team template export install link",
          controls: [
            { label: "Create shared setup", description: "Export a snapshot of agents, skills, and teams.", keywords: "kit template snapshot export share" },
          ],
        },
        canWrite && {
          id: "setup",
          label: "Setup status",
          group: "Connections",
          icon: ListChecks,
          keywords: "ready readiness checklist health",
          controls: [
            { label: "Setup checklist", description: "See what is ready and what still needs setup.", keywords: "readiness check status" },
          ],
        },
        canWrite && {
          id: "devices",
          label: "Devices",
          group: "Connections",
          icon: Desktop,
          keywords: "runner mac computer execution online",
          controls: [
            { label: "Connected computers", description: "Macs and runners executing agent tasks.", keywords: "runner mac laptop desktop machine" },
          ],
        },
        canWrite && me && {
          id: "keys",
          label: "Keys",
          group: "Connections",
          icon: Key,
          keywords: "environment provider api secrets values command rules",
          controls: [
            { label: "Provider & environment keys", description: "Encrypted secrets kept out of chat.", keywords: "api key env secret anthropic openai", target: "Add" },
            { label: "Command rules", description: "Limit which shell commands your agents run.", keywords: "shell command deny allow rules approval" },
          ],
        },
        admin && !SOLO && {
          id: "shared-keys",
          label: "Shared keys",
          group: "Connections",
          icon: ShareNetwork,
          keywords: "team world admin secrets",
          controls: [
            { label: "Team shared keys", description: "Keys set by admins for team agents.", keywords: "org team secrets api" },
          ],
        },
        canWrite && {
          id: "github",
          label: "GitHub",
          group: "Connections",
          icon: GitHubMark as never,
          keywords: "notifications pull requests reviews ci feed gh",
          controls: [
            { label: "GitHub notifications", description: "Watch pull requests, reviews, and CI.", keywords: "github pr pull request ci reviews" },
          ],
        },
        canWrite && {
          id: "connections",
          label: "Connections",
          group: "Connections",
          icon: Plugs,
          keywords: "connections apps integrations linear google calendar gmail notion oauth webhook connect",
          controls: [
            { label: "Connected apps", description: "Linear, Google Calendar, Gmail, Notion, and more.", keywords: "oauth integrations linear notion gmail calendar" },
          ],
        },
        {
          id: "tokens",
          label: SOLO ? "Connect other tools" : "API tokens",
          group: "Connections",
          icon: Code,
          keywords: "mcp claude cursor api tokens",
          controls: [
            { label: SOLO ? "Connect other tools" : "API tokens", description: "Connect Claude Code, Cursor, or external clients.", keywords: "mcp cursor claude token key" },
          ],
        },
        { id: "pro", label: "Loka Pro", group: "Account", icon: Crown, keywords: "pro team organizations iphone ipad watch share waitlist" },
        canWrite && {
          id: "storage",
          label: "Storage",
          group: "Account",
          icon: Broom,
          keywords: "space size cleanup clean delete old disk usage tidy",
          controls: [
            { label: "Disk usage & cleanup", description: "Review storage space and tidy old files.", keywords: "cleanup disk space cache size" },
          ],
        },
        canWrite && { id: "reset", label: "Factory reset", group: "Account", icon: ArrowCounterClockwise, keywords: "factory reset wipe workspace start fresh clear data onboarding" },
        {
          id: "appearance",
          label: "Appearance",
          group: "Preferences",
          icon: Palette,
          keywords: "theme dark light palette deep ink espresso pine classic warm plum charcoal art new art preview style chat thinking reasoning thoughts",
          controls: [
            { label: "Color theme", description: "Switch between Light, Dark, or System.", keywords: "dark mode light system theme" },
            { label: "Dark palette", description: "Choose Deep Ink, Espresso, Pine, Plum, or Charcoal.", keywords: "palette colors dark ink espresso pine plum charcoal" },
            { label: "Show thinking in chat", description: "Display agent reasoning blocks inside chat.", keywords: "reasoning thoughts thinking trace chat" },
            { label: "New art (preview)", description: "Preview updated Loka artwork and portraits.", keywords: "art style portraits preview" },
          ],
        },
        {
          id: "sounds",
          label: "Sounds & music",
          group: "Preferences",
          icon: SpeakerHigh,
          keywords: "volume audio music player playlist youtube mute",
          controls: [
            { label: "Show music player", description: "Display the ambient music player in the rail.", keywords: "music playlist youtube lo-fi" },
            { label: "Play sounds for Loka events", description: "Enable or mute sound effects.", keywords: "sound effects audio chime mute" },
            { label: "Volume", description: "Adjust sound effect loudness.", keywords: "loudness level audio" },
            { label: "Which sounds", description: "Choose and preview individual notification sounds.", keywords: "preview notifications alerts chimes" },
          ],
        },
        canWrite && {
          id: "terminal",
          label: "Terminal",
          group: "Preferences",
          icon: TerminalWindow,
          keywords: "terminal shell font family monospace close minimize minimise ask running close all",
          controls: [
            { label: "Font family", description: "Choose the monospace font used in Terminal.", keywords: "monospace jetbrains font code text" },
            { label: "When you close the terminal", description: "Ask, minimize, or close running shells.", keywords: "close minimize ask running behavior" },
          ],
        },
        canWrite && {
          id: "voice",
          label: "Voice",
          group: "Preferences",
          icon: Microphone,
          keywords: "speech dictate speak spoken replies microphone",
          controls: [
            { label: "Speak replies to dictated messages", description: "Read agent answers aloud after dictation.", keywords: "tts audio spoken voice replies" },
            { label: "Talk into any message box", description: "Show microphone dictation controls in inputs.", keywords: "mic dictation speech" },
            { label: "Dictation", description: "Configure speech-to-text input.", keywords: "speech recognition whisper voice" },
          ],
        },
        {
          id: "shortcuts",
          label: "Shortcuts",
          group: "Preferences",
          icon: Keyboard,
          keywords: "keys keyboard hotkeys bindings",
          controls: [
            { label: "Keyboard shortcuts", description: "Browse all navigation and action hotkeys.", keywords: "hotkeys keybindings cmd ctrl" },
          ],
        },
        updates.view && {
          id: "updates",
          label: "Updates",
          group: "Preferences",
          icon: ArrowsClockwise,
          keywords: "version update upgrade automatic install restart",
          controls: [
            { label: "App updates", description: "Check version and automatic update settings.", keywords: "upgrade release version restart" },
          ],
        },
      ].filter(Boolean) as SettingsNavItem[],
    [canWrite, admin, me, updates.view],
  );
  const [page, setPage] = useState<string>(() => {
    const target = focusSection ? focusPage(focusSection.id) : null;
    return target ?? "profile";
  });
  useEffect(() => {
    const target = focusSection ? focusPage(focusSection.id) : null;
    if (target) setPage(target);
  }, [focusSection]);
  const active = page !== "pro" && items.some((i) => i.id === page) ? page : items[0].id;
  const select = (id: string) => {
    if (id === "pro") return onOpenPro();
    onNavigate(() => {
      setPage(id);
    });
  };

  const [rulesLoaded, setRulesLoaded] = useState(false);
  const [rulesFailed, setRulesFailed] = useState(false);
  const [reach, setReach] = useState<RuleReach>({ agents: [], teams: [] });
  const refresh = useCallback(() => {
    setRulesFailed(false);
    void Promise.all([worldApi.agents().catch(() => [] as WorldAgent[]), teamsApi.list().catch(() => [] as Team[])]).then(([agents, teams]) =>
      setReach({ agents: agents.filter((a) => a.owner_user_id === me?.id && !a.archived_at), teams }),
    );
    return worldApi
      .rules()
      .then((next) => {
        setRules(next);
        setRulesLoaded(true);
      })
      .catch(() => setRulesFailed(true));
  }, [me?.id]);
  useEffect(() => {
    void refresh();
  }, [refresh]);

  const ruleDomains = useMemo(() => Array.from(new Set(rules.map((r) => (r.domain ?? "").trim()).filter(Boolean))).sort(), [rules]);
  const matchesDomainFilter = (r: WorldRule) => {
    if (domainFilter === "all") return true;
    if (domainFilter === "unscoped") return !(r.domain ?? "").trim();
    return (r.domain ?? "").trim() === domainFilter;
  };
  const mine = rules.filter((r) => r.user_id === me?.id && !r.default_key && r.scope !== "care" && matchesDomainFilter(r));
  const defaults = rules.filter((r) => r.user_id === me?.id && r.default_key && matchesDomainFilter(r));
  const care = rules.filter((r) => r.user_id === me?.id && r.scope === "care");
  const untargeted = (r: WorldRule) => !(r.agent_ids ?? []).length && !(r.team_ids ?? []).length && !(r.github_repos ?? []).length && !(r.task_kinds ?? []).length && !(r.domain ?? "").trim();
  const careEverywhere = care.filter(untargeted).sort((a, b) => (b.updated_at ?? "").localeCompare(a.updated_at ?? ""))[0];
  const careScoped = care.filter((r) => !untargeted(r));
  const everyQuestTokens = rules.filter(reachesEveryQuest).reduce((sum, r) => sum + promptTokens(r), 0);
  const setCareEverywhere = async (level: string) => {
    if (careEverywhere) await worldApi.updateRule(careEverywhere.id, { body: level, enabled: true }).catch(() => {});
    else if (level !== "balanced") await worldApi.addRule(level, "care", false).catch(() => {});
    refresh();
  };
  const [careLevel, setCareLevel] = useState("fun");
  const [careRepo, setCareRepo] = useState("");
  const [careError, setCareError] = useState<string | null>(null);
  const addScopedCare = async (e: React.FormEvent) => {
    e.preventDefault();
    const repo = careRepo.trim();
    if (!repo) return;
    setCareError(null);
    try {
      const rule = await worldApi.addRule(careLevel, "care", false, { github_repos: [repo] });
      if (!(rule.github_repos ?? []).length) await worldApi.deleteRule(rule.id);
      setCareRepo("");
    } catch (error) {
      setCareError(error instanceof Error && error.message ? error.message : "Could not save that. Use owner/repo.");
    }
    refresh();
  };
  const everyone = rules.filter((r) => r.user_id === null && matchesDomainFilter(r));

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!draft.trim()) return;
    setAddError(null);
    const cleanDomain = draftDomain.trim().toLowerCase();
    try {
      await worldApi.addRule(draft.trim(), scope, global && admin, cleanDomain ? { domain: cleanDomain } : {});
      setDraft("");
      setDraftDomain("");
      refresh();
    } catch (error) {
      setAddError(error instanceof Error && error.message && !/^\d{3}\b/.test(error.message) ? error.message : "Could not save this rule. Check the domain and try again.");
    }
  };
  return (
    <>
    <SettingsShell
      title="Settings"
      wide={wide}
      flow
      startOnPage={Boolean(focusSection)}
      items={items}
      active={active}
      onSelect={select}
      onClose={onClose}
    >
      {active === "profile" && (
        <>
          <SettingsGroup>
            <SettingsCard rows>
              <div className="flex items-center gap-4 px-4 py-4">
                <button
                  type="button"
                  onClick={() => setAvatarOpen(true)}
                  aria-label="Change profile picture"
                  title="Change profile picture"
                  className="group relative shrink-0 rounded-xl outline-hidden transition-transform duration-150 ease-w-press active:scale-95 focus-visible:ring-2 focus-visible:ring-w-teal focus-visible:ring-offset-2 focus-visible:ring-offset-w-paper motion-reduce:transform-none"
                >
                  <PlayerAvatar userId={me?.id} name={me?.name ?? me?.email} portrait={portrait} size="4.75rem" tall rounded="rounded-xl" />
                  <span aria-hidden className="absolute -bottom-1 -right-1 grid h-6 w-6 place-items-center rounded-md border-2 border-w-ink bg-w-paper text-w-strong shadow-[0_2px_0_rgb(var(--w-ink))] transition-colors duration-150 group-hover:bg-w-sand">
                    <Camera size={12} weight="bold" />
                  </span>
                </button>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-w-lg font-semibold leading-tight text-w-strong">{me?.name || "You"}</p>
                  <p className="mt-1 flex min-w-0 items-center gap-2 text-w-sm text-w-muted">
                    <span className="truncate">@{me?.handle}</span>
                  </p>
                  {me?.email && <p className="mt-0.5 truncate text-w-xs text-w-faint">{me.email}</p>}
                </div>
                <button type="button" onClick={() => setAvatarOpen(true)} className={cn(BTN_SECONDARY_SM, "shrink-0 whitespace-nowrap")}>
                  <Camera size={14} weight="bold" />
                  {avatarUrl ? "Change picture" : "Choose a picture"}
                </button>
              </div>
              <SettingsRow
                htmlFor="profile-display-name"
                title="Display name"
                description={
                  nameState ? (
                    <span role="status" className={nameState.kind === "error" ? "text-w-danger" : "text-w-ok"}>
                      {nameState.text}
                    </span>
                  ) : (
                    "Your @handle is made from it."
                  )
                }
                control={
                  <form
                    className="flex w-full items-center gap-2 @lg:w-auto"
                    onSubmit={async (e) => {
                      e.preventDefault();
                      const trimmed = name.trim();
                      if (!trimmed || trimmed === (me?.name ?? "") || nameSaving) return;
                      setNameSaving(true);
                      try {
                        const ok = await onRename(trimmed);
                        setNameState(
                          ok
                            ? { kind: "saved", text: "Saved. People and agents mention you with your new handle." }
                            : { kind: "error", text: "Use letters or numbers, up to 40 characters." },
                        );
                        if (ok) setName(trimmed);
                      } finally {
                        setNameSaving(false);
                      }
                    }}
                  >
                    <div className="relative min-w-0 flex-1 @lg:w-56 @lg:flex-none">
                      <input
                        id="profile-display-name"
                        value={name}
                        maxLength={40}
                        placeholder="Your name"
                        aria-label="Display name"
                        aria-invalid={nameState?.kind === "error" || undefined}
                        onChange={(e) => {
                          setName(e.target.value);
                          setNameState(null);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Escape" && name !== (me?.name ?? "")) {
                            e.stopPropagation();
                            setName(me?.name ?? "");
                            setNameState(null);
                          }
                        }}
                        className={cn(
                          INPUT,
                          "h-8 w-full text-w-strong touch:h-10",
                          nameState?.kind === "error" && "border-w-danger hover:border-w-danger",
                          nameState?.kind === "saved" && "pr-7",
                        )}
                      />
                      {nameState?.kind === "saved" && (
                        <Check size={14} weight="bold" aria-hidden className="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2 text-w-ok" />
                      )}
                    </div>
                    <button
                      type="submit"
                      disabled={nameSaving || !name.trim() || name.trim() === (me?.name ?? "")}
                      className={cn(BTN_PRIMARY, "shrink-0 px-3.5 touch:h-10")}
                    >
                      {nameSaving ? "Saving" : "Save"}
                    </button>
                  </form>
                }
              />
            </SettingsCard>
          </SettingsGroup>
          <StatusSection me={me} onStatus={onStatus} />
        </>
      )}

      {active === "main-agent" && (
        <>
          <SettingsGroup>
            <SettingsCard rows>
            {assistant ? (
              <SettingsRow
                title={
                  <span className="flex items-center gap-2.5">
                    <AgentFace agent={assistant} size={28} />
                    {assistant.name}
                  </span>
                }
                description={`Runs on ${runtimeName(assistant.cli, assistant.model)}`}
                control={
                  <button type="button" onClick={onOpenAssistant} className={BTN_SECONDARY}>
                    Open
                  </button>
                }
              />
            ) : (
              <SettingsRow
                title="No main agent yet"
                control={
                  <button type="button" onClick={onOpenAssistant} className={cn(BTN, BTN_MD, "bg-w-gold text-w-ink")}>
                    Summon your main agent
                  </button>
                }
              />
            )}
            <SettingsRow title="Change it" description="Use Make main agent in any agent's Settings tab." />
            </SettingsCard>
          </SettingsGroup>
          <SettingsGroup title="Before big work">
            <SettingsCard rows>
              <SettingsRow
                title="How to begin"
                description={beforeBigWorkSaving ? <Shimmer>Saving</Shimmer> : beforeBigWorkNote ?? BEFORE_BIG_WORK_HELP[beforeBigWork]}
                control={
                  <WSelect
                    className="w-52"
                    ariaLabel="Before big work"
                    value={beforeBigWork}
                    disabled={beforeBigWorkSaving}
                    options={BEFORE_BIG_WORK}
                    onChange={async (next) => {
                      const value = next as BeforeBigWork;
                      const previous = beforeBigWork;
                      setBeforeBigWork(value);
                      setBeforeBigWorkSaving(true);
                      const saved = await onBeforeBigWork(value);
                      setBeforeBigWorkSaving(false);
                      if (saved) {
                        setBeforeBigWorkNote(`Saved. ${BEFORE_BIG_WORK_HELP[value]}`);
                      } else {
                        setBeforeBigWork(previous);
                        setBeforeBigWorkNote("Could not save. Try again.");
                      }
                    }}
                  />
                }
              />
            </SettingsCard>
          </SettingsGroup>
          <div data-wide="" className="col-span-full">
            <InputTagsSettingsSection canWrite={canWrite} />
          </div>
        </>
      )}

      {active === "rules" && (
        <Loaded ready={rulesLoaded} error={rulesFailed ? "Your rules could not load" : null} onRetry={refresh} label="Loading your rules" className="space-y-8">
          <SettingsGroup description="Instructions your agents follow from their next turn. Add a domain or limit by agents, teams, or repos so rules stay scoped to the work they cover.">
            {canWrite && (
              <form onSubmit={add} className={cn("overflow-hidden", FIELD, FIELD_FOCUS_WITHIN, "rounded-xl")}>
                <div className="px-2 pt-2 [&_textarea]:min-h-18 [&_textarea]:border-0 [&_textarea]:bg-transparent [&_textarea]:shadow-none [&_textarea]:ring-0 focus-visible:[&_textarea]:ring-0">
                  <VoiceField multiline placeholder="For example: always write tests for new code" ariaLabel="New rule" value={draft} onChange={setDraft} />
                </div>
                <div className="flex flex-wrap items-center gap-3 border-t border-w-line bg-w-card/60 px-3 py-2.5">
                  <WSelect className="w-52" size="sm" ariaLabel="When it applies" value={scope} onChange={setScope} options={SCOPES} />
                  <input
                    className={cn(INPUT_SM, "w-48 font-mono")}
                    placeholder="Domain (e.g. loka, ops-fleet)"
                    aria-label="Rule domain"
                    value={draftDomain}
                    onChange={(e) => setDraftDomain(e.target.value)}
                  />
                  {admin && (
                    <label className="flex items-center gap-2 text-w-sm font-medium text-w-text2">
                      <Switch label="For everyone" checked={global} onChange={setGlobal} />
                      For everyone
                    </label>
                  )}
                  <button type="submit" disabled={!draft.trim()} className={cn(BTN_PRIMARY_SM, "ml-auto")}>
                    <Plus size={14} weight="bold" />
                    Add rule
                  </button>
                </div>
              </form>
            )}
            {addError && <p role="alert" className="text-w-xs text-w-danger">{addError}</p>}
            {ruleDomains.length > 0 && (
              <div className="flex items-center justify-end gap-2">
                <span className="text-w-xs text-w-muted">Domain</span>
                <WSelect
                  size="sm"
                  className="w-48"
                  ariaLabel="Filter rules by domain"
                  value={domainFilter}
                  onChange={setDomainFilter}
                  options={[
                    { value: "all", label: "All domains" },
                    { value: "unscoped", label: "Always active" },
                    ...ruleDomains.map((d) => ({ value: d, label: d })),
                  ]}
                />
              </div>
            )}
            <InfoNote>Rules for every task add about {everyQuestTokens} tokens to each one.</InfoNote>
          </SettingsGroup>
          <SettingsGroup title="How careful" description="Reviews, plans and asking first.">
            <SettingsCard rows>
              <div className="space-y-3 px-4 py-3">
                <Segmented ariaLabel="How careful everywhere" value={careEverywhere?.enabled ? careEverywhere.body : "balanced"} onChange={(v) => void setCareEverywhere(String(v))} options={CARE_LEVELS.map(({ value, label }) => ({ value, label }))} />
                <p className="text-w-xs text-w-muted">{CARE_LEVELS.find((c) => c.value === (careEverywhere?.enabled ? careEverywhere.body : "balanced"))?.hint}</p>
              </div>
              {careScoped.length > 0 && (
                <ul className="divide-y-2 divide-w-line border-t-2 border-w-line">
                  {careScoped.map((r) => (
                    <RuleRow key={`${r.id}:${r.body}:${r.enabled}:${(r.github_repos ?? []).join()}:${(r.task_kinds ?? []).join()}`} rule={r} reach={reach} editable={canWrite} onChanged={refresh} focused={false} />
                  ))}
                </ul>
              )}
              {canWrite && (
                <form onSubmit={addScopedCare} className="flex flex-wrap items-center gap-2 border-t-2 border-w-line px-4 py-3">
                  <WSelect size="sm" className="w-40" ariaLabel="Level" value={careLevel} onChange={setCareLevel} options={CARE_LEVELS} />
                  <input className={cn(INPUT_SM, "min-w-40 flex-1")} placeholder="For a repo: owner/repo" value={careRepo} onChange={(e) => setCareRepo(e.target.value)} aria-label="Repository" />
                  <button type="submit" disabled={!careRepo.trim()} className={BTN_SECONDARY_SM}>Add</button>
                  {careError && <p role="alert" className="w-full text-w-xs text-w-danger">{careError}</p>}
                </form>
              )}
            </SettingsCard>
          </SettingsGroup>
          <SettingsGroup title="Your rules" action={mine.length > 0 ? <span className={COUNT_PILL}>{mine.length}</span> : undefined}>
            {mine.length === 0 ? (
              <EmptyState icon={Scroll} title="No rules yet" description="Write one above and every agent follows it from their next turn." />
            ) : (
              <SettingsCard rows>
                <ul className="divide-y-2 divide-w-line">
                  {mine.map((r) => (
                    <RuleRow key={`${r.id}:${r.body}:${r.scope}:${r.enabled}:${r.domain ?? ""}:${(r.github_repos ?? []).join()}:${(r.task_kinds ?? []).join()}`} rule={r} reach={reach} editable={canWrite} onChanged={refresh} focused={focusSection?.id === "world-rules" && focusSection.recordId === r.id} />
                  ))}
                </ul>
              </SettingsCard>
            )}
          </SettingsGroup>
          {defaults.length > 0 && (
            <SettingsGroup title="Loka defaults" description="Good habits every agent starts with." action={<span className={COUNT_PILL}>{defaults.filter((r) => r.enabled).length}</span>}>
              <SettingsCard rows>
                <ul className="divide-y-2 divide-w-line">
                  {defaults.map((r) => (
                    <RuleRow key={`${r.id}:${r.body}:${r.scope}:${r.enabled}:${r.stock}:${r.domain ?? ""}:${(r.github_repos ?? []).join()}:${(r.task_kinds ?? []).join()}`} rule={r} reach={reach} editable={canWrite} onChanged={refresh} focused={focusSection?.id === "world-rules" && focusSection.recordId === r.id} />
                  ))}
                </ul>
              </SettingsCard>
            </SettingsGroup>
          )}
          {canWrite && me?.id && (
            <SettingsGroup title="Allowed outside the sandbox" description="Commands and folders your tasks may use on your Mac beyond their own folder.">
              <HostPermissionsPanel ownerId={me.id} agents={reach.agents} teams={reach.teams} />
            </SettingsGroup>
          )}
          {everyone.length > 0 && (
            <SettingsGroup title="Everyone's rules" description={admin ? "Set by admins for every person. You can edit these." : "Set by admins for every person."} action={<span className={COUNT_PILL}>{everyone.length}</span>}>
              <SettingsCard rows>
                <ul className="divide-y-2 divide-w-line">
                  {everyone.map((r) => (
                    <RuleRow key={`${r.id}:${r.body}:${r.scope}:${r.enabled}:${r.domain ?? ""}:${(r.github_repos ?? []).join()}:${(r.task_kinds ?? []).join()}`} rule={r} reach={reach} editable={admin} onChanged={refresh} focused={focusSection?.id === "world-rules" && focusSection.recordId === r.id} />
                  ))}
                </ul>
              </SettingsCard>
            </SettingsGroup>
          )}
        </Loaded>
      )}

      {active === "setup" && (
        <SettingsGroup description="What works right now, and the next step for anything that needs setup.">
          <SetupChecklist onAction={() => select("devices")} />
        </SettingsGroup>
      )}

      {active === "devices" && (
        <SettingsGroup description="Agents use these computers for repositories and coding tools.">
          <SettingsCard>
            <DevicesPanel controlPlane={controlPlane} focusId={focusSection?.id === "world-devices" ? focusSection.recordId : undefined} embedded />
          </SettingsCard>
        </SettingsGroup>
      )}

      {active === "keys" && me && (
        <KeysPage ownerId={me.id} />
      )}

      {active === "shared-keys" && (
        <SettingsGroup description="Keys admins set for team agents. Values can never be read back.">
          <SharedKeysPanel embedded />
        </SettingsGroup>
      )}

      {active === "github" && (
        <SettingsGroup description="Let agents hear about your GitHub notifications as they happen.">
          <GithubSection />
        </SettingsGroup>
      )}

      {active === "connections" && me && (
        <SettingsGroup description="Tokens stay encrypted on the Loka server and never reach coding tools.">
          <ConnectionsSection
            ownerId={me.id}
            focusProvider={focusSection?.id === "world-connections" ? focusSection.recordId : undefined}
          />
        </SettingsGroup>
      )}

      {active === "kits" && canWrite && (
        <SettingsGroup description="Shareable snapshots of your agents and teams.">
          <SharedKitsSection />
        </SettingsGroup>
      )}

      {active === "tokens" && (
        <SettingsGroup description="Let Claude Code, Cursor or any MCP client talk to your agents and start tasks.">
          <ApiTokensSection canWrite={canWrite} />
        </SettingsGroup>
      )}

      {active === "storage" && canWrite && <StorageSection />}
      {active === "reset" && canWrite && (
        <SettingsGroup title="Factory reset" description="Wipe this workspace and start fresh.">
          <FactoryResetSection />
        </SettingsGroup>
      )}
      {active === "appearance" && <AppearancePage newArt={!!me?.new_art} onNewArt={onNewArt} />}
      {active === "sounds" && <SoundsPage musicOpen={musicOpen} onToggleMusic={onToggleMusic} />}
      {active === "terminal" && canWrite && <TerminalPage meId={me?.id ?? null} />}
      {active === "updates" && <UpdatesPage state={updates} autoNote="Updates to only the server or the web app apply in place, with no restart." />}

      {active === "voice" && (
        <SettingsGroup>
          <SettingsCard rows>
            <SettingsRow
              title="Speak replies to dictated messages"
              description="Runs in your browser, free and private."
              control={<Switch label="Speak replies to dictated messages" checked={voiceReplies} onChange={() => onToggleVoice()} />}
            />
            <SettingsRow
              title="Talk into any message box"
              description={
                <>
                  Tap or hold the microphone in a message box. Hold <PushToTalkKeys /> anywhere to type what you say into pages, workspaces, chats or the terminal. Away from a box, hold <Keycap size="sm">V</Keycap> to talk to an agent. Agents see the message is spoken and answer in a few short sentences.
                </>
              }
              control={<MicCheck />}
            />
            <DictationEngineRow onKeys={() => select("keys")} />
          </SettingsCard>
          {live && live.state !== "ready" && live.state !== "unavailable" && <SetupHint feature={live} compact className="mt-3" />}
        </SettingsGroup>
      )}

      {active === "shortcuts" && (
        <SettingsGroup description="Letter keys work when you are not typing in a field.">
          <ShortcutGroups />
        </SettingsGroup>
      )}
    </SettingsShell>
    <AvatarPickerModal open={avatarOpen} me={me} onClose={() => setAvatarOpen(false)} />
    </>
  );
}

const DICTATION_ENGINES: { value: DictationEngine; label: string }[] = [
  { value: "device", label: "On this device" },
  { value: "wispr", label: "Wispr Flow" },
];

function DictationEngineRow({ onKeys }: { onKeys: () => void }) {
  const engine = useDictationEngine();
  const [wispr, setWispr] = useState<boolean | null>(null);
  useEffect(() => {
    let live = true;
    void wisprConfigured().then((ok) => live && setWispr(ok));
    return () => {
      live = false;
    };
  }, []);
  const options = DICTATION_ENGINES.map((o) => (o.value === "wispr" && wispr === false && engine !== "wispr" ? { ...o, disabled: true, title: "Add your Wispr Flow key first" } : o));
  return (
    <SettingsRow
      title="Dictation"
      description={
        engine === "wispr" && wispr === false ? (
          <>
            Wispr Flow needs your key.{" "}
            <button type="button" onClick={onKeys} className="underline decoration-w-text2/30 underline-offset-4 hover:decoration-w-text2">
              Add it in Keys
            </button>
            , or switch back to on-device dictation.
          </>
        ) : engine === "wispr" ? (
          "Sent to Wispr Flow with your key. Words appear at each pause."
        ) : (
          <>
            Free and private: the voice model downloads once and runs in this browser. For Wispr Flow,{" "}
            <button type="button" onClick={onKeys} className="underline decoration-w-text2/30 underline-offset-4 hover:decoration-w-text2">
              add your Wispr Flow key
            </button>
            .
          </>
        )
      }
      control={<Segmented ariaLabel="Dictation" value={engine} onChange={setDictationEngine} options={options} />}
    />
  );
}

function KeysPage({ ownerId }: { ownerId: string }) {
  const environment = useQuery({ queryKey: qk.environment(ownerId), queryFn: () => worldApi.environment() });
  const rules = useQuery({ queryKey: qk.commandRules(ownerId), queryFn: () => worldApi.commandRules() });
  const paused = environment.fetchStatus === "paused" || rules.fetchStatus === "paused";
  const failed = environment.isError && rules.isError;
  const ready = (environment.data !== undefined || environment.isError) && (rules.data !== undefined || rules.isError);
  return (
    <Loaded
      ready={ready && !failed}
      error={failed ? "Could not load your keys" : paused && !ready ? "You appear to be offline" : null}
      onRetry={() => {
        void environment.refetch();
        void rules.refetch();
      }}
      label="Loading your keys"
      className="space-y-8"
    >
      <SettingsGroup description="Secrets your agents may use, kept out of chat.">
        <EnvironmentPanel ownerId={ownerId} embedded />
      </SettingsGroup>
      <SettingsGroup title="Command rules" description="Limit which shell commands your agents run.">
        <CommandRulesPanel ownerId={ownerId} />
      </SettingsGroup>
    </Loaded>
  );
}

