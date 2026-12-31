"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { UsersThree } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Shimmer } from "./shimmer";
import { effortOptionsFor, effortsForModel } from "@/lib/effort";
import { CLI_OPTIONS, OPENCODE_OFF_NOTE, worldApi, type BackendModels, type WorldAgent } from "@/lib/world";
import { WSelect } from "./controls";
import { CliPicker, ModelPicker } from "./runtime-controls";
import { BTN_PRIMARY, BTN_SECONDARY, INPUT, PANEL } from "./styles";
import { VoiceField } from "./voice-ui";
import { TagChips } from "./agent-manage";
import { CloseButton, WindowHeader } from "./settings-shell";
import { escapeTaken } from "@/lib/escape";
import { LookFields } from "./look-fields";
import type { Accessory } from "./types";
import type { NavigationRequest } from "@/lib/exact-world-navigation";
import { SOLO } from "@/lib/edition";

export function CreateAgentDialog({ onBeginNavigation, onCreated, onClose }: { onBeginNavigation: () => NavigationRequest; onCreated: (agent: WorldAgent, navigation: NavigationRequest) => void; onClose: () => void }) {
  const [backends, setBackends] = useState<Record<string, BackendModels>>({});
  const [name, setName] = useState("");
  const [persona, setPersona] = useState("");
  const [cli, setCli] = useState("claude");
  const [model, setModel] = useState("");
  const [reasoningEffort, setReasoningEffort] = useState("");
  const [species, setSpecies] = useState("");
  const [accessories, setAccessories] = useState<Accessory[]>([]);
  const [gear, setGear] = useState("");
  const [visibility, setVisibility] = useState<"public" | "private">("private");
  const [tags, setTags] = useState<string[]>([]);
  const [expertise, setExpertise] = useState("");
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cliRef = useRef(cli);
  const cliTouched = useRef(false);
  const modelTouched = useRef(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && !busy && !escapeTaken(e) && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  useEffect(() => {
    worldApi
      .backends()
      .then((next) => {
        setBackends(next);
        const selected = cliTouched.current
          ? cliRef.current
          : (CLI_OPTIONS.find((option) => next[option.value]?.default) ?? CLI_OPTIONS.find((option) => next[option.value]))?.value ?? cliRef.current;
        if (!cliTouched.current) {
          cliRef.current = selected;
          setCli(selected);
        }
        if (!modelTouched.current) {
          const defaultModel = next[selected]?.default_model ?? "";
          setModel(defaultModel);
        }
      })
      .catch(() => setError("Could not load the configured models."));
  }, []);

  const models = useMemo(() => {
    const backend = backends[cli];
    return Array.from(new Set([...(backend?.models ?? []), ...(backend?.default_model ? [backend.default_model] : [])]));
  }, [backends, cli]);
  const effortLevels = useMemo(() => effortsForModel(cli, model, backends), [cli, model, backends]);
  const effortOptions = useMemo(() => effortOptionsFor(effortLevels), [effortLevels]);
  const effectiveEffort = reasoningEffort && effortLevels.includes(reasoningEffort) ? reasoningEffort : "";

  const changeCli = (next: string) => {
    cliRef.current = next;
    cliTouched.current = true;
    const defaultModel = backends[next]?.default_model ?? "";
    modelTouched.current = false;
    setCli(next);
    setModel(defaultModel);
    setReasoningEffort("");
    setError(null);
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy || created || !name.trim() || !persona.trim() || !model.trim()) return;
    const navigation = onBeginNavigation();
    setBusy(true);
    setError(null);
    try {
      const agent = await worldApi.createAgent({
        name: name.trim(),
        persona: persona.trim(),
        cli,
        model: model.trim(),
        reasoning_effort: effectiveEffort || undefined,
        role: "worker",
        look: accessories.length ? { species: species.trim() || "human", accessories } : { species: species.trim() || "human" },
        gear: { quest: gear.trim() },
        visibility,
        tags,
        expertise: expertise.trim() || undefined,
      });
      setCreated(true);
      setBusy(false);
      onCreated(agent, navigation);
    } catch {
      setError("Could not create that agent. Check the details and try again.");
      setBusy(false);
    }
  };

  return (
    <div role="dialog" aria-modal="true" aria-label="New agent" className={cn(PANEL, "pointer-events-auto flex h-full w-full flex-col overflow-hidden")}>
      <WindowHeader title="Create agent" icon={UsersThree} subtitle="Pick a job, a model and a look." onClose={busy ? undefined : onClose} />
      <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col text-w-base">
        <div className="min-h-0 flex-1 stacked:mt-3.5 stacked:mb-0 overflow-y-auto p-4 sm:p-5">
        <label className="block">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Name</span>
          <input autoFocus className={cn(INPUT, "w-full")} value={name} onChange={(e) => setName(e.target.value)} placeholder="Rook" />
        </label>
        <label className="block">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Persona</span>
          <VoiceField multiline ariaLabel="Persona" value={persona} onChange={setPersona} placeholder="What they do and how they work" />
        </label>
        <label className="block">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Expertise</span>
          <VoiceField ariaLabel="Expertise" value={expertise} onChange={setExpertise} placeholder="What they are good at, in a sentence" />
        </label>
        <div>
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Tags (help agents pick who does what)</span>
          <TagChips tags={tags} editable onChange={setTags} />
        </div>
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-[12rem_minmax(0,1fr)]">
          <label className="block min-w-0">
            <span className="mb-1.5 block text-w-sm font-medium text-w-text2">CLI</span>
            <CliPicker ariaLabel="CLI" className="w-full" value={cli} onChange={changeCli} />
          </label>
          <label className="block min-w-0">
            <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Model</span>
            <ModelPicker
              cli={cli}
              ariaLabel="Model"
              value={model}
              onChange={(value) => {
                modelTouched.current = true;
                setModel(value);
              }}
              placeholder={backends[cli] ? "Pick or type a model" : "Configure this backend first"}
              options={models}
              defaultModel={backends[cli]?.default_model}
              labels={backends[cli]?.labels}
            />
          </label>
        </div>
        {effortOptions.length > 0 && (
          <label className="block">
            <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Reasoning effort</span>
            <WSelect
              ariaLabel="Reasoning effort"
              className="w-full"
              value={effectiveEffort}
              onChange={setReasoningEffort}
              options={[
                { value: "", label: "Default", hint: "Let the CLI choose" },
                ...effortOptions.map((option) => ({ value: option.value, label: option.label })),
              ]}
            />
          </label>
        )}
        {Object.keys(backends).length > 0 && !("opencode" in backends) && <p className="-mt-2 text-w-xs text-w-muted">{OPENCODE_OFF_NOTE}</p>}
        <LookFields slug={name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-")} species={species} onSpecies={setSpecies} accessories={accessories} onAccessories={setAccessories} />
        <label className="block">
          <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Task gear</span>
          <VoiceField ariaLabel="Task gear" value={gear} onChange={setGear} placeholder="sword and lantern" />
        </label>
        {!SOLO && (
          <label className="block">
            <span className="mb-1.5 block text-w-sm font-medium text-w-text2">Visibility</span>
            <WSelect
              ariaLabel="Visibility"
              className="w-full"
              value={visibility}
              onChange={(value) => setVisibility(value as "public" | "private")}
              options={[
                { value: "public", label: "Public", hint: "Everyone can see and use this agent" },
                { value: "private", label: "Private", hint: "Only you and admins can see this agent" },
              ]}
            />
          </label>
        )}
        <p className="text-w-xs leading-relaxed text-w-muted">
          New agents start with minimal permissions. You can enable admin permissions later in the agent&apos;s Settings.
        </p>
        {error && <p role="alert" className="rounded-lg border-2 border-w-danger bg-w-rose p-2.5 text-w-sm text-w-danger">{error}</p>}
        </div>
        <div className="flex shrink-0 items-center justify-end gap-2 border-t-2 border-dashed border-w-line2 bg-w-sand/30 px-4 py-3 sm:px-5">
          <button type="button" disabled={busy} onClick={onClose} className={BTN_SECONDARY}>
            Cancel
          </button>
          <button type="submit" disabled={busy || created || !name.trim() || !persona.trim() || !model.trim()} className={BTN_PRIMARY}>
            {busy ? <Shimmer>Creating</Shimmer> : created ? "Created" : "Create agent"}
          </button>
        </div>
      </form>
    </div>
  );
}
