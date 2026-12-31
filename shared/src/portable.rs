use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::environment::{is_vault_reference, open};
use crate::world::{looks_secret, mask_text, mask_url, WorldStore};

pub const FORMAT: &str = "loka.export";
pub const VERSION: i32 = 1;
const MESSAGES_PER_AGENT: i64 = 300;
const STROKES_PER_PRACTICE: i64 = 20;
const MEMORY_MESSAGES: usize = 30;
const MEMORY_CAP: usize = 12_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Source {
    pub user_id: Uuid,
    pub org_id: Uuid,
    #[serde(default)]
    pub org_name: Option<String>,
    #[serde(default)]
    pub main_agent_id: Option<Uuid>,
    #[serde(default)]
    pub app_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bundle {
    pub format: String,
    pub version: i32,
    pub exported_at: DateTime<Utc>,
    pub source: Source,
    #[serde(default)]
    pub agents: Vec<Value>,
    #[serde(default)]
    pub memories: Vec<Value>,
    #[serde(default)]
    pub messages: Vec<Value>,
    #[serde(default)]
    pub skills: Vec<Value>,
    #[serde(default)]
    pub agent_skills: Vec<Value>,
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
    #[serde(default)]
    pub agent_mcp_servers: Vec<Value>,
    #[serde(default)]
    pub subscriptions: Vec<Value>,
    #[serde(default)]
    pub omp_configs: Vec<Value>,
    #[serde(default)]
    pub schedules: Vec<Value>,
    #[serde(default)]
    pub feeds: Vec<Value>,
    #[serde(default)]
    pub rules: Vec<Value>,
    #[serde(default)]
    pub reports: Vec<Value>,
    #[serde(default)]
    pub regions: Vec<Value>,
    #[serde(default)]
    pub items: Vec<Value>,
    #[serde(default)]
    pub todos: Vec<Value>,
    #[serde(default)]
    pub teams: Vec<Value>,
    #[serde(default)]
    pub team_members: Vec<Value>,
    #[serde(default)]
    pub practice_attempts: Vec<Value>,
    #[serde(default)]
    pub practice_coach_prefs: Vec<Value>,
    #[serde(default)]
    pub quests: Vec<Value>,
    #[serde(default)]
    pub milestones: Vec<Value>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub agents: usize,
    pub messages: usize,
    pub skills: usize,
    pub mcp_servers: usize,
    pub schedules: usize,
    pub feeds: usize,
    pub rules: usize,
    pub reports: usize,
    pub regions: usize,
    pub items: usize,
    pub todos: usize,
    pub teams: usize,
    pub practice_attempts: usize,
    pub quests: usize,
}

impl Bundle {
    pub fn counts(&self) -> Counts {
        Counts {
            agents: self.agents.len(),
            messages: self.messages.len(),
            skills: self.skills.len(),
            mcp_servers: self.mcp_servers.len(),
            schedules: self.schedules.len(),
            feeds: self.feeds.len(),
            rules: self.rules.len(),
            reports: self.reports.len(),
            regions: self.regions.len(),
            items: self.items.len(),
            todos: self.todos.len(),
            teams: self.teams.len(),
            practice_attempts: self.practice_attempts.len(),
            quests: self.quests.len(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct ImportOptions {
    #[serde(default)]
    pub make_main: bool,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub wait_for_device: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportSummary {
    pub counts: Counts,
    #[serde(skip)]
    pub agent_map: HashMap<Uuid, Uuid>,
    #[serde(default)]
    pub created_agent_ids: Vec<Uuid>,
    #[serde(default)]
    pub created_team_ids: Vec<Uuid>,
    pub keys_moved: Vec<String>,
    pub keys_kept: Vec<String>,
    pub main_agent_id: Option<Uuid>,
    pub renamed: Vec<String>,
    pub needs_values: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MovingKey {
    pub name: String,
    pub value: String,
    pub agents: Vec<Uuid>,
}

impl std::fmt::Debug for MovingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MovingKey").field("name", &self.name).field("value", &"***").field("agents", &self.agents).finish()
    }
}

#[derive(FromRow)]
struct StoredKey {
    owner_user_id: Uuid,
    name: String,
    ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    vault: bool,
    agent_ids: Vec<Uuid>,
}

pub fn mask_definition(definition: &mut Value) -> bool {
    let mut masked = false;
    for key in ["env", "headers"] {
        if let Some(map) = definition.get_mut(key).and_then(Value::as_object_mut) {
            for (name, v) in map.iter_mut() {
                let keep = v.as_str().is_some_and(|text| text.contains("${secret:") || text.is_empty() || (key == "env" && plain_setting(name, text)));
                if !keep {
                    *v = Value::String("***".into());
                    masked = true;
                }
            }
        }
    }
    if let Some(args) = definition.get_mut("args").and_then(Value::as_array_mut) {
        for arg in args.iter_mut() {
            if let Some(text) = arg.as_str() {
                if text.contains("://") {
                    let hidden = mask_url(text);
                    if hidden != text {
                        *arg = Value::String(hidden);
                        masked = true;
                        continue;
                    }
                }
                if looks_secret(text) && !text.contains("${secret:") {
                    *arg = Value::String(mask_text(text));
                    masked = true;
                }
            }
        }
    }
    if let Some(url) = definition.get_mut("url") {
        if let Some(text) = url.as_str() {
            let hidden = mask_url(text);
            if hidden != text {
                masked = true;
            }
            *url = Value::String(hidden);
        }
    }
    masked
}

pub fn plain_setting(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let secret_name = ["TOKEN", "KEY", "SECRET", "PASS", "AUTH", "CREDENTIAL", "COOKIE", "SESSION", "BEARER", "PRIVATE"].iter().any(|word| name.contains(word));
    !secret_name && !looks_secret(value) && value.len() <= 512
}

fn text_of<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row.get(key).and_then(Value::as_str)
}

fn ids_of(rows: &[Value]) -> Vec<Uuid> {
    rows.iter().filter_map(|row| text_of(row, "id")).filter_map(|text| Uuid::parse_str(text).ok()).collect()
}

const EXPORTED_TABLES: &[&str] = &[
    "agent_profiles",
    "agent_sessions",
    "agent_messages",
    "world_skills",
    "agent_skills",
    "world_mcp_servers",
    "agent_mcp_servers",
    "agent_subscriptions",
    "agent_omp_configs",
    "schedules",
    "agent_feeds",
    "world_rules",
    "world_reports",
    "world_regions",
    "world_items",
    "world_todos",
    "agent_teams",
    "agent_team_members",
    "world_practice_attempts",
    "world_practice_coach_prefs",
    "agent_tasks",
    "task_milestones",
];

fn holds_mask(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("***"),
        Value::Array(items) => items.iter().any(holds_mask),
        Value::Object(map) => map.values().any(holds_mask),
        _ => false,
    }
}

fn remap(value: &mut Value, ids: &HashMap<String, String>) {
    match value {
        Value::String(text) => {
            if let Some(new) = ids.get(&text.to_ascii_lowercase()) {
                *text = new.clone();
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| remap(item, ids)),
        Value::Object(map) => map.values_mut().for_each(|item| remap(item, ids)),
        _ => {}
    }
}

fn is_reference(key: &str) -> bool {
    key != "id" && (key.ends_with("_id") || key.ends_with("_by") || key.ends_with("_agent") || key.ends_with("_user"))
}

fn drop_dangling(row: &mut Map<String, Value>, known: &HashSet<String>) {
    for (key, value) in row.iter_mut() {
        if is_reference(key) {
            if let Some(text) = value.as_str() {
                if Uuid::parse_str(text).is_ok() && !known.contains(&text.to_ascii_lowercase()) {
                    *value = Value::Null;
                }
            }
        }
    }
    for key in ["links", "agent_ids", "team_ids"] {
        if let Some(Value::Array(ids)) = row.get_mut(key) {
            ids.retain(|id| id.as_str().is_some_and(|text| known.contains(&text.to_ascii_lowercase())));
        }
    }
}

fn names_targets(rule: &Value) -> bool {
    ["agent_ids", "team_ids"].iter().any(|key| rule.get(*key).and_then(Value::as_array).is_some_and(|ids| !ids.is_empty()))
}


fn id_of(row: &Value, key: &str) -> Option<String> {
    text_of(row, key).map(str::to_ascii_lowercase)
}

fn quest_key(quest: &Value) -> (String, i64) {
    let at = text_of(quest, "created_at").and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_micros()).unwrap_or(0);
    (text_of(quest, "title").unwrap_or_default().to_string(), at)
}

const QUEST_LEFT_BEHIND: &[&str] = &[
    "agent_session_id",
    "published_head",
    "published_head_at",
    "slack_channel",
    "slack_thread_ts",
    "orchestrator",
    "policy_matches",
    "apps_allowed_at",
    "team_id",
    "task_number",
    "assignee_user_id",
    "external_source",
    "external_id",
    "external_url",
    "not_before",
    "updated_at",
];

fn without(row: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut map = row.as_object().cloned().unwrap_or_default();
    for key in keys {
        map.remove(*key);
    }
    map
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("...");
    out
}

pub fn memory_note(source: &str, summary: Option<&str>, notes: Option<&str>, conversation: &[(String, String)]) -> String {
    let mut parts = vec![format!(
        "[moved] You were moved here from {source}. Everything below is what you knew there. Your persona, notes, skills, schedules, reports and quests came with you, but not the quests' work folders: an open quest starts again from the top when you pick it up."
    )];
    if let Some(summary) = summary.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("What you carried from before:\n{}", clip(summary, 4000)));
    }
    if let Some(notes) = notes.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("Your notes:\n{}", clip(notes, 4000)));
    }
    if !conversation.is_empty() {
        let lines = conversation
            .iter()
            .map(|(who, body)| format!("{who}: {}", clip(body.trim(), 400)))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("Your latest conversation with your owner, oldest first:\n{lines}"));
    }
    clip(&parts.join("\n\n"), MEMORY_CAP)
}

