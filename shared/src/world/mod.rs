use std::{collections::{HashMap, HashSet}, error::Error as StdError, fmt};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    git_names::TrackedPr,
    milestones::{pr_observation_order, pr_observation_time, PrObservationOrder},
    run_causes::Required,
};

mod types;
pub(crate) use types::explicit_null;
mod agents;
mod schedules;
mod rules;
mod kit;
mod inbox;
mod sessions;
mod runs;
mod run_recovery;
mod tasks;
mod pr_settlement;
mod clarifications;
mod messages;
mod input_tags;
mod notifications;
mod usage;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
#[path = "tests/heartbeat_and_mask.rs"]
mod heartbeat_and_mask;
#[cfg(test)]
#[path = "tests/bell.rs"]
mod bell_tests;

pub use types::*;
pub use agents::*;
pub(crate) use agents::{clamp_agent_efforts_in, clear_clarification_waiting_in};
pub(crate) use messages::emit_answered_card_settlement_in;
pub(crate) use notifications::emit_notifications_sync_in;
pub use schedules::*;
pub use rules::*;
pub use kit::*;
pub use inbox::*;
pub use sessions::*;
pub use runs::*;
pub use tasks::*;
pub use pr_settlement::*;
pub use clarifications::*;
pub use messages::*;
pub use input_tags::*;
pub use notifications::*;
pub use usage::*;
pub const CHANNEL_EVENTS: &str = "world_events";

pub const CHANNEL_INBOX: &str = "agent_inbox";

pub const CHANNEL_RUNS: &str = "session_runs";

pub const CHANNEL_SCHEDULES: &str = "schedules_changed";

