use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

use crate::git_names::TrackedPr;
use crate::models::{
    AgentLog, AgentProfile, AgentTask, Policy, PrReview, PrReviewFinding, PrReviewLog, RepoProfile,
    Schedule, ScheduledRun, ScheduledRunLog, TaskAttachment,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogCursor {
    pub created_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Debug)]
pub enum UpdateTaskError {
    InvalidPullRequest,
    PullRequestConflict,
    InvalidSettings,
}

impl std::fmt::Display for UpdateTaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPullRequest => f.write_str("invalid pull request"),
            Self::PullRequestConflict => f.write_str("pull request conflicts with the quest"),
            Self::InvalidSettings => f.write_str("invalid quest settings"),
        }
    }
}

impl std::error::Error for UpdateTaskError {}

const LEGACY_TASK_ACCESS: &str =
    "(user_id = $2 OR ($3 AND org_id = $4 AND assigned_agent_id IS NULL AND assignee_user_id IS NULL))";
const TASK_NUMBER_INDEX: &str = "idx_agent_tasks_user_task_number";
const TASK_NUMBER_RETRIES: usize = 5;

fn is_task_number_conflict(err: &sqlx::Error) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db)
            if db.code().as_deref() == Some("23505")
                && db.constraint() == Some(TASK_NUMBER_INDEX)
    )
}

async fn lock_user_task_number(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('agent_task_number:' || $1::text))")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn set_pr_in(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, id: Uuid, pr_url: &str, pr_number: i32, promote: bool) -> Result<bool> {
    crate::world::lock_quest(tx, id).await?;
    let held = sqlx::query_scalar::<_, bool>(&format!(
        "UPDATE agent_tasks t SET pr_url = COALESCE(t.pr_url, $1), pr_number = COALESCE(t.pr_number, $2),
                status = CASE WHEN $4 AND (t.pr_url IS NULL OR t.pr_number IS NULL) AND t.status NOT IN ('done', 'cancelled')
                              AND NOT {held} THEN 'review' ELSE t.status END
         WHERE t.id = $3 AND t.status <> 'cancelled'
           AND (t.pr_url IS NULL OR lower(t.pr_url) = lower($1))
           AND (t.pr_number IS NULL OR t.pr_number = $2)
         RETURNING {held}",
        held = crate::world::QUEST_HELD,
    ))
    .bind(pr_url)
    .bind(pr_number)
    .bind(id)
    .bind(promote)
    .fetch_optional(&mut **tx)
    .await?;
    if held.is_some_and(|held| !held || !promote) {
        crate::milestones::arm_merge_in(tx, id).await?;
    }
    Ok(held.is_some())
}

#[derive(Clone)]
pub struct Database {
    pool: PgPool,
    shared_workspace: bool,
}

impl Database {
    pub async fn connect(url: &str) -> Result<Self> {
        let max_connections = std::env::var("DATABASE_MAX_CONNECTIONS")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .filter(|value| *value > 0)
            .unwrap_or(10);
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect(url)
            .await?;
        Ok(Self {
            pool,
            shared_workspace: false,
        })
    }

    pub fn from_pool(pool: PgPool) -> Self {
        Self {
            pool,
            shared_workspace: false,
        }
    }

