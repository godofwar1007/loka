"use client";

import { useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowRight, BookOpen, Check, CheckCircle, Key, MagnifyingGlass, Plugs, Storefront, X } from "@phosphor-icons/react";
import { IntegrationMark } from "../brand-marks";
import { requestView } from "@/lib/view-tabs";
import { cn } from "@/lib/utils";
import { paletteScore } from "@/lib/palette-search";
import { qk } from "@/lib/query-keys";
import {
  worldApi,
  type CatalogCategory,
  type CatalogItemKind,
  type CatalogItemView,
  type McpServer,
  type Skill,
} from "@/lib/world";
import { Segmented } from "./controls";
import { ErrorState } from "./error-ui";
import { EmptyState } from "./settings-shell";
import { requestSetup } from "./setup-hint";
import { Shimmer } from "./shimmer";
import { BTN_PRIMARY_SM, BTN_SECONDARY_SM, CHAT_CARD, CHAT_CARD_ACTIONS, CHAT_CARD_ICON, CHAT_CARD_TEXT, CHAT_CARD_TITLE, CHUNKY, FOCUS, INPUT } from "./styles";

const EMPTY_CATALOG: CatalogItemView[] = [];

export const CATALOG_CATEGORY_LABELS: Record<CatalogCategory, string> = {
  engineering: "Engineering",
  productivity: "Productivity",
  communication: "Communication",
  data: "Data",
  design: "Design",
  research: "Research",
  automation: "Automation",
};

const CATEGORIES: { value: "all" | CatalogCategory; label: string }[] = [
  { value: "all", label: "All" },
  { value: "engineering", label: "Engineering" },
  { value: "productivity", label: "Productivity" },
  { value: "communication", label: "Communication" },
  { value: "data", label: "Data" },
  { value: "design", label: "Design" },
  { value: "research", label: "Research" },
  { value: "automation", label: "Automation" },
];

const SERVER_OAUTH_PROVIDERS: Record<string, true> = {
  google_calendar: true,
  gmail: true,
};

function isServerOauth(item: CatalogItemView): boolean {
  return item.auth_kind === "oauth" && Boolean(item.connector_provider && SERVER_OAUTH_PROVIDERS[item.connector_provider]);
}

export function catalogScore(item: CatalogItemView, query: string): number {
  return paletteScore(`catalog:${item.slug}`, query, [
    item.name,
    item.slug,
    item.summary,
    CATALOG_CATEGORY_LABELS[item.category],
    item.kind === "skill" ? "skill skills" : "mcp server tool tools",
    ...item.tags,
  ]);
}

function authNote(item: CatalogItemView): string | null {
  if (item.missing_keys.length > 0) {
    return `Needs ${item.missing_keys.join(", ")}`;
  }
  if (item.required_keys.length > 0) {
    return `Uses ${item.required_keys.join(", ")}`;
  }
  if (item.auth_kind === "oauth") {
    return "One-click OAuth";
  }
  return null;
}

