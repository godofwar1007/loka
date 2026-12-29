"use client";

import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowRight,
  ArrowsClockwise,
  Check,
  CheckCircle,
  Copy,
  Key,
  LinkSimple,
  Plugs,
  Trash,
  WarningCircle,
  WebhooksLogo,
} from "@phosphor-icons/react";
import { IntegrationMark } from "../brand-marks";
import { qk } from "@/lib/query-keys";
import { cn } from "@/lib/utils";
import {
  worldApi,
  type ConnectionRecord,
  type ConnectionsOverview,
  type ConnectorSpec,
  type LinearWebhookResult,
  type WorldAgent,
} from "@/lib/world";
import { useCopy } from "@/lib/copy";
import { AgentFace } from "./channel-ui";
import { WSelect } from "./controls";
import { ErrorState } from "./error-ui";
import { InfoNote, SettingsCard, SettingsGroup } from "./settings-shell";
import { requestSetup } from "./setup-hint";
import { BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, BTN_SM, CHAT_CARD, CHAT_CARD_ACTIONS, CHAT_CARD_ICON, CHAT_CARD_LINK, CHAT_CARD_TEXT, CHAT_CARD_TITLE } from "./styles";
import { Shimmer } from "./work-ui";

export function canonicalConnectorKey(raw: string): string {
  const key = raw.trim().toLowerCase().replace(/-/g, "_");
  if (key === "calendar" || key === "gcal") return "google_calendar";
  if (key === "google_mail" || key === "mail") return "gmail";
  return key;
}

function ProviderIcon({ provider, size = 18 }: { provider: string; size?: number }) {
  const brand = IntegrationMark({ id: provider, size, className: "text-w-strong" });
  if (brand) return brand;
  return <Plugs size={size} weight="duotone" className="shrink-0 text-w-strong" />;
}

function levelLabel(level: string): string {
  switch (level) {
    case "read":
      return "Read";
    case "draft":
      return "Read & draft";
    case "write":
      return "Read & write";
    default:
      return "Off";
  }
}

function ConnectionSkeleton({ rows = 2 }: { rows?: number }) {
  return (
    <div className="space-y-3" aria-busy="true" aria-label="Loading connections">
      {Array.from({ length: rows }).map((_, i) => (
        <div key={i} className="rounded-xl border-2 border-w-line bg-w-card p-4">
          <div className="flex items-center gap-3">
            <div className="h-9 w-9 rounded-lg border-2 border-w-line bg-w-field" />
            <div className="min-w-0 flex-1 space-y-2">
              <div className="h-3.5 w-36 rounded bg-w-line" />
              <div className="h-3 w-64 max-w-full rounded bg-w-field" />
            </div>
            <div className="h-8 w-24 rounded-md bg-w-field" />
          </div>
        </div>
      ))}
    </div>
  );
}

function CopyLine({ label, value }: { label: string; value: string }) {
  const [copied, copy] = useCopy();
  return (
    <div className="flex items-center gap-2 rounded-md border-2 border-w-line bg-w-field px-2.5 py-1.5">
      <span className="shrink-0 text-w-xs font-medium text-w-muted">{label}</span>
      <code className="min-w-0 flex-1 truncate font-mono text-w-xs text-w-strong">{value}</code>
      <button
        type="button"
        onClick={() => copy(value)}
        className="inline-flex shrink-0 items-center gap-1 text-w-xs font-semibold text-w-link hover:underline"
      >
        {copied ? <Check size={12} weight="bold" /> : <Copy size={12} weight="bold" />}
        {copied ? "Copied" : "Copy"}
      </button>
    </div>
  );
}

