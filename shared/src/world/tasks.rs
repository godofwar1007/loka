#[allow(unused_imports)]
use super::*;

pub const PLAN_WAITING_NOTE: &str = "needs you: plan waiting for approval";

pub fn plan_waiting_sql(task: &str) -> String {
    format!("({task}.status NOT IN ('done', 'cancelled') AND EXISTS (SELECT 1 FROM agent_sessions s WHERE s.task_id = {task}.id AND s.plan_state = 'awaiting' AND s.status <> 'archived'))")
}

pub const PR_CLOSED_ERROR: &str = "The pull request was closed without merging";

pub(crate) const QUEST_HELD: &str = "(t.status = 'todo' OR EXISTS (
    SELECT 1 FROM world_events paused
    WHERE paused.task_id = t.id AND paused.type = 'task.updated'
      AND paused.payload->>'status' = 'todo' AND paused.payload->>'from_status' IS DISTINCT FROM 'todo'
      AND paused.created_at > (
        SELECT MAX(work.created_at) FROM session_runs work
        WHERE work.kind IN ('task', 'followup', 'review', 'publish') AND work.status NOT IN ('queued', 'running', 'cancelled')
          AND (work.task_id = t.id OR work.session_id IN (SELECT id FROM agent_sessions WHERE task_id = t.id)))))";

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TaskRef {
    pub id: Uuid,
    pub title: String,
    pub status: String,
    pub assigned_agent_id: Option<Uuid>,
    pub user_id: Uuid,
    #[sqlx(default)]
    #[serde(default)]
    pub assignee_user_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct CancelledTask {
    pub task: TaskRef,
    pub was_open: bool,
    pub dropped: u64,
    pub running: Vec<Uuid>,
    pub archived: u64,
}

#[derive(Debug, Clone)]
pub struct DeletedTask {
    pub task: TaskRef,
    pub subtasks: usize,
    pub dropped: u64,
    pub running: Vec<Uuid>,
    pub archived: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuestAssignee {
    Agent(Uuid),
    Person(Uuid),
    Nobody,
}

#[derive(Debug, Clone, Default)]
pub struct QuestEdit {
    pub status: Option<String>,
    pub assignee: Option<QuestAssignee>,
}

#[derive(Debug, Clone)]
pub struct QuestEdited {
    pub status: String,
    pub running: Vec<Uuid>,
}

pub const QUEST_STATUSES: [&str; 8] = ["todo", "planning", "plan_review", "in_progress", "review", "done", "failed", "cancelled"];

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TaskBrief {
    pub id: Uuid,
    pub title: String,
    pub status: String,
    pub repo: Option<String>,
    pub pr_url: Option<String>,
    pub assigned_agent_id: Option<Uuid>,
    pub assignee_user_id: Option<Uuid>,
    pub result_content: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    pub user_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default)]
    pub plan_first: bool,
    #[sqlx(default)]
    #[serde(default)]
    pub attempts: Option<i16>,
    #[sqlx(default)]
    #[serde(default)]
    pub plan_waiting: bool,
    #[sqlx(default)]
    #[serde(default)]
    pub pace: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub handoff_note: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asking: Option<String>,
    #[sqlx(skip)]
    #[serde(default)]
    pub milestones: Vec<crate::milestones::Milestone>,
    #[sqlx(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<crate::quest_questions::DecisionSummary>,
    #[sqlx(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_wait: Option<crate::conditional_schedules::QuestWaitView>,
    #[sqlx(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_summary: Option<crate::persistent_reasoning::PersistentSummary>,
}

pub(crate) fn task_time_limit_secs(minutes: Option<i64>) -> Result<Option<i32>> {
    match minutes {
        Some(m) if !(WorldStore::MIN_TIME_LIMIT_MINUTES..=WorldStore::MAX_TIME_LIMIT_MINUTES).contains(&m) => anyhow::bail!(
            "a time limit must be between {} minutes and {} hours",
            WorldStore::MIN_TIME_LIMIT_MINUTES,
            WorldStore::MAX_TIME_LIMIT_MINUTES / 60
        ),
        Some(m) => Ok(Some((m * 60) as i32)),
        None => Ok(None),
    }
}

pub(crate) async fn set_task_time_limit_in(tx: &mut Transaction<'_, Postgres>, task_id: Uuid, secs: Option<i32>) -> Result<()> {
    let found = sqlx::query("UPDATE agent_tasks SET time_limit_secs = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(secs)
        .execute(&mut **tx)
        .await?;
    if found.rows_affected() == 0 {
        anyhow::bail!("no such quest");
    }
    sqlx::query(
        "UPDATE session_runs r SET timeout_secs = COALESCE($2, $3)
         WHERE r.status IN ('queued', 'running') AND r.kind IN ('task', 'followup', 'review')
           AND (r.task_id = $1 OR r.session_id IN (SELECT id FROM agent_sessions WHERE task_id = $1))",
    )
    .bind(task_id)
    .bind(secs)
    .bind(default_task_timeout_secs())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) struct TaskCleanup {
    dropped: u64,
    running: Vec<Uuid>,
    archived: u64,
    clarification_agents: Vec<Uuid>,
}

pub(super) fn closing_note(verb: &str, by: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("Quest {verb} by {by}: {reason}"),
        None => format!("Quest {verb} by {by}"),
    }
}

pub(super) async fn reopen_failed_session(tx: &mut Transaction<'_, Postgres>, session_id: Uuid) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE agent_sessions s SET status = 'active', review_rounds = 0, updated_at = NOW()
         WHERE s.id = $1 AND s.role = 'task' AND s.status = 'failed'
           AND (s.attempt_state IS NULL OR s.attempt_state = 'won')
           AND NOT EXISTS (SELECT 1 FROM agent_tasks t WHERE t.id = s.task_id AND t.status = 'cancelled')",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await?
    .rows_affected()
        == 1)
}

