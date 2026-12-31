use anyhow::Result;
use serde_json::json;
use uuid::Uuid;

use crate::orgs::{audit_in, lock_org};
use crate::withdraw::{announce_stopped, close_terminals_of, stop_agents_work, stop_error, StoppedWork, STOPPED_BY};
use crate::world::WorldStore;

pub const CONFIRM_WORD: &str = "RESET";
const WHY: &str = "The workspace was factory reset.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactoryResetRefusal {
    NotFound,
    Unverified,
    NotOwner,
    InvalidConfirm,
}

#[derive(Debug, Default)]
pub struct FactoryResetOutcome {
    pub org_id: Uuid,
    pub agents_removed: usize,
    pub runs_stopped: usize,
    pub wipe_connections_and_keys: bool,
    pub affected_users: Vec<Uuid>,
    pub stopped: StoppedWork,
    pub oauth_tokens_to_revoke: Vec<String>,
}

impl WorldStore {
    pub async fn factory_reset(
        &self,
        user: Uuid,
        org: Uuid,
        confirm: &str,
        wipe_connections_and_keys: bool,
    ) -> Result<std::result::Result<FactoryResetOutcome, FactoryResetRefusal>> {
        if confirm != CONFIRM_WORD {
            return Ok(Err(FactoryResetRefusal::InvalidConfirm));
        }

        let mut tx = self.pool().begin().await?;
        lock_org(&mut tx, org).await?;

        let user_row: Option<(bool, bool)> = sqlx::query_as(
            "SELECT disabled_at IS NOT NULL,
                    verify_required AND \"emailVerified\" IS NULL
                      AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.\"userId\" = u.id AND a.provider <> 'credentials')
             FROM users u WHERE u.id = $1 FOR UPDATE",
        )
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;

        let Some((disabled, unverified)) = user_row else {
            return Ok(Err(FactoryResetRefusal::NotFound));
        };
        if disabled {
            return Ok(Err(FactoryResetRefusal::NotFound));
        }
        if unverified {
            return Ok(Err(FactoryResetRefusal::Unverified));
        }

        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM org_members WHERE org_id = $1 AND user_id = $2",
        )
        .bind(org)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;
        if role.as_deref() != Some("owner") {
            return Ok(Err(FactoryResetRefusal::NotOwner));
        }