export function KitCatalogSection({
  agentId,
  agentName,
  canInstall,
  allowedServerIds,
  allowedSkillIds,
  installedServers,
  installedSkills,
  focusSlug,
  onToggleAllowed,
  onRefresh,
}: {
  agentId: string;
  agentName: string;
  canInstall: boolean;
  allowedServerIds: Set<string>;
  allowedSkillIds: Set<string>;
  installedServers: McpServer[];
  installedSkills: Skill[];
  focusSlug?: string;
  onToggleAllowed: (kind: "mcp-servers" | "skills", id: string, on: boolean) => Promise<void>;
  onRefresh: () => Promise<unknown>;
}) {
  const queryClient = useQueryClient();
  const catalogQuery = useQuery({
    queryKey: qk.kitCatalog(),
    queryFn: () => worldApi.kitCatalog(),
    staleTime: 60_000,
  });
  const items = catalogQuery.data ?? EMPTY_CATALOG;
  const [search, setSearch] = useState(() => focusSlug ?? "");
  const [kindFilter, setKindFilter] = useState<"all" | CatalogItemKind>("all");
  const [categoryFilter, setCategoryFilter] = useState<"all" | CatalogCategory>("all");
  const [busySlug, setBusySlug] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ slug: string; text: string; tone: "ok" | "warn" | "error" } | null>(null);

  const filtered = useMemo(() => {
    const q = search.trim();
    const list = items.filter((item) => {
      if (kindFilter !== "all" && item.kind !== kindFilter) return false;
      if (categoryFilter !== "all" && item.category !== categoryFilter) return false;
      return true;
    });
    if (!q) return list;
    return list
      .map((item, index) => ({ item, index, score: catalogScore(item, q) }))
      .filter((match) => match.score > 0)
      .sort((a, b) => b.score - a.score || a.index - b.index)
      .map((match) => match.item);
  }, [items, search, kindFilter, categoryFilter]);

  const invalidateAll = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: qk.kitCatalog() }),
      queryClient.invalidateQueries({ queryKey: qk.connections() }),
      onRefresh(),
    ]);
  };

  const installItem = async (item: CatalogItemView) => {
    setBusySlug(item.slug);
    setFeedback(null);
    try {
      if (isServerOauth(item) && item.connector_provider) {
        const returnTo = typeof window !== "undefined" ? `${window.location.pathname}${window.location.search}` : "/app";
        const res = await worldApi.startConnection(item.connector_provider, { return_to: returnTo });
        if (res.mode === "oauth" && res.auth_url) {
          window.location.assign(res.auth_url);
          return;
        }
        if (res.mode === "fallback") {
          setFeedback({
            slug: item.slug,
            text: res.fallback_hint ?? res.reason ?? "Connect this app under Settings > Connections.",
            tone: "warn",
          });
          return;
        }
        await invalidateAll();
        setFeedback({ slug: item.slug, text: `Connected ${item.name}.`, tone: "ok" });
        return;
      }

      const res = await worldApi.installCatalogItem(item.slug, { agent_id: agentId });
      if (res.status === "needs_keys") {
        setFeedback({ slug: item.slug, text: res.message, tone: "warn" });
        return;
      }
      if (res.status === "needs_oauth") {
        requestSetup("connections");
        setFeedback({ slug: item.slug, text: res.message, tone: "warn" });
        return;
      }
      await invalidateAll();
      setFeedback({ slug: item.slug, text: res.message, tone: "ok" });
    } catch (err) {
      setFeedback({
        slug: item.slug,
        text: err instanceof Error ? err.message : `Could not install ${item.name}.`,
        tone: "error",
      });
    } finally {
      setBusySlug(null);
    }
  };

  const toggleItem = async (item: CatalogItemView, id: string, nextOn: boolean) => {
    setBusySlug(item.slug);
    setFeedback(null);
    try {
      await onToggleAllowed(item.kind === "skill" ? "skills" : "mcp-servers", id, nextOn);
      await queryClient.invalidateQueries({ queryKey: qk.kitCatalog() });
    } catch {
      setFeedback({ slug: item.slug, text: `Could not update ${item.name} for ${agentName}.`, tone: "error" });
    } finally {
      setBusySlug(null);
    }
  };

  if (catalogQuery.isPending && !catalogQuery.data) {
    return (
      <div className="rounded-xl border-2 border-w-line bg-w-paper/55 px-4 py-6">
        <Shimmer className="text-w-xs text-w-muted">Loading catalog...</Shimmer>
      </div>
    );
  }

  if (catalogQuery.isError) {
    return (
      <ErrorState
        title="Could not load the catalog"
        description="Check your connection and try again."
        onRetry={() => void catalogQuery.refetch()}
      />
    );
  }

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-52 flex-1">
          <MagnifyingGlass
            size={15}
            weight="bold"
            className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-w-muted"
          />
          <input
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search Linear, Sentry, Figma, Postgres, skills..."
            aria-label="Search tool and skill catalog"
            className={cn(INPUT, "h-9 w-full pr-8 pl-9 text-w-sm")}
          />
          {search && (
            <button
              type="button"
              onClick={() => setSearch("")}
              aria-label="Clear search"
              className={cn("absolute top-1/2 right-2 -translate-y-1/2 rounded p-1 text-w-muted hover:text-w-strong", FOCUS)}
            >
              <X size={13} weight="bold" />
            </button>
          )}
        </div>
        <Segmented
          ariaLabel="Catalog type"
          value={kindFilter}
          onChange={setKindFilter}
          options={[
            { value: "all", label: "All" },
            { value: "mcp_server", label: "MCP servers" },
            { value: "skill", label: "Skills" },
          ]}
        />
        <button
          type="button"
          onClick={() => requestView("marketplace")}
          className={BTN_SECONDARY_SM}
        >
          <Storefront size={14} weight="bold" />
          Marketplace
        </button>
      </div>

      <div className="flex flex-wrap items-center gap-1 border-b border-w-line pb-2" role="tablist" aria-label="Catalog category">
        {CATEGORIES.map((cat) => {
          const active = categoryFilter === cat.value;
          return (
            <button
              key={cat.value}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setCategoryFilter(cat.value)}
              className={cn(
                "rounded-md px-2.5 py-1 text-w-xs font-medium transition-colors",
                FOCUS,
                active
                  ? "bg-w-invert font-semibold text-w-oninvert"
                  : "text-w-muted hover:bg-w-sand/60 hover:text-w-strong",
              )}
            >
              {cat.label}
            </button>
          );
        })}
      </div>

      {filtered.length === 0 ? (
        <EmptyState
          icon={MagnifyingGlass}
          title="No matching tools or skills"
          description="Try a different keyword or switch back to all categories."
          action={
            (search.trim() || kindFilter !== "all" || categoryFilter !== "all") ? (
              <button
                type="button"
                onClick={() => {
                  setSearch("");
                  setKindFilter("all");
                  setCategoryFilter("all");
                }}
                className={BTN_SECONDARY_SM}
              >
                Reset filters
              </button>
            ) : undefined
          }
        />
      ) : (
        <ul className="divide-y divide-w-line/80 overflow-hidden rounded-xl border-2 border-w-line bg-w-paper/55">
          {filtered.map((item) => {
            const busy = busySlug === item.slug;
            const serverMatch = item.kind === "mcp_server" && item.installed_id
              ? installedServers.find((s) => s.id === item.installed_id) ?? null
              : null;
            const skillMatch = item.kind === "skill" && item.installed_id
              ? installedSkills.find((s) => s.id === item.installed_id) ?? null
              : null;
            const isGlobal = serverMatch?.scope === "global" || skillMatch?.scope === "global";
            const isAllowed = item.kind === "mcp_server"
              ? Boolean(item.installed_id && allowedServerIds.has(item.installed_id))
              : Boolean(item.installed_id && allowedSkillIds.has(item.installed_id));
            const serverOauth = isServerOauth(item);
            const note = authNote(item);
            const rowFeedback = feedback?.slug === item.slug ? feedback : null;
            const focused = Boolean(focusSlug && focusSlug.toLowerCase() === item.slug.toLowerCase());

            return (
              <li
                key={item.slug}
                className={cn(
                  "px-3.5 py-3 transition-colors hover:bg-w-sand/25",
                  focused && "bg-w-sand/40",
                )}
              >
                <div className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 flex-1 items-start gap-2.5">
                    <span className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-md border border-w-line bg-w-card text-w-strong">
                      {IntegrationMark({ id: item.connector_provider ?? item.slug, size: 15, className: "text-w-strong" }) ??
                        (item.kind === "skill" ? (
                          <BookOpen size={15} weight="duotone" />
                        ) : (
                          <Plugs size={15} weight="duotone" />
                        ))}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                        <span className="text-w-sm font-semibold text-w-strong">{item.name}</span>
                        <span className="text-w-2xs font-medium text-w-muted">
                          {item.kind === "skill" ? "Skill" : "MCP server"} · {CATALOG_CATEGORY_LABELS[item.category]}
                        </span>
                      </div>
                      <p className="mt-0.5 text-w-xs leading-relaxed text-w-text2">{item.summary}</p>
                      {note && (
                        <p className={cn("mt-1 font-mono text-w-2xs", item.missing_keys.length > 0 ? "text-w-warn" : "text-w-muted")}>
                          {note}
                        </p>
                      )}
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5 pt-0.5">
                    {item.installed ? (
                      serverOauth ? (
                        <button
                          type="button"
                          onClick={() => requestSetup("connections")}
                          className={BTN_SECONDARY_SM}
                        >
                          <CheckCircle size={14} weight="fill" className="text-w-ok" />
                          Connected
                        </button>
                      ) : isGlobal ? (
                        <span className="inline-flex h-8 items-center gap-1 rounded-md border border-w-line bg-w-sand/70 px-2.5 text-w-xs font-medium text-w-muted">
                          <Check size={13} weight="bold" className="text-w-ok" />
                          Everyone
                        </span>
                      ) : item.installed_id ? (
                        <button
                          type="button"
                          role="switch"
                          aria-checked={isAllowed}
                          disabled={busy}
                          onClick={() => void toggleItem(item, item.installed_id!, !isAllowed)}
                          className={cn(
                            CHUNKY,
                            "h-8 px-2.5 text-w-xs font-semibold",
                            isAllowed ? "bg-w-seafoam text-w-strong" : "bg-w-card hover:bg-w-sand",
                          )}
                        >
                          {busy ? "Saving..." : isAllowed ? "Allowed" : "Allow"}
                        </button>
                      ) : (
                        <span className="inline-flex h-8 items-center gap-1 text-w-xs font-medium text-w-ok">
                          <CheckCircle size={14} weight="fill" />
                          Installed
                        </span>
                      )
                    ) : serverOauth ? (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void installItem(item)}
                        className={BTN_PRIMARY_SM}
                      >
                        {busy ? "Connecting..." : "Connect"}
                      </button>
                    ) : item.missing_keys.length > 0 ? (
                      <button
                        type="button"
                        onClick={() => requestSetup("keys")}
                        className={BTN_SECONDARY_SM}
                      >
                        <Key size={13} weight="bold" />
                        Add key
                      </button>
                    ) : canInstall ? (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void installItem(item)}
                        className={BTN_PRIMARY_SM}
                      >
                        {busy ? "Installing..." : "Install"}
                      </button>
                    ) : (
                      <span className="text-w-2xs font-medium text-w-muted">Admin required</span>
                    )}
                  </div>
                </div>
                {rowFeedback && (
                  <p
                    className={cn(
                      "mt-2 pl-9 text-w-xs",
                      rowFeedback.tone === "error"
                        ? "text-w-danger"
                        : rowFeedback.tone === "warn"
                          ? "text-w-warn"
                          : "text-w-ok",
                    )}
                  >
                    {rowFeedback.text}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

export function CatalogCard({ slug }: { slug: string }) {
  const queryClient = useQueryClient();
  const normalized = slug.trim().toLowerCase().replace(/_/g, "-");
  const query = useQuery({
    queryKey: qk.kitCatalog(),
    queryFn: () => worldApi.kitCatalog(),
    staleTime: 60_000,
  });
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (query.isPending && !query.data) {
    return (
      <span className={CHAT_CARD}>
        <Shimmer className="text-w-xs text-w-muted">Checking catalog</Shimmer>
      </span>
    );
  }

  const item = query.data?.find((entry) => entry.slug === normalized) ?? null;
  if (!item) {
    return <span className="font-mono text-w-xs text-w-muted">catalog:{slug}</span>;
  }

  const serverOauth = isServerOauth(item);

  const runInstall = async () => {
    setBusy(true);
    setNote(null);
    setError(null);
    try {
      if (serverOauth && item.connector_provider) {
        const returnTo = typeof window !== "undefined" ? `${window.location.pathname}${window.location.search}` : "/app";
        const res = await worldApi.startConnection(item.connector_provider, { return_to: returnTo });
        if (res.mode === "oauth" && res.auth_url) {
          window.location.assign(res.auth_url);
          return;
        }
        if (res.mode === "fallback") {
          setNote(res.fallback_hint ?? res.reason ?? "Connect this app under Settings > Connections.");
          return;
        }
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: qk.kitCatalog() }),
          queryClient.invalidateQueries({ queryKey: qk.connections() }),
        ]);
        return;
      }

      const res = await worldApi.installCatalogItem(item.slug);
      if (res.status === "needs_keys") {
        setNote(res.message);
        return;
      }
      if (res.status === "needs_oauth") {
        requestSetup("connections");
        setNote(res.message);
        return;
      }
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: qk.kitCatalog() }),
        queryClient.invalidateQueries({ queryKey: qk.mcpLibrary() }),
        queryClient.invalidateQueries({ queryKey: qk.skillLibrary() }),
      ]);
      setNote(res.message);
    } catch (err) {
      setError(err instanceof Error ? err.message : `Could not install ${item.name}.`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <span className={CHAT_CARD}>
        <span aria-hidden className={CHAT_CARD_ICON}>
          {IntegrationMark({ id: item.connector_provider ?? item.slug, size: 15, className: "text-w-strong" }) ??
            (item.kind === "skill" ? (
              <BookOpen size={15} weight="duotone" />
            ) : (
              <Plugs size={15} weight="duotone" />
            ))}
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex flex-wrap items-baseline gap-x-2">
            <span className={cn(CHAT_CARD_TITLE, "inline")}>{item.name}</span>
            <span className="text-w-2xs font-medium text-w-muted">
              {item.kind === "skill" ? "Skill" : "MCP server"} · {CATALOG_CATEGORY_LABELS[item.category]}
            </span>
          </span>
          <span className={cn(CHAT_CARD_TEXT, "line-clamp-2")} title={item.summary}>{item.summary}</span>
          {item.missing_keys.length > 0 && !item.installed && (
            <span className="mt-1 block font-mono text-w-2xs text-w-warn">
              Needs {item.missing_keys.join(", ")}
            </span>
          )}

      <span className={CHAT_CARD_ACTIONS}>
        {item.installed ? (
          <span className="inline-flex h-7 items-center gap-1.5 px-1 text-w-xs font-semibold text-w-ok">
            <CheckCircle size={15} weight="fill" />
            {serverOauth ? "Connected" : "Installed"}
          </span>
        ) : serverOauth ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => void runInstall()}
            className={BTN_PRIMARY_SM}
          >
            {busy ? <Shimmer>Connecting</Shimmer> : "Connect"}
          </button>
        ) : item.missing_keys.length > 0 ? (
          <button
            type="button"
            onClick={() => requestSetup("keys")}
            className={BTN_PRIMARY_SM}
          >
            <Key size={13} weight="bold" />
            Add key
            <ArrowRight size={12} weight="bold" />
          </button>
        ) : (
          <button
            type="button"
            disabled={busy}
            onClick={() => void runInstall()}
            className={BTN_PRIMARY_SM}
          >
            {busy ? <Shimmer>Installing</Shimmer> : "Install"}
          </button>
        )}
        {item.installed && serverOauth && (
          <button
            type="button"
            onClick={() => requestSetup("connections")}
            className={BTN_SECONDARY_SM}
          >
            Manage
            <ArrowRight size={12} weight="bold" />
          </button>
        )}
      </span>

      {note && <span className="mt-1.5 block text-w-xs text-w-text2">{note}</span>}
      {error && <span role="alert" className="mt-1.5 block text-w-xs text-w-danger">{error}</span>}
        </span>
    </span>
  );
}
