import type { AgentAccessScope, MessageWindowMode } from "./world-cache-guard.ts";

export interface ScopedReportFilter {
  query?: string;
  folder?: string;
  tag?: string;
  limit?: number;
}

export const qk = {
  worldRoot: () => ["world"] as const,
  worldScope: (scopeTag: string) => ["world", "scoped", scopeTag] as const,
  scoped: (scopeTag: string) => ({
    root: () => ["world", "scoped", scopeTag] as const,
    agents: () => ["world", "scoped", scopeTag, "agents"] as const,
    items: () => ["world", "scoped", scopeTag, "items"] as const,
    todos: () => ["world", "scoped", scopeTag, "todos"] as const,
    notifications: () => ["world", "scoped", scopeTag, "notifications"] as const,
    needsInput: () => ["world", "scoped", scopeTag, "needs-input"] as const,
    agentNeedsInput: (agentId: string) => ["world", "scoped", scopeTag, "needs-input", "agent", agentId] as const,
    inputTags: () => ["world", "scoped", scopeTag, "input-tags"] as const,
    schedules: (agentId: string) => ["world", "scoped", scopeTag, "agent", agentId, "schedules"] as const,
    agentMessages: (agentId: string, access: AgentAccessScope, mode: MessageWindowMode = "latest") =>
      mode === "latest"
        ? (["world", "scoped", scopeTag, "messages", "agent", agentId, access, "latest"] as const)
        : (["world", "scoped", scopeTag, "messages", "agent", agentId, access, "around", mode.around] as const),
    channels: () => ["world", "scoped", scopeTag, "channels"] as const,
    people: () => ["world", "scoped", scopeTag, "people"] as const,
    channelDetail: (channelId: string) => ["world", "scoped", scopeTag, "channel", channelId, "detail"] as const,
    channelMessages: (channelId: string) => ["world", "scoped", scopeTag, "channel", channelId, "messages"] as const,
    quests: () => ["world", "scoped", scopeTag, "quests"] as const,
    questRoom: (taskId: string) => ["world", "scoped", scopeTag, "quest", taskId, "room"] as const,
    taskReasoning: (taskId: string) => ["world", "scoped", scopeTag, "quest", taskId, "reasoning"] as const,
    runText: (runId: string) => ["world", "scoped", scopeTag, "run", runId, "text"] as const,
    runEvents: (runId: string) => ["world", "scoped", scopeTag, "run", runId, "events"] as const,
    homeReports: (kind: "doc" | "canvas") => ["world", "scoped", scopeTag, "home-reports", kind] as const,
    reports: (collection: "reports" | "workspaces", filter?: ScopedReportFilter) =>
      filter
        ? (["world", "scoped", scopeTag, "reports", collection, filter.query ?? "", filter.folder ?? "", filter.tag ?? "", filter.limit ?? 0] as const)
        : (["world", "scoped", scopeTag, "reports", collection] as const),
    reportDetail: (reportId: string) => ["world", "scoped", scopeTag, "report", reportId, "detail"] as const,
    reportRevisions: (reportId: string) => ["world", "scoped", scopeTag, "report", reportId, "revisions"] as const,
    reportRevision: (reportId: string, revision: number) =>
      ["world", "scoped", scopeTag, "report", reportId, "revision", revision] as const,
  }),
  org: {
    all: () => ["world", "org"] as const,
    list: () => ["world", "org", "list"] as const,
    members: () => ["world", "org", "members"] as const,
    settings: () => ["world", "org", "settings"] as const,
    invites: () => ["world", "org", "invites"] as const,
    audit: () => ["world", "org", "audit"] as const,
    plan: () => ["world", "org", "plan"] as const,
  },
  account: () => ["world", "account"] as const,
  tokens: () => ["world", "tokens"] as const,
  flags: () => ["world", "flags"] as const,
  agents: () => ["world", "agents"] as const,
  devices: () => ["world", "devices"] as const,
  people: () => ["world", "people"] as const,
  environment: (ownerId: string) => ["world", "environment", ownerId] as const,
  commandRules: (ownerId: string) => ["world", "command-rules", ownerId] as const,
  hostPermissions: (ownerId: string) => ["world", "host-permissions", ownerId] as const,
  sharedKeys: () => ["world", "shared-keys"] as const,
  github: () => ["world", "github"] as const,
  connections: () => ["world", "connections"] as const,
  terminalFonts: () => ["desktop", "terminal-fonts"] as const,
  backends: () => ["world", "backends"] as const,
  mcpLibrary: () => ["world", "kit", "mcp-library"] as const,
  skillLibrary: () => ["world", "kit", "skill-library"] as const,
  kitCatalog: () => ["world", "kit", "catalog"] as const,
  sharedKits: () => ["world", "shared-kits"] as const,
  marketplace: (key = "all") => ["world", "marketplace", key] as const,
  adminMarketplace: () => ["world", "admin", "marketplace"] as const,
  agent: {
    all: (id: string) => ["world", "agent", id] as const,
    subscriptions: (id: string) => ["world", "agent", id, "subscriptions"] as const,
    watches: (id: string) => ["world", "agent", id, "watches"] as const,
    feeds: (id: string) => ["world", "agent", id, "feeds"] as const,
    schedules: (id: string) => ["world", "agent", id, "schedules"] as const,
    usage: (id: string) => ["world", "agent", id, "usage"] as const,
    crewPreview: (id: string, runnerId: string | null, cli: string, model: string) => ["world", "agent", id, "crew-preview", runnerId, cli, model] as const,
    efforts: (id: string, cli?: string, model?: string) => ["world", "agent", id, "efforts", cli ?? "", model ?? ""] as const,
    effortsAll: (id: string) => ["world", "agent", id, "efforts"] as const,
    kit: (id: string) => ["world", "agent", id, "kit"] as const,
    context: (id: string) => ["world", "agent", id, "context"] as const,
  },
};