        sqlx::query(
            "SELECT id FROM agent_tasks
             WHERE org_id = $1 OR assigned_agent_id IN (SELECT id FROM agent_profiles WHERE org_id = $1)
             ORDER BY id FOR UPDATE",
        )
        .bind(org)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "SELECT r.id FROM session_runs r
             JOIN agent_profiles a ON a.id = r.agent_id
             WHERE a.org_id = $1 ORDER BY r.id FOR UPDATE OF r",
        )
        .bind(org)
        .execute(&mut *tx)
        .await?;
        sqlx::query("SELECT id FROM agent_profiles WHERE org_id = $1 ORDER BY id FOR UPDATE")
            .bind(org)
            .execute(&mut *tx)
            .await?;
        if sqlx::query_scalar::<_, Uuid>("SELECT id FROM orgs WHERE id = $1 FOR UPDATE")
            .bind(org)
            .fetch_optional(&mut *tx)
            .await?
            .is_none()
        {
            return Ok(Err(FactoryResetRefusal::NotFound));
        }

        let affected_users: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM org_members WHERE org_id = $1")
            .bind(org)
            .fetch_all(&mut *tx)
            .await?;
        let agents: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM agent_profiles WHERE org_id = $1")
            .bind(org)
            .fetch_all(&mut *tx)
            .await?;
        let tasks: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM agent_tasks WHERE org_id = $1")
            .bind(org)
            .fetch_all(&mut *tx)
            .await?;
        let channels: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM channels WHERE org_id = $1")
            .bind(org)
            .fetch_all(&mut *tx)
            .await?;
        let items: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM world_items WHERE org_id = $1")
            .bind(org)
            .fetch_all(&mut *tx)
            .await?;
        let org_teams: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT t.id FROM agent_teams t
             WHERE t.channel_id = ANY($1)
                OR t.lead_agent_id = ANY($2)
                OR EXISTS (SELECT 1 FROM agent_team_members m WHERE m.team_id = t.id AND m.member_kind = 'agent' AND m.member_id = ANY($2))
                OR t.id IN (SELECT team_id FROM starter_teams WHERE owner_user_id = $3 AND org_key = $4 AND team_id IS NOT NULL)
                OR (t.owner_user_id = $3
                    AND t.channel_id IS NULL
                    AND t.lead_agent_id IS NULL
                    AND NOT EXISTS (SELECT 1 FROM agent_team_members m WHERE m.team_id = t.id AND m.member_kind = 'agent'))",
        )
        .bind(&channels)
        .bind(&agents)
        .bind(user)
        .bind(org)
        .fetch_all(&mut *tx)
        .await?;
        let mut stopped = stop_agents_work(&mut tx, &agents, WHY).await?;
        if !agents.is_empty() {
            let extra_runs: Vec<(Uuid, bool, Option<Uuid>)> = sqlx::query_as(
                "UPDATE session_runs
                 SET status = 'cancelled', stop_requested_by = COALESCE(stop_requested_by, $2),
                     error = COALESCE(error, $3), finished_at = COALESCE(finished_at, NOW())
                 WHERE agent_id = ANY($1) AND status IN ('queued', 'running')
                 RETURNING id, lease_id IS NOT NULL,
                   COALESCE((SELECT l.runner_id FROM runner_leases l WHERE l.id = session_runs.lease_id), session_runs.runner_id)",
            )
            .bind(&agents)
            .bind(STOPPED_BY)
            .bind(stop_error(WHY))
            .fetch_all(&mut *tx)
            .await?;
            let extra_leases: Vec<(Uuid, Uuid)> = sqlx::query_as(
                "UPDATE runner_leases
                 SET status = 'cancelled', finished_at = COALESCE(finished_at, NOW())
                 WHERE run_id IN (SELECT id FROM session_runs WHERE agent_id = ANY($1))
                   AND status IN ('active', 'finishing')
                 RETURNING run_id, runner_id",
            )
            .bind(&agents)
            .fetch_all(&mut *tx)
            .await?;
            for (run_id, leased, runner_id) in extra_runs {
                stopped.runs.push(run_id);
                if leased {
                    stopped.on_runners.push(run_id);
                }
                if let Some(runner_id) = runner_id {
                    stopped.runners.push(runner_id);
                }
            }
            for (run_id, runner_id) in extra_leases {
                stopped.on_runners.push(run_id);
                stopped.runners.push(runner_id);
            }
            let agent_runners: Vec<Uuid> = sqlx::query_scalar(
                "SELECT DISTINCT runner_id FROM agent_profiles WHERE id = ANY($1) AND runner_id IS NOT NULL",
            )
            .bind(&agents)
            .fetch_all(&mut *tx)
            .await?;
            stopped.runners.extend(agent_runners);
            stopped.runs.sort();
            stopped.runs.dedup();
            stopped.on_runners.sort();
            stopped.on_runners.dedup();
            stopped.runners.sort();
            stopped.runners.dedup();
        }

        close_terminals_of(&mut tx, user).await?;
        if !agents.is_empty() {
            sqlx::query(
                "UPDATE terminal_sessions SET status = 'closed', close_reason = 'workspace_reset', closed_at = NOW()
                 WHERE agent_id = ANY($1) AND closed_at IS NULL",
            )
            .bind(&agents)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM schedules WHERE agent_id = ANY($1)")
                .bind(&agents)
                .execute(&mut *tx)
                .await?;
        }
        if !tasks.is_empty() {
            sqlx::query("DELETE FROM schedules WHERE task_id = ANY($1)")
                .bind(&tasks)
                .execute(&mut *tx)
                .await?;
        }

        sqlx::query("UPDATE org_members SET main_agent_id = NULL WHERE org_id = $1")
            .bind(org)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE users SET main_agent_id = NULL
             WHERE active_org_id = $1 OR main_agent_id = ANY($2)",
        )
        .bind(org)
        .bind(&agents)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM starter_teams
             WHERE (owner_user_id = $1 AND org_key = $2) OR team_id = ANY($3)",
        )
        .bind(user)
        .bind(org)
        .bind(&org_teams)
        .execute(&mut *tx)
        .await?;
        if !org_teams.is_empty() {
            sqlx::query("DELETE FROM agent_teams WHERE id = ANY($1)")
                .bind(&org_teams)
                .execute(&mut *tx)
                .await?;
        }
        if !agents.is_empty() {
            sqlx::query("DELETE FROM agent_team_members WHERE member_kind = 'agent' AND member_id = ANY($1)")
                .bind(&agents)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM channel_members WHERE member_kind = 'agent' AND member_id = ANY($1)")
                .bind(&agents)
                .execute(&mut *tx)
                .await?;
        }

        sqlx::query(
            "DELETE FROM conversation_reads
             WHERE (scope_kind = 'agent' AND scope_id = ANY($1))
                OR (scope_kind = 'channel' AND scope_id = ANY($2))",
        )
        .bind(&agents)
        .bind(&channels)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM academy_offers
             WHERE user_id = $1
               AND (agent_id = ANY($2) OR task_id = ANY($3) OR challenge_id = ANY($4)
                    OR (agent_id IS NULL AND task_id IS NULL AND challenge_id IS NULL))",
        )
        .bind(user)
        .bind(&agents)
        .bind(&tasks)
        .bind(&items)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM challenge_attempts
             WHERE user_id = $1
               AND (challenge_id = ANY($2)
                    OR session_id IN (SELECT id FROM agent_sessions WHERE agent_id = ANY($3)))",
        )
        .bind(user)
        .bind(&items)
        .bind(&agents)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM world_reports WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM channels WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM agent_tasks WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM agent_profiles WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_items WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_regions WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_todos WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_input_tags WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_rules WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_skills WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_command_rules WHERE org_id = $1")
            .bind(org)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM world_practice_coach_prefs WHERE org_id = $1")
            .bind(org)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM world_host_grants WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_kit_installs WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_kits WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_cleanups WHERE org_id = $1").bind(org).execute(&mut *tx).await?;

        sqlx::query("DELETE FROM world_uploads WHERE org_id = $1").bind(org).execute(&mut *tx).await?;

        sqlx::query("DELETE FROM user_progress WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM challenge_attempts WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM academy_offers WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM notification_reads WHERE user_id = $1").bind(user).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM github_seen WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM slack_seen WHERE user_id = $1").bind(user).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM repo_profiles WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM schedules WHERE user_id = $1 AND agent_id IS NULL AND task_id IS NULL")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM terminal_sessions WHERE owner_user_id = $1 AND agent_id IS NULL")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM world_trusted WHERE org_id = $1").bind(org).execute(&mut *tx).await?;

        let mut oauth_tokens_to_revoke = Vec::new();
        if wipe_connections_and_keys {
            sqlx::query("DELETE FROM world_environment WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM world_shared_environment WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            oauth_tokens_to_revoke = Self::delete_org_connections_tx(&mut tx, org).await?;
            sqlx::query("DELETE FROM world_mcp_servers WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM slack_identities WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM slack_link_codes WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM slack_bot_threads WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM api_tokens WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM user_org_integrations WHERE org_id = $1")
                .bind(org)
                .execute(&mut *tx)
                .await?;
        }

        let general_id: Uuid = sqlx::query_scalar(
            "INSERT INTO channels (name, topic, kind, created_by, org_id)
             VALUES ('general', 'Everyone, people and agents', 'channel', $1, $2)
             RETURNING id",
        )
        .bind(user)
        .bind(org)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO channel_members (channel_id, member_kind, member_id)
             SELECT $1, 'user', user_id FROM org_members WHERE org_id = $2
             ON CONFLICT DO NOTHING",
        )
        .bind(general_id)
        .bind(org)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM world_notifications WHERE org_id = $1").bind(org).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM world_events WHERE org_id = $1").bind(org).execute(&mut *tx).await?;

        sqlx::query(
            "UPDATE users
             SET main_agent_id = NULL, onboarding = NULL, onboarded_at = NULL,
                 loka_progress = '{}'::jsonb, input_tags_seeded = FALSE,
                 status_emoji = NULL, status_text = NULL
             WHERE id = $1",
        )
        .bind(user)
        .execute(&mut *tx)
        .await?;

        audit_in(
            &mut tx,
            org,
            Some(user),
            "workspace.factory_reset",
            None,
            json!({
                "wipe_connections_and_keys": wipe_connections_and_keys,
                "agents_removed": agents.len(),
                "runs_stopped": stopped.runs.len(),
            }),
        )
        .await?;

        sqlx::query(
            "INSERT INTO world_events (type, org_id, actor_user_id, payload)
             VALUES ('workspace.reset', $1, $2, $3)",
        )
        .bind(org)
        .bind(user)
        .bind(json!({
            "org_id": org,
            "actor_user_id": user,
            "wipe_connections_and_keys": wipe_connections_and_keys,
        }))
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        announce_stopped(self.pool(), &stopped).await;

        Ok(Ok(FactoryResetOutcome {
            org_id: org,
            agents_removed: agents.len(),
            runs_stopped: stopped.runs.len(),
            wipe_connections_and_keys,
            affected_users,
            stopped,
            oauth_tokens_to_revoke,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    async fn person(pool: &PgPool, tag: &str, label: &str) -> Result<Uuid> {
        Ok(sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, \"emailVerified\", onboarded_at, loka_progress, input_tags_seeded, github_feed, slack_source)
             VALUES ($1, $2, 'write', NOW(), NOW(), '{\"tried\":[\"chat\"]}'::jsonb, TRUE, TRUE, 'desktop') RETURNING id",
        )
        .bind(format!("{label}-{tag}@reset.test"))
        .bind(label)
        .fetch_one(pool)
        .await?)
    }

    async fn seed_workspace(pool: &PgPool, owner: Uuid, org: Uuid, tag: &str) -> Result<(Uuid, Uuid, Uuid, Uuid, Uuid, String)> {
        let runner: Uuid = sqlx::query_scalar(
            "INSERT INTO world_runners (owner_user_id, name, platform, token_hash, status)
             VALUES ($1, $2, 'macos', $3, 'online') RETURNING id",
        )
        .bind(owner)
        .bind(format!("mac-{tag}"))
        .bind([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat())
        .fetch_one(pool)
        .await?;

        let agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
             VALUES ($1, $1, 'claude', 'opus', $2, $3, $4) RETURNING id",
        )
        .bind(format!("bot-{tag}"))
        .bind(owner)
        .bind(org)
        .bind(runner)
        .fetch_one(pool)
        .await?;

        sqlx::query("UPDATE users SET main_agent_id = $2, status_emoji = '🎯', status_text = 'Working' WHERE id = $1")
            .bind(owner)
            .bind(agent)
            .execute(pool)
            .await?;
        sqlx::query("UPDATE org_members SET main_agent_id = $3 WHERE org_id = $1 AND user_id = $2")
            .bind(org)
            .bind(owner)
            .bind(agent)
            .execute(pool)
            .await?;

        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, status, runner_id)
             VALUES ($1, 'task', 'claude', 'opus', 'active', $2) RETURNING id",
        )
        .bind(agent)
        .bind(runner)
        .fetch_one(pool)
        .await?;
        let lease = Uuid::new_v4();
        let run: Uuid = sqlx::query_scalar(
            "INSERT INTO session_runs (session_id, agent_id, kind, status, prompt, started_at, lease_id, runner_id)
             VALUES ($1, $2, 'task', 'running', 'work', NOW(), $3, $4) RETURNING id",
        )
        .bind(session)
        .bind(agent)
        .bind(lease)
        .bind(runner)
        .fetch_one(pool)
        .await?;
        sqlx::query(
            "INSERT INTO runner_leases (id, run_id, runner_id, mcp_token_hash, expires_at)
             VALUES ($1, $2, $3, $4, NOW() + INTERVAL '5 minutes')",
        )
        .bind(lease)
        .bind(run)
        .bind(runner)
        .bind([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat())
        .execute(pool)
        .await?;

        sqlx::query(
            "INSERT INTO agent_messages (agent_id, session_id, author_kind, author_user_id, body)
             VALUES ($1, $2, 'user', $3, 'hello')",
        )
        .bind(agent)
        .bind(session)
        .bind(owner)
        .execute(pool)
        .await?;

        let channel: Uuid = sqlx::query_scalar(
            "INSERT INTO channels (name, kind, created_by, org_id) VALUES ($1, 'channel', $2, $3) RETURNING id",
        )
        .bind(format!("chan-{tag}"))
        .bind(owner)
        .bind(org)
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO channel_members (channel_id, member_kind, member_id) VALUES ($1, 'user', $2), ($1, 'agent', $3)")
            .bind(channel)
            .bind(owner)
            .bind(agent)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO channel_messages (channel_id, author_kind, author_user_id, body) VALUES ($1, 'user', $2, 'hey')")
            .bind(channel)
            .bind(owner)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO conversation_reads (user_id, scope_kind, scope_id, last_read_seq) VALUES ($1, 'agent', $2, 10), ($1, 'channel', $3, 10)")
            .bind(owner)
            .bind(agent)
            .bind(channel)
            .execute(pool)
            .await?;

        let task: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (user_id, org_id, assigned_agent_id, title, description, status)
             VALUES ($1, $2, $3, $4, 'desc', 'in_progress') RETURNING id",
        )
        .bind(owner)
        .bind(org)
        .bind(agent)
        .bind(format!("task-{tag}"))
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO task_milestones (task_id, position, title) VALUES ($1, 1, 'step 1')")
            .bind(task)
            .execute(pool)
            .await?;

        let team: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_teams (owner_user_id, name, slug, lead_agent_id, channel_id)
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(owner)
        .bind(format!("Team {tag}"))
        .bind(format!("team-{tag}"))
        .bind(agent)
        .bind(channel)
        .fetch_one(pool)
        .await?;

        let report: Uuid = sqlx::query_scalar(
            "INSERT INTO world_reports (owner_user_id, author_user_id, org_id, title, slug, body)
             VALUES ($1, $1, $2, $3, $4, 'notes') RETURNING id",
        )
        .bind(owner)
        .bind(org)
        .bind(format!("Report {tag}"))
        .bind(format!("report-{tag}"))
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO world_report_revisions (report_id, revision, title, body, author_user_id) VALUES ($1, 1, 'r1', 'notes', $2)")
            .bind(report)
            .bind(owner)
            .execute(pool)
            .await?;

        sqlx::query("INSERT INTO world_todos (owner_user_id, org_id, text) VALUES ($1, $2, 'buy milk')")
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_rules (user_id, org_id, scope, body) VALUES ($1, $2, 'all', 'be brief')")
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_command_rules (owner_user_id, org_id, kind, rule) VALUES ($1, $2, 'allow', 'cargo test')")
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_skills (name, description, body, scope, created_by, org_id) VALUES ($1, 'd', 'b', 'agent', $2, $3)")
            .bind(format!("skill-{tag}"))
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_input_tags (owner_user_id, org_id, slug, label, tone, position) VALUES ($1, $2, $3, 'Ask', 'amber', 0)")
            .bind(owner)
            .bind(org)
            .bind(format!("tag-{tag}"))
            .execute(pool)
            .await?;
        let region: Uuid = sqlx::query_scalar(
            "INSERT INTO world_regions (owner_user_id, org_id, name, slug, theme, seed)
             VALUES ($1, $2, 'Custom', $3, 'meadow', 1) RETURNING id",
        )
        .bind(owner)
        .bind(org)
        .bind(format!("region-{tag}"))
        .fetch_one(pool)
        .await?;
        sqlx::query("INSERT INTO world_items (kind, name, owner_user_id, org_id, region_id, data) VALUES ('list', 'pin', $1, $2, $3, '{}'::jsonb)")
            .bind(owner)
            .bind(org)
            .bind(region)
            .execute(pool)
            .await?;
        let object_key = format!("pic-{tag}.png");
        sqlx::query("INSERT INTO world_uploads (mime, name, size, bytes, uploaded_by, org_id) VALUES ('image/png', $1, 4, '\\x01020304', $2, $3)")
            .bind(&object_key)
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO user_progress (user_id, org_id, xp, level) VALUES ($1, $2, 120, 3)")
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query(
            "INSERT INTO user_org_integrations (user_id, org_id, slack_source, github_feed, academy_on)
             VALUES ($1, $2, 'desktop', TRUE, TRUE)
             ON CONFLICT (user_id, org_id) DO UPDATE SET slack_source = 'desktop', github_feed = TRUE, academy_on = TRUE",
        )
        .bind(owner)
        .bind(org)
        .execute(pool)
        .await?;
        let nonce = vec![3u8; 12];
        sqlx::query("INSERT INTO world_environment (owner_user_id, org_id, name, ciphertext, nonce) VALUES ($1, $2, 'OPENAI_API_KEY', '\\x0102'::bytea, $3)")
            .bind(owner)
            .bind(org)
            .bind(&nonce)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_shared_environment (org_id, name, ciphertext, nonce, note, updated_by) VALUES ($1, 'SHARED_KEY', '\\x0102'::bytea, $2, '', $3)")
            .bind(org)
            .bind(&nonce)
            .bind(owner)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_connections (user_id, org_id, provider, state) VALUES ($1, $2, 'linear', 'connected')")
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO world_mcp_servers (name, definition, scope, created_by, org_id) VALUES ($1, '{\"url\":\"https://mcp.example.com\"}'::jsonb, 'agent', $2, $3)")
            .bind(format!("mcp-{tag}"))
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO slack_identities (team_id, slack_user_id, user_id, org_id, linked_by) VALUES ($1, $2, $3, $4, 'code')")
            .bind(format!("T{tag}"))
            .bind(format!("U{tag}"))
            .bind(owner)
            .bind(org)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO api_tokens (user_id, org_id, name, token_hash, prefix, scope) VALUES ($1, $2, 'cli', $3, 'loka_', 'read')")
            .bind(owner)
            .bind(org)
            .bind([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat())
            .execute(pool)
            .await?;

        Ok((runner, agent, channel, task, team, object_key))
    }

    struct TestOrg {
        id: Uuid,
    }

    async fn test_org(pool: &PgPool, owner: Uuid) -> Result<TestOrg> {
        let id: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Test Org', $2) RETURNING id")
            .bind(format!("reset-{}", &Uuid::new_v4().simple().to_string()[..8]))
            .bind(owner)
            .fetch_one(pool)
            .await?;
        sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
            .bind(id)
            .bind(owner)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO channels (name, topic, kind, created_by, org_id) VALUES ('general', 'Everyone', 'channel', $1, $2)")
            .bind(owner)
            .bind(id)
            .execute(pool)
            .await?;
        Ok(TestOrg { id })
    }

    async fn count_by(pool: &PgPool, sql: &str, id: Uuid) -> Result<i64> {
        Ok(sqlx::query_scalar(sql).bind(id).fetch_one(pool).await?)
    }

    #[tokio::test]
    async fn factory_reset_enforces_confirm_and_verified_owner_auth() -> Result<()> {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(1).await? else {
            return Ok(());
        };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string()[..8].to_string();

        let owner = person(&pool, &tag, "owner").await?;
        let admin = person(&pool, &tag, "admin").await?;
        let member = person(&pool, &tag, "member").await?;
        let guest = person(&pool, &tag, "guest").await?;
        let outsider = person(&pool, &tag, "outsider").await?;
        let org = test_org(&pool, owner).await?;
        for (u, role) in [(admin, "admin"), (member, "member"), (guest, "guest")] {
            sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, $3)")
                .bind(org.id)
                .bind(u)
                .bind(role)
                .execute(&pool)
                .await?;
        }

        assert_eq!(store.factory_reset(owner, org.id, "", false).await?.unwrap_err(), FactoryResetRefusal::InvalidConfirm);
        assert_eq!(store.factory_reset(owner, org.id, "reset", false).await?.unwrap_err(), FactoryResetRefusal::InvalidConfirm);
        assert_eq!(store.factory_reset(owner, org.id, "RESET ", false).await?.unwrap_err(), FactoryResetRefusal::InvalidConfirm);

        for caller in [admin, member, guest, outsider] {
            assert_eq!(
                store.factory_reset(caller, org.id, CONFIRM_WORD, false).await?.unwrap_err(),
                FactoryResetRefusal::NotOwner,
                "non-owner {caller} must be refused"
            );
        }

        assert_eq!(
            store.factory_reset(Uuid::new_v4(), org.id, CONFIRM_WORD, false).await?.unwrap_err(),
            FactoryResetRefusal::NotFound
        );

        sqlx::query("UPDATE users SET verify_required = TRUE, \"emailVerified\" = NULL WHERE id = $1")
            .bind(owner)
            .execute(&pool)
            .await?;
        assert_eq!(
            store.factory_reset(owner, org.id, CONFIRM_WORD, false).await?.unwrap_err(),
            FactoryResetRefusal::Unverified
        );
        Ok(())
    }

    #[tokio::test]
    async fn factory_reset_preserves_connections_and_isolates_other_tenants() -> Result<()> {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(1).await? else {
            return Ok(());
        };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let tag_a = Uuid::new_v4().simple().to_string()[..8].to_string();
        let tag_b = Uuid::new_v4().simple().to_string()[..8].to_string();

        let alice = person(&pool, &tag_a, "alice").await?;
        let bob = person(&pool, &tag_b, "bob").await?;
        let org_a = test_org(&pool, alice).await?;
        let org_b = test_org(&pool, bob).await?;

        let (runner_a, agent_a, chan_a, _task_a, team_a, _upload_key_a) = seed_workspace(&pool, alice, org_a.id, &tag_a).await?;
        let (runner_b, agent_b, chan_b, _task_b, team_b, _upload_key_b) = seed_workspace(&pool, bob, org_b.id, &tag_b).await?;

        let outcome = store.factory_reset(alice, org_a.id, CONFIRM_WORD, false).await?.expect("reset");
        assert_eq!(outcome.agents_removed, 1);
        assert_eq!(outcome.runs_stopped, 1);
        assert!(!outcome.wipe_connections_and_keys);

        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_profiles WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_sessions WHERE agent_id = $1", agent_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM session_runs WHERE agent_id = $1", agent_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM runner_leases WHERE runner_id = $1", runner_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_messages WHERE agent_id = $1", agent_a).await?, 0);
        let org_a_channels: Vec<String> = sqlx::query_scalar("SELECT name FROM channels WHERE org_id = $1")
            .bind(org_a.id)
            .fetch_all(&pool)
            .await?;
        assert_eq!(org_a_channels, vec!["general"]);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM channels WHERE id = $1", chan_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM channel_messages WHERE channel_id IN (SELECT id FROM channels WHERE org_id = $1)", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM conversation_reads WHERE scope_id = $1", chan_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_tasks WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_teams WHERE id = $1", team_a).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_reports WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_todos WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_rules WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_command_rules WHERE owner_user_id = $1", alice).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_skills WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_input_tags WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_regions WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_items WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_uploads WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM user_progress WHERE user_id = $1", alice).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_notifications WHERE org_id = $1", org_a.id).await?, 0);

        let events: Vec<(String, Option<Uuid>, serde_json::Value)> =
            sqlx::query_as("SELECT type, actor_user_id, payload FROM world_events WHERE org_id = $1 ORDER BY seq")
                .bind(org_a.id)
                .fetch_all(&pool)
                .await?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "workspace.reset");
        assert_eq!(events[0].1, Some(alice));
        assert_eq!(events[0].2["actor_user_id"], alice.to_string());

        assert!(store.onboarding_pending(alice).await?);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM users WHERE id = $1", alice).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_environment WHERE owner_user_id = $1", alice).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_shared_environment WHERE org_id = $1", org_a.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_connections WHERE org_id = $1", org_a.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_mcp_servers WHERE org_id = $1", org_a.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM slack_identities WHERE user_id = $1", alice).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM api_tokens WHERE org_id = $1", org_a.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_runners WHERE owner_user_id = $1", alice).await?, 1);

        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_profiles WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM session_runs WHERE agent_id = $1 AND status = 'running'", agent_b).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM runner_leases WHERE runner_id = $1 AND status = 'active'", runner_b).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM channels WHERE org_id = $1", org_b.id).await?, 2);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM channels WHERE id = $1", chan_b).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM conversation_reads WHERE scope_id = $1", chan_b).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_tasks WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_teams WHERE id = $1", team_b).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_reports WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_todos WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_rules WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_command_rules WHERE owner_user_id = $1", bob).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_skills WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_uploads WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM user_progress WHERE user_id = $1", bob).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_environment WHERE owner_user_id = $1", bob).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_connections WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_mcp_servers WHERE org_id = $1", org_b.id).await?, 1);
        assert!(!store.onboarding_pending(bob).await?);

        let fresh_agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id)
             VALUES ($1, 'Fresh', 'claude', 'opus', $2, $3) RETURNING id",
        )
        .bind(format!("fresh-{tag_a}"))
        .bind(alice)
        .bind(org_a.id)
        .fetch_one(&pool)
        .await?;
        let fresh_session: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, status) VALUES ($1, 'main', 'claude', 'opus', 'active') RETURNING id",
        )
        .bind(fresh_agent)
        .fetch_one(&pool)
        .await?;
        sqlx::query("INSERT INTO agent_messages (agent_id, session_id, author_kind, author_user_id, body) VALUES ($1, $2, 'user', $3, 'fresh start')")
            .bind(fresh_agent)
            .bind(fresh_session)
            .bind(alice)
            .execute(&pool)
            .await?;
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM agent_messages WHERE agent_id = $1", fresh_agent).await?, 1);
        Ok(())
    }

    #[tokio::test]
    async fn factory_reset_with_connections_wipe_removes_keys_oauth_and_mcp_only_for_target() -> Result<()> {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(1).await? else {
            return Ok(());
        };
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let tag_a = Uuid::new_v4().simple().to_string()[..8].to_string();
        let tag_b = Uuid::new_v4().simple().to_string()[..8].to_string();

        let alice = person(&pool, &tag_a, "alice2").await?;
        let bob = person(&pool, &tag_b, "bob2").await?;
        let org_a = test_org(&pool, alice).await?;
        let org_b = test_org(&pool, bob).await?;

        seed_workspace(&pool, alice, org_a.id, &tag_a).await?;
        seed_workspace(&pool, bob, org_b.id, &tag_b).await?;

        let outcome = store.factory_reset(alice, org_a.id, CONFIRM_WORD, true).await?.expect("reset with keys");
        assert!(outcome.wipe_connections_and_keys);

        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_environment WHERE owner_user_id = $1", alice).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_shared_environment WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_connections WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_mcp_servers WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM slack_identities WHERE org_id = $1", org_a.id).await?, 0);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM api_tokens WHERE org_id = $1", org_a.id).await?, 0);
        assert!(!store.github_feed_settings(alice, org_a.id).await?.enabled);
        assert_eq!(store.slack_source(alice, org_a.id).await?, "both");
        assert!(store.github_feed_settings(bob, org_b.id).await?.enabled);
        assert_eq!(store.slack_source(bob, org_b.id).await?, "desktop");
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM users WHERE id = $1", alice).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_runners WHERE owner_user_id = $1", alice).await?, 1);

        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_environment WHERE owner_user_id = $1", bob).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_shared_environment WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_connections WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM world_mcp_servers WHERE org_id = $1", org_b.id).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM slack_identities WHERE user_id = $1", bob).await?, 1);
        assert_eq!(count_by(&pool, "SELECT COUNT(*) FROM api_tokens WHERE org_id = $1", org_b.id).await?, 1);
        Ok(())
    }
}
