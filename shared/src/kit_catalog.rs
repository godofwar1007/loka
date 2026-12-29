use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::connectors::{
    self, AuthMode, PROVIDER_GMAIL, PROVIDER_GOOGLE_CALENDAR, PROVIDER_LINEAR, PROVIDER_NOTION,
};
use crate::environment::{secret_reference_names, validate_mcp_transport};
use crate::world::{builtin_skill, parse_skill_markdown, WorldStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogItemKind {
    McpServer,
    Skill,
}

impl CatalogItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::McpServer => "mcp_server",
            Self::Skill => "skill",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "mcp_server" | "mcp" | "server" | "tool" | "tools" => Some(Self::McpServer),
            "skill" | "skills" => Some(Self::Skill),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogCategory {
    Engineering,
    Productivity,
    Communication,
    Data,
    Design,
    Research,
    Automation,
}

impl CatalogCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Engineering => "engineering",
            Self::Productivity => "productivity",
            Self::Communication => "communication",
            Self::Data => "data",
            Self::Design => "design",
            Self::Research => "research",
            Self::Automation => "automation",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "engineering" | "code" | "dev" | "devtools" => Some(Self::Engineering),
            "productivity" | "project_tracking" | "docs" | "calendar" => Some(Self::Productivity),
            "communication" | "email" | "chat" | "messaging" => Some(Self::Communication),
            "data" | "database" | "analytics" => Some(Self::Data),
            "design" | "ui" => Some(Self::Design),
            "research" | "web" | "knowledge" => Some(Self::Research),
            "automation" | "workflow" | "workflows" => Some(Self::Automation),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogAuthKind {
    None,
    Oauth,
    ApiKey,
}

impl CatalogAuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Oauth => "oauth",
            Self::ApiKey => "api_key",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogInstallStatus {
    Installed,
    AlreadyInstalled,
    NeedsOauth,
    NeedsKeys,
}

#[derive(Debug, Clone, Copy)]
pub enum CatalogPayload {
    Connector(&'static str),
    McpCommand {
        command: &'static str,
        args: &'static [&'static str],
        env: &'static [(&'static str, &'static str)],
    },
    BuiltinSkill(&'static str),
    CuratedSkill(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct CatalogSpec {
    pub slug: &'static str,
    pub name: &'static str,
    pub kind: CatalogItemKind,
    pub category: CatalogCategory,
    pub summary: &'static str,
    pub tags: &'static [&'static str],
    pub auth_kind: CatalogAuthKind,
    pub required_keys: &'static [&'static str],
    pub connector_provider: Option<&'static str>,
    pub payload: CatalogPayload,
}

impl CatalogSpec {
    pub fn install_spec(&self) -> Value {
        match self.payload {
            CatalogPayload::Connector(provider) => {
                if let Some(def) = connectors::mcp_definition(provider, false) {
                    def
                } else {
                    json!({
                        "connector": provider,
                        "auth": "oauth",
                    })
                }
            }
            CatalogPayload::McpCommand { command, args, env } => {
                let mut map = serde_json::Map::new();
                map.insert("command".into(), json!(command));
                map.insert("args".into(), json!(args));
                if !env.is_empty() {
                    let env_map: serde_json::Map<String, Value> = env
                        .iter()
                        .map(|(k, v)| ((*k).to_string(), json!(v)))
                        .collect();
                    map.insert("env".into(), Value::Object(env_map));
                }
                Value::Object(map)
            }
            CatalogPayload::BuiltinSkill(name) => json!({
                "skill_name": name,
                "builtin": true,
            }),
            CatalogPayload::CuratedSkill(_) => json!({
                "skill_name": self.slug,
                "builtin": false,
            }),
        }
    }

    pub fn skill_markdown(&self) -> Option<&'static str> {
        match self.payload {
            CatalogPayload::BuiltinSkill(name) => builtin_skill(name),
            CatalogPayload::CuratedSkill(body) => Some(body),
            _ => None,
        }
    }

    pub fn mcp_server_name(&self) -> &'static str {
        if let Some(provider) = self.connector_provider {
            if let Some(connector) = connectors::find_connector(provider) {
                if let Some(name) = connector.mcp_server_name {
                    return name;
                }
            }
        }
        self.slug
    }

    pub fn is_server_oauth(&self) -> bool {
        self.connector_provider
            .and_then(connectors::find_connector)
            .is_some_and(|c| c.auth_mode == AuthMode::ServerOauth)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItemView {
    pub slug: String,
    pub name: String,
    pub kind: CatalogItemKind,
    pub category: CatalogCategory,
    pub summary: String,
    pub tags: Vec<String>,
    pub auth_kind: CatalogAuthKind,
    pub required_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_provider: Option<String>,
    pub install_spec: Value,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_id: Option<Uuid>,
    pub missing_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogInstallResponse {
    pub status: CatalogInstallStatus,
    pub slug: String,
    pub kind: CatalogItemKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_agent_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_provider: Option<String>,
    pub missing_keys: Vec<String>,
    pub message: String,
}

const SKILL_CODE_REVIEW: &str = "\
---
name: code-review
description: Review pull requests and diffs for correctness, regressions, edge cases and maintainability with concrete file and line references.
---
# Code review

Inspect the full diff before commenting.

## Priorities
1. Correctness and edge cases: null handling, off-by-one errors, race conditions, error propagation and transaction boundaries.
2. Security: auth checks, tenant isolation, input validation and secret handling.
3. Regressions: broken contracts, missing migrations, unhandled backwards compatibility and stale callers.
4. Maintainability: dead code, duplicated logic and unclear control flow.

## Output
- Rank findings by user impact (blocking first, minor notes last).
- Cite exact file paths, symbols and line numbers.
- Skip style nits that linters already enforce.
";

const SKILL_SECURITY_AUDIT: &str = "\
---
name: security-audit
description: Audit repositories, diffs and dependencies for injection bugs, auth bypasses, leaked secrets and vulnerable packages.
---
# Security audit

Run the ecosystem audit command when available (`npm audit --omit=dev`, `cargo audit`, `pip-audit`, `govulncheck ./...`).

## Checklist
- Secrets: no hardcoded tokens, keys or credentials in code, tests or config.
- Access control: verify org, owner and role checks on every read and write route.
- Injection: check SQL queries, shell invocations, SSRF targets and HTML rendering.
- Dependencies: flag critical or high severity CVEs with remediation versions.

Report exact paths, reproduction conditions and minimal fixes.
";

const SKILL_INCIDENT_POSTMORTEM: &str = "\
---
name: incident-postmortem
description: Turn outage timelines, alerts and logs into a blameless postmortem page with root cause, timeline and concrete follow-ups.
---
# Incident postmortem

Produce a crisp, blameless postmortem focused on system causes.

## Structure
1. Summary: customer impact, duration and severity in three sentences.
2. Timeline: UTC timestamps for detection, mitigation and full recovery.
3. Root cause: the trigger and the underlying structural weakness.
4. What worked and what failed: alerts, runbooks, rollbacks and communication.
5. Follow-up actions: specific, owned prevention items with clear verification criteria.
";

pub const CATALOG: &[CatalogSpec] = &[
    CatalogSpec {
        slug: "linear",
        name: "Linear",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Productivity,
        summary: "Search, create and update Linear issues, projects and cycles via MCP.",
        tags: &["issues", "tickets", "project tracking", "sprint", "roadmap", "bugs", "backlog", "linear"],
        auth_kind: CatalogAuthKind::Oauth,
        required_keys: &[],
        connector_provider: Some(PROVIDER_LINEAR),
        payload: CatalogPayload::Connector(PROVIDER_LINEAR),
    },
    CatalogSpec {
        slug: "notion",
        name: "Notion",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Productivity,
        summary: "Search, read and update Notion pages and databases through Notion MCP.",
        tags: &["docs", "wiki", "notes", "pages", "knowledge base", "databases", "notion"],
        auth_kind: CatalogAuthKind::Oauth,
        required_keys: &[],
        connector_provider: Some(PROVIDER_NOTION),
        payload: CatalogPayload::Connector(PROVIDER_NOTION),
    },
    CatalogSpec {
        slug: "google-calendar",
        name: "Google Calendar",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Productivity,
        summary: "List, search and create calendar events with zero-AI schedule checks.",
        tags: &["calendar", "meetings", "schedule", "events", "availability", "gcal", "google"],
        auth_kind: CatalogAuthKind::Oauth,
        required_keys: &[],
        connector_provider: Some(PROVIDER_GOOGLE_CALENDAR),
        payload: CatalogPayload::Connector(PROVIDER_GOOGLE_CALENDAR),
    },
    CatalogSpec {
        slug: "gmail",
        name: "Gmail",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Communication,
        summary: "Search email threads, read messages and prepare drafts without exposing tokens.",
        tags: &["email", "inbox", "mail", "drafts", "threads", "messages", "gmail", "google"],
        auth_kind: CatalogAuthKind::Oauth,
        required_keys: &[],
        connector_provider: Some(PROVIDER_GMAIL),
        payload: CatalogPayload::Connector(PROVIDER_GMAIL),
    },
    CatalogSpec {
        slug: "slack",
        name: "Slack",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Communication,
        summary: "Read channels, inspect threads and post messages in Slack workspaces.",
        tags: &["chat", "channels", "messages", "threads", "team", "communication", "slack"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["SLACK_BOT_TOKEN"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@modelcontextprotocol/server-slack"],
            env: &[("SLACK_BOT_TOKEN", "${secret:SLACK_BOT_TOKEN}")],
        },
    },
    CatalogSpec {
        slug: "github",
        name: "GitHub",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Browse repositories, inspect pull requests, triage issues and search code on GitHub.",
        tags: &["git", "repos", "pull requests", "issues", "code", "ci", "actions", "github"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["GITHUB_PERSONAL_ACCESS_TOKEN"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@modelcontextprotocol/server-github"],
            env: &[("GITHUB_PERSONAL_ACCESS_TOKEN", "${secret:GITHUB_PERSONAL_ACCESS_TOKEN}")],
        },
    },
    CatalogSpec {
        slug: "sentry",
        name: "Sentry",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Inspect error logs, stack traces, release regressions and live production issues in Sentry.",
        tags: &["errors", "error logs", "crashes", "stack traces", "exceptions", "monitoring", "alerts", "sentry"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["SENTRY_AUTH_TOKEN"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@sentry/mcp-server"],
            env: &[("SENTRY_AUTH_TOKEN", "${secret:SENTRY_AUTH_TOKEN}")],
        },
    },
    CatalogSpec {
        slug: "vercel",
        name: "Vercel",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Check deployments, preview URLs, build logs and project settings on Vercel.",
        tags: &["deploy", "deployments", "hosting", "preview", "logs", "frontend", "nextjs", "vercel"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["VERCEL_API_TOKEN"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "vercel-mcp"],
            env: &[("VERCEL_API_TOKEN", "${secret:VERCEL_API_TOKEN}")],
        },
    },
    CatalogSpec {
        slug: "figma",
        name: "Figma",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Design,
        summary: "Read Figma design files, frames, layout tokens and component specs directly in agent turns.",
        tags: &["design", "design files", "ui", "wireframes", "prototypes", "components", "tokens", "figma"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["FIGMA_API_KEY"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "figma-developer-mcp", "--stdio"],
            env: &[("FIGMA_API_KEY", "${secret:FIGMA_API_KEY}")],
        },
    },
    CatalogSpec {
        slug: "postgres",
        name: "PostgreSQL",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Data,
        summary: "Inspect table schemas and run read-only SQL queries against PostgreSQL databases.",
        tags: &["database", "sql", "query", "schema", "tables", "analytics", "postgres", "postgresql"],
        auth_kind: CatalogAuthKind::ApiKey,
        required_keys: &["DATABASE_URL"],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@modelcontextprotocol/server-postgres"],
            env: &[("DATABASE_URL", "${secret:DATABASE_URL}")],
        },
    },
    CatalogSpec {
        slug: "playwright",
        name: "Playwright Browser",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Automate real browser flows, inspect rendered pages, run end-to-end checks and capture screenshots.",
        tags: &["browser", "automation", "testing", "e2e", "screenshots", "web", "scraping", "playwright"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@playwright/mcp@latest"],
            env: &[],
        },
    },
    CatalogSpec {
        slug: "context7",
        name: "Context7 Docs",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Research,
        summary: "Fetch up-to-date library documentation and API references directly into agent context.",
        tags: &["docs", "documentation", "libraries", "api reference", "sdk", "up-to-date", "context7"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@upstash/context7-mcp"],
            env: &[],
        },
    },
    CatalogSpec {
        slug: "fetch",
        name: "Web Fetch",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Research,
        summary: "Fetch web pages and convert HTML documentation or articles into clean markdown.",
        tags: &["http", "web", "scrape", "read webpage", "markdown", "url", "articles", "fetch"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "uvx",
            args: &["mcp-server-fetch"],
            env: &[],
        },
    },
    CatalogSpec {
        slug: "filesystem",
        name: "Filesystem",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Engineering,
        summary: "Read, search and inspect local directories and project files through MCP.",
        tags: &["files", "folders", "local", "read", "write", "directory", "filesystem"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@modelcontextprotocol/server-filesystem", "."],
            env: &[],
        },
    },
    CatalogSpec {
        slug: "memory",
        name: "Knowledge Graph Memory",
        kind: CatalogItemKind::McpServer,
        category: CatalogCategory::Productivity,
        summary: "Store and query structured entities, relationships and facts across agent turns.",
        tags: &["knowledge graph", "entities", "recall", "notes", "context", "memory"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::McpCommand {
            command: "npx",
            args: &["-y", "@modelcontextprotocol/server-memory"],
            env: &[],
        },
    },
    CatalogSpec {
        slug: "suggest-quests",
        name: "Suggest Tasks",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Automation,
        summary: "Scan recent failures, feeds and open issues to file concrete, opt-in to-do suggestions for approval.",
        tags: &["proactive", "backlog", "todos", "suggestions", "maintenance", "triage", "tasks"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::BuiltinSkill("suggest-quests"),
    },
    CatalogSpec {
        slug: "repo-team",
        name: "Repo Team Builder",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Engineering,
        summary: "Scout a GitHub repository's merged work and reviewers to propose a tailored agent team.",
        tags: &["team", "github", "contributors", "onboarding", "reviewers", "agents", "repo"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::BuiltinSkill("repo-team"),
    },
    CatalogSpec {
        slug: "goal-kit",
        name: "Goal Setup Planner",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Productivity,
        summary: "Turn plain-English goals into a proposed setup of agents, connections, routines and skills.",
        tags: &["setup", "workflow", "planning", "tools", "recommend", "starter", "goal"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::BuiltinSkill("goal-kit"),
    },
    CatalogSpec {
        slug: "eval-hillclimb",
        name: "Eval & Hillclimb",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Engineering,
        summary: "Build real-data binary evals and hillclimb prompts, skills, agents, or model cost and latency with overfit and noise guards.",
        tags: &["eval", "hillclimb", "benchmark", "prompts", "skills", "classifier", "grader", "overfit", "latency", "cost", "tuning", "quality"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::BuiltinSkill("eval-hillclimb"),
    },
    CatalogSpec {
        slug: "formal-verify",
        name: "Formal Verify & Spec Audit",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Engineering,
        summary: "Opt-in invariant checks, exhaustive state-machine tests, Z3 guards, and behavioral spec audits for risky stateful or security work.",
        tags: &["verification", "invariants", "state-machine", "z3", "model-check", "pdd", "review", "correctness", "safety"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::BuiltinSkill("formal-verify"),
    },
    CatalogSpec {
        slug: "code-review",
        name: "Code Review Playbook",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Engineering,
        summary: "Structured pull request review focused on correctness, security, regressions and clear line references.",
        tags: &["review", "pull request", "quality", "diff", "bugs", "regression", "pr"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::CuratedSkill(SKILL_CODE_REVIEW),
    },
    CatalogSpec {
        slug: "security-audit",
        name: "Security Audit",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Engineering,
        summary: "Audit codebases and dependencies for secrets, injection bugs, auth gaps and known CVEs.",
        tags: &["security", "vulnerabilities", "cve", "audit", "secrets", "owasp", "review"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::CuratedSkill(SKILL_SECURITY_AUDIT),
    },
    CatalogSpec {
        slug: "incident-postmortem",
        name: "Incident Postmortem",
        kind: CatalogItemKind::Skill,
        category: CatalogCategory::Automation,
        summary: "Write blameless incident postmortems with UTC timelines, root causes and owned follow-ups.",
        tags: &["incident", "outage", "postmortem", "root cause", "on-call", "reliability", "sre"],
        auth_kind: CatalogAuthKind::None,
        required_keys: &[],
        connector_provider: None,
        payload: CatalogPayload::CuratedSkill(SKILL_INCIDENT_POSTMORTEM),
    },
];

pub fn find(slug: &str) -> Option<&'static CatalogSpec> {
    let needle = slug.trim().to_ascii_lowercase().replace('_', "-");
    if needle.is_empty() {
        return None;
    }
    CATALOG
        .iter()
        .find(|item| item.slug == needle || item.mcp_server_name().eq_ignore_ascii_case(&needle))
}

fn tokenize(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let (m, n) = (a_chars.len(), b_chars.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut d = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in d.iter_mut().enumerate().take(m + 1) {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate().take(n + 1) {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1
                && j > 1
                && a_chars[i - 1] == b_chars[j - 2]
                && a_chars[i - 2] == b_chars[j - 1]
            {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[m][n]
}

fn word_match_score(term: &str, word: &str) -> u32 {
    if term == word {
        return 100;
    }
    if word.starts_with(term) {
        return 85;
    }
    if term.len() >= 3 && word.contains(term) {
        return 70;
    }
    let max_dist = match term.len() {
        0..=3 => 0,
        4..=5 => 1,
        _ => 2,
    };
    if max_dist == 0 {
        return 0;
    }
    let len_diff = word.len().abs_diff(term.len());
    if len_diff > max_dist {
        return 0;
    }
    let dist = damerau_levenshtein(term, word);
    if dist <= max_dist {
        return 60 - (dist as u32 * 12);
    }
    if word.len() > term.len() {
        let prefix: String = word.chars().take(term.len()).collect();
        let p_dist = damerau_levenshtein(term, &prefix);
        if p_dist <= 1 {
            return 45;
        }
    }
    0
}

pub fn score_fields(
    primary_slug: &str,
    title: &str,
    summary: &str,
    tags: &[&str],
    category: &str,
    kind: &str,
    query: &str,
) -> u32 {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return 1;
    }
    let slug = primary_slug.to_ascii_lowercase();
    let name = title.to_ascii_lowercase();
    let normalized = trimmed.replace([' ', '_'], "-");
    if (!slug.is_empty() && slug == normalized) || name == trimmed {
        return 1000;
    }
    if (!slug.is_empty() && slug.starts_with(&normalized)) || name.starts_with(&trimmed) {
        return 850;
    }

    let terms = tokenize(&trimmed);
    if terms.is_empty() {
        return 1;
    }

    let primary_words: Vec<String> = tokenize(primary_slug)
        .into_iter()
        .chain(tokenize(title))
        .collect();
    let tag_words: Vec<String> = tags
        .iter()
        .flat_map(|t| tokenize(t))
        .chain(tokenize(category))
        .chain(tokenize(kind))
        .collect();
    let summary_words = tokenize(summary);

    let mut total = 0u32;
    let mut matched_terms = 0usize;
    for term in &terms {
        let p_best = primary_words
            .iter()
            .map(|w| word_match_score(term, w))
            .max()
            .unwrap_or(0);
        let t_best = tag_words
            .iter()
            .map(|w| word_match_score(term, w))
            .max()
            .unwrap_or(0);
        let s_best = summary_words
            .iter()
            .map(|w| word_match_score(term, w))
            .max()
            .unwrap_or(0);
        let weighted = (p_best * 4).max(t_best * 3).max(s_best * 2);
        if weighted > 0 {
            matched_terms += 1;
            total += weighted;
        }
    }

    if matched_terms == 0 {
        return 0;
    }
    if matched_terms == terms.len() {
        total + 150
    } else if terms.len() > 1 && matched_terms * 2 >= terms.len() {
        total / 2
    } else {
        0
    }
}

pub fn score_spec(spec: &CatalogSpec, query: &str) -> u32 {
    score_fields(
        spec.slug,
        spec.name,
        spec.summary,
        spec.tags,
        spec.category.as_str(),
        spec.kind.as_str(),
        query,
    )
}

pub fn search_specs(
    query: Option<&str>,
    category: Option<CatalogCategory>,
    kind: Option<CatalogItemKind>,
) -> Vec<&'static CatalogSpec> {
    let q = query.map(str::trim).unwrap_or("");
    let mut scored: Vec<(u32, usize, &'static CatalogSpec)> = CATALOG
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            category.is_none_or(|c| item.category == c) && kind.is_none_or(|k| item.kind == k)
        })
        .filter_map(|(idx, item)| {
            let s = score_spec(item, q);
            (s > 0).then_some((s, idx, item))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

fn spec_matches_installed_mcp(spec: &CatalogSpec, server_name: &str, definition: &Value) -> bool {
    if server_name.eq_ignore_ascii_case(spec.mcp_server_name())
        || server_name.eq_ignore_ascii_case(spec.slug)
    {
        return true;
    }
    if let Some(provider) = spec.connector_provider {
        if let Some(connector) = connectors::find_connector(provider) {
            if let Some(url) = connector.mcp_url {
                if definition.get("url").and_then(Value::as_str) == Some(url) {
                    return true;
                }
                if definition
                    .get("args")
                    .and_then(Value::as_array)
                    .is_some_and(|args| args.iter().any(|a| a.as_str() == Some(url)))
                {
                    return true;
                }
            }
        }
    }
    false
}

impl WorldStore {
    async fn configured_key_names(&self, user_id: Option<Uuid>, org_id: Option<Uuid>) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        let org = org_id.unwrap_or(crate::orgs::DEFAULT_ORG);
        if let Some(uid) = user_id {
            for entry in self.list_environment(uid, org).await? {
                names.insert(entry.name);
            }
        }
        if let Some(oid) = org_id {
            for entry in self.list_shared_keys(oid).await? {
                names.insert(entry.name);
            }
        }
        Ok(names)
    }

    pub async fn kit_catalog_for(
        &self,
        user_id: Option<Uuid>,
        org_id: Option<Uuid>,
        is_admin: bool,
        query: Option<&str>,
        category: Option<CatalogCategory>,
        kind: Option<CatalogItemKind>,
    ) -> Result<Vec<CatalogItemView>> {
        let specs = search_specs(query, category, kind);
        let servers = self.list_mcp_servers(org_id).await?;
        let skills = self.visible_skills(user_id, is_admin, org_id).await?;
        let connections = match (user_id, org_id) {
            (Some(uid), Some(oid)) => self.list_connections(uid, oid).await?,
            _ => Vec::new(),
        };
        let configured_keys = self.configured_key_names(user_id, org_id).await?;

        let connected_by_provider: BTreeMap<String, Uuid> = connections
            .into_iter()
            .filter(|c| c.state == "connected")
            .map(|c| (c.provider, c.id))
            .collect();

        Ok(specs
            .into_iter()
            .map(|spec| {
                let installed_id = match spec.kind {
                    CatalogItemKind::McpServer => {
                        let via_conn = spec
                            .connector_provider
                            .and_then(|p| connected_by_provider.get(p).copied());
                        let via_mcp = servers
                            .iter()
                            .find(|s| spec_matches_installed_mcp(spec, &s.name, &s.definition))
                            .map(|s| s.id);
                        via_mcp.or(via_conn)
                    }
                    CatalogItemKind::Skill => skills
                        .iter()
                        .find(|s| s.name.eq_ignore_ascii_case(spec.slug))
                        .map(|s| s.id),
                };
                let missing_keys: Vec<String> = spec
                    .required_keys
                    .iter()
                    .filter(|k| !configured_keys.contains(**k))
                    .map(|k| (*k).to_string())
                    .collect();
                CatalogItemView {
                    slug: spec.slug.to_string(),
                    name: spec.name.to_string(),
                    kind: spec.kind,
                    category: spec.category,
                    summary: spec.summary.to_string(),
                    tags: spec.tags.iter().map(|t| (*t).to_string()).collect(),
                    auth_kind: spec.auth_kind,
                    required_keys: spec.required_keys.iter().map(|k| (*k).to_string()).collect(),
                    connector_provider: spec.connector_provider.map(str::to_string),
                    install_spec: spec.install_spec(),
                    installed: installed_id.is_some(),
                    installed_id,
                    missing_keys,
                }
            })
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn install_catalog_item(
        &self,
        user_id: Uuid,
        org_id: Option<Uuid>,
        is_admin: bool,
        slug: &str,
        agent_id: Option<Uuid>,
        global: bool,
        auto_grant_own_keys: bool,
    ) -> Result<CatalogInstallResponse> {
        let spec = find(slug).ok_or_else(|| anyhow!("unknown catalog item {slug}"))?;

        if spec.is_server_oauth() {
            let provider = spec.connector_provider.unwrap_or(spec.slug);
            let existing = match org_id {
                Some(oid) => self
                    .list_connections(user_id, oid)
                    .await?
                    .into_iter()
                    .find(|c| c.provider == provider && c.state == "connected"),
                None => None,
            };
            if let Some(conn) = existing {
                return Ok(CatalogInstallResponse {
                    status: CatalogInstallStatus::AlreadyInstalled,
                    slug: spec.slug.to_string(),
                    kind: spec.kind,
                    name: spec.name.to_string(),
                    installed_id: Some(conn.id),
                    attached_agent_id: None,
                    connector_provider: Some(provider.to_string()),
                    missing_keys: Vec::new(),
                    message: format!("{} is already connected.", spec.name),
                });
            }
            return Ok(CatalogInstallResponse {
                status: CatalogInstallStatus::NeedsOauth,
                slug: spec.slug.to_string(),
                kind: spec.kind,
                name: spec.name.to_string(),
                installed_id: None,
                attached_agent_id: None,
                connector_provider: Some(provider.to_string()),
                missing_keys: Vec::new(),
                message: format!("Connect {} with OAuth in one click to enable it.", spec.name),
            });
        }

        if let Some(target_id) = agent_id {
            let target = self
                .get_agent(target_id)
                .await?
                .ok_or_else(|| anyhow!("agent not found"))?;
            if target.org_id != org_id {
                bail!("agent belongs to another organization");
            }
            if !is_admin && target.owner_user_id != Some(user_id) {
                bail!("agent belongs to another owner");
            }
        }

        match spec.kind {
            CatalogItemKind::Skill => {
                let existing = self
                    .visible_skills(Some(user_id), is_admin, org_id)
                    .await?
                    .into_iter()
                    .find(|s| s.name.eq_ignore_ascii_case(spec.slug));
                if let Some(skill) = existing {
                    let attached = if let Some(aid) = agent_id {
                        self.attach_skill(aid, skill.id, true).await?;
                        Some(aid)
                    } else {
                        None
                    };
                    return Ok(CatalogInstallResponse {
                        status: CatalogInstallStatus::AlreadyInstalled,
                        slug: spec.slug.to_string(),
                        kind: spec.kind,
                        name: spec.name.to_string(),
                        installed_id: Some(skill.id),
                        attached_agent_id: attached,
                        connector_provider: None,
                        missing_keys: Vec::new(),
                        message: match attached {
                            Some(_) => format!("{} was already installed and is now allowed on this agent.", spec.name),
                            None => format!("{} is already installed.", spec.name),
                        },
                    });
                }
                let markdown = spec
                    .skill_markdown()
                    .ok_or_else(|| anyhow!("catalog skill {} has no markdown body", spec.slug))?;
                let (front_name, front_desc, body) = parse_skill_markdown(markdown);
                let skill_name = front_name.unwrap_or_else(|| spec.slug.to_string());
                let description = front_desc.unwrap_or_else(|| spec.summary.to_string());
                let scope = if global { "global" } else { "agent" };
                let entry = self
                    .upsert_skill(&skill_name, &description, &body, None, scope, Some(user_id), org_id)
                    .await?;
                let attached = if let Some(aid) = agent_id {
                    self.attach_skill(aid, entry.id, true).await?;
                    Some(aid)
                } else {
                    None
                };
                let _ = sqlx::query(
                    "INSERT INTO world_catalog_stats (slug, install_count, updated_at)
                     VALUES ($1, 1, NOW())
                     ON CONFLICT (slug) DO UPDATE
                     SET install_count = world_catalog_stats.install_count + 1, updated_at = NOW()",
                )
                .bind(spec.slug)
                .execute(self.pool())
                .await;
                Ok(CatalogInstallResponse {
                    status: CatalogInstallStatus::Installed,
                    slug: spec.slug.to_string(),
                    kind: spec.kind,
                    name: spec.name.to_string(),
                    installed_id: Some(entry.id),
                    attached_agent_id: attached,
                    connector_provider: None,
                    missing_keys: Vec::new(),
                    message: format!("Installed {} skill.", spec.name),
                })
            }
            CatalogItemKind::McpServer => {
                let definition = spec.install_spec();
                validate_mcp_transport(&definition)?;
                let secret_names = secret_reference_names(&definition)?;
                let has_secrets = !secret_names.is_empty();

                let configured_keys = self.configured_key_names(Some(user_id), org_id).await?;
                let missing_keys: Vec<String> = secret_names
                    .iter()
                    .filter(|k| !configured_keys.contains(*k))
                    .cloned()
                    .collect();
                if !missing_keys.is_empty() {
                    return Ok(CatalogInstallResponse {
                        status: CatalogInstallStatus::NeedsKeys,
                        slug: spec.slug.to_string(),
                        kind: spec.kind,
                        name: spec.name.to_string(),
                        installed_id: None,
                        attached_agent_id: None,
                        connector_provider: spec.connector_provider.map(str::to_string),
                        missing_keys: missing_keys.clone(),
                        message: format!(
                            "Add {} in Settings > Keys first, then install {}.",
                            missing_keys.join(", "),
                            spec.name
                        ),
                    });
                }

                if has_secrets && global {
                    bail!("MCP servers with environment secret references cannot be global");
                }

                let existing = self
                    .list_mcp_servers(org_id)
                    .await?
                    .into_iter()
                    .find(|s| spec_matches_installed_mcp(spec, &s.name, &s.definition));

                let mut target_agent_id = agent_id;
                if has_secrets && target_agent_id.is_none() {
                    let agents = self.list_agents_in(org_id).await?;
                    target_agent_id = agents
                        .iter()
                        .find(|a| a.owner_user_id == Some(user_id) && a.is_main && a.archived_at.is_none())
                        .or_else(|| agents.iter().find(|a| a.owner_user_id == Some(user_id) && a.archived_at.is_none()))
                        .map(|a| a.id);
                }

                if has_secrets {
                    let Some(aid) = target_agent_id else {
                        return Ok(CatalogInstallResponse {
                            status: CatalogInstallStatus::NeedsKeys,
                            slug: spec.slug.to_string(),
                            kind: spec.kind,
                            name: spec.name.to_string(),
                            installed_id: existing.as_ref().map(|s| s.id),
                            attached_agent_id: None,
                            connector_provider: spec.connector_provider.map(str::to_string),
                            missing_keys: secret_names.into_iter().collect(),
                            message: format!(
                                "Pick an agent and grant {} in Settings > Keys before installing {}.",
                                spec.required_keys.join(", "),
                                spec.name
                            ),
                        });
                    };
                    let agent = self
                        .get_agent(aid)
                        .await?
                        .ok_or_else(|| anyhow!("agent not found"))?;
                    if agent.owner_user_id != Some(user_id) {
                        bail!("MCP servers with secret references can only be attached to your own agents");
                    }
                    let mut granted: BTreeSet<String> =
                        self.environment_names_for_agent(aid).await?.into_iter().collect();
                    let ungranted: Vec<String> = secret_names
                        .iter()
                        .filter(|k| !granted.contains(*k))
                        .cloned()
                        .collect();
                    if !ungranted.is_empty() && auto_grant_own_keys {
                        let agent_org = agent.org_id.unwrap_or(crate::orgs::DEFAULT_ORG);
                        let own_entries = self.list_environment(user_id, agent_org).await?;
                        for key_name in &ungranted {
                            if let Some(entry) = own_entries.iter().find(|e| e.name == *key_name) {
                                let mut ids = entry.agent_ids.clone();
                                if !ids.contains(&aid) {
                                    ids.push(aid);
                                    self.set_environment_agents(user_id, agent_org, key_name, &ids).await?;
                                }
                                granted.insert(key_name.clone());
                            }
                        }
                    }
                    let still_missing: Vec<String> = secret_names
                        .iter()
                        .filter(|k| !granted.contains(*k))
                        .cloned()
                        .collect();
                    if !still_missing.is_empty() {
                        return Ok(CatalogInstallResponse {
                            status: CatalogInstallStatus::NeedsKeys,
                            slug: spec.slug.to_string(),
                            kind: spec.kind,
                            name: spec.name.to_string(),
                            installed_id: existing.as_ref().map(|s| s.id),
                            attached_agent_id: None,
                            connector_provider: spec.connector_provider.map(str::to_string),
                            missing_keys: still_missing.clone(),
                            message: format!(
                                "Grant {} to {} in Settings > Keys first, then install {}.",
                                still_missing.join(", "),
                                agent.name,
                                spec.name
                            ),
                        });
                    }
                }

                if let Some(server) = existing {
                    let attached = if let Some(aid) = target_agent_id {
                        self.attach_mcp_server(aid, server.id, true).await?;
                        Some(aid)
                    } else {
                        None
                    };
                    return Ok(CatalogInstallResponse {
                        status: CatalogInstallStatus::AlreadyInstalled,
                        slug: spec.slug.to_string(),
                        kind: spec.kind,
                        name: spec.name.to_string(),
                        installed_id: Some(server.id),
                        attached_agent_id: attached,
                        connector_provider: spec.connector_provider.map(str::to_string),
                        missing_keys: Vec::new(),
                        message: match attached {
                            Some(_) => format!("{} was already installed and is now allowed on this agent.", spec.name),
                            None => format!("{} is already installed.", spec.name),
                        },
                    });
                }

                let scope = if global { "global" } else { "agent" };
                let entry = self
                    .upsert_mcp_server(spec.mcp_server_name(), &definition, scope, Some(user_id), org_id)
                    .await?;
                let attached = if let Some(aid) = target_agent_id {
                    self.attach_mcp_server(aid, entry.id, true).await?;
                    Some(aid)
                } else {
                    None
                };
                let _ = sqlx::query(
                    "INSERT INTO world_catalog_stats (slug, install_count, updated_at)
                     VALUES ($1, 1, NOW())
                     ON CONFLICT (slug) DO UPDATE
                     SET install_count = world_catalog_stats.install_count + 1, updated_at = NOW()",
                )
                .bind(spec.slug)
                .execute(self.pool())
                .await;
                Ok(CatalogInstallResponse {
                    status: CatalogInstallStatus::Installed,
                    slug: spec.slug.to_string(),
                    kind: spec.kind,
                    name: spec.name.to_string(),
                    installed_id: Some(entry.id),
                    attached_agent_id: attached,
                    connector_provider: spec.connector_provider.map(str::to_string),
                    missing_keys: Vec::new(),
                    message: format!("Installed {} MCP server.", spec.name),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{keyless_definition, NewAgent};

    #[test]
    fn catalog_entries_are_unique_valid_and_keyless() {
        assert!(CATALOG.len() >= 18);
        let mut slugs = BTreeSet::new();
        for spec in CATALOG {
            assert!(slugs.insert(spec.slug), "duplicate catalog slug {}", spec.slug);
            assert!(!spec.name.is_empty());
            assert!(!spec.summary.is_empty());
            assert!(!spec.tags.is_empty());
            assert!(!spec.summary.contains('\u{2014}'), "no em dashes in {}", spec.slug);
            match spec.kind {
                CatalogItemKind::McpServer => {
                    if !spec.is_server_oauth() {
                        let def = spec.install_spec();
                        validate_mcp_transport(&def).expect(spec.slug);
                        assert!(keyless_definition(&def), "{} must use secret refs only", spec.slug);
                        let refs = secret_reference_names(&def).expect(spec.slug);
                        let declared: BTreeSet<String> =
                            spec.required_keys.iter().map(|k| (*k).to_string()).collect();
                        assert_eq!(refs, declared, "required_keys mismatch for {}", spec.slug);
                    }
                }
                CatalogItemKind::Skill => {
                    let md = spec.skill_markdown().expect(spec.slug);
                    let (name, desc, body) = parse_skill_markdown(md);
                    assert_eq!(name.as_deref(), Some(spec.slug), "skill frontmatter name mismatch");
                    assert!(desc.is_some(), "skill {} missing frontmatter description", spec.slug);
                    assert!(!body.trim().is_empty(), "skill {} empty body", spec.slug);
                }
            }
        }
    }

    #[test]
    fn fuzzy_search_handles_typos_and_outcome_queries() {
        let linear = search_specs(Some("lnear"), None, None);
        assert_eq!(linear.first().map(|s| s.slug), Some("linear"));

        let sentry = search_specs(Some("snetry"), None, None);
        assert_eq!(sentry.first().map(|s| s.slug), Some("sentry"));

        let errors = search_specs(Some("error logs"), None, None);
        assert_eq!(errors.first().map(|s| s.slug), Some("sentry"));

        let design = search_specs(Some("design files"), None, None);
        assert_eq!(design.first().map(|s| s.slug), Some("figma"));

        let cal = search_specs(Some("calnedar"), None, None);
        assert_eq!(cal.first().map(|s| s.slug), Some("google-calendar"));

        let skills_only = search_specs(None, None, Some(CatalogItemKind::Skill));
        assert!(skills_only.iter().all(|s| s.kind == CatalogItemKind::Skill));
        assert!(skills_only.len() >= 5);

        let eng_only = search_specs(None, Some(CatalogCategory::Engineering), None);
        assert!(eng_only.iter().all(|s| s.category == CatalogCategory::Engineering));
        assert!(!eng_only.is_empty());

        let evals = search_specs(Some("eval hillclimb"), None, Some(CatalogItemKind::Skill));
        assert_eq!(evals.first().map(|s| s.slug), Some("eval-hillclimb"));
        assert!(builtin_skill("eval-hillclimb").is_some());

        let fv = search_specs(Some("formal verify"), None, Some(CatalogItemKind::Skill));
        assert_eq!(fv.first().map(|s| s.slug), Some("formal-verify"));
        let fv_z3 = search_specs(Some("z3 invariants"), Some(CatalogCategory::Engineering), Some(CatalogItemKind::Skill));
        assert_eq!(fv_z3.first().map(|s| s.slug), Some("formal-verify"));
        let raw_fv = builtin_skill("formal-verify").expect("formal-verify builtin skill must exist");
        let (fv_name, fv_desc, fv_body) = parse_skill_markdown(raw_fv);
        assert_eq!(fv_name.as_deref(), Some("formal-verify"));
        assert!(fv_desc.as_deref().is_some_and(|d| !d.trim().is_empty()));
        assert!(fv_body.contains("Proven") && fv_body.contains("Tested") && fv_body.contains("Trusted") && fv_body.contains("Not applicable"));
        assert!(!raw_fv.contains('\u{2014}') && !raw_fv.contains('\u{2728}'));

        let none = search_specs(Some("zzzzzzzz"), None, None);
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn catalog_live_merge_and_install_lifecycle() -> Result<()> {
        let Some(pool) = crate::test_db::connect().await? else {
            return Ok(());
        };
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let org_id: Uuid = sqlx::query_scalar(
            "INSERT INTO orgs (slug, name) VALUES ($1, 'Catalog Test Org') RETURNING id",
        )
        .bind(format!("cat-{tag}"))
        .fetch_one(&pool)
        .await?;
        let user_id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role) VALUES ($1, 'Catalog Tester', 'admin') RETURNING id",
        )
        .bind(format!("cat-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
        let agent = store
            .create_agent(NewAgent {
                slug: &format!("cat-agent-{tag}"),
                name: "Catalog Agent",
                avatar_emoji: "A",
                cli: "claude",
                model: "sonnet",
                persona: Some("Test"),
                role: "worker",
                visibility: "private",
                owner_user_id: Some(user_id),
                org_id: Some(org_id),
                look: Value::Null,
                gear: Value::Null,
                revoked_powers: None,
            })
            .await?;
        let before = store
            .kit_catalog_for(Some(user_id), Some(org_id), true, None, None, None)
            .await?;
        let playwright_before = before.iter().find(|i| i.slug == "playwright").unwrap();
        assert!(!playwright_before.installed);
        let sentry_before = before.iter().find(|i| i.slug == "sentry").unwrap();
        assert_eq!(sentry_before.missing_keys, vec!["SENTRY_AUTH_TOKEN"]);

        let need_key = store
            .install_catalog_item(user_id, Some(org_id), true, "sentry", Some(agent.id), false, true)
            .await?;
        assert_eq!(need_key.status, CatalogInstallStatus::NeedsKeys);
        assert_eq!(need_key.missing_keys, vec!["SENTRY_AUTH_TOKEN"]);

        let need_oauth = store
            .install_catalog_item(user_id, Some(org_id), true, "google-calendar", Some(agent.id), false, true)
            .await?;
        assert_eq!(need_oauth.status, CatalogInstallStatus::NeedsOauth);
        assert_eq!(need_oauth.connector_provider.as_deref(), Some("google_calendar"));

        let first = store
            .install_catalog_item(user_id, Some(org_id), true, "playwright", Some(agent.id), false, true)
            .await?;
        assert_eq!(first.status, CatalogInstallStatus::Installed);
        assert!(first.installed_id.is_some());
        assert_eq!(first.attached_agent_id, Some(agent.id));

        let second = store
            .install_catalog_item(user_id, Some(org_id), true, "playwright", Some(agent.id), false, true)
            .await?;
        assert_eq!(second.status, CatalogInstallStatus::AlreadyInstalled);
        assert_eq!(second.installed_id, first.installed_id);

        let skill_res = store
            .install_catalog_item(user_id, Some(org_id), true, "code-review", Some(agent.id), false, true)
            .await?;
        assert_eq!(skill_res.status, CatalogInstallStatus::Installed);
        assert!(skill_res.installed_id.is_some());

        let after = store
            .kit_catalog_for(Some(user_id), Some(org_id), true, None, None, None)
            .await?;
        assert!(after.iter().find(|i| i.slug == "playwright").unwrap().installed);
        assert!(after.iter().find(|i| i.slug == "code-review").unwrap().installed);

        let attached_mcps = store.mcp_servers_for(agent.id).await?;
        assert!(attached_mcps.iter().any(|m| m.name == "playwright"));
        let attached_skills = store.skills_for(agent.id).await?;
        assert!(attached_skills.iter().any(|s| s.name == "code-review"));

        sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org_id).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = $1").bind(user_id).execute(&pool).await?;
        Ok(())
    }
}
