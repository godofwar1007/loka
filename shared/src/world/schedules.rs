#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AgentSchedule {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub name: String,
    pub prompt: String,
    pub cron_expression: Option<String>,
    pub run_at: Option<DateTime<Utc>>,
    pub next_run_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    pub enabled: bool,
    #[sqlx(default)]
    pub kind: String,
    #[sqlx(default)]
    pub task_id: Option<Uuid>,
    #[sqlx(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_event: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output_hash: Option<String>,
    #[sqlx(default)]
    pub consecutive_unchanged: i32,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_config: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Value>,
    #[sqlx(default)]
    #[serde(default = "default_notify_mode")]
    pub notify_mode: String,
    #[sqlx(default)]
    #[serde(default)]
    pub notify_recovery: bool,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_minutes: Option<i32>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default = "default_signal_state")]
    pub last_signal_state: String,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_signal_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_signal_summary: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub checks_run: i32,
    #[sqlx(default)]
    #[serde(default)]
    pub wakes_triggered: i32,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<Uuid>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_reason: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_interval_secs: Option<i32>,
    #[sqlx(default)]
    #[serde(default)]
    pub one_shot: bool,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_state: Option<String>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

pub(super) fn default_notify_mode() -> String {
    "on_transition".to_string()
}

pub(super) fn default_signal_state() -> String {
    "ok".to_string()
}

pub const FOLLOW_UP_HOURS_DEFAULT: i64 = 24;

pub const FOLLOW_UP_HOURS_MAX: i64 = 168;

pub const FOLLOW_UP_MIN_MINUTES: i64 = 5;

#[derive(Debug, Clone, FromRow)]
pub struct OwnedSchedule {
    pub agent: String,
    pub agent_slug: String,
    #[sqlx(flatten)]
    pub schedule: AgentSchedule,
}

impl AgentSchedule {
    pub fn is_heartbeat(&self) -> bool {
        self.kind == "heartbeat"
    }

    pub fn is_action(&self) -> bool {
        self.kind == crate::pr_actions::KIND
    }

    pub fn is_script(&self) -> bool {
        self.kind == crate::script_schedules::KIND
    }

    pub fn is_http(&self) -> bool {
        self.kind == crate::conditional_schedules::KIND_HTTP
    }

    pub fn is_tool(&self) -> bool {
        self.kind == crate::conditional_schedules::KIND_TOOL
    }

    pub fn is_conditional(&self) -> bool {
        self.is_script() || self.is_http() || self.is_tool()
    }

    pub fn is_quest_wait(&self) -> bool {
        self.target_session_id.is_some()
    }
}