pub(crate) async fn notify_run_channels(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    runner_id: Option<Uuid>,
) -> Result<()> {
    sqlx::query("SELECT pg_notify('session_runs', $1)")
        .bind(run_id.to_string())
        .execute(&mut **tx)
        .await?;
    if let Some(runner_id) = runner_id {
        sqlx::query("SELECT pg_notify('runner_jobs', $1)")
            .bind(runner_id.to_string())
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

const AGENT_COLUMNS: &str = "id, slug, name, avatar_emoji, cli, model, system_prompt_addendum, persona, role, look, gear, status, status_detail, owner_user_id, visibility, paused_reason, archived_at, archive_delete_at, tags, expertise, created_at, revoked_powers, approval_mode, reviewer, daily_budget_usd, daily_token_budget, agent_profiles.org_id, agent_profiles.quest_context, agent_profiles.asking, agent_profiles.crew_variants, agent_profiles.reasoning_effort,
    (EXISTS (SELECT 1 FROM users u WHERE u.main_agent_id = agent_profiles.id) OR EXISTS (SELECT 1 FROM org_members om WHERE om.main_agent_id = agent_profiles.id)) AS is_main,
    agent_profiles.runner_id,
    (SELECT r.name FROM world_runners r WHERE r.id = agent_profiles.runner_id) AS runner_name,
    COALESCE((SELECT jsonb_agg(job ORDER BY started_at) FROM (
      SELECT jsonb_build_object(
          'run_id', jr.id, 'session_id', jr.session_id, 'task_id', jr.task_id, 'kind', jr.kind, 'status', jr.status,
          'title', COALESCE(jt.title, js.title), 'activity', jr.activity,
          'waiting', CASE WHEN jr.status = 'queued' AND (jr.runner_id IS NULL OR EXISTS (SELECT 1 FROM world_runners wr WHERE wr.id = jr.runner_id AND wr.last_seen_at > NOW() - INTERVAL '75 seconds')) THEN jr.waiting_for END,
          'started_at', COALESCE(jr.started_at, jr.created_at)) AS job,
        jr.created_at AS started_at
      FROM session_runs jr
      JOIN agent_sessions js ON js.id = jr.session_id
      LEFT JOIN agent_tasks jt ON jt.id = jr.task_id
      WHERE jr.agent_id = agent_profiles.id
        AND jr.kind IN ('task', 'review', 'followup', 'publish')
        AND jr.status IN ('queued', 'running')
      UNION ALL
      SELECT jsonb_build_object(
          'run_id', ws.id, 'session_id', ws.target_session_id, 'task_id', ws.task_id, 'kind', 'task', 'status', 'running',
          'title', COALESCE(jt.title, js.title),
          'activity', CASE WHEN NULLIF(BTRIM(ws.wait_reason), '') IS NOT NULL THEN 'Waiting: ' || BTRIM(ws.wait_reason) ELSE 'Waiting for condition' END,
          'waiting', NULL,
          'started_at', ws.created_at) AS job,
        ws.created_at AS started_at
      FROM schedules ws
      JOIN agent_sessions js ON js.id = ws.target_session_id
      JOIN agent_tasks jt ON jt.id = ws.task_id
      WHERE ws.agent_id = agent_profiles.id
        AND ws.enabled = TRUE
        AND ws.wait_state = 'waiting'
        AND ws.target_session_id IS NOT NULL
        AND (ws.expires_at IS NULL OR ws.expires_at > NOW())
        AND jt.status NOT IN ('done', 'cancelled')
        AND NOT EXISTS (
          SELECT 1 FROM session_runs jr2
          WHERE jr2.agent_id = agent_profiles.id
            AND jr2.kind IN ('task', 'review', 'followup', 'publish')
            AND jr2.status IN ('queued', 'running')
            AND (jr2.session_id = ws.target_session_id OR jr2.task_id = ws.task_id)
        )
    ) active_jobs), '[]'::jsonb) AS jobs";

#[derive(Clone)]
pub struct WorldStore {
    pool: PgPool,
    default_backend: Option<(String, String)>,
}

const QUIET_WINDOW_MINUTES: i32 = 30;

fn failure_limit(event: &NewEvent) -> Option<i64> {
    let payload = &event.payload;
    match event.event_type.as_str() {
        "agent.status" if payload.get("status").and_then(Value::as_str) == Some("error") => Some(1),
        "run.failed" | "run.timed_out" => Some(3),
        "task.finished" if payload.get("error").is_some_and(|error| !error.is_null()) => Some(3),
        _ => None,
    }
}

async fn over_failure_limit(tx: &mut Transaction<'_, Postgres>, event: &NewEvent) -> Result<bool> {
    let (Some(agent_id), Some(limit)) = (event.agent_id, failure_limit(event)) else {
        return Ok(false);
    };
    let recent = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM world_events
         WHERE agent_id = $1 AND type = $2
           AND created_at > NOW() - make_interval(mins => $3)
           AND COALESCE(payload->>'quiet', '') <> 'true'
           AND (type <> 'agent.status' OR payload->>'status' = 'error')
           AND (type <> 'task.finished' OR COALESCE(jsonb_typeof(payload->'error'), 'null') <> 'null')",
    )
    .bind(agent_id)
    .bind(&event.event_type)
    .bind(QUIET_WINDOW_MINUTES)
    .fetch_one(&mut **tx)
    .await?;
    Ok(recent >= limit)
}

pub async fn emit_in(
    tx: &mut Transaction<'_, Postgres>,
    event: &NewEvent,
    wake: Option<(Uuid, &str)>,
) -> Result<i64> {
    let quiet = over_failure_limit(tx, event).await?;
    let mut payload = event.payload.clone();
    if let (true, Some(fields)) = (quiet, payload.as_object_mut()) {
        fields.insert("quiet".into(), Value::Bool(true));
    }
    let wake = if quiet { None } else { wake };
    let seq = sqlx::query_scalar::<_, i64>(
        "INSERT INTO world_events (type, agent_id, session_id, run_id, task_id, actor_user_id, payload)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING seq",
    )
    .bind(&event.event_type)
    .bind(event.agent_id)
    .bind(event.session_id)
    .bind(event.run_id)
    .bind(event.task_id)
    .bind(event.actor_user_id)
    .bind(&payload)
    .fetch_one(&mut **tx)
    .await?;
    if let Some((agent_id, kind)) = wake {
        sqlx::query("INSERT INTO agent_inbox (agent_id, kind, event_seq, payload) VALUES ($1, $2, $3, $4)")
            .bind(agent_id)
            .bind(kind)
            .bind(seq)
            .bind(&payload)
            .execute(&mut **tx)
            .await?;
    }
    Ok(seq)
}

impl WorldStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool, default_backend: None }
    }

    pub fn with_default_backend(mut self, cli: impl Into<String>, model: impl Into<String>) -> Self {
        let cli = cli.into();
        let model = model.into();
        if !cli.trim().is_empty() {
            self.default_backend = Some((cli, model));
        }
        self
    }

    pub fn default_backend(&self) -> Option<(&str, &str)> {
        self.default_backend.as_ref().map(|(cli, model)| (cli.as_str(), model.as_str()))
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn emit(&self, event: NewEvent, wake: Option<(Uuid, &str)>) -> Result<i64> {
        let mut tx = self.pool.begin().await?;
        let seq = emit_in(&mut tx, &event, wake).await?;
        tx.commit().await?;
        Ok(seq)
    }

}