export function ConnectCard({ provider }: { provider: string }) {
  const queryClient = useQueryClient();
  const normalized = canonicalConnectorKey(provider);
  const query = useQuery({
    queryKey: qk.connections(),
    queryFn: () => worldApi.connections(),
    staleTime: 15_000,
  });
  const [busy, setBusy] = useState(false);
  const [fallbackNote, setFallbackNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (query.isPending && !query.data) {
    return (
      <span className={CHAT_CARD}>
        <Shimmer className="text-w-xs text-w-muted">Checking connection</Shimmer>
      </span>
    );
  }

  const data = query.data;
  const spec = data?.catalog.find((c) => c.provider === normalized) ?? null;
  const conn = data?.connections.find((c) => c.provider === normalized) ?? null;

  if (!spec) {
    return <span className="font-mono text-w-xs text-w-muted">connect:{provider}</span>;
  }

  const start = async (useApiKey = false) => {
    setBusy(true);
    setError(null);
    setFallbackNote(null);
    try {
      const returnTo = typeof window !== "undefined" ? `${window.location.pathname}${window.location.search}` : "/app";
      const res = await worldApi.startConnection(spec.provider, {
        return_to: returnTo,
        use_api_key: useApiKey,
      });
      if (res.mode === "oauth" && res.auth_url) {
        window.location.assign(res.auth_url);
        return;
      }
      if (res.mode === "fallback") {
        setFallbackNote(res.fallback_hint ?? res.reason ?? "OAuth is not configured on this server yet.");
        return;
      }
      if (res.connection && data) {
        const nextList = [
          ...data.connections.filter((c) => c.provider !== res.connection!.provider),
          res.connection,
        ];
        queryClient.setQueryData<ConnectionsOverview>(qk.connections(), {
          ...data,
          connections: nextList,
        });
      } else {
        void queryClient.invalidateQueries({ queryKey: qk.connections() });
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not start connection. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const confirm = async () => {
    if (!conn) return;
    setBusy(true);
    setError(null);
    try {
      const updated = await worldApi.confirmConnection(conn.id);
      if (data) {
        queryClient.setQueryData<ConnectionsOverview>(qk.connections(), {
          ...data,
          connections: data.connections.map((c) => (c.id === updated.id ? updated : c)),
        });
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not confirm connection.");
    } finally {
      setBusy(false);
    }
  };

  if (conn && conn.state === "connected") {
    const account = conn.external_account_email || conn.external_account_label;
    return (
      <span className={cn(CHAT_CARD, "items-center py-2.5")}>
        <span aria-hidden className={CHAT_CARD_ICON}>
          <ProviderIcon provider={spec.provider} size={15} />
        </span>
        <span className="min-w-0 flex-1">
          <span className={cn(CHAT_CARD_TITLE, "flex items-center gap-1.5")}>
            <span className="truncate" title={account ?? undefined}>{spec.name} is connected{account ? ` (${account})` : ""}</span>
            <CheckCircle size={14} weight="fill" className="shrink-0 text-w-ok" />
          </span>
          <span className={CHAT_CARD_TEXT}>
            {conn.agents.length > 0
              ? `${conn.agents.length} ${conn.agents.length === 1 ? "agent has" : "agents have"} access`
              : "No agent has access yet"}
          </span>
        </span>
        <button
          type="button"
          onClick={() => requestSetup("connections")}
          className={cn(BTN_SECONDARY_SM, "shrink-0")}
        >
          Manage
          <ArrowRight size={12} weight="bold" />
        </button>
      </span>
    );
  }

  if (conn && conn.state === "pending") {
    return (
      <span className={CHAT_CARD}>
        <span aria-hidden className={CHAT_CARD_ICON}>
          <ProviderIcon provider={spec.provider} size={15} />
        </span>
        <span className="min-w-0 flex-1">
          <span className={CHAT_CARD_TITLE}>Finish signing in to {spec.name}</span>
          <span className={CHAT_CARD_TEXT}>
            {conn.external_account_label || "Sign in when an agent first uses it, then mark it connected."}
          </span>
        <span className={CHAT_CARD_ACTIONS}>
          <button
            type="button"
            disabled={busy}
            onClick={() => void confirm()}
            className={BTN_PRIMARY_SM}
          >
            <Check size={13} weight="bold" />
            {busy ? "Saving..." : "Mark connected"}
          </button>
          <button
            type="button"
            onClick={() => requestSetup("connections")}
            className={CHAT_CARD_LINK}
          >
            Manage
          </button>
        </span>
        {error && (
          <span role="alert" className="mt-1.5 block text-w-xs text-w-danger">
            {error}
          </span>
        )}
        </span>
      </span>
    );
  }

  const needsReauth = conn?.state === "needs_reauth";

  return (
    <span role="group" aria-label={`Connect ${spec.name}`} className={CHAT_CARD}>
      <span aria-hidden className={cn(CHAT_CARD_ICON, needsReauth && "text-w-warn")}>
        {needsReauth ? <WarningCircle size={15} weight="fill" /> : <ProviderIcon provider={spec.provider} size={15} />}
      </span>
      <span className="min-w-0 flex-1">
        <span className={CHAT_CARD_TITLE}>{needsReauth ? `Reconnect ${spec.name}` : `Connect ${spec.name}`}</span>
        <span className={CHAT_CARD_TEXT}>{needsReauth && conn?.last_error ? conn.last_error : spec.summary}</span>
      <span className={CHAT_CARD_ACTIONS}>
        <button
          type="button"
          disabled={busy}
          onClick={() => void start(false)}
          className={BTN_PRIMARY_SM}
        >
          <LinkSimple size={13} weight="bold" />
          {busy ? <Shimmer>Connecting</Shimmer> : needsReauth ? "Reconnect" : "Connect"}
        </button>
        {spec.auth_mode === "mcp_oauth" && spec.api_key_env && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void start(true)}
            className={BTN_SECONDARY_SM}
          >
            <Key size={13} weight="bold" />
            Use API key
          </button>
        )}
        <button
          type="button"
          onClick={() => requestSetup("connections")}
          className={CHAT_CARD_LINK}
        >
          Connections
        </button>
      </span>
      {fallbackNote && (
        <span className="mt-2 block rounded-md border border-w-line bg-w-field px-2.5 py-2 text-w-xs text-w-text2">
          {fallbackNote}
        </span>
      )}
      {error && (
        <span role="alert" className="mt-1.5 block text-w-xs text-w-danger">
          {error}
        </span>
      )}
      </span>
    </span>
  );
}

function ConnectorCard({
  spec,
  connection,
  agents,
  googleConfigured,
  focused,
  onOverviewChange,
}: {
  spec: ConnectorSpec;
  connection: ConnectionRecord | null;
  agents: WorldAgent[];
  googleConfigured: boolean;
  focused: boolean;
  onOverviewChange: (updater: (prev: ConnectionsOverview) => ConnectionsOverview) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [grantBusy, setGrantBusy] = useState<string | null>(null);
  const [webhookBusy, setWebhookBusy] = useState(false);
  const [webhook, setWebhook] = useState<LinearWebhookResult | null>(null);
  const [fallbackNote, setFallbackNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const connect = async (useApiKey = false) => {
    setBusy(true);
    setError(null);
    setFallbackNote(null);
    try {
      const res = await worldApi.startConnection(spec.provider, {
        return_to: "/app",
        use_api_key: useApiKey,
      });
      if (res.mode === "oauth" && res.auth_url) {
        window.location.assign(res.auth_url);
        return;
      }
      if (res.mode === "fallback") {
        setFallbackNote(res.fallback_hint ?? res.reason ?? "OAuth is not configured on this server.");
        return;
      }
      if (res.connection) {
        const saved = res.connection;
        onOverviewChange((prev) => ({
          ...prev,
          connections: [...prev.connections.filter((c) => c.provider !== saved.provider), saved],
        }));
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not connect. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async () => {
    if (!connection) return;
    const removed = connection;
    setBusy(true);
    setError(null);
    onOverviewChange((prev) => ({
      ...prev,
      connections: prev.connections.filter((c) => c.id !== removed.id),
    }));
    try {
      await worldApi.disconnectConnection(removed.id);
    } catch (e) {
      onOverviewChange((prev) => ({
        ...prev,
        connections: [...prev.connections, removed],
      }));
      setError(e instanceof Error ? e.message : "Could not disconnect. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const changeGrant = async (agentId: string, nextLevel: string) => {
    if (!connection) return;
    const levelValue = nextLevel === "off" ? null : nextLevel;
    const previous = connection;
    const optimistic: ConnectionRecord = {
      ...connection,
      agents: levelValue
        ? [...connection.agents.filter((a) => a.agent_id !== agentId), { agent_id: agentId, level: levelValue }]
        : connection.agents.filter((a) => a.agent_id !== agentId),
    };
    setGrantBusy(agentId);
    setError(null);
    onOverviewChange((prev) => ({
      ...prev,
      connections: prev.connections.map((c) => (c.id === connection.id ? optimistic : c)),
    }));
    try {
      const updated = await worldApi.setConnectionAgentGrant(connection.id, agentId, levelValue);
      onOverviewChange((prev) => ({
        ...prev,
        connections: prev.connections.map((c) => (c.id === updated.id ? updated : c)),
      }));
    } catch (e) {
      onOverviewChange((prev) => ({
        ...prev,
        connections: prev.connections.map((c) => (c.id === previous.id ? previous : c)),
      }));
      setError(e instanceof Error ? e.message : "Could not update agent access.");
    } finally {
      setGrantBusy(null);
    }
  };

  const createWebhook = async () => {
    setWebhookBusy(true);
    setError(null);
    try {
      const created = await worldApi.createLinearWebhook({});
      setWebhook(created);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not create Linear webhook.");
    } finally {
      setWebhookBusy(false);
    }
  };

  const confirm = async () => {
    if (!connection) return;
    setBusy(true);
    setError(null);
    try {
      const updated = await worldApi.confirmConnection(connection.id);
      onOverviewChange((prev) => ({
        ...prev,
        connections: prev.connections.map((c) => (c.id === updated.id ? updated : c)),
      }));
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not confirm connection.");
    } finally {
      setBusy(false);
    }
  };

  const isConnected = connection?.state === "connected";
  const isPending = connection?.state === "pending";
  const needsReauth = connection?.state === "needs_reauth";
  const accountText = connection?.external_account_email || connection?.external_account_label || null;
  const grantOptions = [
    { value: "off", label: "Off" },
    ...spec.access_levels.map((level) => ({ value: level, label: levelLabel(level) })),
  ];

  return (
    <div
      className={cn(
        "rounded-xl border-2 bg-w-card transition-colors",
        focused ? "border-w-teal ring-2 ring-w-teal/25" : "border-w-line2",
      )}
    >
      <div className="flex flex-wrap items-start gap-3 p-4">
        <span className="grid h-10 w-10 shrink-0 place-items-center rounded-lg border-2 border-w-line bg-w-field">
          <ProviderIcon provider={spec.provider} size={20} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-w-base font-semibold text-w-strong">{spec.name}</h3>
            {isConnected && (
              <span className="inline-flex items-center gap-1 text-w-xs font-semibold text-w-ok">
                <CheckCircle size={14} weight="fill" />
                Connected{accountText ? ` - ${accountText}` : ""}
              </span>
            )}
            {isPending && (
              <span className="inline-flex items-center gap-1 text-w-xs font-semibold text-w-warn">
                <WarningCircle size={14} weight="fill" />
                {accountText || "Finish sign-in"}
              </span>
            )}
            {needsReauth && (
              <span className="inline-flex items-center gap-1 text-w-xs font-semibold text-w-warn">
                <WarningCircle size={14} weight="fill" />
                Reconnect required
              </span>
            )}
          </div>
          <p className="mt-0.5 text-w-sm text-w-text2">{spec.summary}</p>
          {needsReauth && connection?.last_error && (
            <p className="mt-1 text-w-xs text-w-warn">{connection.last_error}</p>
          )}
          {spec.auth_mode === "server_oauth" && !googleConfigured && !isConnected && spec.fallback_hint && (
            <p className="mt-1.5 text-w-xs text-w-muted">{spec.fallback_hint}</p>
          )}
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          {isPending && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void confirm()}
              className={BTN_PRIMARY_SM}
            >
              <Check size={13} weight="bold" />
              {busy ? "Saving..." : "Mark connected"}
            </button>
          )}
          {!isConnected && !isPending && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void connect(false)}
              className={BTN_PRIMARY_SM}
            >
              {needsReauth ? <ArrowsClockwise size={13} weight="bold" /> : <LinkSimple size={13} weight="bold" />}
              {busy ? "Connecting..." : needsReauth ? "Reconnect" : "Connect"}
            </button>
          )}
          {!isConnected && !isPending && spec.auth_mode === "mcp_oauth" && spec.api_key_env && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void connect(true)}
              className={BTN_SECONDARY_SM}
            >
              <Key size={13} weight="bold" />
              API key
            </button>
          )}
          {connection && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void disconnect()}
              className={cn(BTN_DANGER, BTN_SM)}
            >
              <Trash size={13} weight="bold" />
              Disconnect
            </button>
          )}
        </div>
      </div>

      {connection && agents.length > 0 && (
        <div className="border-t-2 border-w-line px-4 py-3">
          <p className="mb-2 text-w-xs font-semibold text-w-muted">Agent access</p>
          <ul className="divide-y divide-w-line">
            {agents.map((agent) => {
              const current = connection.agents.find((a) => a.agent_id === agent.id)?.level ?? "off";
              return (
                <li key={agent.id} className="flex items-center justify-between gap-3 py-2 first:pt-0 last:pb-0">
                  <span className="flex min-w-0 items-center gap-2">
                    <AgentFace agent={agent} size={22} />
                    <span className="truncate text-w-sm font-medium text-w-text">{agent.name}</span>
                  </span>
                  <WSelect
                    size="sm"
                    className="w-36"
                    ariaLabel={`${spec.name} access for ${agent.name}`}
                    value={current}
                    disabled={grantBusy === agent.id}
                    options={grantOptions}
                    onChange={(next) => void changeGrant(agent.id, next)}
                  />
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {spec.supports_webhook && (
        <div className="border-t-2 border-w-line px-4 py-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-w-xs text-w-text2">
              Receive instant {spec.name} events with zero-AI webhook filtering.
            </span>
            <button
              type="button"
              disabled={webhookBusy}
              onClick={() => void createWebhook()}
              className={BTN_SECONDARY_SM}
            >
              <WebhooksLogo size={13} weight="bold" />
              {webhookBusy ? "Creating..." : "Create Linear webhook"}
            </button>
          </div>
          {webhook && (
            <div className="mt-3 space-y-2 rounded-lg border-2 border-w-line bg-w-paper p-3">
              <p className="text-w-xs font-semibold text-w-strong">
                Linear webhook created (secret shown once)
              </p>
              {webhook.webhook_url && <CopyLine label="URL" value={webhook.webhook_url} />}
              <CopyLine label="Secret" value={webhook.secret} />
              <p className="text-w-xs text-w-muted">{webhook.setup}</p>
            </div>
          )}
        </div>
      )}

      {fallbackNote && (
        <div className="border-t-2 border-w-line px-4 py-3 text-w-xs text-w-text2">
          {fallbackNote}
        </div>
      )}
      {error && (
        <p role="alert" className="border-t-2 border-w-line px-4 py-2.5 text-w-xs text-w-danger">
          {error}
        </p>
      )}
    </div>
  );
}

export function ConnectionsSection({
  ownerId,
  focusProvider,
}: {
  ownerId: string;
  focusProvider?: string;
}) {
  const queryClient = useQueryClient();
  const connectionsQuery = useQuery({
    queryKey: qk.connections(),
    queryFn: () => worldApi.connections(),
  });
  const agentsQuery = useQuery({
    queryKey: qk.agents(),
    queryFn: () => worldApi.agents(),
  });

  const ownAgents = (agentsQuery.data ?? []).filter(
    (a) => a.owner_user_id === ownerId && !a.archived_at,
  );

  if (connectionsQuery.isPending && !connectionsQuery.data) {
    return <ConnectionSkeleton rows={4} />;
  }

  if (connectionsQuery.isError || !connectionsQuery.data) {
    return (
      <ErrorState
        title="Connections could not load"
        description="Check your connection and try again."
        onRetry={() => void connectionsQuery.refetch()}
      />
    );
  }

  const data = connectionsQuery.data;
  const focusNormalized = focusProvider ? canonicalConnectorKey(focusProvider) : undefined;

  const updateOverview = (updater: (prev: ConnectionsOverview) => ConnectionsOverview) => {
    queryClient.setQueryData<ConnectionsOverview>(qk.connections(), (prev) =>
      prev ? updater(prev) : prev,
    );
  };

  return (
    <div className="space-y-6 motion-safe:animate-w-fade">
      <InfoNote>
        Tokens stay encrypted on the Loka server and never reach coding tools.
      </InfoNote>
      <div className="space-y-3">
        {data.catalog.map((spec) => {
          const connection = data.connections.find((c) => c.provider === spec.provider) ?? null;
          return (
            <ConnectorCard
              key={spec.provider}
              spec={spec}
              connection={connection}
              agents={ownAgents}
              googleConfigured={data.oauth_configured.google}
              focused={focusNormalized === spec.provider}
              onOverviewChange={updateOverview}
            />
          );
        })}
      </div>
      <SettingsGroup
        title="Zero-AI schedule checks"
        description="Agents can check meetings or inbox queries without an AI turn and wake only on a match."
      >
        <SettingsCard>
          <p className="text-w-xs leading-relaxed text-w-text2">
            Ask an agent: &ldquo;Check my calendar every 15 minutes and wake me only when a meeting starts in the next 10 minutes&rdquo; or &ldquo;Watch my Gmail for invoices and create a to-do when a new one arrives.&rdquo;
          </p>
        </SettingsCard>
      </SettingsGroup>
    </div>
  );
}