pub(crate) async fn reopen_quest(tx: &mut Transaction<'_, Postgres>, task_id: Option<Uuid>) -> Result<bool> {
    let Some(task_id) = task_id else { return Ok(false) };
    Ok(sqlx::query("UPDATE agent_tasks SET status = 'in_progress', error_message = NULL WHERE id = $1 AND status = 'failed'")
        .bind(task_id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
        == 1)
}

pub(super) async fn release_quest(tx: &mut Transaction<'_, Postgres>, task_id: Uuid, agent_id: Uuid, note: &str) -> Result<(Vec<Uuid>, Vec<Uuid>)> {
    let work = "r.agent_id = $2 AND r.kind IN ('task', 'followup', 'review', 'publish')
                AND (r.task_id = $1 OR r.session_id IN (SELECT id FROM agent_sessions WHERE task_id = $1))";
    sqlx::query(&format!(
        "UPDATE session_runs r SET status = 'cancelled', error = $3, finished_at = NOW()
         WHERE r.status = 'queued' AND {work}"
    ))
    .bind(task_id)
    .bind(agent_id)
    .bind(note)
    .execute(&mut **tx)
    .await?;
    let running = sqlx::query_scalar::<_, Uuid>(&format!(
        "SELECT r.id FROM session_runs r WHERE r.status = 'running' AND {work} ORDER BY r.created_at"
    ))
    .bind(task_id)
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
         WHERE task_id = $1 AND agent_id = $2 AND role IN ('task', 'review') AND status <> 'archived'",
    )
    .bind(task_id)
    .bind(agent_id)
    .execute(&mut **tx)
    .await?;
    let clarification_agents = settle_task_closure(tx, task_id, Some(agent_id), note).await?;
    sqlx::query(
        "UPDATE agent_inbox SET status = 'done'
         WHERE agent_id = $2 AND status = 'pending' AND kind = 'task.assigned' AND payload->>'task_id' = $1::text",
    )
    .bind(task_id)
    .bind(agent_id)
    .execute(&mut **tx)
    .await?;
    Ok((running, clarification_agents))
}

pub(super) async fn lock_task(tx: &mut Transaction<'_, Postgres>, task_id: Uuid) -> Result<TaskRef> {
    sqlx::query_as::<_, TaskRef>("SELECT id, title, status, assigned_agent_id, user_id, assignee_user_id FROM agent_tasks WHERE id = $1 FOR UPDATE")
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("task not found"))
}

pub(crate) async fn lock_quest(tx: &mut Transaction<'_, Postgres>, task_id: Uuid) -> Result<()> {
    sqlx::query("SELECT 1 FROM agent_tasks WHERE id = $1 FOR NO KEY UPDATE").bind(task_id).execute(&mut **tx).await?;
    Ok(())
}

pub(crate) async fn quest_held_in(tx: &mut Transaction<'_, Postgres>, task_id: Uuid) -> Result<bool> {
    lock_quest(tx, task_id).await?;
    Ok(sqlx::query_scalar::<_, bool>(&format!("SELECT {QUEST_HELD} FROM agent_tasks t WHERE t.id = $1"))
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await?
        .unwrap_or(false))
}

pub(super) async fn halt_task_runs(tx: &mut Transaction<'_, Postgres>, task_id: Uuid, note: &str) -> Result<(u64, Vec<Uuid>)> {
    let work = "r.kind IN ('task', 'followup', 'review', 'publish')
                AND (r.task_id = $1 OR r.session_id IN (SELECT id FROM agent_sessions WHERE task_id = $1))";
    let dropped = sqlx::query_as::<_, (Uuid, Option<Uuid>)>(&format!(
        "UPDATE session_runs r SET status = 'cancelled', error = $2, finished_at = NOW(), waiting_for = NULL
         WHERE r.status = 'queued' AND {work}
         RETURNING r.id, r.runner_id"
    ))
    .bind(task_id)
    .bind(note)
    .fetch_all(&mut **tx)
    .await?;
    if let Some((first_id, _)) = dropped.first() {
        let runner_id = dropped.iter().find_map(|(_, r)| *r);
        notify_run_channels(tx, *first_id, runner_id).await?;
    }
    let dropped = dropped.len() as u64;
    let running = sqlx::query_scalar::<_, Uuid>(&format!(
        "SELECT r.id FROM session_runs r WHERE r.status = 'running' AND {work} ORDER BY r.created_at"
    ))
    .bind(task_id)
    .fetch_all(&mut **tx)
    .await?;
    crate::conditional_schedules::cancel_quest_waits_in(tx, task_id, None, note).await?;
    Ok((dropped, running))
}

