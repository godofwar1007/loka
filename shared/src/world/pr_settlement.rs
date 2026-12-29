#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone)]
pub struct ClosedPullRequest<'a> {
    pub url: &'a str,
    pub repo: &'a str,
    pub branch: &'a str,
    pub number: i32,
    pub merged: bool,
    pub closed_at: Option<DateTime<Utc>>,
}

pub(super) struct PullRequestResult<'a> {
    url: &'a str,
    merged: bool,
    observed_at: Option<DateTime<Utc>>,
    order: PullRequestOrder,
    work_result: bool,
}

#[derive(Clone, Copy)]
pub(super) enum PullRequestOrder {
    Legacy,
    Ordered,
    Runner,
}

pub(super) struct WebhookPullRequest<'a> {
    repo: &'a str,
    branch: &'a str,
    number: i32,
}

impl WorldStore {
    pub async fn settle_pr(&self, task_id: Uuid, expected_pr_url: &str, merged: bool) -> Result<bool> {
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged, observed_at: None, order: PullRequestOrder::Legacy, work_result: false },
            None,
            false,
            None,
            None,
        )
        .await
    }

    pub async fn settle_pr_observed(
        &self,
        task_id: Uuid,
        expected_pr_url: &str,
        merged: bool,
        observed_at: DateTime<Utc>,
    ) -> Result<bool> {
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged, observed_at: Some(observed_at), order: PullRequestOrder::Ordered, work_result: false },
            None,
            false,
            None,
            None,
        )
        .await
    }

    pub async fn settle_pr_from_webhook(
        &self,
        task_id: Uuid,
        pr: ClosedPullRequest<'_>,
    ) -> Result<bool> {
        let Some(identity) = TrackedPr::parse(pr.url) else {
            return Ok(false);
        };
        if pr.branch.is_empty() || !identity.repo().eq_ignore_ascii_case(pr.repo) || identity.number() != pr.number {
            return Ok(false);
        }
        let result = PullRequestResult { url: pr.url, merged: pr.merged, observed_at: pr.closed_at, order: PullRequestOrder::Ordered, work_result: false };
        let webhook = WebhookPullRequest { repo: pr.repo, branch: pr.branch, number: pr.number };
        self.settle_pr_inner(task_id, result, None, false, Some(webhook), None).await
    }

    pub async fn task_failure_is_stale(&self, task_id: Uuid, run_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            &format!("SELECT CASE
                 WHEN t.status IN ('cancelled', 'todo') OR {SUPERSEDED_RUN} THEN TRUE
                 WHEN t.status <> 'done' THEN FALSE
                 ELSE EXISTS (
                   SELECT 1 FROM session_runs r
                   JOIN world_events e ON e.task_id = t.id AND e.created_at >= r.created_at
                   WHERE r.id = $2 AND (
                     e.type = 'task.merged' AND e.payload->>'pr_url' = t.pr_url
                     OR e.type = 'task.finished' AND e.payload->>'status' = 'done'
                     OR e.type = 'task.changed' AND e.payload->>'status' = 'done'
                       AND e.payload->>'changed' IN ('status', 'created')
                   )
                 )
               END
             FROM agent_tasks t WHERE t.id = $1"),
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(false))
    }

    pub async fn settle_pr_from_runner(&self, task_id: Uuid, expected_pr_url: &str, merged: bool, runner_id: Uuid) -> Result<bool> {
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged, observed_at: None, order: PullRequestOrder::Legacy, work_result: false },
            Some(runner_id),
            false,
            None,
            None,
        )
        .await
    }

    pub async fn settle_pr_from_runner_observed(
        &self,
        task_id: Uuid,
        expected_pr_url: &str,
        merged: bool,
        runner_id: Uuid,
        observed_at: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged, observed_at, order: PullRequestOrder::Runner, work_result: false },
            Some(runner_id),
            false,
            None,
            None,
        )
        .await
    }

    pub async fn settle_published_pr(
        &self,
        task_id: Uuid,
        expected_pr_url: &str,
        merged: bool,
        observed_at: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        let order = if observed_at.is_some() { PullRequestOrder::Ordered } else { PullRequestOrder::Legacy };
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged, observed_at, order, work_result: true },
            None,
            false,
            None,
            None,
        )
        .await
    }

    pub async fn settle_merged_followup(
        &self,
        task_id: Uuid,
        session_id: Uuid,
        expected_pr_url: &str,
    ) -> Result<bool> {
        self.settle_pr_inner(
            task_id,
            PullRequestResult { url: expected_pr_url, merged: true, observed_at: None, order: PullRequestOrder::Legacy, work_result: true },
            None,
            false,
            None,
            Some(session_id),
        )
        .await
    }

    async fn settle_pr_inner(
        &self,
        task_id: Uuid,
        result: PullRequestResult<'_>,
        runner_id: Option<Uuid>,
        require_recorded_merge: bool,
        webhook: Option<WebhookPullRequest<'_>>,
        followup_session: Option<Uuid>,
    ) -> Result<bool> {
        let expected_pr_url = result.url;
        let merged = result.merged;
        let Some(result_pr) = TrackedPr::parse(expected_pr_url) else {
            return Ok(false);
        };
        let mut tx = self.pool.begin().await?;
        let task = sqlx::query_as::<_, (String, String, Option<Uuid>, Option<String>, Option<String>)>(
            "SELECT t.title, t.status, t.assigned_agent_id, t.pr_url, t.merged_pr_url
             FROM agent_tasks t
             WHERE t.id = $1 AND ($2::uuid IS NULL OR EXISTS (
               SELECT 1 FROM world_runners w
               JOIN agent_profiles a ON a.id = t.assigned_agent_id
               WHERE w.id = $2 AND w.status = 'online' AND a.owner_user_id = w.owner_user_id
                 AND a.runner_id = w.id AND a.paused_reason IS NULL
             )) AND ($3::text IS NULL
               OR t.pr_url IS NOT NULL AND lower(t.pr_url) = lower($5)
               OR t.pr_url IS NULL AND t.branch = $4
                 AND lower(regexp_replace(regexp_replace(COALESCE(t.repo, ''), '^https?://github\\.com/', ''), '\\.git$', '')) = lower($3))
             FOR UPDATE OF t",
        )
        .bind(task_id)
        .bind(runner_id)
        .bind(webhook.as_ref().map(|pr| pr.repo))
        .bind(webhook.as_ref().map(|pr| pr.branch))
        .bind(webhook.as_ref().map(|_| expected_pr_url))
        .fetch_optional(&mut *tx)
        .await?;
        let Some((title, status, agent_id, pr_url, merged_pr_url)) = task else {
            return Ok(false);
        };
        if matches!(status.as_str(), "cancelled" | "todo") || (result.work_result && quest_held_in(&mut tx, task_id).await?) {
            return Ok(false);
        }
        if let Some(session_id) = followup_session {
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
        }
        if let Some(pr) = webhook.as_ref() {
            if pr_url
                .as_deref()
                .is_some_and(|url| TrackedPr::parse(url).is_none_or(|tracked| !tracked.same_identity(result_pr)))
            {
                return Ok(false);
            }
            sqlx::query(
                "UPDATE agent_tasks SET pr_url = COALESCE(pr_url, $2), pr_number = $3
                 WHERE id = $1 AND (pr_url IS NULL OR pr_number IS DISTINCT FROM $3)",
            )
            .bind(task_id)
            .bind(expected_pr_url)
            .bind(pr.number)
            .execute(&mut *tx)
            .await?;
        } else if !pr_url.as_deref().and_then(TrackedPr::parse).is_some_and(|tracked| tracked.same_identity(result_pr)) {
            return Ok(false);
        }
        let expected_pr_url = pr_url.as_deref().unwrap_or(expected_pr_url);
        let tracked_pr = TrackedPr::parse(expected_pr_url).expect("validated pull request");
        let mut observed_at = result.observed_at;
        let runner_result = matches!(result.order, PullRequestOrder::Runner);
        if !merged {
            let ordering = sqlx::query_as::<_, (Value, String, Option<String>, Option<DateTime<Utc>>)>(
                "SELECT data, status, detail,
                        CASE WHEN jsonb_typeof(data->'runner_pr_claimed_at') = 'number'
                     THEN to_timestamp((data->>'runner_pr_claimed_at')::double precision) END
                 FROM task_milestones WHERE task_id = $1 AND kind = 'merge' FOR UPDATE",
            )
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or((Value::Object(Default::default()), String::new(), None, None));
            if runner_result {
                let claim_matches_pr = ordering
                    .0
                    .get("runner_pr_claimed_url")
                    .and_then(Value::as_str)
                    .is_none_or(|url| TrackedPr::parse(url).is_some_and(|claimed| claimed.same_identity(tracked_pr)));
                let matches_claim = match (observed_at.as_ref(), ordering.3.as_ref()) {
                    (Some(observed), Some(claimed))
                        if observed
                            .signed_duration_since(claimed)
                            .num_microseconds()
                            .is_some_and(|difference| difference.abs() <= 1) =>
                    {
                        true
                    }
                    (None, Some(_)) => true,
                    _ => false,
                };
                if !claim_matches_pr || !matches_claim {
                    return Ok(false);
                }
                observed_at = ordering.3;
            }
            if let Some(observed_at) = observed_at {
                match pr_observation_order(&ordering.0, tracked_pr, observed_at) {
                    PrObservationOrder::Older => return Ok(false),
                    PrObservationOrder::Same => {
                        let closed_pr_matches = ordering
                            .0
                            .get("closed_pr_url")
                            .and_then(Value::as_str)
                            .and_then(TrackedPr::parse)
                            .is_some_and(|closed| closed.same_identity(tracked_pr));
                        let closed_at_matches = ordering.0.get("closed_at").and_then(Value::as_f64).is_some_and(|closed_at| {
                            (closed_at - observed_at.timestamp_micros() as f64 / 1_000_000.0).abs() <= 0.000001
                        });
                        if !(status == "failed"
                            && ordering.1 == "failed"
                            && ordering.2.as_deref() == Some("Closed without merging")
                            && closed_pr_matches
                            && closed_at_matches)
                        {
                            return Ok(false);
                        }
                    }
                    PrObservationOrder::Newer => {}
                }
            } else if pr_observation_time(&ordering.0, tracked_pr).is_some() {
                return Ok(false);
            }
        }
        let recorded_merge = merged_pr_url
            .as_deref()
            .and_then(TrackedPr::parse)
            .is_some_and(|recorded| recorded.same_identity(tracked_pr));
        if require_recorded_merge && !recorded_merge {
            return Ok(false);
        }
        if !merged && (status == "done" || recorded_merge) {
            return Ok(false);
        }
        sqlx::query(
            "SELECT p.id FROM agent_tasks c JOIN agent_tasks p ON p.id = c.parent_task_id
             WHERE c.id = $1 FOR NO KEY UPDATE OF p",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;
        let mut close_transition = false;
        if merged {
            sqlx::query(
                "UPDATE agent_tasks SET status = 'done', error_message = NULL, merged_pr_url = $2
                 WHERE id = $1 AND (status <> 'done' OR error_message IS NOT NULL OR merged_pr_url IS DISTINCT FROM $2)",
            )
                .bind(task_id)
                .bind(expected_pr_url)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE task_milestones
                 SET status = CASE WHEN kind = 'merge' THEN 'done' ELSE 'skipped' END,
                     detail = CASE WHEN kind = 'merge' THEN 'Merged' ELSE detail END,
                     done_at = CASE WHEN kind = 'merge' THEN COALESCE(done_at, NOW()) ELSE NULL END,
                     next_check_at = NULL, updated_at = NOW()
                 WHERE task_id = $1
                   AND ((kind = 'merge' AND status <> 'done') OR (kind = 'work' AND status IN ('pending', 'active')))",
            )
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
            if let Some(session_id) = followup_session {
                sqlx::query(
                    "UPDATE session_runs
                     SET status = 'cancelled', error = 'The pull request was already merged.', finished_at = NOW()
                     WHERE session_id = $1 AND kind = 'followup' AND status = 'queued'",
                )
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "UPDATE agent_sessions SET status = 'completed', updated_at = NOW()
                     WHERE id = $1 AND status <> 'archived'",
                )
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
            }
        } else {
            close_transition = sqlx::query("UPDATE agent_tasks SET status = 'failed', error_message = $2 WHERE id = $1 AND (status <> 'failed' OR error_message IS DISTINCT FROM $2)")
                .bind(task_id)
                .bind(PR_CLOSED_ERROR)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
            close_transition |= sqlx::query(
                "UPDATE task_milestones
                 SET status = 'failed', detail = 'Closed without merging',
                     data = jsonb_set(data, '{closed_pr_url}', to_jsonb($2::text))
                       || CASE WHEN $3::timestamptz IS NULL THEN '{}'::jsonb
                         ELSE jsonb_build_object(
                           'closed_at', EXTRACT(EPOCH FROM $3::timestamptz),
                           'recheck_after', EXTRACT(EPOCH FROM $3::timestamptz),
                           'recheck_pr_url', $2::text
                         ) END,
                     done_at = NOW(), next_check_at = NULL, updated_at = NOW()
                 WHERE task_id = $1 AND kind = 'merge'
                   AND (status IN ('pending', 'active')
                     OR status = 'skipped' AND detail = 'No pull request was opened')",
            )
            .bind(task_id)
            .bind(expected_pr_url)
            .bind(observed_at)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                > 0;
            sqlx::query(
                "UPDATE task_milestones
                 SET data = jsonb_set(data, '{closed_pr_url}', to_jsonb($2::text))
                       || jsonb_build_object(
                         'closed_at', EXTRACT(EPOCH FROM $3::timestamptz),
                         'recheck_after', EXTRACT(EPOCH FROM $3::timestamptz),
                         'recheck_pr_url', $2::text
                       ),
                     updated_at = NOW()
                 WHERE task_id = $1 AND kind = 'merge' AND status = 'failed' AND detail = 'Closed without merging'
                   AND $3::timestamptz IS NOT NULL
                   AND COALESCE((data->>'closed_at')::double precision, '-Infinity'::double precision)
                     < EXTRACT(EPOCH FROM $3::timestamptz)",
            )
            .bind(task_id)
            .bind(expected_pr_url)
            .bind(observed_at)
            .execute(&mut *tx)
            .await?;
        }
        let clarification_agents = settle_task_closure(
            &mut tx,
            task_id,
            None,
            if merged { "Quest merged" } else { "Quest failed" },
        )
        .await?;
        let event_type = if merged { "task.merged" } else { "task.pr_closed" };
        let announced = if recorded_merge {
            true
        } else if !merged && close_transition {
            false
        } else {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM world_events WHERE task_id = $1 AND type = $2 AND payload->>'pr_url' = $3)",
            )
            .bind(task_id)
            .bind(event_type)
            .bind(expected_pr_url)
            .fetch_one(&mut *tx)
            .await?
        };
        if let Some(agent_id) = agent_id.filter(|_| !announced) {
            let status = if merged { "done" } else { "failed" };
            let error = (!merged).then_some(PR_CLOSED_ERROR);
            let session_id = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM agent_sessions WHERE task_id = $1 AND role = 'task' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?;
            let main_session_id = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM agent_sessions WHERE agent_id = $1 AND role = 'main' AND status = 'active'",
            )
            .bind(agent_id)
            .fetch_optional(&mut *tx)
            .await?;
            self.upsert_quest_card_in(
                &mut tx,
                QuestCardPatch {
                    agent_id,
                    task_id,
                    main_session_id,
                    body: if merged { "The pull request was merged." } else { "The pull request was closed without merging." },
                    meta: json!({
                        "kind": "quest",
                        "title": title,
                        "status": status,
                        "pr_url": expected_pr_url,
                        "error": error,
                        "task_id": task_id,
                        "session_id": session_id,
                        "merged": merged,
                    }),
                    record_history: true,
                },
            )
            .await?;
            let event = NewEvent::new(event_type)
                .agent(agent_id)
                .task(Some(task_id))
                .payload(json!({ "task_id": task_id, "title": title, "pr_url": expected_pr_url, "status": status }));
            emit_in(
                &mut tx,
                &event,
                Some((agent_id, event_type)),
            )
            .await?;
        }
        tx.commit().await?;
        let _ = self.clear_clarification_waiting(&clarification_agents).await;
        Ok(true)
    }

    pub async fn settle_merged_quests(&self) -> Result<Vec<Uuid>> {
        let candidates = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT t.id, t.pr_url FROM agent_tasks t
             WHERE t.pr_url IS NOT NULL AND t.status <> 'cancelled'
               AND t.merged_pr_url = t.pr_url
               AND (t.status <> 'done' OR t.error_message IS NOT NULL OR EXISTS (
                 SELECT 1 FROM task_milestones m WHERE m.task_id = t.id AND m.status IN ('pending', 'active')
               ))
               AND NOT EXISTS (
                 SELECT 1 FROM session_runs o
                 WHERE o.kind IN ('task', 'followup', 'review', 'publish') AND o.status IN ('queued', 'running')
                   AND (o.task_id = t.id OR o.session_id IN (SELECT id FROM agent_sessions WHERE task_id = t.id))
               )",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut settled = Vec::with_capacity(candidates.len());
        for (task_id, pr_url) in candidates {
            if self
                .settle_pr_inner(
                    task_id,
                    PullRequestResult { url: &pr_url, merged: true, observed_at: None, order: PullRequestOrder::Legacy, work_result: false },
                    None,
                    true,
                    None,
                    None,
                )
                .await?
            {
                settled.push(task_id);
            }
        }
        Ok(settled)
    }

    pub async fn settle_cancelled_reviews(&self) -> Result<Vec<Uuid>> {
        let stuck = sqlx::query_as::<_, (Uuid, Uuid, Uuid, Uuid, Uuid, Option<String>)>(
            "SELECT DISTINCT ON (t.id) t.id, r.agent_id, r.id, s.id, p.id, r.error
             FROM session_runs r
             JOIN agent_sessions s ON s.id = r.session_id AND s.role = 'review'
             JOIN agent_sessions p ON p.id = s.parent_session_id AND p.status <> 'archived'
             JOIN agent_tasks t ON t.id = p.task_id AND t.status = 'in_progress'
             WHERE r.kind = 'review' AND r.status = 'cancelled'
               AND s.asked_by->>'manual' IS DISTINCT FROM 'true'
               AND s.asked_by->'compare' IS NULL
               AND (t.merged_pr_url IS NULL OR t.merged_pr_url IS DISTINCT FROM t.pr_url)
               AND NOT EXISTS (
                 SELECT 1 FROM session_runs o
                 WHERE o.kind IN ('task', 'followup', 'review', 'publish')
                   AND (o.task_id = t.id OR o.session_id IN (SELECT id FROM agent_sessions WHERE task_id = t.id))
                   AND (o.status IN ('queued', 'running') OR o.created_at > r.created_at)
               )
             ORDER BY t.id, r.created_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut settled = Vec::with_capacity(stuck.len());
        for (task_id, agent_id, run_id, session_id, task_session_id, error) in stuck {
            let mut tx = self.pool.begin().await?;
            let moved = sqlx::query("UPDATE agent_tasks SET status = 'review' WHERE id = $1 AND status = 'in_progress'")
                .bind(task_id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
            if !moved {
                continue;
            }
            let summary = error.unwrap_or_else(|| "The review run was cancelled".to_string());
            emit_in(
                &mut tx,
                &NewEvent::new("review.finished")
                    .agent(agent_id)
                    .session(session_id)
                    .run(run_id)
                    .task(Some(task_id))
                    .payload(serde_json::json!({
                        "task_id": task_id,
                        "task_session_id": task_session_id,
                        "cancelled": true,
                        "review": { "verdict": "review cancelled", "summary": summary },
                    })),
                Some((agent_id, "review.finished")),
            )
            .await?;
            tx.commit().await?;
            settled.push(task_id);
        }
        Ok(settled)
    }

    pub async fn quest_merged_pr(&self, task_id: Uuid) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            "SELECT t.pr_url FROM agent_tasks t
             WHERE t.id = $1 AND t.pr_url IS NOT NULL AND t.status <> 'cancelled'
               AND t.merged_pr_url = t.pr_url",
        )
        .bind(task_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn settle_cancelled_work(&self) -> Result<Vec<Uuid>> {
        let stuck = sqlx::query_as::<_, (Uuid, Uuid, Uuid, Uuid, String, bool, Option<String>)>(
            "SELECT t.id, r.agent_id, r.id, r.session_id, r.kind, r.started_at IS NOT NULL, r.error
             FROM (
               SELECT t.id, t.assigned_agent_id, newest.id AS run_id
               FROM agent_tasks t
               CROSS JOIN LATERAL (
                 SELECT work.id FROM (
                   (SELECT r.id, r.created_at FROM session_runs r
                    WHERE r.task_id = t.id AND r.kind IN ('task', 'followup', 'review', 'publish')
                    ORDER BY r.created_at DESC LIMIT 1)
                   UNION ALL
                   (SELECT r.id, r.created_at FROM agent_sessions qs
                    JOIN session_runs r ON r.session_id = qs.id
                    WHERE qs.task_id = t.id AND r.kind IN ('task', 'followup', 'review', 'publish')
                    ORDER BY r.created_at DESC LIMIT 1)
                 ) work
                 ORDER BY work.created_at DESC LIMIT 1
               ) newest
               WHERE t.status = 'in_progress'
             ) t
             JOIN session_runs r ON r.id = t.run_id AND r.status = 'cancelled' AND r.agent_id = t.assigned_agent_id AND r.carries_on IS NULL
             JOIN agent_sessions s ON s.id = r.session_id AND s.status <> 'archived'
             WHERE NOT (r.kind = 'review' AND s.asked_by->'compare' IS NULL)
               AND NOT EXISTS (
                 SELECT 1 FROM session_runs carrying
                 WHERE carrying.carries_on IS NOT NULL
                   AND (carrying.task_id = t.id OR carrying.session_id IN (SELECT id FROM agent_sessions WHERE task_id = t.id))
               )
               AND NOT EXISTS (
                 SELECT 1 FROM session_runs o
                 WHERE o.kind IN ('task', 'followup', 'review', 'publish') AND o.status IN ('queued', 'running')
                   AND (o.task_id = t.id OR o.session_id IN (SELECT id FROM agent_sessions WHERE task_id = t.id))
               )",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut settled = Vec::with_capacity(stuck.len());
        for (task_id, agent_id, run_id, session_id, kind, started, why) in stuck {
            let mut tx = self.pool.begin().await?;
            let locked = sqlx::query_scalar::<_, Uuid>("SELECT id FROM agent_tasks WHERE id = $1 AND status = 'in_progress' FOR UPDATE")
                .bind(task_id)
                .fetch_optional(&mut *tx)
                .await?;
            if locked.is_none() {
                continue;
            }
            let superseded = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (
                   SELECT 1 FROM session_runs o, session_runs r
                   WHERE r.id = $2 AND o.kind IN ('task', 'followup', 'review', 'publish')
                     AND (o.task_id = $1 OR o.session_id IN (SELECT id FROM agent_sessions WHERE task_id = $1))
                     AND (o.status IN ('queued', 'running') OR o.created_at > r.created_at)
                 ) OR EXISTS (
                   SELECT 1 FROM session_runs carrying
                   WHERE carrying.carries_on IS NOT NULL
                     AND (carrying.task_id = $1 OR carrying.session_id IN (SELECT id FROM agent_sessions WHERE task_id = $1))
                 )",
            )
            .bind(task_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await?;
            if superseded {
                continue;
            }
            let reason = match why.as_deref().map(str::trim).filter(|why| !why.is_empty()) {
                Some(why) => format!("It was cancelled: {why}"),
                None => "It was cancelled before it finished".to_string(),
            };
            let error = format!("The {kind} run was cancelled, so the quest stopped. {reason}");
            sqlx::query("UPDATE agent_tasks SET status = 'failed', error_message = $2 WHERE id = $1")
                .bind(task_id)
                .bind(&error)
                .execute(&mut *tx)
                .await?;
            let clarification_agents = settle_task_closure(&mut tx, task_id, None, "Quest failed").await?;
            sqlx::query("UPDATE session_runs SET cause = COALESCE(cause, 'cancelled') WHERE id = $1")
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
            let mut payload = crate::cli_errors::failure_payload(Some(task_id), &error, session_id, &kind);
            if let Some(fields) = payload.as_object_mut() {
                fields.insert("cause".into(), json!("cancelled"));
                fields.insert("stage".into(), json!(if started { "run" } else { "queue" }));
                fields.insert("reason".into(), json!(reason));
            }
            emit_in(
                &mut tx,
                &NewEvent::new("run.failed").agent(agent_id).session(session_id).run(run_id).task(Some(task_id)).payload(payload),
                Some((agent_id, "run.failed")),
            )
            .await?;
            tx.commit().await?;
            let _ = self.clear_clarification_waiting(&clarification_agents).await;
            settled.push(task_id);
        }
        Ok(settled)
    }

}