impl WorldStore {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_agent_schedule(
        &self,
        user_id: Uuid,
        agent_id: Uuid,
        name: &str,
        prompt: &str,
        cron_expression: Option<&str>,
        run_at: Option<DateTime<Utc>>,
        kind: &str,
    ) -> Result<AgentSchedule> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "INSERT INTO schedules (user_id, agent_id, name, prompt, cron_expression, run_at, kind)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (agent_id) WHERE kind = 'heartbeat'
             DO UPDATE SET prompt = EXCLUDED.prompt, cron_expression = EXCLUDED.cron_expression,
                           enabled = true, next_run_at = NULL
             RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind",
        )
        .bind(user_id)
        .bind(agent_id)
        .bind(name)
        .bind(prompt)
        .bind(cron_expression)
        .bind(run_at)
        .bind(kind)
        .fetch_one(&self.pool)
        .await?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_follow_up_schedule(
        &self,
        user_id: Uuid,
        agent_id: Uuid,
        name: &str,
        prompt: &str,
        cron_expression: &str,
        task_id: Option<Uuid>,
        hours: Option<i64>,
    ) -> Result<AgentSchedule> {
        let hours = hours.unwrap_or(FOLLOW_UP_HOURS_DEFAULT).clamp(1, FOLLOW_UP_HOURS_MAX);
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "INSERT INTO schedules (user_id, agent_id, name, prompt, cron_expression, kind, task_id, expires_at)
             VALUES ($1, $2, $3, $4, $5, 'routine', $6, NOW() + make_interval(hours => $7))
             RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at",
        )
        .bind(user_id)
        .bind(agent_id)
        .bind(name)
        .bind(prompt)
        .bind(cron_expression)
        .bind(task_id)
        .bind(hours as i32)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn drop_expired_schedules(&self) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM schedules WHERE expires_at <= NOW() AND target_session_id IS NULL").execute(&self.pool).await?.rows_affected())
    }

    pub async fn update_agent_schedule(
        &self,
        agent_id: Uuid,
        id: Uuid,
        prompt: Option<&str>,
        cron_expression: Option<&str>,
    ) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE schedules SET prompt = COALESCE($3, prompt),
                    cron_expression = CASE WHEN $4::TEXT IS NULL THEN cron_expression ELSE $4 END,
                    run_at = CASE WHEN $4::TEXT IS NULL THEN run_at ELSE NULL END,
                    next_run_at = NULL
             WHERE id = $2 AND agent_id = $1 AND kind NOT IN ('action', 'script') AND target_session_id IS NULL",
        )
        .bind(agent_id)
        .bind(id)
        .bind(prompt)
        .bind(cron_expression)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn fire_schedule(&self, schedule: &AgentSchedule) -> Result<bool> {
        if schedule.is_action() {
            return Ok(self.queue_pr_action(schedule).await?.is_some());
        }
        if schedule.is_script() {
            return Ok(self.queue_script_schedule(schedule).await?.is_some());
        }
        if schedule.is_http() || schedule.is_tool() {
            return Ok(self.queue_conditional_schedule(schedule).await?.is_some());
        }
        if self.tick_pending(schedule.agent_id, schedule.id).await? {
            return Ok(false);
        }
        let mut payload = serde_json::json!({
            "schedule_id": schedule.id,
            "name": schedule.name,
            "prompt": schedule.prompt,
        });
        if schedule.is_heartbeat() {
            payload["heartbeat"] = serde_json::json!(true);
            payload["quiet"] = serde_json::json!(true);
        }
        self.emit(
            NewEvent::new("tick").agent(schedule.agent_id).payload(payload),
            Some((schedule.agent_id, "tick")),
        )
        .await?;
        Ok(true)
    }

    pub async fn tick_pending(&self, agent_id: Uuid, schedule_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM agent_inbox
                            WHERE agent_id = $1 AND kind = 'tick' AND status IN ('pending', 'processing')
                              AND payload->>'schedule_id' = $2::TEXT)",
        )
        .bind(agent_id)
        .bind(schedule_id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn list_agent_schedules(&self, agent_id: Uuid) -> Result<Vec<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules
             WHERE agent_id = $1 AND (expires_at IS NULL OR expires_at > NOW()) ORDER BY created_at",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn schedule_by_id(&self, id: Uuid) -> Result<Option<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules
             WHERE id = $1 AND (expires_at IS NULL OR expires_at > NOW())",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn set_agent_schedule_enabled(&self, agent_id: Uuid, id: Uuid, enabled: bool) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE schedules SET enabled = $3, next_run_at = NULL WHERE id = $2 AND agent_id = $1 AND target_session_id IS NULL",
        )
        .bind(agent_id)
        .bind(id)
        .bind(enabled)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn owner_schedules(&self, owner: Uuid, org: Uuid) -> Result<Vec<OwnedSchedule>> {
        Ok(sqlx::query_as::<_, OwnedSchedule>(
            "SELECT a.name AS agent, a.slug AS agent_slug, s.id, s.agent_id, s.name, s.prompt, s.cron_expression, s.run_at,
                    s.next_run_at, s.enabled, s.kind, s.task_id, s.expires_at, s.action, s.on_event, s.fired, s.outcome, s.run_id,
                    s.script, s.last_output_hash, s.consecutive_unchanged,
                    s.check_config, s.condition, s.notify_mode, s.notify_recovery, s.cooldown_minutes,
                    s.last_checked_at, s.last_signal_state, s.last_signal_at, s.last_signal_summary, s.checks_run, s.wakes_triggered,
                    s.target_session_id, s.wait_reason, s.wait_interval_secs, s.one_shot, s.wait_state, s.created_at
             FROM schedules s JOIN agent_profiles a ON a.id = s.agent_id
             WHERE a.owner_user_id = $1 AND a.org_id = $2 AND (s.expires_at IS NULL OR s.expires_at > NOW())
             ORDER BY a.name, s.created_at",
        )
        .bind(owner)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_agent_schedule(&self, agent_id: Uuid, id: Uuid) -> Result<bool> {
        sqlx::query(
            "WITH cancelled AS (
              UPDATE session_runs SET status = 'cancelled', error = 'The scheduled job was deleted before it ran', finished_at = NOW()
              WHERE status = 'queued' AND kind IN ('action', 'script', 'check')
                AND id = (SELECT run_id FROM schedules WHERE id = $2 AND agent_id = $1 AND kind IN ('action', 'script', 'http', 'tool'))
              RETURNING session_id
             )
             UPDATE agent_sessions SET status = 'archived', updated_at = NOW() WHERE id IN (SELECT session_id FROM cancelled)",
        )
        .bind(agent_id)
        .bind(id)
        .execute(&self.pool)
        .await?;
        let mut tx = self.pool.begin().await?;
        let deleted: Option<(Option<Uuid>, Option<Uuid>, Option<String>)> = sqlx::query_as(
            "DELETE FROM schedules WHERE id = $2 AND agent_id = $1
             RETURNING task_id, target_session_id, wait_reason",
        )
        .bind(agent_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((task_id, Some(target_session), ref wait_reason)) = deleted {
            let event = NewEvent::new("quest.wait_cancelled")
                .agent(agent_id)
                .session(target_session)
                .task(task_id)
                .payload(json!({
                    "schedule_id": id,
                    "task_id": task_id,
                    "session_id": target_session,
                    "reason": wait_reason,
                    "cancelled_reason": "Wait schedule deleted",
                    "quiet": true,
                }));
            emit_in(&mut tx, &event, None).await?;
        }
        tx.commit().await?;
        Ok(deleted.is_some())
    }

    pub async fn next_schedule_at(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
            "SELECT MIN(
               CASE
                 WHEN s.target_session_id IS NOT NULL AND s.expires_at IS NOT NULL
                 THEN LEAST(COALESCE(s.next_run_at, s.expires_at), s.expires_at)
                 ELSE s.next_run_at
               END
             ) FROM schedules s
             JOIN agent_profiles a ON a.id = s.agent_id
             WHERE s.agent_id IS NOT NULL AND s.enabled = true AND a.runner_id IS NULL",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn next_runner_schedule_at(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
            "SELECT MIN(
               CASE
                 WHEN s.target_session_id IS NOT NULL AND s.expires_at IS NOT NULL
                 THEN LEAST(COALESCE(s.next_run_at, s.expires_at), s.expires_at)
                 ELSE s.next_run_at
               END
             ) FROM schedules s
             JOIN agent_profiles a ON a.id = s.agent_id
             JOIN world_runners r ON r.id = a.runner_id
             JOIN users u ON u.id = r.owner_user_id
             WHERE s.agent_id IS NOT NULL AND s.enabled = true AND a.runner_id IS NOT NULL
               AND a.owner_user_id = r.owner_user_id AND r.status NOT IN ('paused', 'revoked')
               AND u.world_role IN ('write', 'admin')",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn schedules_missing_next_run(&self) -> Result<Vec<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, kind, expires_at, target_session_id, wait_interval_secs FROM schedules
             WHERE agent_id IS NOT NULL AND enabled = true AND next_run_at IS NULL
               AND EXISTS (SELECT 1 FROM agent_profiles a WHERE a.id = schedules.agent_id AND a.runner_id IS NULL)",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn runner_schedules_missing_next_run(&self) -> Result<Vec<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT s.id, s.agent_id, s.name, s.prompt, s.cron_expression, s.run_at, s.next_run_at, s.kind, s.expires_at, s.target_session_id, s.wait_interval_secs
             FROM schedules s
             JOIN agent_profiles a ON a.id = s.agent_id
             JOIN world_runners r ON r.id = a.runner_id
             JOIN users u ON u.id = r.owner_user_id
             WHERE s.agent_id IS NOT NULL AND s.enabled = true AND s.next_run_at IS NULL
               AND a.owner_user_id = r.owner_user_id AND r.status NOT IN ('paused', 'revoked')
               AND u.world_role IN ('write', 'admin')",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn set_schedule_next_run(&self, id: Uuid, next: Option<DateTime<Utc>>, disable: bool) -> Result<()> {
        sqlx::query(
            "UPDATE schedules SET next_run_at = $2, enabled = CASE WHEN $3 THEN false ELSE enabled END WHERE id = $1",
        )
        .bind(id)
        .bind(next)
        .bind(disable)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn claim_due_schedules(&self) -> Result<Vec<AgentSchedule>> {
        self.drop_expired_schedules().await?;
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "UPDATE schedules SET next_run_at = NULL
             WHERE id IN (
               SELECT id FROM schedules
               WHERE agent_id IS NOT NULL AND enabled = true AND next_run_at <= NOW()
                 AND (target_session_id IS NULL OR (wait_state = 'waiting' AND expires_at > NOW()
                   AND NOT EXISTS (SELECT 1 FROM session_runs r WHERE r.session_id = schedules.target_session_id AND r.status = 'running')))
                 AND EXISTS (SELECT 1 FROM agent_profiles a WHERE a.id = schedules.agent_id AND a.runner_id IS NULL)
               FOR UPDATE SKIP LOCKED
             )
           RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, kind, task_id, expires_at, action, on_event, fired, script, last_output_hash, consecutive_unchanged, check_config, condition, notify_mode, notify_recovery, cooldown_minutes, last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered, target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn claim_due_runner_schedules(&self) -> Result<Vec<AgentSchedule>> {
        self.drop_expired_schedules().await?;
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "UPDATE schedules SET next_run_at = NULL
             WHERE id IN (
               SELECT s.id FROM schedules s
               JOIN agent_profiles a ON a.id = s.agent_id
               JOIN world_runners r ON r.id = a.runner_id
               JOIN users u ON u.id = r.owner_user_id
               WHERE s.agent_id IS NOT NULL AND s.enabled = true AND s.next_run_at <= NOW()
                 AND (s.target_session_id IS NULL OR (s.wait_state = 'waiting' AND s.expires_at > NOW()
                   AND NOT EXISTS (SELECT 1 FROM session_runs sr WHERE sr.session_id = s.target_session_id AND sr.status = 'running')))
                 AND a.owner_user_id = r.owner_user_id AND r.status NOT IN ('paused', 'revoked')
                 AND u.world_role IN ('write', 'admin')
               FOR UPDATE OF s SKIP LOCKED
             )
           RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, kind, task_id, expires_at, action, on_event, fired, script, last_output_hash, consecutive_unchanged, check_config, condition, notify_mode, notify_recovery, cooldown_minutes, last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered, target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at",
        )
        .fetch_all(&self.pool)
        .await?)
    }

}