pub(super) async fn clean_up_task(tx: &mut Transaction<'_, Postgres>, task_id: Uuid, note: &str) -> Result<TaskCleanup> {
    let (dropped, running) = halt_task_runs(tx, task_id, note).await?;
    let archived = sqlx::query(
        "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
         WHERE task_id = $1 AND role IN ('task', 'review') AND status <> 'archived'",
    )
    .bind(task_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    let clarification_agents = settle_task_closure(tx, task_id, None, note).await?;
    sqlx::query(
        "UPDATE task_milestones SET status = 'skipped', detail = 'Quest closed', next_check_at = NULL, updated_at = NOW()
         WHERE task_id = $1 AND status IN ('pending', 'active')",
    )
    .bind(task_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE agent_inbox SET status = 'done'
         WHERE status = 'pending' AND kind = 'task.assigned' AND payload->>'task_id' = $1::text",
    )
    .bind(task_id)
    .execute(&mut **tx)
    .await?;
    Ok(TaskCleanup { dropped, running, archived, clarification_agents })
}

impl WorldStore {
    pub async fn finished_report_unchanged(
        &self,
        session_id: Uuid,
        report: &Value,
        pr_url: Option<&str>,
        error: Option<&str>,
    ) -> Result<bool> {
        let last = sqlx::query_as::<_, (Value, Option<String>)>(
            "SELECT e.payload, t.status FROM world_events e
             JOIN agent_sessions s ON s.id = e.session_id
             LEFT JOIN agent_tasks t ON t.id = s.task_id
             WHERE e.session_id = $1 AND e.type = 'task.finished'
             ORDER BY e.seq DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((payload, quest_status)) = last else { return Ok(false) };
        let reopened = error.is_some() && quest_status.as_deref().is_some_and(|status| status != "failed");
        Ok(!reopened
            && payload.get("report") == Some(report)
            && payload.get("pr_url").cloned().unwrap_or(Value::Null) == json!(pr_url)
            && payload.get("error").cloned().unwrap_or(Value::Null) == json!(error))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn reconcile_task_completion(
        &self,
        task_id: Uuid,
        summary: Option<&str>,
        milestone_positions: &[i32],
        milestone_titles: &[String],
        error: Option<&str>,
        pr_url: Option<&str>,
        changes_requested: bool,
    ) -> Result<Option<(&'static str, bool)>> {
        let mut tx = self.pool.begin().await?;
        lock_quest(&mut tx, task_id).await?;
        let task = sqlx::query_as::<_, (String, Option<String>, Option<String>, bool)>(&format!(
            "SELECT t.status, t.pr_url, t.merged_pr_url, {QUEST_HELD} FROM agent_tasks t WHERE t.id = $1"
        ))
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((current_status, tracked_pr_url, merged_pr_url, held)) = task else {
            tx.rollback().await?;
            return Ok(None);
        };
        let tracked_pr = tracked_pr_url.as_deref().and_then(TrackedPr::parse);
        if let Some(expected_pr_url) = pr_url {
            let Some(expected_pr) = TrackedPr::parse(expected_pr_url) else {
                tx.rollback().await?;
                return Ok(None);
            };
            if !tracked_pr.is_some_and(|tracked| expected_pr.same_identity(tracked)) {
                tx.rollback().await?;
                return Ok(None);
            }
        }
        let merged = error.is_none()
            && tracked_pr
                .zip(merged_pr_url.as_deref().and_then(TrackedPr::parse))
                .is_some_and(|(tracked, merged)| tracked.same_identity(merged));
        let status = crate::milestones::finished_status(error.is_some(), merged, tracked_pr_url.is_some(), changes_requested);
        if held || current_status == "cancelled" || current_status == "done" && (status != "done" || error.is_some()) {
            tx.rollback().await?;
            return Ok(None);
        }
        if current_status == "done" {
            tx.rollback().await?;
            return Ok(Some((status, false)));
        }
        if let Some(summary) = summary {
            sqlx::query("UPDATE agent_tasks SET result_content = $2 WHERE id = $1 AND result_content IS DISTINCT FROM $2")
                .bind(task_id)
                .bind(summary)
                .execute(&mut *tx)
                .await?;
        }
        let explicit_tracking = !milestone_positions.is_empty()
            || !milestone_titles.is_empty()
            || sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM task_milestones WHERE task_id = $1 AND kind = 'work' AND status = 'done')",
            )
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
        crate::milestones::complete_work_in(
            &mut tx,
            task_id,
            milestone_positions,
            milestone_titles,
            status == "done" && !explicit_tracking,
        )
        .await?;
        let watching = if error.is_none() || pr_url.is_some() {
            crate::milestones::arm_merge_in(&mut tx, task_id).await?
        } else {
            false
        };
        sqlx::query(
            "UPDATE agent_tasks SET status = $2, error_message = $3
             WHERE id = $1 AND (status IS DISTINCT FROM $2 OR error_message IS DISTINCT FROM $3)",
        )
        .bind(task_id)
        .bind(status)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, None, "Quest completed").await?;
        tx.commit().await?;
        Ok(Some((status, watching)))
    }

    pub async fn accessible_repos(&self, owner: Uuid, org: Option<Uuid>) -> Result<Vec<String>> {
        let Some(org) = org else {
            return Ok(Vec::new());
        };
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT repo FROM (
               SELECT repo FROM repo_profiles WHERE user_id = $1 AND org_id = $2
               UNION ALL
               SELECT repo FROM agent_tasks
               WHERE repo IS NOT NULL
                 AND org_id = $2
               UNION ALL
               SELECT unnest(github_repos) AS repo FROM world_rules
               WHERE enabled AND cardinality(github_repos) > 0
                 AND org_id = $2 AND (user_id IS NULL OR user_id = $1)
               UNION ALL
               SELECT unnest(github_repos) AS repo FROM world_host_grants
               WHERE owner_user_id = $1 AND org_id = $2 AND cardinality(github_repos) > 0
             ) repos",
        )
        .bind(owner)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        let mut concrete: Vec<String> = Vec::new();
        let mut wildcards: Vec<String> = Vec::new();
        for raw in rows {
            let trimmed = raw.trim();
            if trimmed.ends_with("/*") {
                if let Ok(clean) = crate::pr_actions::clean_rule_repos(&[trimmed.to_string()]) {
                    for entry in clean {
                        if !wildcards.iter().any(|known| known.eq_ignore_ascii_case(&entry)) {
                            wildcards.push(entry);
                        }
                    }
                }
            } else if let Ok(repo) = crate::git_names::github_repo(trimmed) {
                if !concrete.iter().any(|known| known.eq_ignore_ascii_case(&repo)) {
                    concrete.push(repo);
                }
            }
        }
        concrete.extend(wildcards);
        Ok(concrete)
    }

    pub async fn attach_quest_repo(&self, task_id: Uuid, owner: Uuid, org: Option<Uuid>, repo: &str) -> Result<String> {
        let accessible = self.accessible_repos(owner, org).await?;
        let Some(canonical) = crate::git_names::accessible_repo_match(repo, &accessible) else {
            anyhow::bail!("{repo} is not a connected repository for this workspace. Connect it first or ask the owner to attach it.");
        };
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query_as::<_, (Option<String>, String, Option<Uuid>, Option<Uuid>)>(
            "SELECT repo, status, user_id, org_id FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((existing_repo, status, _task_user, task_org)) = row else {
            anyhow::bail!("quest not found");
        };
        let allowed = org.is_some() && task_org == org;
        if !allowed {
            anyhow::bail!("quest is not accessible for this workspace");
        }
        if matches!(status.as_str(), "done" | "cancelled") {
            anyhow::bail!("cannot attach a repository to a closed quest");
        }
        if let Some(existing) = existing_repo {
            if existing.eq_ignore_ascii_case(&canonical) {
                tx.commit().await?;
                self.notify_owner_runners(Some(owner), org).await;
                return Ok(existing);
            }
            anyhow::bail!("this quest already has repository {existing} attached; cannot switch to {canonical}");
        }
        sqlx::query("UPDATE agent_tasks SET repo = $2 WHERE id = $1")
            .bind(task_id)
            .bind(&canonical)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.notify_owner_runners(Some(owner), org).await;
        Ok(canonical)
    }

    pub async fn task_repo_for_run(&self, run_id: Uuid) -> Result<Option<(String, Option<String>)>> {
        let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "SELECT t.repo, COALESCE(NULLIF(t.target_branch, ''), rp.branch)
             FROM session_runs r
             JOIN agent_tasks t ON t.id = r.task_id
             LEFT JOIN repo_profiles rp ON lower(rp.repo) = lower(t.repo)
             WHERE r.id = $1",
        )
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|(repo, target_branch)| repo.map(|repo| (repo, target_branch))))
    }

    pub async fn owner_tasks(&self, owner: Uuid, org: Option<Uuid>, agent_id: Option<Uuid>, open_only: bool, limit: i64) -> Result<Vec<TaskBrief>> {
        Ok(sqlx::query_as::<_, TaskBrief>(&format!(
            "SELECT t.id, t.title, t.status, t.repo, t.pr_url, t.assigned_agent_id, t.assignee_user_id, t.user_id, t.result_content, t.updated_at,
                    t.handoff_note, {} AS plan_waiting
             FROM agent_tasks t
             WHERE ($2::uuid IS NULL OR t.assigned_agent_id = $2) AND ($5::uuid IS NULL OR t.org_id = $5)
               AND (NOT $3 OR t.status NOT IN ('done', 'cancelled'))
               AND (EXISTS (SELECT 1 FROM agent_profiles p WHERE p.id = t.assigned_agent_id AND p.owner_user_id = $1)
                    OR (t.assigned_agent_id IS NULL AND (t.user_id = $1 OR t.assignee_user_id = $1)))
             ORDER BY t.updated_at DESC NULLS LAST LIMIT $4",
            plan_waiting_sql("t")
        ))
        .bind(owner)
        .bind(agent_id)
        .bind(open_only)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn person_tasks(&self, org: Option<Uuid>, person_id: Uuid, open_only: bool, limit: i64) -> Result<Vec<TaskBrief>> {
        Ok(sqlx::query_as::<_, TaskBrief>(&format!(
            "SELECT t.id, t.title, t.status, t.repo, t.pr_url, t.assigned_agent_id, t.assignee_user_id, t.user_id, t.result_content, t.updated_at,
                    t.handoff_note, {} AS plan_waiting
             FROM agent_tasks t
             WHERE t.assigned_agent_id IS NULL AND t.assignee_user_id = $1
               AND ($4::uuid IS NULL OR t.org_id = $4)
               AND (NOT $2 OR t.status NOT IN ('done', 'cancelled'))
             ORDER BY t.updated_at DESC NULLS LAST LIMIT $3",
            plan_waiting_sql("t")
        ))
        .bind(person_id)
        .bind(open_only)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn agent_tasks(&self, agent_id: Option<Uuid>, open_only: bool, limit: i64) -> Result<Vec<TaskBrief>> {
        Ok(sqlx::query_as::<_, TaskBrief>(&format!(
            "SELECT id, title, status, repo, pr_url, assigned_agent_id, assignee_user_id, result_content, updated_at, handoff_note, {} AS plan_waiting
             FROM agent_tasks
             WHERE ($1::uuid IS NULL OR assigned_agent_id = $1)
               AND (NOT $2 OR status NOT IN ('done', 'cancelled'))
             ORDER BY updated_at DESC NULLS LAST LIMIT $3",
            plan_waiting_sql("agent_tasks")
        ))
        .bind(agent_id)
        .bind(open_only)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn resume_task_session(&self, agent_id: Uuid, task_id: Uuid, from: &str, brief: Option<&str>) -> Result<TaskResume> {
        let prompt = resume_prompt(from, brief);
        self.resume_task_session_with_continuation(agent_id, task_id, from, brief, &prompt, None).await
    }

    pub async fn resume_clarification_task_session(
        &self,
        agent_id: Uuid,
        task_id: Uuid,
        from: &str,
        brief: Option<&str>,
        item: &InboxItem,
    ) -> Result<TaskResume> {
        let prompt = resume_prompt(from, brief);
        self.resume_task_session_with_continuation(agent_id, task_id, from, brief, &prompt, Some(item)).await
    }

    async fn resume_task_session_with_continuation(
        &self,
        agent_id: Uuid,
        task_id: Uuid,
        from: &str,
        brief: Option<&str>,
        prompt: &str,
        continuation: Option<&InboxItem>,
    ) -> Result<TaskResume> {
        let mut tx = self.pool.begin().await?;
        let guarded_continuation = continuation.and_then(clarification_continuation_task) == Some(task_id);
        let mut facts = crate::quests::load_resume_facts(&mut tx, agent_id, task_id, true, guarded_continuation).await?;
        let continuation_kind = if let Some(item) = continuation {
            let assigned = sqlx::query_scalar::<_, Option<Uuid>>("SELECT assigned_agent_id FROM agent_tasks WHERE id = $1")
                .bind(task_id)
                .fetch_one(&mut *tx)
                .await?;
            let current = clarification_continuation_current_for_task(&mut tx, item, task_id, &facts.status, assigned).await?;
            if current.is_none() {
                if !clarification_continuation_unbound(item) {
                    finish_clarification_continuation(
                        &mut tx,
                        item.id,
                        Some("Quest changed after the clarification answer"),
                    )
                    .await?;
                }
                tx.commit().await?;
                anyhow::bail!("quest changed after the clarification answer")
            }
            current
        } else {
            None
        };
        if continuation_kind == Some(ClarificationContinuationKind::Bound)
            && facts.active.as_ref().is_some_and(|active| {
                matches!(active.kind.as_str(), "task" | "followup")
                    && facts.live.as_ref().is_some_and(|session| session.id == active.session_id)
            })
        {
            facts.active = None;
        }
        let (session_id, plan_skipped) = match crate::quests::decide_resume(&facts) {
            crate::quests::ResumePlan::Refused(reason) => anyhow::bail!(reason),
            crate::quests::ResumePlan::Busy(active) => {
                return Ok(TaskResume::Busy { session_id: active.session_id, kind: active.kind, status: active.status })
            }
            crate::quests::ResumePlan::AwaitingPlan(session_id) => {
                if let Some(item) = continuation.filter(|_| continuation_kind.is_some()) {
                    park_clarification_continuation(&mut tx, item, task_id, session_id, "plan").await?;
                    tx.commit().await?;
                    return Ok(TaskResume::Parked);
                }
                return Ok(TaskResume::AwaitingPlan(session_id));
            }
            crate::quests::ResumePlan::AwaitingClarification => {
                if let (Some(item), Some(session)) = (
                    continuation.filter(|_| continuation_kind.is_some()),
                    facts.live.as_ref(),
                ) {
                    park_clarification_continuation(&mut tx, item, task_id, session.id, "clarification").await?;
                    tx.commit().await?;
                    return Ok(TaskResume::Parked);
                }
                return Ok(TaskResume::AwaitingClarification);
            }
            crate::quests::ResumePlan::Fresh => {
                crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, None, &format!("Resumed manually by {from}")).await?;
                tx.commit().await?;
                return Ok(TaskResume::Fresh);
            }
            crate::quests::ResumePlan::Resume { session_id, plan_skipped } => (session_id, plan_skipped),
        };
        crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, None, &format!("Resumed manually by {from}")).await?;
        if plan_skipped {
            sqlx::query("UPDATE agent_sessions SET plan_state = 'approved' WHERE id = $1")
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
            crate::quests::finish_single_prework_in(&mut tx, session_id).await?;
        }
        let prompt = if plan_skipped { format!("{}\n\n{prompt}", crate::quests::PLAN_SKIPPED) } else { prompt.to_string() };
        sqlx::query("UPDATE agent_sessions SET status = 'active', updated_at = NOW() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE agent_tasks
             SET status = 'in_progress', error_message = CASE WHEN status = 'failed' THEN NULL ELSE error_message END
             WHERE id = $1 AND status NOT IN ('done', 'cancelled')",
        )
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
        let contextual_agents = if facts.status == "done" {
            settle_contextual_task_clarifications(&mut tx, &[task_id], "Quest resumed").await?
        } else {
            Vec::new()
        };
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, activity, request)
             VALUES ($1, $2, $3, 'followup', 'queued', $4, 3600, 'Picking the quest back up', $5)
             RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .bind(prompt)
        .bind(crate::run_request::RunRequest::asked(from, if continuation.is_some() { None } else { brief }).value())
        .fetch_one(&mut *tx)
        .await?;
        if let Some(item) = continuation {
            link_clarification_continuation(&mut tx, run_id, item).await?;
            sqlx::query("UPDATE agent_tasks SET status = 'in_progress', error_message = NULL WHERE id = $1")
                .bind(task_id)
                .execute(&mut *tx)
                .await?;
            finish_clarification_continuation(&mut tx, item.id, None).await?;
        }
        adopt_saved_clarifications(&mut tx, run_id, session_id, agent_id, task_id).await?;
        tx.commit().await?;
        let _ = self.clear_clarification_waiting(&contextual_agents).await;
        if plan_skipped {
            self.announce_plan_skipped(agent_id, session_id, run_id, Some(task_id)).await?;
        }
        Ok(TaskResume::Resumed { session_id, run_id })
    }

    pub async fn find_tasks_by_prefix(&self, prefix: &str) -> Result<Vec<TaskRef>> {
        self.find_tasks_by_prefix_in(None, prefix).await
    }

    pub async fn find_tasks_by_prefix_in(&self, org: Option<Uuid>, prefix: &str) -> Result<Vec<TaskRef>> {
        Ok(sqlx::query_as::<_, TaskRef>(
            "SELECT id, title, status, assigned_agent_id, user_id, assignee_user_id FROM agent_tasks
             WHERE id::text LIKE $1 || '%' AND ($2::uuid IS NULL OR org_id = $2) ORDER BY updated_at DESC NULLS LAST LIMIT 5",
        )
        .bind(prefix.trim().to_lowercase())
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn cancel_task(&self, task_id: Uuid, by: &str, reason: Option<&str>) -> Result<CancelledTask> {
        let mut tx = self.pool.begin().await?;
        let task = lock_task(&mut tx, task_id).await?;
        let was_open = !matches!(task.status.as_str(), "done" | "cancelled");
        if was_open {
            sqlx::query("UPDATE agent_tasks SET status = 'cancelled' WHERE id = $1")
                .bind(task_id)
                .execute(&mut *tx)
                .await?;
        }
        let cleanup = clean_up_task(&mut tx, task_id, &closing_note("cancelled", by, reason)).await?;
        let mut event = NewEvent::new("task.cancelled");
        event.agent_id = task.assigned_agent_id;
        event.task_id = Some(task_id);
        event.payload = json!({
            "title": task.title,
            "by": by,
            "reason": reason,
            "was_open": was_open,
            "dropped_runs": cleanup.dropped,
            "stopping_runs": cleanup.running.len(),
        });
        emit_in(&mut tx, &event, None).await?;
        tx.commit().await?;
        let _ = self.clear_clarification_waiting(&cleanup.clarification_agents).await;
        Ok(CancelledTask { task, was_open, dropped: cleanup.dropped, running: cleanup.running, archived: cleanup.archived })
    }

    pub async fn delete_task(&self, task_id: Uuid, by: &str, reason: Option<&str>) -> Result<DeletedTask> {
        let mut tx = self.pool.begin().await?;
        let org: Uuid = sqlx::query_scalar("SELECT org_id FROM agent_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| anyhow::anyhow!("task not found"))?;
        crate::orgs::lock_org_parent(&mut tx, org).await?;
        let task = lock_task(&mut tx, task_id).await?;
        let subtasks = sqlx::query_as::<_, TaskRef>(
            "SELECT id, title, status, assigned_agent_id, user_id, assignee_user_id FROM agent_tasks WHERE parent_task_id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_all(&mut *tx)
        .await?;
        let open: Vec<&TaskRef> = subtasks.iter().filter(|t| !matches!(t.status.as_str(), "done" | "cancelled")).collect();
        if !open.is_empty() {
            anyhow::bail!(
                "it has {} open subtasks ({}); cancel or delete those first",
                open.len(),
                open.iter().map(|t| t.id.to_string()[..8].to_string()).collect::<Vec<_>>().join(", ")
            );
        }
        let note = closing_note("deleted", by, reason);
        let contextual_agents = settle_deleted_task_clarifications(&mut tx, &[task_id], &note).await?;
        let mut cleanup = clean_up_task(&mut tx, task_id, &note).await?;
        cleanup.clarification_agents.extend(contextual_agents);
        for sub in &subtasks {
            let more = clean_up_task(&mut tx, sub.id, &note).await?;
            cleanup.dropped += more.dropped;
            cleanup.archived += more.archived;
            cleanup.running.extend(more.running);
            cleanup.clarification_agents.extend(more.clarification_agents);
        }
        let payload = json!({
            "title": task.title,
            "status": task.status,
            "by": by,
            "reason": reason,
            "subtasks": subtasks.len(),
            "dropped_runs": cleanup.dropped,
            "stopping_runs": cleanup.running.len(),
        });
        sqlx::query("SELECT world_emit_task_deleted(t, $2) FROM agent_tasks t WHERE t.id = $1")
            .bind(task_id)
            .bind(payload)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(task_id).execute(&mut *tx).await?;
        tx.commit().await?;
        let _ = self.clear_clarification_waiting(&cleanup.clarification_agents).await;
        Ok(DeletedTask { task, subtasks: subtasks.len(), dropped: cleanup.dropped, running: cleanup.running, archived: cleanup.archived })
    }

    pub async fn quests(&self, viewer: Uuid, org: Uuid, limit: i64) -> Result<Vec<TaskBrief>> {
        Ok(sqlx::query_as::<_, TaskBrief>(&format!(
            "SELECT id, title, status, repo, pr_url, assigned_agent_id, assignee_user_id, left(result_content, 600) AS result_content, updated_at, user_id,
                    plan_first, attempts, pace, handoff_note, asking, {} AS plan_waiting
             FROM agent_tasks
             WHERE org_id = $3 AND (assigned_agent_id IS NOT NULL
                OR (COALESCE(source, '') <> 'chat' AND (user_id = $1 OR assignee_user_id = $1)))
             ORDER BY updated_at DESC NULLS LAST LIMIT $2",
            plan_waiting_sql("agent_tasks")
        ))
        .bind(viewer)
        .bind(limit)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn plan_waiting(&self, task_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(&format!("SELECT {} FROM agent_tasks t WHERE t.id = $1", plan_waiting_sql("t")))
            .bind(task_id)
            .fetch_optional(&self.pool)
            .await?
            .unwrap_or(false))
    }

    pub const MIN_TIME_LIMIT_MINUTES: i64 = 5;

    pub const MAX_TIME_LIMIT_MINUTES: i64 = 24 * 60;

    pub async fn set_task_time_limit(&self, task_id: Uuid, minutes: Option<i64>) -> Result<Option<i32>> {
        let secs = task_time_limit_secs(minutes)?;
        let mut tx = self.pool.begin().await?;
        set_task_time_limit_in(&mut tx, task_id, secs).await?;
        tx.commit().await?;
        Ok(secs)
    }

    pub async fn set_task_handoff_note(&self, task_id: Uuid, note: Option<&str>) -> Result<()> {
        let cleaned = note.map(str::trim).filter(|s| !s.is_empty());
        sqlx::query("UPDATE agent_tasks SET handoff_note = $2, updated_at = NOW() WHERE id = $1")
            .bind(task_id)
            .bind(cleaned)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn notify_person_task_assigned(
        &self,
        task_id: Uuid,
        title: &str,
        assignee_user_id: Uuid,
        actor_user_id: Option<Uuid>,
        agent_id: Option<Uuid>,
        by: &str,
        by_kind: &str,
        handoff_note: Option<&str>,
    ) -> Result<()> {
        let mut event = NewEvent::new("task.assigned").task(Some(task_id)).actor(actor_user_id);
        if let Some(agent) = agent_id {
            event = event.agent(agent);
        }
        let note = handoff_note.map(str::trim).filter(|s| !s.is_empty());
        event = event.payload(json!({
            "task_id": task_id,
            "title": title,
            "assignee_user_id": assignee_user_id,
            "by": by,
            "by_kind": by_kind,
            "handoff_note": note,
        }));
        self.emit(event, None).await?;
        Ok(())
    }

    pub async fn edit_quest(&self, task_id: Uuid, edit: &QuestEdit, actor: Uuid, by: &str) -> Result<QuestEdited> {
        self.edit_quest_with(task_id, edit, None, false, actor, by).await
    }

    pub async fn edit_quest_with(
        &self,
        task_id: Uuid,
        edit: &QuestEdit,
        handoff_note: Option<Option<&str>>,
        by_agent: bool,
        actor: Uuid,
        by: &str,
    ) -> Result<QuestEdited> {
        let mut tx = self.pool.begin().await?;
        let (title, from_status, from_agent, from_user, from_note): (String, String, Option<Uuid>, Option<Uuid>, Option<String>) = sqlx::query_as(
            "SELECT title, status, assigned_agent_id, assignee_user_id, handoff_note FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("task not found"))?;
        let closed = |s: &str| matches!(s, "done" | "cancelled" | "failed");
        let mut status = edit.status.clone().unwrap_or_else(|| from_status.clone());
        let (agent, person) = match edit.assignee {
            Some(QuestAssignee::Agent(id)) => (Some(id), None),
            Some(QuestAssignee::Person(id)) => (None, Some(id)),
            Some(QuestAssignee::Nobody) => (None, None),
            None => (from_agent, from_user),
        };
        let next_note = match handoff_note {
            Some(raw) => raw.map(str::trim).filter(|s| !s.is_empty()).map(String::from),
            None => from_note,
        };
        let mut running = Vec::new();
        let mut clarification_agents = Vec::new();
        if let Some(old) = from_agent.filter(|old| agent != Some(*old)) {
            let (released, settled) = release_quest(&mut tx, task_id, old, &format!("Quest handed off by {by}")).await?;
            running.extend(released);
            clarification_agents.extend(settled);
        }
        if edit.status.is_none()
            && ((agent.is_some() && agent != from_agent) || (person.is_some() && person != from_user))
            && closed(&status)
        {
            status = "todo".into();
        }
        sqlx::query("UPDATE agent_tasks SET status = $2, assigned_agent_id = $3, assignee_user_id = $4, handoff_note = $5 WHERE id = $1")
            .bind(task_id)
            .bind(&status)
            .bind(agent)
            .bind(person)
            .bind(&next_note)
            .execute(&mut *tx)
            .await?;
        if from_status == "done" && (status != "done" || agent != from_agent) {
            clarification_agents.extend(
                settle_contextual_task_clarifications(
                    &mut tx,
                    &[task_id],
                    &format!("Quest moved to {status} by {by}"),
                )
                .await?,
            );
        }
        if status != from_status && matches!(status.as_str(), "done" | "cancelled") {
            let verb = if status == "done" { "marked done" } else { "cancelled" };
            let cleanup = clean_up_task(&mut tx, task_id, &closing_note(verb, by, None)).await?;
            running.extend(cleanup.running);
            clarification_agents.extend(cleanup.clarification_agents);
        } else if status != from_status || status == "todo" {
            let note = format!("Quest moved to {status} by {by}");
            if status == "todo" {
                running.extend(halt_task_runs(&mut tx, task_id, &note).await?.1);
            }
            if status != from_status {
                clarification_agents.extend(retire_task_continuations(&mut tx, task_id, None, &note).await?);
                if matches!(status.as_str(), "todo" | "planning" | "plan_review" | "review" | "failed") {
                    clarification_agents.extend(settle_task_clarifications(&mut tx, task_id, None, None, None, &note).await?);
                }
                crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, None, &note).await?;
            }
        }
        if agent != from_agent {
            crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, None, &format!("Quest reassigned by {by}")).await?;
        }
        let mut event = NewEvent::new("task.updated");
        event.agent_id = agent.or(from_agent);
        event.task_id = Some(task_id);
        event.actor_user_id = Some(actor);
        event.payload = json!({
            "title": title,
            "by": by,
            "by_user_id": actor,
            "by_kind": if by_agent { "agent" } else { "user" },
            "status": status,
            "from_status": from_status,
            "assigned_agent_id": agent,
            "assignee_user_id": person,
            "from_agent_id": from_agent,
            "from_user_id": from_user,
            "handoff_note": next_note,
            "stopping_runs": running.len(),
        });
        emit_in(&mut tx, &event, None).await?;
        tx.commit().await?;
        clarification_agents.sort_unstable();
        clarification_agents.dedup();
        running.sort_unstable();
        running.dedup();
        let _ = self.clear_clarification_waiting(&clarification_agents).await;
        Ok(QuestEdited { status, running })
    }

    pub async fn complete_task_run(&self, id: Uuid, run_created_at: DateTime<Utc>) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let pending_prework = sqlx::query_scalar::<_, bool>(
            "SELECT COALESCE(asked_by->>'before_big_work_phase' IN ('pending', 'planning'), FALSE)
             FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if pending_prework {
            return Ok(false);
        }
        let has_followup = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM session_runs
               WHERE session_id = $1 AND kind = 'followup' AND created_at > $2 AND steered_into IS NULL
             )",
        )
        .bind(id)
        .bind(run_created_at)
        .fetch_one(&mut *tx)
        .await?;
        let completed = !has_followup
            && sqlx::query("UPDATE agent_sessions SET status = 'completed', updated_at = NOW() WHERE id = $1 AND status <> 'archived'")
                .bind(id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                == 1;
        tx.commit().await?;
        Ok(completed)
    }

    pub async fn complete_followup(&self, id: Uuid) -> Result<FollowupAdvance> {
        let mut tx = self.pool.begin().await?;
        let (role, status, pending_prework) = sqlx::query_as::<_, (String, String, bool)>(
            "SELECT role, status, COALESCE(asked_by->>'before_big_work_phase' IN ('pending', 'planning'), FALSE)
             FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if pending_prework {
            return Ok(FollowupAdvance::Wait);
        }
        let waiting = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM session_runs
               WHERE session_id = $1 AND kind = 'followup' AND status IN ('queued', 'running')
             )",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let advance = match (role.as_str(), status.as_str()) {
            ("task", "active" | "completed") if waiting => FollowupAdvance::Wait,
            ("task", "active") => {
                sqlx::query("UPDATE agent_sessions SET status = 'completed', updated_at = NOW() WHERE id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                FollowupAdvance::Advance { was_completed: false }
            }
            ("task", "completed") => FollowupAdvance::Advance { was_completed: true },
            _ => FollowupAdvance::Wait,
        };
        tx.commit().await?;
        Ok(advance)
    }

    pub async fn fail_queued_followups(&self, session_id: Uuid, error: &str) -> Result<()> {
        sqlx::query(
            "UPDATE session_runs
             SET status = 'failed', error = $2, finished_at = NOW()
             WHERE session_id = $1 AND kind = 'followup' AND status = 'queued'",
        )
        .bind(session_id)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn fail_task_session(&self, task_id: Uuid, session_id: Uuid, run_id: Uuid, error: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let task_status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM agent_tasks WHERE id = $1 FOR UPDATE",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        if task_status.as_deref().is_none_or(|status| matches!(status, "done" | "cancelled" | "todo")) {
            return Ok(false);
        }
        let superseded = sqlx::query_scalar::<_, bool>(&format!("SELECT {SUPERSEDED_RUN}"))
            .bind(task_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await?;
        if superseded {
            return Ok(false);
        }
        let session = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM agent_sessions
             WHERE id = $1 AND task_id = $2 AND role = 'task' AND status <> 'archived'
             FOR UPDATE",
        )
        .bind(session_id)
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        if session.is_none() {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE agent_tasks SET status = 'failed', error_message = $2
             WHERE id = $1 AND status NOT IN ('done', 'cancelled')",
        )
        .bind(task_id)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE agent_sessions SET status = 'failed', summary = $2, updated_at = NOW()
             WHERE id = $1 AND status <> 'archived'",
        )
        .bind(session_id)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE session_runs
             SET status = 'failed', error = $2, finished_at = NOW()
             WHERE session_id = $1 AND kind = 'followup' AND status = 'queued'",
        )
        .bind(session_id)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        let clarification_agents = settle_task_closure(&mut tx, task_id, None, "Quest failed").await?;
        tx.commit().await?;
        let _ = self.clear_clarification_waiting(&clarification_agents).await;
        Ok(true)
    }

    pub async fn request_review(
        &self,
        task_session: &AgentSession,
        reviewer: Option<&WorldAgent>,
        choice: Option<&ReviewerChoice>,
        focus: Option<&str>,
        requested_by: Uuid,
    ) -> Result<SessionRun> {
        let picked = match (choice, reviewer) {
            (None, None) => match self.get_agent(task_session.agent_id).await? {
                Some(agent) => Some(self.reviewer_for(&agent, task_session).await?),
                None => None,
            },
            _ => None,
        };
        let mut tx = self.pool.begin().await?;
        let agent_default = sqlx::query_scalar::<_, Option<Value>>("SELECT reviewer FROM agent_profiles WHERE id = $1 FOR SHARE")
            .bind(task_session.agent_id)
            .fetch_one(&mut *tx)
            .await?;
        let current = sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(task_session.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("session not found"))?;
        if current.role != "task" {
            anyhow::bail!("only task sessions can be reviewed");
        }
        if current.working_dir.as_deref().is_none_or(|dir| dir.trim().is_empty()) {
            anyhow::bail!("that session has no saved quest folder to review. Resume the quest with start_task, then review its new session");
        }
        let task_id = current
            .task_id
            .ok_or_else(|| anyhow::anyhow!("that session has no task"))?;
        let (backend, model) = match (choice, reviewer) {
            (Some(c), _) => (c.cli.clone().unwrap_or_else(|| current.backend.clone()), c.model.clone()),
            (None, Some(r)) => (r.cli.clone(), r.model.clone()),
            (None, None) => match (current.reviewer.is_some() || agent_default.is_some(), picked) {
                (false, Some(picked)) => picked,
                _ => current.review_target(agent_default.as_ref()),
            },
        };
        let review = sqlx::query_as::<_, AgentSession>(
            "INSERT INTO agent_sessions
               (agent_id, role, backend, model, parent_session_id, task_id, working_dir, usage_baseline, asked_by)
             VALUES ($1, 'review', $2, $3, $4, $5, $6, '{}'::jsonb, $7)
             RETURNING *",
        )
        .bind(current.agent_id)
        .bind(&backend)
        .bind(&model)
        .bind(current.id)
        .bind(task_id)
        .bind(current.working_dir.as_deref())
        .bind(serde_json::json!({ "manual": true, "agent_id": requested_by, "reviewer": reviewer.map(|r| r.name.clone()).unwrap_or_else(|| format!("{backend} {model}")) }))
        .fetch_one(&mut *tx)
        .await?;
        let asked = crate::run_request::RunRequest::review(focus).value();
        let focus = focus.map(|f| format!("\nFocus especially on: {f}\n")).unwrap_or_default();
        let prompt = format!(
            "You are an independent reviewer. Another session did the work in this quest folder and you have no stake in it.{focus}\nInspect the changes (git status and git diff if this is a repository, otherwise read the files). Look only for substantive problems: bugs, missing pieces, security, broken builds or tests. Do not edit files.\n\nEnd with:\n<!-- verdict\n{{\"verdict\": \"approve\" | \"changes\", \"summary\": \"...\", \"findings\": [{{\"severity\": \"high|medium|low\", \"path\": \"...\", \"issue\": \"...\"}}]}}\nverdict -->"
        );
        let run = sqlx::query_as::<_, SessionRun>(
            "INSERT INTO session_runs
               (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, request)
             VALUES ($1, $2, $3, 'review', 'queued', $4, 3600, $5)
             RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                       timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                       created_at, started_at, finished_at, request",
        )
        .bind(review.id)
        .bind(current.agent_id)
        .bind(task_id)
        .bind(prompt)
        .bind(asked)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(run)
    }

    pub async fn quest_held(&self, task_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(&format!("SELECT {QUEST_HELD} FROM agent_tasks t WHERE t.id = $1"))
            .bind(task_id)
            .fetch_optional(&self.pool)
            .await?
            .unwrap_or(false))
    }

    pub async fn run_answer_payloads(&self, run_id: Uuid) -> Result<Vec<Value>> {
        Ok(sqlx::query_scalar::<_, Value>(
            "WITH run_ids AS (
               SELECT current_run.id, current_run.session_id, current_run.agent_id, current_run.task_id, 0 AS lineage
               FROM session_runs current_run WHERE current_run.id = $1
               UNION ALL
               SELECT source_run.id, source_run.session_id, source_run.agent_id, source_run.task_id, 1 AS lineage
               FROM session_runs current_run
               JOIN agent_sessions current_session ON current_session.id = current_run.session_id
               JOIN session_runs source_run
                 ON source_run.session_id::text = current_session.asked_by->>'best_of_prework_session_id'
                AND source_run.task_id = current_run.task_id AND source_run.agent_id = current_run.agent_id
               WHERE current_run.id = $1
             ), resources AS (
               SELECT i.payload, ids.lineage, 0 AS source, i.id::text AS resource_id,
                      i.id AS inbox_order, NULL::uuid AS message_order
               FROM run_ids ids
               JOIN runner_run_inbox x ON x.run_id = ids.id
               JOIN agent_inbox i ON i.id = x.inbox_id
               WHERE i.agent_id = ids.agent_id
                 AND (ids.lineage = 0 OR i.status = 'done' AND i.payload ? 'clarification_continuation')
               UNION ALL
               SELECT answer.meta, ids.lineage, 1 AS source, answer.id::text AS resource_id,
                      NULL::bigint AS inbox_order, answer.id AS message_order
               FROM run_ids ids
               JOIN agent_messages answer ON answer.run_id = ids.id
               WHERE answer.agent_id = ids.agent_id
                 AND answer.author_kind = 'user' AND answer.meta ? 'answers'
               AND EXISTS (
                 SELECT 1 FROM agent_messages card
                 JOIN agent_sessions card_session
                   ON card_session.id::text = card.meta->'clarification'->>'session_id'
                  AND card_session.agent_id = ids.agent_id
                  AND card_session.task_id = ids.task_id
                 WHERE card.id::text = answer.meta->>'answers' AND card.agent_id = answer.agent_id
                   AND card.author_kind <> 'user'
                   AND card.meta->'clarification'->>'task_id' = ids.task_id::text
               )
              UNION ALL
              SELECT current_run.request, 0 AS lineage, 2 AS source, current_run.id::text AS resource_id,
                     NULL::bigint AS inbox_order, current_run.id AS message_order
              FROM session_runs current_run
              WHERE current_run.id = $1
                AND current_run.kind = 'quick'
                AND current_run.request ? 'attachments'
             ), unique_resources AS (
               SELECT DISTINCT ON (source, resource_id)
                      payload, lineage, source, inbox_order, message_order
               FROM resources
               ORDER BY source, resource_id, lineage
             )
             SELECT payload FROM unique_resources ORDER BY lineage, source, inbox_order, message_order",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?)
    }

}