    pub fn with_shared_workspace(mut self, shared: bool) -> Self {
        self.shared_workspace = shared;
        self
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn is_shared_workspace(&self) -> bool {
        self.shared_workspace
    }






    pub async fn next_actionable_task(&self) -> Result<Option<AgentTask>> {
        let task = sqlx::query_as::<_, AgentTask>(
            r#"SELECT t.* FROM agent_tasks t
               WHERE t.status IN ('todo', 'planning', 'in_progress')
               AND t.assignee_user_id IS NULL
               AND (
                 t.assigned_agent_id IS NULL
                 OR EXISTS (
                   SELECT 1 FROM agent_profiles p
                   WHERE p.id = t.assigned_agent_id AND p.paused_reason IS NULL
                 )
               )
               AND NOT EXISTS (
                 SELECT 1 FROM agent_tasks sub WHERE sub.parent_task_id = t.id
               )
               AND (t.not_before IS NULL OR t.not_before <= now())
               ORDER BY
                 CASE t.priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 WHEN 'low' THEN 3 END,
                 t.created_at ASC
               LIMIT 1"#,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn active_task_ids(&self) -> Result<Vec<Uuid>> {
        let rows = sqlx::query_scalar::<_, Uuid>(
            r#"SELECT t.id FROM agent_tasks t
               WHERE t.status IN ('planning', 'in_progress')
               AND t.assignee_user_id IS NULL
               AND (
                 t.assigned_agent_id IS NULL
                 OR EXISTS (
                   SELECT 1 FROM agent_profiles p
                   WHERE p.id = t.assigned_agent_id AND p.paused_reason IS NULL
                 )
               )
               AND NOT EXISTS (
                 SELECT 1 FROM agent_tasks sub WHERE sub.parent_task_id = t.id
               )"#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn tasks_with_pending_feedback(&self) -> Result<Vec<AgentTask>> {
        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT t.* FROM agent_tasks t
               WHERE t.status IN ('review', 'plan_review')
               AND t.feedback IS NOT NULL AND t.feedback != ''
               AND t.assignee_user_id IS NULL
               AND (
                 t.assigned_agent_id IS NULL
                 OR EXISTS (
                   SELECT 1 FROM agent_profiles p
                   WHERE p.id = t.assigned_agent_id AND p.paused_reason IS NULL
                 )
               )
               ORDER BY t.updated_at ASC"#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    pub async fn get_task(&self, id: Uuid) -> Result<Option<AgentTask>> {
        let task = sqlx::query_as::<_, AgentTask>("SELECT * FROM agent_tasks WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(task)
    }

    pub async fn get_tasks(&self, ids: &[Uuid]) -> Result<Vec<AgentTask>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_as::<_, AgentTask>(
            "SELECT * FROM agent_tasks WHERE id = ANY($1::uuid[]) ORDER BY array_position($1::uuid[], id)",
        )
        .bind(ids)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn list_tasks_for_user(&self, user_id: Uuid) -> Result<Vec<AgentTask>> {
        if self.shared_workspace {
            let tasks = sqlx::query_as::<_, AgentTask>(
                r#"SELECT * FROM agent_tasks
                   WHERE source IS DISTINCT FROM 'chat'
                   ORDER BY
                     CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 WHEN 'low' THEN 3 END,
                     created_at ASC"#,
            )
            .fetch_all(&self.pool)
            .await?;
            return Ok(tasks);
        }
        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE user_id = $1
               AND source IS DISTINCT FROM 'chat'
               ORDER BY
                 CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 WHEN 'low' THEN 3 END,
                 created_at ASC"#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    pub async fn list_tasks_for_user_in_org(&self, user_id: Uuid, org_id: Uuid) -> Result<Vec<AgentTask>> {
        if self.shared_workspace {
            let tasks = sqlx::query_as::<_, AgentTask>(
                r#"SELECT * FROM agent_tasks
                   WHERE org_id = $1
                   AND source IS DISTINCT FROM 'chat'
                   ORDER BY
                     CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 WHEN 'low' THEN 3 END,
                     created_at ASC"#,
            )
            .bind(org_id)
            .fetch_all(&self.pool)
            .await?;
            return Ok(tasks);
        }
        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE user_id = $1 AND org_id = $2
               AND source IS DISTINCT FROM 'chat'
               ORDER BY
                 CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 WHEN 'low' THEN 3 END,
                 created_at ASC"#,
        )
        .bind(user_id)
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    pub async fn list_chats_for_user(&self, user_id: Uuid) -> Result<Vec<AgentTask>> {
        if self.shared_workspace {
            let tasks = sqlx::query_as::<_, AgentTask>(
                r#"SELECT * FROM agent_tasks
                   WHERE source = 'chat'
                   ORDER BY created_at DESC"#,
            )
            .fetch_all(&self.pool)
            .await?;
            return Ok(tasks);
        }

        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE user_id = $1
               AND source = 'chat'
               ORDER BY created_at DESC"#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_task(
        &self,
        user_id: Uuid,
        title: &str,
        description: Option<&str>,
        repo: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
    ) -> Result<AgentTask> {
        self.create_task_full(
            user_id,
            title,
            description,
            repo,
            priority,
            cli,
            model,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_task_full(
        &self,
        user_id: Uuid,
        title: &str,
        description: Option<&str>,
        repo: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
        assignee_user_id: Option<Uuid>,
        assigned_agent_id: Option<Uuid>,
        external_source: Option<&str>,
        external_id: Option<&str>,
        external_url: Option<&str>,
        planner_agent_id: Option<Uuid>,
        implementer_agent_id: Option<Uuid>,
        reviewer_agent_id: Option<Uuid>,
        kind: Option<&str>,
        output_target: Option<&str>,
        orchestrator: Option<&serde_json::Value>,
        source: Option<&str>,
    ) -> Result<AgentTask> {
        let mut attempt = 0;
        let task = loop {
            let mut tx = self.pool.begin().await?;
            lock_user_task_number(&mut tx, user_id).await?;
            let result = sqlx::query_as::<_, AgentTask>(
                r#"INSERT INTO agent_tasks (
                     user_id, title, description, repo, priority, position, cli, model,
                     assignee_user_id, assigned_agent_id,
                     external_source, external_id, external_url,
                     planner_agent_id, implementer_agent_id, reviewer_agent_id,
                     kind, output_target, orchestrator, source
                   )
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)
                   RETURNING *"#,
            )
            .bind(user_id)
            .bind(title)
            .bind(description)
            .bind(repo)
            .bind(priority)
            .bind(Utc::now().timestamp_millis() as f64)
            .bind(cli)
            .bind(model)
            .bind(assignee_user_id)
            .bind(assigned_agent_id)
            .bind(external_source)
            .bind(external_id)
            .bind(external_url)
            .bind(planner_agent_id)
            .bind(implementer_agent_id)
            .bind(reviewer_agent_id)
            .bind(kind.unwrap_or("code"))
            .bind(output_target.unwrap_or("none"))
            .bind(orchestrator)
            .bind(source)
            .fetch_one(&mut *tx)
            .await;
            match result {
                Ok(task) => {
                    tx.commit().await?;
                    break task;
                }
                Err(err) if is_task_number_conflict(&err) && attempt + 1 < TASK_NUMBER_RETRIES => {
                    let _ = tx.rollback().await;
                    attempt += 1;
                }
                Err(err) => return Err(err.into()),
            }
        };
        Ok(task)
    }

    pub async fn update_task(
        &self,
        id: Uuid,
        user_id: Uuid,
        updates: &std::collections::HashMap<String, serde_json::Value>,
    ) -> Result<u64> {
        self.update_task_with_settings(id, user_id, updates, None, None).await
    }

    pub async fn update_task_with_settings(
        &self,
        id: Uuid,
        user_id: Uuid,
        updates: &std::collections::HashMap<String, serde_json::Value>,
        time_limit: Option<Option<i64>>,
        quest: Option<&crate::quests::ValidChoice>,
    ) -> Result<u64> {
        let allowed = [
            "title",
            "description",
            "repo",
            "target_branch",
            "status",
            "priority",
            "position",
            "branch",
            "plan_content",
            "result_content",
            "feedback",
            "agent_session_id",
            "error_message",
            "cli",
            "model",
            "assignee_user_id",
            "assigned_agent_id",
            "handoff_note",
            "planner_agent_id",
            "implementer_agent_id",
            "reviewer_agent_id",
            "external_source",
            "external_id",
            "external_url",
            "slack_channel",
            "slack_thread_ts",
            "kind",
            "output_target",
            "output_ref",
            "not_before",
            "orchestrator",
            "source",
        ];

        let mut set_clauses = Vec::new();
        let mut values: Vec<String> = Vec::new();
        let mut idx = 1u32;

        for (key, value) in updates {
            if allowed.contains(&key.as_str()) {
                if key == "not_before" {
                    set_clauses.push(format!("\"{}\" = ${}::timestamptz", key, idx));
                } else if key == "orchestrator" {
                    set_clauses.push(format!("\"{}\" = ${}::jsonb", key, idx));
                } else {
                    set_clauses.push(format!("\"{}\" = ${}", key, idx));
                }
                values.push(match value {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                });
                idx += 1;
            }
        }

        let pr_url = updates.get("pr_url");
        let pr_number = updates.get("pr_number");
        let pr = match (pr_url, pr_number) {
            (None, None) => None,
            (Some(serde_json::Value::String(url)), Some(serde_json::Value::Number(number))) => {
                let number = number
                    .as_i64()
                    .and_then(|number| i32::try_from(number).ok())
                    .filter(|number| *number > 0)
                    .ok_or(UpdateTaskError::InvalidPullRequest)?;
                Some((url.as_str(), number))
            }
            _ => return Err(UpdateTaskError::InvalidPullRequest.into()),
        };
        let time_limit_secs = time_limit
            .map(crate::world::task_time_limit_secs)
            .transpose()
            .map_err(|_| UpdateTaskError::InvalidSettings)?;
        let quest = quest.filter(|choice| !choice.is_empty());
        let has_settings = time_limit_secs.is_some() || quest.is_some();

        if set_clauses.is_empty() && pr.is_none() && !has_settings {
            return Ok(0);
        }

        let sql = if self.shared_workspace {
            format!(
                "UPDATE agent_tasks SET {} WHERE id = ${}",
                set_clauses.join(", "),
                idx,
            )
        } else {
            format!(
                "UPDATE agent_tasks SET {} WHERE id = ${} AND user_id = ${}",
                set_clauses.join(", "),
                idx,
                idx + 1,
            )
        };

        if pr.is_none() && !has_settings {
            let mut query = sqlx::query(&sql);
            for val in &values {
                if val.is_empty() {
                    query = query.bind(None::<String>);
                } else {
                    query = query.bind(val);
                }
            }
            if self.shared_workspace {
                query = query.bind(id);
            } else {
                query = query.bind(id).bind(user_id);
            }
            let rows = query.execute(&self.pool).await?.rows_affected();
            return Ok(rows);
        }

        let mut tx = self.pool.begin().await?;
        let stored_repo = if self.shared_workspace {
            sqlx::query_scalar::<_, Option<String>>("SELECT repo FROM agent_tasks WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
        } else {
            sqlx::query_scalar::<_, Option<String>>("SELECT repo FROM agent_tasks WHERE id = $1 AND user_id = $2 FOR UPDATE")
                .bind(id)
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?
        };
        let Some(stored_repo) = stored_repo else {
            return Ok(0);
        };
        if let Some((pr_url, pr_number)) = pr {
            let effective_repo = match updates.get("repo") {
                Some(serde_json::Value::String(repo)) => Some(repo.clone()),
                Some(_) => None,
                None => stored_repo,
            }
            .and_then(|repo| crate::git_names::github_repo(&repo).ok())
            .ok_or(UpdateTaskError::InvalidPullRequest)?;
            if !crate::runners::pr_url_matches(pr_url, &effective_repo, i64::from(pr_number)) {
                return Err(UpdateTaskError::InvalidPullRequest.into());
            }
        }

        let rows = if set_clauses.is_empty() {
            1
        } else {
            let mut query = sqlx::query(&sql);
            for val in &values {
                if val.is_empty() {
                    query = query.bind(None::<String>);
                } else {
                    query = query.bind(val);
                }
            }
            if self.shared_workspace {
                query = query.bind(id);
            } else {
                query = query.bind(id).bind(user_id);
            }
            query.execute(&mut *tx).await?.rows_affected()
        };
        if let Some((pr_url, pr_number)) = pr {
            if !set_pr_in(&mut tx, id, pr_url, pr_number, false).await? {
                return Err(UpdateTaskError::PullRequestConflict.into());
            }
        }
        if let Some(secs) = time_limit_secs {
            crate::world::set_task_time_limit_in(&mut tx, id, secs).await?;
        }
        if let Some(choice) = quest {
            if let Err(error) = crate::quests::set_quest_options_in(&mut tx, id, choice).await {
                if error.downcast_ref::<crate::quests::InvalidQuestOptions>().is_some() {
                    return Err(UpdateTaskError::InvalidSettings.into());
                }
                return Err(error);
            }
        }
        tx.commit().await?;
        Ok(rows)
    }

    pub async fn delete_task(&self, id: Uuid, user_id: Uuid) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let org = sqlx::query_scalar::<_, Uuid>(&format!("SELECT org_id FROM agent_tasks WHERE id = $1 AND {LEGACY_TASK_ACCESS}"))
            .bind(id)
            .bind(user_id)
            .bind(self.shared_workspace)
            .bind(crate::orgs::DEFAULT_ORG)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(org) = org else {
            tx.rollback().await?;
            return Ok(0);
        };
        if !crate::orgs::lock_org_parent(&mut tx, org).await? {
            tx.rollback().await?;
            return Ok(0);
        }
        let allowed = sqlx::query_scalar::<_, Uuid>(&format!(
            "SELECT id FROM agent_tasks WHERE id = $1 AND {LEGACY_TASK_ACCESS} FOR UPDATE"
        ))
        .bind(id)
        .bind(user_id)
        .bind(self.shared_workspace)
        .bind(crate::orgs::DEFAULT_ORG)
        .fetch_optional(&mut *tx)
        .await?;
        if allowed.is_none() {
            tx.rollback().await?;
            return Ok(0);
        }
        let task_ids = sqlx::query_scalar::<_, Uuid>(
            "WITH RECURSIVE descendants(id) AS (
               SELECT $1::uuid
               UNION
               SELECT child.id FROM agent_tasks child JOIN descendants parent ON child.parent_task_id = parent.id
             )
             SELECT task.id FROM agent_tasks task JOIN descendants ON descendants.id = task.id
             ORDER BY task.id FOR UPDATE OF task",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        let mut clarification_agents = crate::world::settle_deleted_task_clarifications(&mut tx, &task_ids, "Quest deleted").await?;
        for task_id in task_ids {
            clarification_agents.extend(crate::world::settle_task_closure(&mut tx, task_id, None, "Quest deleted").await?);
        }
        clarification_agents.sort_unstable();
        clarification_agents.dedup();
        let deleted = sqlx::query("DELETE FROM agent_tasks WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        let _ = crate::world::WorldStore::new(self.pool.clone())
            .clear_clarification_waiting(&clarification_agents)
            .await;
        Ok(deleted)
    }

    pub async fn update_status(&self, id: Uuid, status: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let previous = sqlx::query_scalar::<_, String>("SELECT status FROM agent_tasks WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let changed = previous
            .as_deref()
            .is_some_and(|previous| previous != "cancelled" && (previous != "done" || status == "done"));
        if changed {
            sqlx::query("UPDATE agent_tasks SET status = $1 WHERE id = $2")
                .bind(status)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let mut clarification_agents = Vec::new();
        if changed && previous.as_deref() != Some(status) && matches!(status, "done" | "failed" | "cancelled") {
            let note = match status {
                "done" => "Quest finished",
                "failed" => "Quest failed",
                _ => "Quest cancelled",
            };
            clarification_agents.extend(crate::world::settle_task_closure(&mut tx, id, None, note).await?);
        }
        tx.commit().await?;
        let _ = crate::world::WorldStore::new(self.pool.clone())
            .clear_clarification_waiting(&clarification_agents)
            .await;
        Ok(changed)
    }

    pub async fn settle_current_pr(&self, id: Uuid, pr_url: &str, merged: bool) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let current = sqlx::query_scalar::<_, bool>(
            "SELECT TRUE FROM agent_tasks WHERE id = $1 AND pr_url = $2 FOR UPDATE",
        )
        .bind(id)
        .bind(pr_url)
        .fetch_optional(&mut *tx)
        .await?
        .is_some();
        if !current {
            tx.rollback().await?;
            return Ok(false);
        }
        let (status, detail) = if merged {
            ("done", "Merged")
        } else {
            ("failed", "Closed without merging")
        };
        sqlx::query(
            "UPDATE task_milestones
             SET status = $2, detail = $3, done_at = NOW(), next_check_at = NULL, updated_at = NOW()
             WHERE task_id = $1 AND kind = 'merge' AND status IN ('pending', 'active')",
        )
        .bind(id)
        .bind(status)
        .bind(detail)
        .execute(&mut *tx)
        .await?;
        if merged {
            let open: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM task_milestones WHERE task_id = $1 AND status IN ('pending', 'active')",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if open == 0 {
                sqlx::query("UPDATE agent_tasks SET status = 'done' WHERE id = $1 AND status <> 'cancelled'")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
        } else {
            sqlx::query(
                "UPDATE agent_tasks
                 SET error_message = 'The pull request was closed without merging', status = 'failed'
                 WHERE id = $1 AND status <> 'cancelled'",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn set_plan(&self, id: Uuid, plan: &str) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET plan_content = $1, status = 'plan_review' WHERE id = $2",
        )
        .bind(plan)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_result_content(&self, id: Uuid, content: &str) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET result_content = $1 WHERE id = $2")
            .bind(content)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_branch(&self, id: Uuid, branch: &str) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET branch = $1 WHERE id = $2")
            .bind(branch)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_pr(&self, id: Uuid, pr_url: &str, pr_number: i32) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        set_pr_in(&mut tx, id, pr_url, pr_number, true).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn replace_current_pr(
        &self,
        task_id: Uuid,
        expected_old_url: &str,
        expected_old_number: i32,
        new_url: &str,
        new_number: i32,
    ) -> Result<bool> {
        let Some(old_pr) = TrackedPr::parse(expected_old_url) else {
            return Ok(false);
        };
        let Some(new_pr) = TrackedPr::parse(new_url) else {
            return Ok(false);
        };
        if old_pr.number() != expected_old_number
            || new_pr.number() != new_number
            || !old_pr.repo().eq_ignore_ascii_case(new_pr.repo())
            || old_pr.same_identity(new_pr)
        {
            return Ok(false);
        }
        let old_url = old_pr.url();
        let new_url = new_pr.url();
        let mut tx = self.pool.begin().await?;
        crate::world::lock_quest(&mut tx, task_id).await?;
        let held = sqlx::query_scalar::<_, bool>(&format!(
            "UPDATE agent_tasks t
             SET pr_url = $4, pr_number = $5,
                 status = CASE WHEN {held} THEN t.status ELSE 'review' END,
                 error_message = CASE WHEN {held} THEN t.error_message END
             WHERE t.id = $1 AND t.status <> 'cancelled'
               AND lower(t.pr_url) = lower($2) AND (t.pr_number IS NULL OR t.pr_number = $3)
               AND lower(regexp_replace(trim(trailing '/' from regexp_replace(trim(COALESCE(t.repo, '')), '^https?://github\\.com/', '', 'i')), '\\.git$', '')) = lower($6)
             RETURNING {held}",
            held = crate::world::QUEST_HELD,
        ))
        .bind(task_id)
        .bind(old_url)
        .bind(expected_old_number)
        .bind(new_url)
        .bind(new_number)
        .bind(old_pr.repo())
        .fetch_optional(&mut *tx)
        .await?;
        let changed = held.is_some();
        if held == Some(false) {
            crate::milestones::arm_merge_in(&mut tx, task_id).await?;
        }
        tx.commit().await?;
        Ok(changed)
    }

    pub async fn set_error(&self, id: Uuid, error_message: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let previous = sqlx::query_scalar::<_, String>("SELECT status FROM agent_tasks WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let changed = previous.as_deref().is_some_and(|status| !matches!(status, "done" | "cancelled"));
        if changed {
            sqlx::query("UPDATE agent_tasks SET error_message = $1, status = 'failed' WHERE id = $2")
                .bind(error_message)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let clarification_agents = if changed && previous.as_deref() != Some("failed") {
            crate::world::settle_task_closure(&mut tx, id, None, "Quest failed").await?
        } else {
            Vec::new()
        };
        tx.commit().await?;
        let _ = crate::world::WorldStore::new(self.pool.clone())
            .clear_clarification_waiting(&clarification_agents)
            .await;
        Ok(changed)
    }

    pub async fn clear_feedback(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET feedback = NULL WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn add_cost(&self, id: Uuid, amount: f64) -> Result<()> {
        if amount <= 0.0 {
            return Ok(());
        }
        sqlx::query("UPDATE agent_tasks SET cost_usd = cost_usd + $1 WHERE id = $2")
            .bind(amount)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_session_id(&self, id: Uuid, session_id: &str) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET agent_session_id = $1 WHERE id = $2")
            .bind(session_id)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn find_task_by_branch(&self, repo: &str, branch: &str, pr_url: Option<&str>) -> Result<Option<AgentTask>> {
        let pr_url = pr_url.and_then(TrackedPr::parse).map(TrackedPr::url);
        let task = sqlx::query_as::<_, AgentTask>(
            "SELECT * FROM agent_tasks
             WHERE ($3::text IS NOT NULL AND lower(pr_url) = lower($3))
               OR branch = $1
                 AND ($3::text IS NULL OR pr_url IS NULL)
                 AND lower(regexp_replace(regexp_replace(COALESCE(repo, ''), '^https?://github\\.com/', ''), '\\.git$', '')) = lower($2)
             ORDER BY CASE
               WHEN $3::text IS NOT NULL AND lower(pr_url) = lower($3) AND branch = $1 THEN 0
               WHEN $3::text IS NOT NULL AND lower(pr_url) = lower($3) THEN 1
               ELSE 2
             END
             LIMIT 1",
        )
        .bind(branch)
        .bind(repo)
        .bind(pr_url)
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn set_feedback(&self, id: Uuid, feedback: &str) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET feedback = $1 WHERE id = $2")
            .bind(feedback)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_not_before(&self, id: Uuid, not_before: Option<DateTime<Utc>>) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET not_before = $1 WHERE id = $2")
            .bind(not_before)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn count_logs_for_phase(&self, task_id: Uuid, phase: &str) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM agent_logs WHERE task_id = $1 AND phase = $2",
        )
        .bind(task_id)
        .bind(phase)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    pub async fn set_task_slack_thread(
        &self,
        id: Uuid,
        slack_channel: &str,
        slack_thread_ts: &str,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE agent_tasks SET slack_channel = $1, slack_thread_ts = $2 WHERE id = $3",
        )
        .bind(slack_channel)
        .bind(slack_thread_ts)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn stale_completed_tasks(&self, older_than_hours: i64) -> Result<Vec<AgentTask>> {
        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE status IN ('done', 'failed', 'cancelled')
               AND updated_at < NOW() - make_interval(hours => $1::int)
               AND branch IS NOT NULL"#,
        )
        .bind(older_than_hours)
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_subtask(
        &self,
        parent_id: Uuid,
        user_id: Uuid,
        title: &str,
        description: Option<&str>,
        repo: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
        kind: Option<&str>,
    ) -> Result<AgentTask> {
        let mut attempt = 0;
        let task = loop {
            let mut tx = self.pool.begin().await?;
            lock_user_task_number(&mut tx, user_id).await?;
            let result = sqlx::query_as::<_, AgentTask>(
                r#"INSERT INTO agent_tasks
                     (user_id, parent_task_id, title, description, repo, priority, position, cli, model, kind)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                   RETURNING *"#,
            )
            .bind(user_id)
            .bind(parent_id)
            .bind(title)
            .bind(description)
            .bind(repo)
            .bind(priority)
            .bind(Utc::now().timestamp_millis() as f64)
            .bind(cli)
            .bind(model)
            .bind(kind.unwrap_or("code"))
            .fetch_one(&mut *tx)
            .await;
            match result {
                Ok(task) => {
                    tx.commit().await?;
                    break task;
                }
                Err(err) if is_task_number_conflict(&err) && attempt + 1 < TASK_NUMBER_RETRIES => {
                    let _ = tx.rollback().await;
                    attempt += 1;
                }
                Err(err) => return Err(err.into()),
            }
        };
        Ok(task)
    }

    pub async fn get_subtasks(&self, parent_id: Uuid) -> Result<Vec<AgentTask>> {
        let tasks = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE parent_task_id = $1
               ORDER BY position ASC, created_at ASC"#,
        )
        .bind(parent_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(tasks)
    }

    pub async fn get_task_attachments(&self, task_id: Uuid) -> Result<Vec<TaskAttachment>> {
        let attachments = sqlx::query_as::<_, TaskAttachment>(
            "SELECT * FROM task_attachments WHERE task_id = $1 ORDER BY created_at ASC",
        )
        .bind(task_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(attachments)
    }

    pub async fn copy_task_attachments(&self, from_task_id: Uuid, to_task_id: Uuid) -> Result<u64> {
        let result = sqlx::query(
            r#"INSERT INTO task_attachments (task_id, filename, content_type, data, size_bytes)
               SELECT $1, filename, content_type, data, size_bytes
               FROM task_attachments WHERE task_id = $2"#,
        )
        .bind(to_task_id)
        .bind(from_task_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn insert_log(
        &self,
        task_id: Uuid,
        phase: &str,
        message: &str,
        log_type: &str,
        metadata: Option<serde_json::Value>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO agent_logs (task_id, phase, message, log_type, metadata)
               VALUES ($1, $2, $3, $4, $5)"#,
        )
        .bind(task_id)
        .bind(phase)
        .bind(message)
        .bind(log_type)
        .bind(metadata)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_logs(&self, task_id: Uuid, limit: i64) -> Result<Vec<AgentLog>> {
        let logs = sqlx::query_as::<_, AgentLog>(
            r#"SELECT * FROM (
                 SELECT * FROM agent_logs WHERE task_id = $1
                 ORDER BY created_at DESC LIMIT $2
               ) sub ORDER BY created_at ASC"#,
        )
        .bind(task_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(logs)
    }

    pub async fn get_logs_since(
        &self,
        task_id: Uuid,
        cursor: Option<LogCursor>,
        limit: i64,
    ) -> Result<Vec<AgentLog>> {
        let after_created_at = cursor.as_ref().map(|c| c.created_at);
        let after_id = cursor.as_ref().map(|c| c.id);
        let logs = sqlx::query_as::<_, AgentLog>(
            r#"SELECT * FROM agent_logs
               WHERE task_id = $1
               AND (
                 $2::timestamptz IS NULL
                 OR created_at > $2
                 OR (created_at = $2 AND id > $3)
               )
               ORDER BY created_at ASC, id ASC
               LIMIT $4"#,
        )
        .bind(task_id)
        .bind(after_created_at)
        .bind(after_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(logs)
    }

    pub async fn task_belongs_to_user(&self, task_id: Uuid, user_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(&format!("SELECT EXISTS (SELECT 1 FROM agent_tasks WHERE id = $1 AND {LEGACY_TASK_ACCESS})"))
            .bind(task_id)
            .bind(user_id)
            .bind(self.shared_workspace)
            .bind(crate::orgs::DEFAULT_ORG)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn get_all_schedules(&self) -> Result<Vec<Schedule>> {
        let rows = sqlx::query_as::<_, Schedule>("SELECT * FROM schedules ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    pub async fn list_schedules_for_user(&self, user_id: Uuid) -> Result<Vec<Schedule>> {
        if self.shared_workspace {
            let rows =
                sqlx::query_as::<_, Schedule>("SELECT * FROM schedules ORDER BY created_at ASC")
                    .fetch_all(&self.pool)
                    .await?;
            return Ok(rows);
        }
        let rows = sqlx::query_as::<_, Schedule>(
            "SELECT * FROM schedules WHERE user_id = $1 ORDER BY created_at ASC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn get_schedule(&self, id: Uuid) -> Result<Option<Schedule>> {
        let row = sqlx::query_as::<_, Schedule>("SELECT * FROM schedules WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_schedule(
        &self,
        user_id: Uuid,
        name: &str,
        prompt: &str,
        repos: Option<&str>,
        cron_expression: Option<&str>,
        run_at: Option<&str>,
        skills: &[String],
        mcp_servers: &[String],
        max_open_tasks: i32,
        task_prefix: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
    ) -> Result<Schedule> {
        let row = sqlx::query_as::<_, Schedule>(
            r#"INSERT INTO schedules (
                 user_id, name, prompt, repos, cron_expression, run_at,
                 skills, mcp_servers, max_open_tasks, task_prefix,
                 priority, cli, model
               ) VALUES ($1, $2, $3, $4, $5, $6::timestamptz, $7, $8, $9, $10, $11, $12, $13)
               RETURNING *"#,
        )
        .bind(user_id)
        .bind(name)
        .bind(prompt)
        .bind(repos)
        .bind(cron_expression)
        .bind(run_at)
        .bind(skills)
        .bind(mcp_servers)
        .bind(max_open_tasks)
        .bind(task_prefix)
        .bind(priority)
        .bind(cli)
        .bind(model)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn update_schedule_fields(
        &self,
        id: Uuid,
        user_id: Uuid,
        updates: &serde_json::Value,
    ) -> Result<u64> {
        let obj = match updates.as_object() {
            Some(o) => o,
            None => return Ok(0),
        };

        let mut set_parts = Vec::new();
        let mut bind_idx = 1u32;
        let mut string_vals: Vec<Option<String>> = Vec::new();
        let mut timestamp_vals: Vec<Option<DateTime<Utc>>> = Vec::new();
        let mut array_vals: Vec<Option<Vec<String>>> = Vec::new();

        let text_fields = [
            "name",
            "prompt",
            "repos",
            "cron_expression",
            "task_prefix",
            "priority",
            "cli",
            "model",
        ];
        for field in &text_fields {
            if let Some(val) = obj.get(*field) {
                set_parts.push(format!("\"{}\" = ${}", field, bind_idx));
                string_vals.push(val.as_str().map(|s| s.to_string()));
                bind_idx += 1;
            }
        }

        if let Some(val) = obj.get("run_at") {
            set_parts.push(format!("run_at = ${}", bind_idx));
            let parsed = val
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            timestamp_vals.push(parsed);
            bind_idx += 1;
        }

        let array_fields = ["skills", "mcp_servers"];
        for field in &array_fields {
            if let Some(val) = obj.get(*field) {
                set_parts.push(format!("{} = ${}", field, bind_idx));
                let parsed = val.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect::<Vec<String>>()
                });
                array_vals.push(parsed);
                bind_idx += 1;
            }
        }

        if let Some(val) = obj.get("enabled") {
            if let Some(b) = val.as_bool() {
                set_parts.push(format!("enabled = {}", b));
            }
        }

        if let Some(val) = obj.get("max_open_tasks") {
            if let Some(n) = val.as_i64() {
                set_parts.push(format!("max_open_tasks = {}", n));
            }
        }

        if set_parts.is_empty() {
            return Ok(0);
        }

        let sql = if self.shared_workspace {
            format!(
                "UPDATE schedules SET {} WHERE id = ${}",
                set_parts.join(", "),
                bind_idx,
            )
        } else {
            format!(
                "UPDATE schedules SET {} WHERE id = ${} AND user_id = ${}",
                set_parts.join(", "),
                bind_idx,
                bind_idx + 1,
            )
        };

        let mut query = sqlx::query(&sql);
        for val in &string_vals {
            match val {
                Some(s) => query = query.bind(s),
                None => query = query.bind(None::<String>),
            }
        }
        for val in &timestamp_vals {
            query = query.bind(*val);
        }
        for val in &array_vals {
            query = query.bind(val.as_deref());
        }
        if self.shared_workspace {
            query = query.bind(id);
        } else {
            query = query.bind(id).bind(user_id);
        }

        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    pub async fn delete_schedule(&self, id: Uuid, user_id: Uuid) -> Result<u64> {
        let result = if self.shared_workspace {
            sqlx::query("DELETE FROM schedules WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await?
        } else {
            sqlx::query("DELETE FROM schedules WHERE id = $1 AND user_id = $2")
                .bind(id)
                .bind(user_id)
                .execute(&self.pool)
                .await?
        };
        Ok(result.rows_affected())
    }

    pub async fn schedule_belongs_to_user(&self, id: Uuid, user_id: Uuid) -> Result<bool> {
        if self.shared_workspace {
            let count =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM schedules WHERE id = $1")
                    .bind(id)
                    .fetch_one(&self.pool)
                    .await?;
            return Ok(count > 0);
        }
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM schedules WHERE id = $1 AND user_id = $2",
        )
        .bind(id)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(count > 0)
    }

    pub async fn get_last_run(&self, schedule_id: Uuid) -> Result<Option<ScheduledRun>> {
        let run = sqlx::query_as::<_, ScheduledRun>(
            "SELECT * FROM scheduled_runs WHERE schedule_id = $1 ORDER BY started_at DESC LIMIT 1",
        )
        .bind(schedule_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(run)
    }

    pub async fn create_run(&self, schedule_id: Uuid) -> Result<ScheduledRun> {
        let run = sqlx::query_as::<_, ScheduledRun>(
            "INSERT INTO scheduled_runs (schedule_id) VALUES ($1) RETURNING *",
        )
        .bind(schedule_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(run)
    }

    pub async fn complete_run(
        &self,
        run_id: Uuid,
        status: &str,
        summary: Option<&str>,
        tasks_created: &[Uuid],
        cost_usd: f64,
    ) -> Result<()> {
        sqlx::query(
            r#"UPDATE scheduled_runs
               SET status = $1, summary_markdown = $2, tasks_created = $3,
                   cost_usd = $4, completed_at = NOW()
               WHERE id = $5"#,
        )
        .bind(status)
        .bind(summary)
        .bind(tasks_created)
        .bind(cost_usd)
        .bind(run_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_run_log(&self, run_id: Uuid, level: &str, message: &str) -> Result<()> {
        sqlx::query("INSERT INTO scheduled_run_logs (run_id, level, message) VALUES ($1, $2, $3)")
            .bind(run_id)
            .bind(level)
            .bind(message)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn count_open_tasks_with_prefix(&self, user_id: Uuid, prefix: &str) -> Result<i64> {
        let pattern = format!("{prefix}%");
        if self.shared_workspace {
            let count = sqlx::query_scalar::<_, i64>(
                r#"SELECT COUNT(*) FROM agent_tasks
                   WHERE title LIKE $1
                   AND status NOT IN ('done', 'failed', 'cancelled')"#,
            )
            .bind(&pattern)
            .fetch_one(&self.pool)
            .await?;
            return Ok(count);
        }
        let count = sqlx::query_scalar::<_, i64>(
            r#"SELECT COUNT(*) FROM agent_tasks
               WHERE user_id = $1 AND title LIKE $2
               AND status NOT IN ('done', 'failed', 'cancelled')"#,
        )
        .bind(user_id)
        .bind(&pattern)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    pub async fn max_prefix_number(&self, user_id: Uuid, prefix: &str) -> Result<i32> {
        let pattern = format!("{prefix}-%");
        let titles: Vec<String> = if self.shared_workspace {
            sqlx::query_scalar(r#"SELECT title FROM agent_tasks WHERE title LIKE $1"#)
                .bind(&pattern)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query_scalar(
                r#"SELECT title FROM agent_tasks
                   WHERE user_id = $1 AND title LIKE $2"#,
            )
            .bind(user_id)
            .bind(&pattern)
            .fetch_all(&self.pool)
            .await?
        };

        let prefix_dash = format!("{prefix}-");
        let max_num = titles
            .iter()
            .filter_map(|title| {
                let after = title.strip_prefix(&prefix_dash)?;
                let num_str = after.split(|c: char| !c.is_ascii_digit()).next()?;
                num_str.parse::<i32>().ok()
            })
            .max()
            .unwrap_or(0);

        Ok(max_num)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_task_from_schedule(
        &self,
        user_id: Uuid,
        title: &str,
        description: Option<&str>,
        repo: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
    ) -> Result<AgentTask> {
        let mut attempt = 0;
        let task = loop {
            let mut tx = self.pool.begin().await?;
            lock_user_task_number(&mut tx, user_id).await?;
            let result = sqlx::query_as::<_, AgentTask>(
                r#"INSERT INTO agent_tasks (user_id, title, description, repo, priority, position, cli, model)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                   RETURNING *"#,
            )
            .bind(user_id)
            .bind(title)
            .bind(description)
            .bind(repo)
            .bind(priority)
            .bind(Utc::now().timestamp_millis() as f64)
            .bind(cli)
            .bind(model)
            .fetch_one(&mut *tx)
            .await;
            match result {
                Ok(task) => {
                    tx.commit().await?;
                    break task;
                }
                Err(err) if is_task_number_conflict(&err) && attempt + 1 < TASK_NUMBER_RETRIES => {
                    let _ = tx.rollback().await;
                    attempt += 1;
                }
                Err(err) => return Err(err.into()),
            }
        };
        Ok(task)
    }

    pub async fn get_repo_profile(&self, repo: &str) -> Result<Option<RepoProfile>> {
        let profile =
            sqlx::query_as::<_, RepoProfile>("SELECT * FROM repo_profiles WHERE repo = $1")
                .bind(repo)
                .fetch_optional(&self.pool)
                .await?;
        Ok(profile)
    }

    pub async fn get_all_repo_profiles(&self) -> Result<Vec<RepoProfile>> {
        let profiles =
            sqlx::query_as::<_, RepoProfile>("SELECT * FROM repo_profiles ORDER BY repo ASC")
                .fetch_all(&self.pool)
                .await?;
        Ok(profiles)
    }

    pub async fn get_repo_profiles_in_org(&self, org_id: Uuid) -> Result<Vec<RepoProfile>> {
        let profiles = sqlx::query_as::<_, RepoProfile>(
            "SELECT * FROM repo_profiles WHERE org_id = $1 ORDER BY repo ASC",
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(profiles)
    }

    pub async fn get_repo_profile_in_org(
        &self,
        id: Uuid,
        org_id: Uuid,
    ) -> Result<Option<RepoProfile>> {
        let profile = sqlx::query_as::<_, RepoProfile>(
            "SELECT * FROM repo_profiles WHERE id = $1 AND org_id = $2",
        )
        .bind(id)
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(profile)
    }

    pub async fn get_ready_repo_profiles(&self) -> Result<Vec<RepoProfile>> {
        let profiles = sqlx::query_as::<_, RepoProfile>(
            "SELECT * FROM repo_profiles WHERE status = 'ready' ORDER BY repo ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(profiles)
    }

    pub async fn upsert_repo_profile(
        &self,
        user_id: Uuid,
        org_id: Uuid,
        repo: &str,
        branch: &str,
    ) -> Result<RepoProfile> {
        let profile = sqlx::query_as::<_, RepoProfile>(
            r#"INSERT INTO repo_profiles (user_id, org_id, repo, branch, status)
               VALUES ($1, $2, $3, $4, 'pending')
               ON CONFLICT (user_id, org_id, repo) DO UPDATE SET
                 branch = EXCLUDED.branch,
                 status = CASE
                   WHEN repo_profiles.status IN ('ready', 'stale', 'failed') THEN 'pending'
                   ELSE repo_profiles.status
                 END
               RETURNING *"#,
        )
        .bind(user_id)
        .bind(org_id)
        .bind(repo)
        .bind(branch)
        .fetch_one(&self.pool)
        .await?;
        Ok(profile)
    }

    pub async fn set_repo_profile_status(&self, id: Uuid, status: &str) -> Result<()> {
        sqlx::query("UPDATE repo_profiles SET status = $1 WHERE id = $2")
            .bind(status)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn try_claim_repo_for_onboarding(&self, id: Uuid) -> Result<bool> {
        let row: Option<(Uuid,)> = sqlx::query_as(
            "UPDATE repo_profiles SET status = 'onboarding'
             WHERE id = $1 AND status IN ('pending', 'stale')
             RETURNING id",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        if row.is_some() {
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn set_repo_profile_data(
        &self,
        id: Uuid,
        summary: &str,
        profile_json: serde_json::Value,
        commit_sha: &str,
        cost_usd: f64,
    ) -> Result<()> {
        sqlx::query(
            r#"UPDATE repo_profiles
               SET summary = $1, profile_json = $2, last_commit_sha = $3,
                   cost_usd = cost_usd + $4, status = 'ready',
                   last_onboarded_at = NOW(), error_message = NULL
               WHERE id = $5"#,
        )
        .bind(summary)
        .bind(profile_json)
        .bind(commit_sha)
        .bind(cost_usd)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_repo_profile_error(&self, id: Uuid, error: &str) -> Result<()> {
        sqlx::query("UPDATE repo_profiles SET status = 'failed', error_message = $1 WHERE id = $2")
            .bind(error)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_repo_webhook_status(
        &self,
        id: Uuid,
        status: &str,
        webhook_url: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"UPDATE repo_profiles
               SET webhook_status = $1, webhook_url = $2, webhook_error = $3
               WHERE id = $4"#,
        )
        .bind(status)
        .bind(webhook_url)
        .bind(error)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn find_task_by_github_issue(
        &self,
        repo: &str,
        issue_number: i32,
    ) -> Result<Option<AgentTask>> {
        let pattern = format!("GH-{}: %", issue_number);
        let task = sqlx::query_as::<_, AgentTask>(
            "SELECT * FROM agent_tasks WHERE repo = $1 AND title LIKE $2 LIMIT 1",
        )
        .bind(repo)
        .bind(&pattern)
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn get_repo_sync_issues(&self, repo: &str) -> Result<bool> {
        let result =
            sqlx::query_scalar::<_, bool>("SELECT sync_issues FROM repo_profiles WHERE repo = $1")
                .bind(repo)
                .fetch_optional(&self.pool)
                .await?;
        Ok(result.unwrap_or(true))
    }

    pub async fn update_repo_sync_issues(&self, id: Uuid, sync_issues: bool) -> Result<()> {
        sqlx::query("UPDATE repo_profiles SET sync_issues = $1 WHERE id = $2")
            .bind(sync_issues)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_repo_review_config(
        &self,
        id: Uuid,
        review_prs: Option<bool>,
        review_agent_id: Option<Option<Uuid>>,
    ) -> Result<u64> {
        let mut set_parts: Vec<String> = Vec::new();
        let mut bind_idx = 1u32;

        if review_prs.is_some() {
            set_parts.push(format!("review_prs = ${bind_idx}"));
            bind_idx += 1;
        }
        if review_agent_id.is_some() {
            set_parts.push(format!("review_agent_id = ${bind_idx}"));
            bind_idx += 1;
        }
        if set_parts.is_empty() {
            return Ok(0);
        }
        let sql = format!(
            "UPDATE repo_profiles SET {} WHERE id = ${}",
            set_parts.join(", "),
            bind_idx,
        );
        let mut query = sqlx::query(&sql);
        if let Some(b) = review_prs {
            query = query.bind(b);
        }
        if let Some(opt) = review_agent_id {
            query = query.bind(opt);
        }
        query = query.bind(id);
        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    pub async fn enqueue_pr_review(
        &self,
        repo: &str,
        pr_number: i32,
        pr_url: Option<&str>,
        head_sha: &str,
        author: Option<&str>,
        reviewer_agent_id: Option<Uuid>,
    ) -> Result<Option<PrReview>> {
        let row = sqlx::query_as::<_, PrReview>(
            r#"INSERT INTO pr_reviews
                 (repo, pr_number, pr_url, head_sha, author, reviewer_agent_id, status)
               VALUES ($1, $2, $3, $4, $5, $6, 'pending')
               ON CONFLICT (repo, head_sha) DO NOTHING
               RETURNING *"#,
        )
        .bind(repo)
        .bind(pr_number)
        .bind(pr_url)
        .bind(head_sha)
        .bind(author)
        .bind(reviewer_agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn claim_pending_pr_review(&self) -> Result<Option<PrReview>> {
        let row = sqlx::query_as::<_, PrReview>(
            r#"UPDATE pr_reviews
               SET status = 'running'
               WHERE id = (
                   SELECT id FROM pr_reviews
                   WHERE status = 'pending'
                   ORDER BY created_at ASC
                   LIMIT 1
                   FOR UPDATE SKIP LOCKED
               )
               RETURNING *"#,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn complete_pr_review(
        &self,
        id: Uuid,
        status: &str,
        comments_posted: i32,
        cost_usd: f64,
        error_message: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"UPDATE pr_reviews
               SET status = $1, comments_posted = $2, cost_usd = $3,
                   error_message = $4, completed_at = NOW()
               WHERE id = $5"#,
        )
        .bind(status)
        .bind(comments_posted)
        .bind(cost_usd)
        .bind(error_message)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_pr_reviews_for_repo(&self, repo: &str, limit: i64) -> Result<Vec<PrReview>> {
        let rows = sqlx::query_as::<_, PrReview>(
            r#"SELECT * FROM pr_reviews
               WHERE repo = $1
               ORDER BY created_at DESC
               LIMIT $2"#,
        )
        .bind(repo)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn get_pr_review(&self, id: Uuid) -> Result<Option<PrReview>> {
        let row = sqlx::query_as::<_, PrReview>("SELECT * FROM pr_reviews WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row)
    }

    pub async fn insert_pr_review_log(
        &self,
        review_id: Uuid,
        phase: &str,
        message: &str,
        log_type: &str,
        metadata: Option<serde_json::Value>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO pr_review_logs (review_id, phase, message, log_type, metadata)
               VALUES ($1, $2, $3, $4, $5)"#,
        )
        .bind(review_id)
        .bind(phase)
        .bind(message)
        .bind(log_type)
        .bind(metadata)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_pr_review_logs(
        &self,
        review_id: Uuid,
        limit: i64,
    ) -> Result<Vec<PrReviewLog>> {
        let rows = sqlx::query_as::<_, PrReviewLog>(
            r#"SELECT * FROM (
                 SELECT * FROM pr_review_logs WHERE review_id = $1
                 ORDER BY created_at DESC LIMIT $2
               ) sub ORDER BY created_at ASC"#,
        )
        .bind(review_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_pr_review_finding(
        &self,
        review_id: Uuid,
        path: &str,
        line: i32,
        start_line: Option<i32>,
        side: &str,
        body: &str,
        severity: &str,
        posted: bool,
        skip_reason: Option<&str>,
    ) -> Result<PrReviewFinding> {
        let row = sqlx::query_as::<_, PrReviewFinding>(
            r#"INSERT INTO pr_review_findings
                 (review_id, path, line, start_line, side, body, severity, posted, skip_reason)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
               RETURNING *"#,
        )
        .bind(review_id)
        .bind(path)
        .bind(line)
        .bind(start_line)
        .bind(side)
        .bind(body)
        .bind(severity)
        .bind(posted)
        .bind(skip_reason)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn get_pr_review_findings(&self, review_id: Uuid) -> Result<Vec<PrReviewFinding>> {
        let rows = sqlx::query_as::<_, PrReviewFinding>(
            r#"SELECT * FROM pr_review_findings
               WHERE review_id = $1
               ORDER BY created_at ASC"#,
        )
        .bind(review_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn delete_repo_profile(&self, id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM repo_profiles WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn disable_schedule(&self, schedule_id: Uuid) -> Result<()> {
        sqlx::query("UPDATE schedules SET enabled = false WHERE id = $1")
            .bind(schedule_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_schedule_runs(
        &self,
        schedule_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ScheduledRun>> {
        let runs = sqlx::query_as::<_, ScheduledRun>(
            "SELECT * FROM scheduled_runs WHERE schedule_id = $1 ORDER BY started_at DESC LIMIT $2",
        )
        .bind(schedule_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(runs)
    }

    pub async fn get_run_logs(&self, schedule_id: Uuid, run_id: Uuid, limit: i64) -> Result<Vec<ScheduledRunLog>> {
        let logs = sqlx::query_as::<_, ScheduledRunLog>(
            r#"SELECT * FROM (
                 SELECT l.* FROM scheduled_run_logs l
                 JOIN scheduled_runs r ON r.id = l.run_id
                 WHERE l.run_id = $1 AND r.schedule_id = $3
                 ORDER BY l.created_at DESC LIMIT $2
               ) sub ORDER BY created_at ASC"#,
        )
        .bind(run_id)
        .bind(limit)
        .bind(schedule_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(logs)
    }

    pub async fn find_task_by_external(
        &self,
        source: &str,
        external_id: &str,
    ) -> Result<Option<AgentTask>> {
        let task = sqlx::query_as::<_, AgentTask>(
            "SELECT * FROM agent_tasks WHERE external_source = $1 AND external_id = $2 LIMIT 1",
        )
        .bind(source)
        .bind(external_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn find_task_by_slack_thread(
        &self,
        slack_channel: &str,
        slack_thread_ts: &str,
    ) -> Result<Option<AgentTask>> {
        let task = sqlx::query_as::<_, AgentTask>(
            "SELECT * FROM agent_tasks WHERE slack_channel = $1 AND slack_thread_ts = $2 LIMIT 1",
        )
        .bind(slack_channel)
        .bind(slack_thread_ts)
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn first_user_id(&self) -> Result<Option<Uuid>> {
        let default_id = Uuid::parse_str("00000000-0000-0000-0000-000000000000").unwrap();
        let exists =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
                .bind(default_id)
                .fetch_one(&self.pool)
                .await?;
        if exists {
            return Ok(Some(default_id));
        }
        let id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users LIMIT 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(id)
    }

    pub async fn schedule_exists_by_name(&self, name: &str) -> Result<bool> {
        let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM schedules WHERE name = $1")
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(count > 0)
    }

    pub async fn list_agent_profiles(&self) -> Result<Vec<AgentProfile>> {
        let rows = sqlx::query_as::<_, AgentProfile>(
            "SELECT * FROM agent_profiles ORDER BY is_default DESC, name ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn list_agent_profiles_in_org(&self, org_id: Uuid) -> Result<Vec<AgentProfile>> {
        let rows = sqlx::query_as::<_, AgentProfile>(
            "SELECT * FROM agent_profiles WHERE org_id = $1 ORDER BY is_default DESC, name ASC",
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn get_agent_profile(&self, id: Uuid) -> Result<Option<AgentProfile>> {
        let row = sqlx::query_as::<_, AgentProfile>("SELECT * FROM agent_profiles WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row)
    }

    pub async fn upsert_agent_profile_by_slug(
        &self,
        slug: &str,
        name: &str,
        cli: &str,
        model: &str,
        is_default: bool,
    ) -> Result<AgentProfile> {
        let inserted = sqlx::query_as::<_, AgentProfile>(
            r#"INSERT INTO agent_profiles (slug, name, cli, model, is_default)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (org_id, world_handle_key(slug)) DO NOTHING
               RETURNING *"#,
        )
        .bind(slug)
        .bind(name)
        .bind(cli)
        .bind(model)
        .bind(is_default)
        .fetch_optional(&self.pool)
        .await?;

        if let Some(row) = inserted {
            return Ok(row);
        }

        let row = sqlx::query_as::<_, AgentProfile>(
            "SELECT * FROM agent_profiles
             WHERE org_id = COALESCE(world_only_org(), world_default_org())
               AND world_handle_key(slug) = world_handle_key($1)
             LIMIT 1",
        )
        .bind(slug)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_agent_profile(
        &self,
        slug: &str,
        name: &str,
        cli: &str,
        model: &str,
        avatar_emoji: &str,
        system_prompt_addendum: Option<&str>,
    ) -> Result<AgentProfile> {
        let row = sqlx::query_as::<_, AgentProfile>(
            r#"INSERT INTO agent_profiles
                 (slug, name, cli, model, avatar_emoji, system_prompt_addendum)
               VALUES ($1, $2, $3, $4, $5, $6)
               RETURNING *"#,
        )
        .bind(slug)
        .bind(name)
        .bind(cli)
        .bind(model)
        .bind(avatar_emoji)
        .bind(system_prompt_addendum)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn update_agent_profile(&self, id: Uuid, updates: &serde_json::Value) -> Result<u64> {
        let obj = match updates.as_object() {
            Some(o) => o,
            None => return Ok(0),
        };

        let mut set_parts: Vec<String> = Vec::new();
        let mut bind_idx = 1u32;
        let mut string_vals: Vec<Option<String>> = Vec::new();

        let text_fields = [
            "name",
            "avatar_emoji",
            "cli",
            "model",
            "system_prompt_addendum",
            "paused_reason",
        ];
        for field in &text_fields {
            if let Some(val) = obj.get(*field) {
                set_parts.push(format!("\"{}\" = ${}", field, bind_idx));
                string_vals.push(match val {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                });
                bind_idx += 1;
            }
        }

        if let Some(val) = obj.get("is_default") {
            if let Some(b) = val.as_bool() {
                if b {
                    sqlx::query("UPDATE agent_profiles SET is_default = FALSE WHERE is_default = TRUE AND id <> $1")
                        .bind(id)
                        .execute(&self.pool)
                        .await?;
                }
                set_parts.push(format!("is_default = {}", b));
            }
        }

        if set_parts.is_empty() {
            return Ok(0);
        }

        set_parts.push("updated_at = NOW()".to_string());

        let sql = format!(
            "UPDATE agent_profiles SET {} WHERE id = ${}",
            set_parts.join(", "),
            bind_idx,
        );

        let mut query = sqlx::query(&sql);
        for val in &string_vals {
            match val {
                Some(s) => query = query.bind(s),
                None => query = query.bind(None::<String>),
            }
        }
        query = query.bind(id);

        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    pub async fn agent_profile_stats(&self, id: Uuid) -> Result<(i64, i64, i64, i64, f64)> {
        let (total, open, prs, cost): (i64, i64, i64, f64) = sqlx::query_as(
            r#"SELECT
                 COUNT(*) AS total,
                 COUNT(*) FILTER (WHERE status NOT IN ('done', 'failed', 'cancelled')) AS open,
                 COUNT(*) FILTER (WHERE pr_url IS NOT NULL) AS prs,
                 COALESCE(SUM(cost_usd), 0)::FLOAT8 AS cost
               FROM agent_tasks
               WHERE assigned_agent_id = $1"#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;

        let reviews: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM pr_reviews WHERE reviewer_agent_id = $1")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;

        Ok((total, open, prs, reviews, cost))
    }

    pub async fn list_tasks_for_agent(&self, id: Uuid, limit: i64) -> Result<Vec<AgentTask>> {
        let rows = sqlx::query_as::<_, AgentTask>(
            r#"SELECT * FROM agent_tasks
               WHERE assigned_agent_id = $1
               ORDER BY updated_at DESC NULLS LAST
               LIMIT $2"#,
        )
        .bind(id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn list_pr_reviews_by_agent(&self, id: Uuid, limit: i64) -> Result<Vec<PrReview>> {
        let rows = sqlx::query_as::<_, PrReview>(
            r#"SELECT * FROM pr_reviews
               WHERE reviewer_agent_id = $1
               ORDER BY created_at DESC
               LIMIT $2"#,
        )
        .bind(id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn delete_agent_profile(&self, id: Uuid) -> Result<u64> {
        let deleted = crate::world::WorldStore::new(self.pool.clone()).delete_agent(id).await?;
        Ok(deleted)
    }



    pub async fn list_policies(&self) -> Result<Vec<Policy>> {
        let rows = sqlx::query_as::<_, Policy>(
            "SELECT * FROM policies ORDER BY enabled DESC, created_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn list_active_policies(&self) -> Result<Vec<Policy>> {
        let rows = sqlx::query_as::<_, Policy>("SELECT * FROM policies WHERE enabled = TRUE")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_policy(
        &self,
        name: &str,
        repo_pattern: &str,
        path_glob: &str,
        message: &str,
        severity: &str,
    ) -> Result<Policy> {
        let row = sqlx::query_as::<_, Policy>(
            r#"INSERT INTO policies (name, repo_pattern, path_glob, message, severity)
               VALUES ($1, $2, $3, $4, $5)
               RETURNING *"#,
        )
        .bind(name)
        .bind(repo_pattern)
        .bind(path_glob)
        .bind(message)
        .bind(severity)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn update_policy(&self, id: Uuid, updates: &serde_json::Value) -> Result<u64> {
        let obj = match updates.as_object() {
            Some(o) => o,
            None => return Ok(0),
        };

        let mut set_parts: Vec<String> = Vec::new();
        let mut bind_idx = 1u32;
        let mut string_vals: Vec<Option<String>> = Vec::new();

        let text_fields = ["name", "repo_pattern", "path_glob", "message", "severity"];
        for field in &text_fields {
            if let Some(val) = obj.get(*field) {
                set_parts.push(format!("\"{}\" = ${}", field, bind_idx));
                string_vals.push(val.as_str().map(|s| s.to_string()));
                bind_idx += 1;
            }
        }
        if let Some(val) = obj.get("enabled") {
            if let Some(b) = val.as_bool() {
                set_parts.push(format!("enabled = {b}"));
            }
        }
        if set_parts.is_empty() {
            return Ok(0);
        }
        set_parts.push("updated_at = NOW()".to_string());
        let sql = format!(
            "UPDATE policies SET {} WHERE id = ${}",
            set_parts.join(", "),
            bind_idx,
        );
        let mut query = sqlx::query(&sql);
        for val in &string_vals {
            match val {
                Some(s) => query = query.bind(s),
                None => query = query.bind(None::<String>),
            }
        }
        query = query.bind(id);
        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    pub async fn delete_policy(&self, id: Uuid) -> Result<u64> {
        let result = sqlx::query("DELETE FROM policies WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    pub async fn set_task_policy_matches(
        &self,
        id: Uuid,
        matches: Option<&serde_json::Value>,
    ) -> Result<()> {
        sqlx::query("UPDATE agent_tasks SET policy_matches = $1 WHERE id = $2")
            .bind(matches)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_config_schedule(
        &self,
        user_id: Uuid,
        name: &str,
        prompt: &str,
        repos: Option<&str>,
        cron_expression: Option<&str>,
        run_at: Option<&str>,
        skills: &[String],
        mcp_servers: &[String],
        max_open_tasks: i32,
        task_prefix: Option<&str>,
        priority: &str,
        cli: Option<&str>,
        model: Option<&str>,
        enabled: bool,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO schedules (
                 user_id, name, prompt, repos, cron_expression, run_at,
                 skills, mcp_servers, max_open_tasks, task_prefix,
                 priority, cli, model, enabled
               ) VALUES ($1, $2, $3, $4, $5, $6::timestamptz, $7, $8, $9, $10, $11, $12, $13, $14)"#,
        )
        .bind(user_id)
        .bind(name)
        .bind(prompt)
        .bind(repos)
        .bind(cron_expression)
        .bind(run_at)
        .bind(skills)
        .bind(mcp_servers)
        .bind(max_open_tasks)
        .bind(task_prefix)
        .bind(priority)
        .bind(cli)
        .bind(model)
        .bind(enabled)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parallel_create_task_for_same_user_allocates_distinct_sequential_numbers() -> Result<()> {
        let Some(db) = crate::test_db::connect_isolated_db_with_max(12).await? else {
            return Ok(());
        };
        let tag = Uuid::new_v4().simple().to_string();
        let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("parallel-task-{tag}@example.test"))
            .fetch_one(db.pool())
            .await?;

        let mut set = tokio::task::JoinSet::new();
        for i in 0..8 {
            let database = Database::from_pool(db.pool().clone());
            set.spawn(async move {
                database.create_task_full(
                    user_id,
                    &format!("Parallel task {i}"),
                    Some("desc"),
                    None,
                    "medium",
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    Some("code"),
                    Some("none"),
                    None,
                    Some("chat"),
                )
                .await
            });
        }
        let mut numbers = Vec::new();
        while let Some(res) = set.join_next().await {
            let task = res.expect("join")?;
            numbers.push(task.task_number.expect("task_number assigned"));
        }
        numbers.sort();
        assert_eq!(numbers, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        Ok(())
    }
}