fn archived_agent(agent: &Value) -> bool {
    agent.get("archived_at").is_some_and(|at| !at.is_null())
}

fn agent_insert_order(agents: &[Value]) -> Vec<&Value> {
    let mut ordered: Vec<&Value> = agents.iter().collect();
    ordered.sort_by_key(|agent| !archived_agent(agent));
    ordered
}

impl WorldStore {
    async fn existing_tables(&self) -> Result<std::collections::HashSet<String>> {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT table_name::text FROM information_schema.tables
             WHERE table_schema = current_schema() AND table_name = ANY($1)",
        )
        .bind(EXPORTED_TABLES)
        .fetch_all(self.pool())
        .await?;
        Ok(names.into_iter().collect())
    }

    async fn export_rows(&self, sql: &str, user: Uuid, org: Uuid, agents: &[Uuid]) -> Result<Vec<Value>> {
        Ok(sqlx::query_scalar::<_, Value>(sql)
            .bind(user)
            .bind(org)
            .bind(agents)
            .fetch_all(self.pool())
            .await?)
    }

    pub async fn export_bundle(&self, user: Uuid, org: Uuid, app_url: Option<String>) -> Result<Bundle> {
        let tables = self.existing_tables().await?;
        let has = |table: &str| tables.contains(table);
        let agents = if has("agent_profiles") {
            self.export_rows(
                "SELECT to_jsonb(a) FROM agent_profiles a
                 WHERE a.owner_user_id = $1 AND a.org_id = $2 AND cardinality($3::uuid[]) >= 0
                 ORDER BY a.created_at",
                user,
                org,
                &[],
            )
            .await?
        } else {
            Vec::new()
        };
        let ids = ids_of(&agents);
        let (org_name, main_agent_id): (Option<String>, Option<Uuid>) = sqlx::query_as(
            "SELECT o.name, m.main_agent_id FROM orgs o
             LEFT JOIN org_members m ON m.org_id = o.id AND m.user_id = $1
             WHERE o.id = $2",
        )
        .bind(user)
        .bind(org)
        .fetch_optional(self.pool())
        .await?
        .unwrap_or((None, None));
        let q = |table: &'static str, sql: &'static str| {
            let present = has(table);
            let ids = &ids;
            async move {
                if present {
                    self.export_rows(sql, user, org, ids).await
                } else {
                    Ok(Vec::new())
                }
            }
        };
        let memories = q(
            "agent_sessions",
            "SELECT jsonb_build_object('agent_id', s.agent_id, 'summary', s.summary) FROM agent_sessions s
             WHERE s.agent_id = ANY($3) AND s.role = 'main' AND s.status = 'active' AND s.summary IS NOT NULL
               AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL",
        )
        .await?;
        let messages = if has("agent_messages") {
            sqlx::query_scalar::<_, Value>(
                "SELECT to_jsonb(m) - 'session_id' - 'run_id' - 'n' - 'reply_to' - 'reply_count' - 'last_reply_at' FROM (
                   SELECT m.*, row_number() OVER (PARTITION BY m.agent_id ORDER BY m.created_at DESC) AS n
                   FROM agent_messages m
                   WHERE m.agent_id = ANY($2)
                     AND COALESCE(m.meta->>'thread_user_id', m.author_user_id::text, $1::text) = $1::text
                 ) m WHERE n <= $3 ORDER BY created_at",
            )
            .bind(user)
            .bind(&ids)
            .bind(MESSAGES_PER_AGENT)
            .fetch_all(self.pool())
            .await?
        } else {
            Vec::new()
        };
        let skills = q("world_skills", "SELECT to_jsonb(s) FROM world_skills s WHERE s.created_by = $1 AND s.org_id = $2 AND cardinality($3::uuid[]) >= 0").await?;
        let agent_skills = q(
            "agent_skills",
            "SELECT jsonb_build_object('agent_id', x.agent_id, 'skill_id', x.skill_id, 'name', s.name)
             FROM agent_skills x JOIN world_skills s ON s.id = x.skill_id
             WHERE x.agent_id = ANY($3) AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL",
        )
        .await?;
        let mut mcp_servers = q("world_mcp_servers", "SELECT to_jsonb(s) FROM world_mcp_servers s WHERE s.created_by = $1 AND s.org_id = $2 AND cardinality($3::uuid[]) >= 0").await?;
        for server in &mut mcp_servers {
            if let Some(definition) = server.get_mut("definition") {
                mask_definition(definition);
            }
        }
        let agent_mcp_servers = q(
            "agent_mcp_servers",
            "SELECT jsonb_build_object('agent_id', x.agent_id, 'server_id', x.server_id, 'name', s.name)
             FROM agent_mcp_servers x JOIN world_mcp_servers s ON s.id = x.server_id
             WHERE x.agent_id = ANY($3) AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL",
        )
        .await?;
        let subscriptions = q(
            "agent_subscriptions",
            "SELECT to_jsonb(x) FROM agent_subscriptions x WHERE x.agent_id = ANY($3) AND x.task_id IS NULL AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL",
        )
        .await?;
        let mut omp_configs = q("agent_omp_configs", "SELECT to_jsonb(x) FROM agent_omp_configs x WHERE x.agent_id = ANY($3) AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL").await?;
        omp_configs.retain_mut(|row| {
            let Some(config) = text_of(row, "config").map(str::to_string) else { return false };
            match crate::omp_config::masked(&config) {
                Ok((text, _)) => {
                    row["config"] = Value::String(text);
                    true
                }
                Err(_) => false,
            }
        });
        let schedules = q("schedules", "SELECT to_jsonb(x) FROM schedules x WHERE x.agent_id = ANY($3) AND x.user_id = $1 AND $2::uuid IS NOT NULL AND x.kind NOT IN ('action', 'script', 'http', 'tool')").await?;
        let feeds = q(
            "agent_feeds",
            "SELECT to_jsonb(x) - 'secret_ciphertext' - 'secret_nonce' FROM agent_feeds x WHERE x.agent_id = ANY($3) AND $1::uuid IS NOT NULL AND $2::uuid IS NOT NULL",
        )
        .await?;
        let rules = q("world_rules", "SELECT to_jsonb(x) FROM world_rules x WHERE x.user_id = $1 AND x.org_id = $2 AND cardinality($3::uuid[]) >= 0 ORDER BY x.position").await?;
        let reports = q("world_reports", "SELECT to_jsonb(x) FROM world_reports x WHERE x.owner_user_id = $1 AND x.org_id = $2 AND cardinality($3::uuid[]) >= 0 ORDER BY x.created_at").await?;
        let regions = q("world_regions", "SELECT to_jsonb(x) FROM world_regions x WHERE x.owner_user_id = $1 AND x.org_id = $2 AND cardinality($3::uuid[]) >= 0").await?;
        let items = q(
            "world_items",
            "SELECT to_jsonb(x) FROM world_items x WHERE x.owner_user_id = $1 AND x.org_id = $2
               AND x.status IS DISTINCT FROM 'archived' AND NOT (x.kind = 'timer' AND x.status = 'done')
               AND cardinality($3::uuid[]) >= 0",
        )
        .await?;
        let todos = q("world_todos", "SELECT to_jsonb(x) FROM world_todos x WHERE x.owner_user_id = $1 AND x.org_id = $2 AND x.status = 'open' AND cardinality($3::uuid[]) >= 0").await?;
        let teams = if has("agent_team_members") {
            q(
                "agent_teams",
                "SELECT to_jsonb(t) FROM agent_teams t WHERE t.owner_user_id = $1 AND $2::uuid IS NOT NULL
                   AND (t.lead_agent_id = ANY($3) OR EXISTS (SELECT 1 FROM agent_team_members m WHERE m.team_id = t.id AND m.member_kind = 'agent' AND m.member_id = ANY($3)))",
            )
            .await?
        } else {
            Vec::new()
        };
        let practice_attempts = if has("world_practice_attempts") && has("world_reports") {
            self.export_rows(
                &format!(
                    "SELECT CASE WHEN x.rank <= {STROKES_PER_PRACTICE} THEN x.row
                                 ELSE jsonb_set(x.row, '{{strokes}}', jsonb_build_object('width', x.row->'strokes'->'width', 'height', x.row->'strokes'->'height', 'strokes', '[]'::jsonb)) END
                     FROM (SELECT to_jsonb(p) - 'coach_message_id' AS row, p.report_id, p.n,
                                  row_number() OVER (PARTITION BY p.report_id ORDER BY p.n DESC) AS rank
                           FROM world_practice_attempts p JOIN world_reports r ON r.id = p.report_id
                           WHERE r.owner_user_id = $1 AND r.org_id = $2 AND p.user_id = $1 AND cardinality($3::uuid[]) >= 0) x
                     ORDER BY x.report_id, x.n"
                ),
                user,
                org,
                &ids,
            )
            .await?
        } else {
            Vec::new()
        };
        let practice_coach_prefs = q(
            "world_practice_coach_prefs",
            "SELECT to_jsonb(p) FROM world_practice_coach_prefs p WHERE p.user_id = $1 AND p.org_id = $2 AND p.agent_id = ANY($3)",
        )
        .await?;
        let quests = q("agent_tasks", "SELECT to_jsonb(x) FROM agent_tasks x WHERE x.user_id = $1 AND x.org_id = $2 AND cardinality($3::uuid[]) >= 0 ORDER BY x.created_at").await?;
        let milestones = if has("agent_tasks") {
            q(
                "task_milestones",
                "SELECT to_jsonb(m) FROM task_milestones m JOIN agent_tasks t ON t.id = m.task_id
                 WHERE t.user_id = $1 AND t.org_id = $2 AND cardinality($3::uuid[]) >= 0 ORDER BY m.task_id, m.position",
            )
            .await?
        } else {
            Vec::new()
        };
        let team_ids = ids_of(&teams);
        let team_members = if has("agent_team_members") {
            sqlx::query_scalar::<_, Value>("SELECT to_jsonb(m) FROM agent_team_members m WHERE m.team_id = ANY($1)")
                .bind(&team_ids)
                .fetch_all(self.pool())
                .await?
        } else {
            Vec::new()
        };
        Ok(Bundle {
            format: FORMAT.into(),
            version: VERSION,
            exported_at: Utc::now(),
            source: Source { user_id: user, org_id: org, org_name, main_agent_id, app_url },
            agents,
            memories,
            messages,
            skills,
            agent_skills,
            mcp_servers,
            agent_mcp_servers,
            subscriptions,
            omp_configs,
            schedules,
            feeds,
            rules,
            reports,
            regions,
            items,
            todos,
            teams,
            team_members,
            practice_attempts,
            practice_coach_prefs,
            quests,
            milestones,
        })
    }

    pub async fn moving_keys(&self, owner: Uuid) -> Result<Vec<MovingKey>> {
        let rows = sqlx::query_as::<_, StoredKey>(
            "SELECT e.owner_user_id, e.name, e.ciphertext, e.nonce, e.vault,
                    COALESCE(array_agg(g.agent_id ORDER BY g.agent_id)
                      FILTER (WHERE g.agent_id IS NOT NULL), ARRAY[]::uuid[]) AS agent_ids
             FROM world_environment e
             LEFT JOIN world_environment_agents g
               ON g.owner_user_id = e.owner_user_id AND g.name = e.name
             WHERE e.owner_user_id = $1
             GROUP BY e.owner_user_id, e.name, e.ciphertext, e.nonce, e.vault
             ORDER BY e.name",
        )
        .bind(owner)
        .fetch_all(self.pool())
        .await?;
        let mut keys = Vec::new();
        for row in rows {
            if row.vault {
                continue;
            }
            let plaintext = open(row.owner_user_id, &row.name, &row.ciphertext, &row.nonce)?;
            let value = String::from_utf8(plaintext).map_err(|_| anyhow!("environment decryption failed"))?;
            if value.trim().is_empty() || is_vault_reference(&value) {
                continue;
            }
            keys.push(MovingKey { name: row.name, value, agents: row.agent_ids });
        }
        Ok(keys)
    }

    async fn table_columns(&self, table: &str) -> Result<HashSet<String>> {
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_schema = current_schema() AND table_name = $1 AND is_generated = 'NEVER'",
        )
        .bind(table)
        .fetch_all(self.pool())
        .await?;
        Ok(columns.into_iter().collect())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_quests(
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        org: Uuid,
        quests: &[Value],
        milestones: &[Value],
        ids: &HashMap<String, String>,
        known: &HashSet<String>,
        cols: &HashMap<&str, HashSet<String>>,
        skip: Option<&HashSet<(String, i64)>>,
    ) -> Result<usize> {
        let mut placed: Vec<Uuid> = Vec::new();
        let mut parents: Vec<(Uuid, Uuid)> = Vec::new();
        for quest in quests {
            if let Some(skip) = skip {
                if skip.contains(&quest_key(quest)) {
                    continue;
                }
            }
            let mut value = Value::Object(without(quest, QUEST_LEFT_BEHIND));
            remap(&mut value, ids);
            let Value::Object(mut row) = value else { continue };
            drop_dangling(&mut row, known);
            let Some(id) = row.get("id").and_then(Value::as_str).and_then(|t| Uuid::parse_str(t).ok()) else { continue };
            if let Some(parent) = row.remove("parent_task_id").and_then(|p| p.as_str().and_then(|t| Uuid::parse_str(t).ok())) {
                parents.push((id, parent));
            }
            let open = matches!(row.get("status").and_then(Value::as_str), Some("todo" | "planning" | "plan_review" | "in_progress") | None);
            if open {
                row.insert("status".into(), Value::String("todo".into()));
                row.insert("started_at".into(), Value::Null);
            }
            row.insert("user_id".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(tx, "agent_tasks", &cols["agent_tasks"], row).await?;
            placed.push(id);
        }
        if placed.is_empty() {
            return Ok(0);
        }
        for (child, parent) in parents {
            sqlx::query("UPDATE agent_tasks SET parent_task_id = $2 WHERE id = $1 AND EXISTS (SELECT 1 FROM agent_tasks p WHERE p.id = $2 AND p.user_id = $3)")
                .bind(child)
                .bind(parent)
                .bind(user)
                .execute(&mut **tx)
                .await?;
        }
        let placed_text: HashSet<String> = placed.iter().map(Uuid::to_string).collect();
        for milestone in milestones {
            let mut value = Value::Object(without(milestone, &["updated_at"]));
            remap(&mut value, ids);
            let Value::Object(row) = value else { continue };
            if !row.get("task_id").and_then(Value::as_str).is_some_and(|t| placed_text.contains(t)) {
                continue;
            }
            Self::insert_row(tx, "task_milestones", &cols["task_milestones"], row).await?;
        }
        sqlx::query("DELETE FROM agent_inbox WHERE kind = 'task.assigned' AND payload->>'task_id' = ANY($1)")
            .bind(placed.iter().map(Uuid::to_string).collect::<Vec<_>>())
            .execute(&mut **tx)
            .await?;
        sqlx::query("DELETE FROM world_events WHERE type = 'task.assigned' AND task_id = ANY($1)").bind(&placed).execute(&mut **tx).await?;
        Ok(placed.len())
    }

    async fn insert_row(
        tx: &mut Transaction<'_, Postgres>,
        table: &str,
        columns: &HashSet<String>,
        row: Map<String, Value>,
    ) -> Result<()> {
        let mut names: Vec<&String> = row.keys().filter(|k| columns.contains(*k)).collect();
        names.sort();
        if names.is_empty() {
            return Ok(());
        }
        let list = names.iter().map(|n| format!("\"{}\"", n.replace('"', ""))).collect::<Vec<_>>().join(", ");
        let sql = format!("INSERT INTO {table} ({list}) SELECT {list} FROM jsonb_populate_record(NULL::{table}, $1)");
        sqlx::query(&sql).bind(Value::Object(row)).execute(&mut **tx).await?;
        Ok(())
    }

    async fn free_name(conn: &mut sqlx::PgConnection, sql: &str, scope: Option<Uuid>, wanted: &str, taken: &mut HashSet<String>) -> Result<String> {
        let base = wanted.trim();
        for n in 1..1000 {
            let candidate = if n == 1 { base.to_string() } else { format!("{base}-{n}") };
            if taken.contains(&candidate.to_ascii_lowercase()) {
                continue;
            }
            let used: bool = match scope {
                Some(scope) => sqlx::query_scalar(sql).bind(&candidate).bind(scope).fetch_one(&mut *conn).await?,
                None => sqlx::query_scalar(sql).bind(&candidate).fetch_one(&mut *conn).await?,
            };
            if !used {
                taken.insert(candidate.to_ascii_lowercase());
                return Ok(candidate);
            }
        }
        bail!("could not find a free name for {base}")
    }

    pub(crate) async fn import_kit_bundle(&self, user: Uuid, org: Uuid, bundle: Bundle) -> Result<ImportSummary> {
        let options = ImportOptions { make_main: false, admin: false, wait_for_device: false };
        self.import_bundle_inner(user, org, bundle, options, true).await
    }

    async fn import_bundle_inner(&self, user: Uuid, org: Uuid, mut bundle: Bundle, options: ImportOptions, kit_strict: bool) -> Result<ImportSummary> {
        if bundle.format != FORMAT {
            bail!("This file is not a Loka export.");
        }
        if bundle.version > VERSION {
            bail!("This export was made by a newer Loka. Update this Loka first.");
        }
        if kit_strict {
            for agent in &mut bundle.agents {
                if let Some(obj) = agent.as_object_mut() {
                    obj.remove("archived_at");
                    obj.remove("archive_delete_at");
                }
            }
        }
        let mut summary = ImportSummary { counts: bundle.counts(), ..Default::default() };
        let mut ids: HashMap<String, String> = HashMap::new();
        let groups = [
            &bundle.agents,
            &bundle.skills,
            &bundle.mcp_servers,
            &bundle.schedules,
            &bundle.feeds,
            &bundle.rules,
            &bundle.reports,
            &bundle.regions,
            &bundle.items,
            &bundle.todos,
            &bundle.messages,
            &bundle.teams,
            &bundle.practice_attempts,
            &bundle.subscriptions,
            &bundle.quests,
            &bundle.milestones,
        ];
        for group in groups {
            for row in group.iter() {
                if let Some(id) = id_of(row, "id") {
                    ids.insert(id, Uuid::new_v4().to_string());
                }
            }
        }
        ids.insert(bundle.source.user_id.to_string(), user.to_string());
        ids.insert(bundle.source.org_id.to_string(), org.to_string());
        let known: HashSet<String> = ids.values().cloned().collect();

        let mut slugs: HashMap<String, String> = HashMap::new();
        let mut taken = HashSet::new();
        for agent in &bundle.agents {
            let Some(slug) = text_of(agent, "slug") else { continue };
            let mut fresh = String::new();
            for n in 1..1000 {
                let candidate = if n == 1 { slug.to_string() } else { format!("{slug}-{n}") };
                if taken.contains(&candidate) || self.slug_taken(Some(org), &candidate).await? {
                    continue;
                }
                fresh = candidate;
                break;
            }
            if fresh.is_empty() {
                bail!("could not find a free handle for @{slug}");
            }
            if fresh != slug {
                summary.renamed.push(format!("@{slug} is now @{fresh}"));
            }
            taken.insert(fresh.clone());
            slugs.insert(slug.to_string(), fresh);
        }

        let mut skill_names: HashMap<String, String> = HashMap::new();
        let mut taken_skills = HashSet::new();
        for skill in &bundle.skills {
            let Some(name) = text_of(skill, "name") else { continue };
            let wanted = slugs
                .iter()
                .find(|(old, _)| name == format!("{old}-notes"))
                .map(|(_, new)| format!("{new}-notes"))
                .unwrap_or_else(|| name.to_string());
            let fresh = Self::free_name(&mut *self.pool().acquire().await?, "SELECT EXISTS (SELECT 1 FROM world_skills WHERE lower(name) = lower($1) AND org_id = $2)", Some(org), &wanted, &mut taken_skills)
                .await?;
            if fresh != wanted {
                summary.renamed.push(format!("skill {name} is now {fresh}"));
            }
            skill_names.insert(name.to_string(), fresh);
        }
        let mut server_names: HashMap<String, String> = HashMap::new();
        let mut taken_servers = HashSet::new();
        for server in &bundle.mcp_servers {
            let Some(name) = text_of(server, "name") else { continue };
            let fresh = Self::free_name(&mut *self.pool().acquire().await?, "SELECT EXISTS (SELECT 1 FROM world_mcp_servers WHERE lower(name) = lower($1))", None, name, &mut taken_servers)
                .await?;
            if fresh != name {
                summary.renamed.push(format!("MCP server {name} is now {fresh}"));
            }
            server_names.insert(name.to_string(), fresh);
        }

        let prepare = |row: &Value, drop: &[&str]| -> Map<String, Value> {
            let mut value = Value::Object(without(row, drop));
            remap(&mut value, &ids);
            let mut map = match value {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            drop_dangling(&mut map, &known);
            map
        };

        let mut cols = HashMap::new();
        for table in [
            "agent_profiles",
            "world_regions",
            "world_skills",
            "world_mcp_servers",
            "agent_skills",
            "agent_mcp_servers",
            "agent_subscriptions",
            "agent_omp_configs",
            "schedules",
            "agent_feeds",
            "world_rules",
            "world_reports",
            "world_items",
            "world_todos",
            "agent_messages",
            "agent_sessions",
            "world_practice_attempts",
            "agent_tasks",
            "task_milestones",
        ] {
            cols.insert(table, self.table_columns(table).await?);
        }

        let mut tx = self.pool().begin().await?;
        let mut new_agents = Vec::new();
        for agent in agent_insert_order(&bundle.agents) {
            let mut row = prepare(
                agent,
                &[
                    "runner_id",
                    "paused_reason",
                    "status",
                    "status_detail",
                    "inbox_claimed_by",
                    "inbox_claimed_at",
                    "pending_move",
                    "budget_warned_on",
                    "budget_paused_on",
                    "is_default",
                    "updated_at",
                ],
            );
            if let Some(slug) = text_of(agent, "slug").and_then(|s| slugs.get(s)) {
                row.insert("slug".into(), Value::String(slug.clone()));
            }
            row.insert("owner_user_id".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            if kit_strict {
                row.insert("approval_mode".into(), Value::String("read_only".into()));
                let revoked: Vec<Value> = crate::powers::ALL.iter().map(|(p, _)| Value::String((*p).to_string())).collect();
                row.insert("revoked_powers".into(), Value::Array(revoked));
                row.insert("visibility".into(), Value::String("private".into()));
                row.remove("daily_budget_usd");
                row.remove("daily_token_budget");
                row.remove("reviewer");
            }
            if archived_agent(agent) {
                row.insert("paused_reason".into(), Value::String(crate::archive::ARCHIVED.into()));
            }
            if let Some(id) = row.get("id").and_then(Value::as_str).and_then(|t| Uuid::parse_str(t).ok()) {
                new_agents.push(id);
                if let Some(old) = text_of(agent, "id").and_then(|t| Uuid::parse_str(t).ok()) {
                    summary.agent_map.insert(old, id);
                }
            }
            Self::insert_row(&mut tx, "agent_profiles", &cols["agent_profiles"], row).await?;
        }
        summary.created_agent_ids = new_agents.clone();
        let mut taken_regions = HashSet::new();
        for region in &bundle.regions {
            let mut row = prepare(region, &["updated_at"]);
            if let Some(slug) = text_of(region, "slug") {
                let fresh = Self::free_name(&mut tx, "SELECT EXISTS (SELECT 1 FROM world_regions WHERE slug = $1 AND owner_user_id = $2)", Some(user), slug, &mut taken_regions)
                    .await?;
                row.insert("slug".into(), Value::String(fresh));
            }
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_regions", &cols["world_regions"], row).await?;
        }
        for skill in &bundle.skills {
            let mut row = prepare(skill, &["updated_at"]);
            if let Some(name) = text_of(skill, "name").and_then(|n| skill_names.get(n)) {
                row.insert("name".into(), Value::String(name.clone()));
            }
            if !options.admin {
                row.insert("scope".into(), Value::String("agent".into()));
            }
            row.insert("created_by".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_skills", &cols["world_skills"], row).await?;
        }
        for server in &bundle.mcp_servers {
            let mut row = prepare(server, &[]);
            if let Some(name) = text_of(server, "name").and_then(|n| server_names.get(n)) {
                if server.get("definition").is_some_and(holds_mask) {
                    summary.needs_values.push(name.clone());
                }
                row.insert("name".into(), Value::String(name.clone()));
            }
            if !options.admin {
                row.insert("scope".into(), Value::String("agent".into()));
            }
            row.insert("created_by".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_mcp_servers", &cols["world_mcp_servers"], row).await?;
        }
        for (links, table, key, names, lookup) in [
            (&bundle.agent_skills, "agent_skills", "skill_id", &skill_names, "SELECT id FROM world_skills WHERE lower(name) = lower($1) AND org_id = $2"),
            (
                &bundle.agent_mcp_servers,
                "agent_mcp_servers",
                "server_id",
                &server_names,
                "SELECT id FROM world_mcp_servers WHERE lower(name) = lower($1) AND org_id = $2",
            ),
        ] {
            for link in links {
                let Some(agent) = id_of(link, "agent_id").and_then(|id| ids.get(&id).cloned()) else { continue };
                let target = match id_of(link, key).and_then(|id| ids.get(&id).cloned()) {
                    Some(id) => Some(id),
                    None => match text_of(link, "name") {
                        Some(name) if !names.contains_key(name) => sqlx::query_scalar::<_, Uuid>(lookup)
                            .bind(name)
                            .bind(org)
                            .fetch_optional(&mut *tx)
                            .await?
                            .map(|id| id.to_string()),
                        _ => None,
                    },
                };
                let Some(target) = target else {
                    if let Some(name) = text_of(link, "name") {
                        summary.notes.push(format!("{name} is not in this organization, so it was not attached"));
                    }
                    continue;
                };
                let mut row = Map::new();
                row.insert("agent_id".into(), Value::String(agent));
                row.insert(key.into(), Value::String(target));
                let list = format!("agent_id, {key}");
                let sql = format!("INSERT INTO {table} ({list}) SELECT {list} FROM jsonb_populate_record(NULL::{table}, $1) ON CONFLICT DO NOTHING");
                sqlx::query(&sql).bind(Value::Object(row)).execute(&mut *tx).await?;
            }
        }
        for sub in &bundle.subscriptions {
            let row = if kit_strict {
                prepare(
                    sub,
                    &[
                        "last_digest",
                        "suppressed_count",
                        "last_suppressed_at",
                        "last_signal_state",
                        "last_signal_at",
                        "last_signal_summary",
                        "last_output_hash",
                        "events_received",
                        "wakes_triggered",
                        "last_event_at",
                        "last_wake_at",
                        "expires_at",
                        "task_id",
                    ],
                )
            } else {
                prepare(sub, &[])
            };
            Self::insert_row(&mut tx, "agent_subscriptions", &cols["agent_subscriptions"], row).await?;
        }
        for config in &bundle.omp_configs {
            let row = prepare(config, &["updated_at"]);
            if text_of(config, "config").is_some_and(|c| c.contains("***")) {
                summary.needs_values.push("omp models".into());
            }
            Self::insert_row(&mut tx, "agent_omp_configs", &cols["agent_omp_configs"], row).await?;
        }
        for schedule in bundle.schedules.iter().filter(|s| {
            let kind = text_of(s, "kind");
            if kind == Some(crate::pr_actions::KIND) {
                return false;
            }
            if kit_strict {
                true
            } else {
                !matches!(kind, Some(k) if k == crate::script_schedules::KIND || k == crate::conditional_schedules::KIND_HTTP || k == crate::conditional_schedules::KIND_TOOL)
            }
        }) {
            let drop_fields: &[&str] = if kit_strict {
                &[
                    "next_run_at",
                    "updated_at",
                    "last_output_hash",
                    "consecutive_unchanged",
                    "last_checked_at",
                    "last_signal_state",
                    "last_signal_at",
                    "last_signal_summary",
                    "checks_run",
                    "wakes_triggered",
                    "fired",
                    "outcome",
                    "run_id",
                    "task_id",
                    "expires_at",
                ]
            } else {
                &["next_run_at", "updated_at"]
            };
            let mut row = prepare(schedule, drop_fields);
            for (key, names) in [("skills", &skill_names), ("mcp_servers", &server_names)] {
                if let Some(Value::Array(list)) = row.get_mut(key) {
                    for entry in list.iter_mut() {
                        if let Some(new) = entry.as_str().and_then(|n| names.get(n)) {
                            *entry = Value::String(new.clone());
                        }
                    }
                }
            }
            if kit_strict {
                match text_of(schedule, "kind") {
                    Some(k) if k == crate::script_schedules::KIND => {
                        row.insert("enabled".into(), Value::Bool(false));
                        if let Some(name) = text_of(schedule, "name") {
                            summary.notes.push(format!("Script schedule {name} was installed paused so you can review its command before turning it on."));
                        }
                    }
                    Some(k) if k == crate::conditional_schedules::KIND_HTTP => {
                        row.insert("enabled".into(), Value::Bool(false));
                        if let Some(name) = text_of(schedule, "name") {
                            summary.notes.push(format!("HTTP schedule {name} was installed paused so you can review its URL before turning it on."));
                        }
                    }
                    Some(k) if k == crate::conditional_schedules::KIND_TOOL => {
                        if let Some(cfg) = row.get_mut("check_config").and_then(Value::as_object_mut) {
                            for field in ["mcp_server", "server"] {
                                if let Some(server) = cfg.get(field).and_then(Value::as_str).map(str::to_string) {
                                    if let Some(renamed) = server_names.get(&server) {
                                        cfg.insert(field.into(), Value::String(renamed.clone()));
                                    }
                                }
                            }
                        }
                        row.insert("enabled".into(), Value::Bool(false));
                        if let Some(name) = text_of(schedule, "name") {
                            summary.notes.push(format!("Tool schedule {name} was installed paused because kit agents start in read-only approval mode."));
                        }
                    }
                    _ => {}
                }
            }
            row.insert("user_id".into(), Value::String(user.to_string()));
            Self::insert_row(&mut tx, "schedules", &cols["schedules"], row).await?;
        }
        let mut webhooks = 0;
        for feed in &bundle.feeds {
            let mut row = prepare(
                feed,
                &[
                    "next_poll_at", "last_polled_at", "last_error", "updated_at", "secret_ciphertext", "secret_nonce", "secret_set_at",
                    "secret_shown_at", "auth_grace_until", "authed_at", "unauth_at", "grace_noted_at", "auth_failures", "auth_failed_at",
                    "auth_noted_at",
                ],
            );
            if row.get("token").is_some_and(|t| !t.is_null()) {
                row.insert("token".into(), Value::String(crate::feeds::new_token()));
                webhooks += 1;
                if let Some(name) = text_of(feed, "name") {
                    summary.notes.push(format!("The webhook feed {name} has a new address and a new secret; open its feed to see the secret and update the service that sends to it"));
                }
            }
            row.insert("owner_user_id".into(), Value::String(user.to_string()));
            Self::insert_row(&mut tx, "agent_feeds", &cols["agent_feeds"], row).await?;
        }
        for rule in &bundle.rules {
            if kit_strict && text_of(rule, "scope") == Some(crate::approvals::SCOPE) {
                continue;
            }
            let mut row = if kit_strict {
                prepare(rule, &["updated_at", "default_key", "stock"])
            } else {
                prepare(rule, &["updated_at"])
            };
            if names_targets(rule) && !names_targets(&Value::Object(row.clone())) {
                row.insert("enabled".into(), Value::Bool(false));
            }
            row.insert("user_id".into(), Value::String(user.to_string()));
            if kit_strict || row.get("org_id").is_some_and(|o| !o.is_null()) {
                row.insert("org_id".into(), Value::String(org.to_string()));
            }
            if !kit_strict {
                if let Some(key) = row.get("default_key").and_then(Value::as_str) {
                    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM world_rules WHERE user_id = $1 AND default_key = $2)")
                        .bind(user)
                        .bind(key)
                        .fetch_one(&mut *tx)
                        .await?;
                    if taken {
                        continue;
                    }
                }
            }
            Self::insert_row(&mut tx, "world_rules", &cols["world_rules"], row).await?;
        }
        for item in &bundle.items {
            let mut row = prepare(item, &["updated_at"]);
            row.insert("owner_user_id".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_items", &cols["world_items"], row).await?;
        }
        let mut taken_reports = HashSet::new();
        Self::insert_quests(&mut tx, user, org, &bundle.quests, &bundle.milestones, &ids, &known, &cols, None).await?;
        for report in &bundle.reports {
            let mut row = prepare(report, &["task_id", "channel_id", "updated_at", "share_token", "shared_at"]);
            if let Some(slug) = text_of(report, "slug") {
                let fresh = Self::free_name(&mut tx, "SELECT EXISTS (SELECT 1 FROM world_reports WHERE slug = $1 AND owner_user_id = $2)", Some(user), slug, &mut taken_reports)
                    .await?;
                row.insert("slug".into(), Value::String(fresh));
            }
            row.insert("owner_user_id".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_reports", &cols["world_reports"], row).await?;
        }
        for todo in &bundle.todos {
            let mut row = prepare(todo, &["updated_at", "last_nudged_at"]);
            row.insert("owner_user_id".into(), Value::String(user.to_string()));
            row.insert("org_id".into(), Value::String(org.to_string()));
            Self::insert_row(&mut tx, "world_todos", &cols["world_todos"], row).await?;
        }
        for message in &bundle.messages {
            let mut row = prepare(message, &["session_id", "run_id"]);
            if let Some(Value::Object(meta)) = row.get_mut("meta") {
                meta.remove("task_id");
                meta.remove("attachments");
            }
            Self::insert_row(&mut tx, "agent_messages", &cols["agent_messages"], row).await?;
        }
        for attempt in &bundle.practice_attempts {
            let mut row = prepare(attempt, &["coach_message_id"]);
            if row.get("report_id").is_none_or(Value::is_null) {
                continue;
            }
            row.insert("user_id".into(), Value::String(user.to_string()));
            Self::insert_row(&mut tx, "world_practice_attempts", &cols["world_practice_attempts"], row).await?;
        }
        for pref in &bundle.practice_coach_prefs {
            let Some(agent) = id_of(pref, "agent_id").and_then(|id| ids.get(&id)).and_then(|n| Uuid::parse_str(n).ok()) else { continue };
            let Some(subject) = text_of(pref, "subject") else { continue };
            sqlx::query(
                "INSERT INTO world_practice_coach_prefs (user_id, org_id, subject, agent_id) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (user_id, org_id, subject) DO UPDATE SET agent_id = EXCLUDED.agent_id, updated_at = NOW()
                 WHERE NOT EXISTS (SELECT 1 FROM agent_profiles a WHERE a.id = world_practice_coach_prefs.agent_id AND a.org_id = $2 AND a.archived_at IS NULL)",
            )
            .bind(user)
            .bind(org)
            .bind(subject)
            .bind(agent)
            .execute(&mut *tx)
            .await?;
        }

        let source = bundle
            .source
            .org_name
            .as_deref()
            .map(|name| format!("the organization {name} in another Loka"))
            .unwrap_or_else(|| "another Loka".to_string());
        for agent in &bundle.agents {
            let Some(old) = id_of(agent, "id") else { continue };
            let Some(new) = ids.get(&old).and_then(|n| Uuid::parse_str(n).ok()) else { continue };
            let summary_text = bundle
                .memories
                .iter()
                .find(|m| id_of(m, "agent_id").as_deref() == Some(old.as_str()))
                .and_then(|m| text_of(m, "summary"));
            let notes = text_of(agent, "slug").and_then(|slug| {
                bundle
                    .skills
                    .iter()
                    .find(|s| text_of(s, "name") == Some(&format!("{slug}-notes")))
                    .and_then(|s| text_of(s, "body"))
            });
            let mut conversation: Vec<(String, String)> = bundle
                .messages
                .iter()
                .filter(|m| id_of(m, "agent_id").as_deref() == Some(old.as_str()))
                .filter_map(|m| {
                    let who = if text_of(m, "author_kind") == Some("agent") { "You" } else { "Owner" };
                    text_of(m, "body").map(|b| (who.to_string(), b.to_string()))
                })
                .collect();
            if conversation.len() > MEMORY_MESSAGES {
                conversation.drain(..conversation.len() - MEMORY_MESSAGES);
            }
            let memory = if kit_strict { None } else { Some(memory_note(&source, summary_text, notes, &conversation)) };
            sqlx::query(
                "INSERT INTO agent_sessions (agent_id, role, backend, model, summary, usage_baseline)
                 SELECT id, 'main', cli, model, $2, '{}'::jsonb FROM agent_profiles WHERE id = $1",
            )
            .bind(new)
            .bind(memory)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        if webhooks > 0 {
            if let Err(error) = self.ensure_feed_secrets().await {
                tracing::warn!(%error, "imported webhook feeds got no secret yet");
            }
        }

        for team in &bundle.teams {
            let Some(old) = id_of(team, "id") else { continue };
            let mut agents = Vec::new();
            let mut people = Vec::new();
            for member in bundle.team_members.iter().filter(|m| id_of(m, "team_id").as_deref() == Some(old.as_str())) {
                let Some(mapped) = id_of(member, "member_id").and_then(|id| ids.get(&id)).and_then(|n| Uuid::parse_str(n).ok()) else { continue };
                if text_of(member, "member_kind") == Some("agent") {
                    agents.push(mapped);
                } else if mapped == user {
                    people.push(mapped);
                }
            }
            let lead = id_of(team, "lead_agent_id").and_then(|id| ids.get(&id)).and_then(|n| Uuid::parse_str(n).ok());
            let new = crate::teams::NewTeam {
                name: text_of(team, "name").unwrap_or("Team").to_string(),
                purpose: text_of(team, "purpose").unwrap_or_default().to_string(),
                rules: text_of(team, "rules").unwrap_or_default().to_string(),
                lead,
                agents,
                people,
                channel: text_of(team, "channel_name").map(str::to_string),
                created_by_agent: None,
                org: Some(org),
            };
            match self.create_team(user, new).await {
                Ok(created) => {
                    summary.created_team_ids.push(created.id);
                    if let Some(temp_id) = ids.get(&old).and_then(|s| Uuid::parse_str(s).ok()) {
                        let _ = sqlx::query(
                            "UPDATE world_rules SET team_ids = array_replace(team_ids, $1, $2)
                             WHERE user_id = $3 AND org_id = $4 AND $1 = ANY(team_ids)",
                        )
                        .bind(temp_id)
                        .bind(created.id)
                        .bind(user)
                        .bind(org)
                        .execute(self.pool())
                        .await;
                    }
                }
                Err(error) => {
                    summary.notes.push(format!("The team {} was not recreated: {error}", text_of(team, "name").unwrap_or("Team")));
                }
            }
        }

        if !kit_strict {
            let has_main: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM org_members m JOIN agent_profiles a ON a.id = m.main_agent_id
                 WHERE m.org_id = $1 AND m.user_id = $2)",
            )
            .bind(org)
            .bind(user)
            .fetch_one(self.pool())
            .await?;
            let old_main = bundle.source.main_agent_id.map(|id| id.to_string());
            let new_main = old_main.and_then(|id| ids.get(&id)).and_then(|n| Uuid::parse_str(n).ok());
            if let Some(main) = new_main.filter(|_| options.make_main || !has_main) {
                self.set_main_agent(user, main).await?;
                summary.main_agent_id = Some(main);
            }
        }
        let runners = crate::runners::RunnerStore::new(self.pool().clone());
        for agent in new_agents.iter().filter(|_| !options.wait_for_device) {
            if let Err(error) = runners.assign_default_runner(*agent).await {
                tracing::warn!(%error, agent_id = %agent, "could not pick a device for an imported agent");
            }
        }
        summary.needs_values.sort();
        summary.needs_values.dedup();
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_literal_values_but_keeps_secret_refs() {
        let mut definition = json!({
            "command": "npx",
            "env": {"TOKEN": "abc123", "KEY": "${secret:KEY}"},
        });
        assert!(mask_definition(&mut definition));
        assert_eq!(definition["env"]["TOKEN"], json!("***"));
        assert_eq!(definition["env"]["KEY"], json!("${secret:KEY}"));

        let mut remote = json!({
            "command": "npx",
            "args": ["-y", "mcp-remote", "https://mcp.notion.com/mcp"],
            "env": {"MCP_REMOTE_CONFIG_DIR": "/Users/me/.mcp-auth/work", "NOTION_TOKEN": "ntn_x", "API_SECRET": "short"},
        });
        assert!(mask_definition(&mut remote));
        assert_eq!(remote["env"]["MCP_REMOTE_CONFIG_DIR"], json!("/Users/me/.mcp-auth/work"));
        assert_eq!(remote["env"]["NOTION_TOKEN"], json!("***"));
        assert_eq!(remote["env"]["API_SECRET"], json!("***"));

        let mut tavily = json!({
            "type": "http",
            "url": "https://mcp.tavily.com/mcp/?tavilyApiKey=tvly-dev-abcdEFGH12345678",
            "args": ["DEEPSEEK_KEY=abc123xyz", "https://mcp.exa.ai/mcp?exaApiKey=a1b2c3d4-e5f6"],
        });
        assert!(mask_definition(&mut tavily));
        assert_eq!(tavily["url"], json!("https://mcp.tavily.com/mcp/?tavilyApiKey=***"));
        assert_eq!(tavily["args"], json!(["DEEPSEEK_KEY=***", "https://mcp.exa.ai/mcp?exaApiKey=***"]));
        assert_eq!(remote["args"], json!(["-y", "mcp-remote", "https://mcp.notion.com/mcp"]));

        let mut headers = json!({"url": "https://example.com/mcp", "headers": {"X-Team": "", "Authorization": "Bearer abc"}});
        assert!(mask_definition(&mut headers));
        assert_eq!(headers["headers"]["Authorization"], json!("***"));
        assert_eq!(headers["headers"]["X-Team"], json!(""));

        let mut plain = json!({"command": "uvx", "args": ["server"], "env": {"WORKSPACE": "/Users/me/code"}});
        assert!(!mask_definition(&mut plain));
        assert_eq!(plain["env"]["WORKSPACE"], json!("/Users/me/code"));
    }

    #[test]
    fn plain_settings_are_short_and_never_secret_named() {
        assert!(plain_setting("WORKSPACE_DIR", "/Users/me/code"));
        assert!(plain_setting("LOG_LEVEL", "debug"));
        assert!(!plain_setting("GITHUB_TOKEN", "x"));
        assert!(!plain_setting("db_password", "hunter2"));
        assert!(!plain_setting("SESSION_NAME", "work"));
        assert!(!plain_setting("NOTES", &"a".repeat(513)));
        assert!(!plain_setting("NOTES", "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[test]
    fn moving_keys_never_print_their_value() {
        let key = MovingKey { name: "OPENAI_API_KEY".into(), value: "sk-very-secret".into(), agents: vec![] };
        assert!(!format!("{key:?}").contains("sk-very-secret"));
    }

    #[tokio::test]
    async fn export_bundle_and_keys_for_the_move() -> Result<()> {
        let Some(pool) = crate::test_db::connect_with_max(1).await? else {
            return Ok(());
        };
        crate::environment::initialize_for_tests();
        let store = WorldStore::new(pool.clone());
        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Mover') RETURNING id")
            .bind(format!("portable-{}@example.com", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let other: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Someone else') RETURNING id")
            .bind(format!("portable-{}@example.com", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let home = crate::orgs::DEFAULT_ORG;
        for user in [owner, other] {
            sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING")
                .bind(home)
                .bind(user)
                .execute(&pool)
                .await?;
        }
        let slug = format!("mover-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let agent = store
            .create_agent(crate::world::NewAgent {
                slug: &slug,
                name: "Mover",
                avatar_emoji: "",
                cli: "claude",
                model: "sonnet",
                persona: Some("Calm and careful."),
                role: "worker",
                look: json!({}),
                gear: json!({}),
                visibility: "private",
                owner_user_id: Some(owner),
                org_id: Some(home),
                revoked_powers: Some(Vec::new()),
            })
            .await?;
        sqlx::query("INSERT INTO agent_messages (agent_id, author_kind, author_user_id, body) VALUES ($1, 'user', $2, 'Remember the blue door')")
            .bind(agent.id)
            .bind(owner)
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO world_skills (name, body, created_by, org_id) VALUES ($1, 'Likes tea', $2, $3)")
            .bind(format!("{slug}-notes"))
            .bind(owner)
            .bind(home)
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO world_mcp_servers (name, definition, created_by, org_id) VALUES ($1, $2, $3, $4)")
            .bind(format!("{slug}-server"))
            .bind(json!({"command": "npx", "env": {"API_TOKEN": "tok_live_value", "WORKSPACE": "/tmp/work"}}))
            .bind(owner)
            .bind(home)
            .execute(&pool)
            .await?;
        let report = |title: &str, body: &str| crate::reports::NewReport {
            owner_user_id: owner,
            by: crate::reports::ReportActor::User(owner),
            title: title.into(),
            body: body.into(),
            folder: None,
            tags: vec![],
            visibility: None,
            pinned: false,
            task_id: None,
        };
        store.create_report(report("Plan", "Body")).await?;
        store.create_report(report("Index", "See [[Plan]].")).await?;

        store.save_environment(owner, home, "OPENAI_API_KEY", "sk-test-value").await?;
        store.set_environment_agents(owner, home, "OPENAI_API_KEY", &[agent.id]).await?;
        store.save_environment(owner, home, "VAULTED_KEY", "op://Private/Item/credential").await?;
        store.save_environment(other, home, "OTHER_KEY", "not-yours").await?;

        let bundle = store.export_bundle(owner, home, Some("http://127.0.0.1:3000".into())).await?;
        assert_eq!((bundle.format.as_str(), bundle.version), (FORMAT, VERSION));
        assert_eq!(bundle.source.user_id, owner);
        assert_eq!(bundle.agents.len(), 1);
        assert_eq!(bundle.reports.len(), 2);
        assert_eq!(bundle.messages.len(), 1);
        assert_eq!(bundle.skills.len(), 1);
        assert_eq!(bundle.mcp_servers.len(), 1);
        assert_eq!(bundle.mcp_servers[0]["definition"]["env"]["API_TOKEN"], json!("***"));
        assert_eq!(bundle.mcp_servers[0]["definition"]["env"]["WORKSPACE"], json!("/tmp/work"));
        assert!(bundle.messages[0].get("session_id").is_none());
        let text = serde_json::to_string(&bundle)?;
        assert!(!text.contains("tok_live_value"));
        let back: Bundle = serde_json::from_str(&text)?;
        assert_eq!(back.agents.len(), 1);

        let theirs = store.export_bundle(other, home, None).await?;
        assert!(theirs.agents.is_empty() && theirs.reports.is_empty() && theirs.skills.is_empty());

        let keys = store.moving_keys(owner).await?;
        assert_eq!(keys, vec![MovingKey { name: "OPENAI_API_KEY".into(), value: "sk-test-value".into(), agents: vec![agent.id] }]);

        sqlx::query("DELETE FROM world_reports WHERE owner_user_id = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM world_skills WHERE created_by = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM world_mcp_servers WHERE created_by = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_profiles WHERE owner_user_id = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(vec![owner, other]).execute(&pool).await?;
        Ok(())
    }
}
