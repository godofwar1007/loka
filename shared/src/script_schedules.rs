use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::world::{AgentSchedule, InboxItem, NewEvent, WorldStore};

pub const KIND: &str = "script";
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
pub const MIN_TIMEOUT_SECS: u64 = 5;
pub const MAX_TIMEOUT_SECS: u64 = 300;
pub const MAX_OUTPUT_BYTES: usize = 8192;
pub const MAX_COMMAND_CHARS: usize = 2000;
pub const PROMOTION_THRESHOLD: i32 = 3;
pub const SHARED_DEVICE: &str = "Script schedules only run on your own device, not a shared one.";

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptSpec {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl ScriptSpec {
    pub fn validated(command: &str, cwd: Option<&str>, timeout_secs: Option<u64>, label: Option<&str>) -> Result<Self> {
        let command = command.trim();
        if command.is_empty() {
            bail!("script schedule requires a non-empty command");
        }
        if command.chars().count() > MAX_COMMAND_CHARS {
            bail!("script command must be at most {MAX_COMMAND_CHARS} characters");
        }
        if command.contains('\0') {
            bail!("script command cannot contain NUL bytes");
        }
        let timeout_secs = match timeout_secs {
            None => DEFAULT_TIMEOUT_SECS,
            Some(secs) if (MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&secs) => secs,
            Some(_) => bail!("timeout_secs must be between {MIN_TIMEOUT_SECS} and {MAX_TIMEOUT_SECS}"),
        };
        let cwd = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(path) if path.contains('\0') || path.contains('\n') || path.contains('\r') => {
                bail!("script cwd must be a single valid path")
            }
            Some(path) if path.len() > 512 => bail!("script cwd is too long"),
            Some(path) => Some(path.to_string()),
        };
        let label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        Ok(Self {
            command: command.to_string(),
            cwd,
            timeout_secs,
            label,
        })
    }

    pub fn display_label(&self) -> String {
        if let Some(label) = self.label.as_deref().filter(|l| !l.is_empty()) {
            return label.to_string();
        }
        let first = self.command.lines().next().unwrap_or(&self.command).trim();
        let short: String = first.chars().take(60).collect();
        if first.chars().count() > 60 {
            format!("{short}...")
        } else {
            short
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptJob {
    pub schedule_id: Uuid,
    pub spec: ScriptSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptResult {
    pub exit_code: i32,
    pub output: String,
    pub output_hash: String,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub terminal: bool,
}

impl ScriptResult {
    pub fn failed(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            exit_code: -1,
            output: String::new(),
            output_hash: output_hash(""),
            timed_out: false,
            truncated: false,
            error: Some(message),
            terminal: false,
        }
    }

    pub fn terminal_failure(message: impl Into<String>) -> Self {
        let mut res = Self::failed(message);
        res.terminal = true;
        res
    }

    pub fn from_output(raw: &str) -> Option<Self> {
        serde_json::from_str(raw).ok()
    }
}

pub fn resolve_script_cwd(requested: Option<&str>, session_working_dir: Option<&str>) -> Result<Option<String>> {
    let session_dir = session_working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(session_dir.map(String::from));
    };
    let path = std::path::Path::new(raw);
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        bail!("working_dir must stay inside the workspace");
    }
    if path.is_absolute() {
        return Ok(Some(raw.to_string()));
    }
    if path.has_root() || path.components().any(|c| matches!(c, std::path::Component::Prefix(_))) {
        bail!("working_dir must stay inside the workspace");
    }
    let cleaned: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if cleaned.is_empty() {
        return Ok(session_dir.map(String::from));
    }
    let normalized = cleaned.join("/");
    if normalized.starts_with("tasks/") || normalized.starts_with("agents/") {
        return Ok(Some(normalized));
    }
    match session_dir {
        Some(base) => {
            let base = base.trim_end_matches('/');
            if normalized == base || normalized.starts_with(&format!("{base}/")) {
                return Ok(Some(normalized));
            }
            if cleaned.len() == 1
                && std::path::Path::new(base).file_name().and_then(|n| n.to_str()) == Some(cleaned[0].as_str())
            {
                return Ok(Some(base.to_string()));
            }
            Ok(Some(format!("{base}/{normalized}")))
        }
        None => Ok(Some(normalized)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptDecision {
    Baseline,
    Unchanged,
    Changed,
    Failed,
}

impl ScriptDecision {
    pub fn wakes_agent(self) -> bool {
        matches!(self, ScriptDecision::Changed | ScriptDecision::Failed)
    }

    pub fn event(self) -> &'static str {
        match self {
            ScriptDecision::Baseline => "script.checked",
            ScriptDecision::Unchanged => "script.unchanged",
            ScriptDecision::Changed => "script.changed",
            ScriptDecision::Failed => "script.failed",
        }
    }
}

pub fn output_hash(output: &str) -> String {
    let normalized = output.replace("\r\n", "\n");
    let trimmed = normalized.trim_end();
    let sum = ring::digest::digest(&ring::digest::SHA256, trimmed.as_bytes());
    sum.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn decide(previous_hash: Option<&str>, result: &ScriptResult) -> ScriptDecision {
    if result.timed_out || result.error.is_some() || result.exit_code != 0 {
        return ScriptDecision::Failed;
    }
    match previous_hash {
        None => ScriptDecision::Baseline,
        Some(prev) if prev == result.output_hash => ScriptDecision::Unchanged,
        Some(_) => ScriptDecision::Changed,
    }
}

pub fn script_job(schedule: &AgentSchedule) -> Result<ScriptJob> {
    let raw = schedule.script.clone().ok_or_else(|| anyhow::anyhow!("the schedule holds no script"))?;
    let spec: ScriptSpec = serde_json::from_value(raw)?;
    Ok(ScriptJob {
        schedule_id: schedule.id,
        spec,
        previous_hash: schedule.last_output_hash.clone(),
    })
}

impl WorldStore {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_script_schedule(
        &self,
        user_id: Uuid,
        agent_id: Uuid,
        name: &str,
        prompt: &str,
        cron_expression: Option<&str>,
        run_at: Option<DateTime<Utc>>,
        spec: &ScriptSpec,
    ) -> Result<AgentSchedule> {
        if cron_expression.is_none() && run_at.is_none() {
            bail!("script schedule needs cron_expression or run_at");
        }
        let spec_json = serde_json::to_value(spec)?;
        let prompt = if prompt.trim().is_empty() {
            format!("Script \"{}\" changed or failed.", name.trim())
        } else {
            prompt.trim().to_string()
        };
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "INSERT INTO schedules (user_id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, script)
             VALUES ($1, $2, $3, $4, $5, $6, $6, TRUE, 'script', $7)
             RETURNING id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                       action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged",
        )
        .bind(user_id)
        .bind(agent_id)
        .bind(name.trim())
        .bind(&prompt)
        .bind(cron_expression)
        .bind(run_at)
        .bind(spec_json)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn queue_script_schedule(&self, schedule: &AgentSchedule) -> Result<Option<Uuid>> {
        let mut tx = self.pool().begin().await?;
        let row = sqlx::query_as::<_, (Uuid, Value, Option<Uuid>)>(
            "SELECT agent_id, script, task_id FROM schedules
             WHERE id = $1 AND kind = 'script' AND enabled = TRUE AND run_id IS NULL AND script IS NOT NULL
               AND (target_session_id IS NULL OR (wait_state = 'waiting' AND (expires_at IS NULL OR expires_at > NOW())))
             FOR UPDATE",
        )
        .bind(schedule.id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((agent_id, raw_script, task_id)) = row else {
            return Ok(None);
        };
        let spec: ScriptSpec = serde_json::from_value(raw_script)?;
        let session_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, status, working_dir)
             VALUES ($1, 'script', 'script', 'script', 'active', 'agents/' || $1::text)
             RETURNING id",
        )
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
        let label = spec.display_label();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, activity)
             VALUES ($1, $2, $3, 'script', 'queued', $4, $5, $6)
             RETURNING id",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(task_id)
        .bind(&spec.command)
        .bind(spec.timeout_secs as i32)
        .bind(format!("Running script: {label}"))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE schedules SET run_id = $2 WHERE id = $1")
            .bind(schedule.id)
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(run_id))
    }

    pub async fn script_schedule_of_run(&self, run_id: Uuid) -> Result<Option<AgentSchedule>> {
        Ok(sqlx::query_as::<_, AgentSchedule>(
            "SELECT id, agent_id, name, prompt, cron_expression, run_at, next_run_at, enabled, kind, task_id, expires_at,
                    action, on_event, fired, outcome, run_id, script, last_output_hash, consecutive_unchanged,
                    check_config, condition, notify_mode, notify_recovery, cooldown_minutes,
                    last_checked_at, last_signal_state, last_signal_at, last_signal_summary, checks_run, wakes_triggered,
                    target_session_id, wait_reason, wait_interval_secs, one_shot, wait_state, created_at
             FROM schedules WHERE run_id = $1 AND kind = 'script'",
        )
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn settle_script_schedule(&self, run_id: Uuid, result: &ScriptResult) -> Result<Option<(ScriptSpec, ScriptDecision)>> {
        let has_custom_condition = sqlx::query_scalar::<_, bool>(
            "SELECT condition IS NOT NULL OR target_session_id IS NOT NULL FROM schedules WHERE run_id = $1 AND kind = 'script'",
        )
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?;
        if has_custom_condition == Some(true) {
            let raw = sqlx::query_scalar::<_, Value>(
                "SELECT script FROM schedules WHERE run_id = $1 AND kind = 'script'",
            )
            .bind(run_id)
            .fetch_optional(self.pool())
            .await?;
            let outcome = crate::conditional_schedules::CheckOutcome::from_script(result);
            let settled = self.settle_conditional_schedule(run_id, &outcome).await?;
            return match (raw, settled) {
                (Some(raw_script), Some(tr)) => {
                    let spec: ScriptSpec = serde_json::from_value(raw_script)?;
                    let dec = match tr.action {
                        crate::conditional_schedules::TransitionAction::Failed => ScriptDecision::Failed,
                        crate::conditional_schedules::TransitionAction::Triggered
                        | crate::conditional_schedules::TransitionAction::Recovered => ScriptDecision::Changed,
                        crate::conditional_schedules::TransitionAction::Silent => ScriptDecision::Unchanged,
                    };
                    Ok(Some((spec, dec)))
                }
                _ => Ok(None),
            };
        }
        let mut tx = self.pool().begin().await?;
        let row = sqlx::query_as::<_, (Uuid, Uuid, String, String, Value, Option<String>)>(
            "SELECT id, agent_id, name, prompt, script, last_output_hash
             FROM schedules
             WHERE run_id = $1 AND kind = 'script'
             FOR UPDATE",
        )
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((schedule_id, agent_id, name, prompt, raw_script, previous_hash)) = row else {
            sqlx::query(
                "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
                 WHERE id = (SELECT session_id FROM session_runs WHERE id = $1) AND role IN ('script', 'check')",
            )
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(None);
        };
        let spec: ScriptSpec = serde_json::from_value(raw_script)?;
        let decision = decide(previous_hash.as_deref(), result);
        let now = Utc::now();
        let signal_state = match decision {
            ScriptDecision::Baseline | ScriptDecision::Unchanged => "ok",
            ScriptDecision::Changed => "triggered",
            ScriptDecision::Failed => "error",
        };
        let summary = crate::conditional_schedules::compact_summary(
            result.error.as_deref().unwrap_or(&result.output),
            None,
            Some(result.exit_code),
            decision == ScriptDecision::Failed,
        );
        let wakes_delta = if decision.wakes_agent() { 1 } else { 0 };
        match decision {
            ScriptDecision::Baseline | ScriptDecision::Changed => {
                sqlx::query(
                    "UPDATE schedules
                     SET run_id = NULL, last_output_hash = $2, consecutive_unchanged = 0,
                         last_checked_at = $3, last_signal_state = $4,
                         last_signal_at = CASE WHEN $5 > 0 THEN $3 ELSE last_signal_at END,
                         last_signal_summary = $6,
                         checks_run = checks_run + 1,
                         wakes_triggered = wakes_triggered + $5
                     WHERE id = $1",
                )
                .bind(schedule_id)
                .bind(&result.output_hash)
                .bind(now)
                .bind(signal_state)
                .bind(wakes_delta)
                .bind(&summary)
                .execute(&mut *tx)
                .await?;
            }
            ScriptDecision::Unchanged => {
                sqlx::query(
                    "UPDATE schedules
                     SET run_id = NULL, consecutive_unchanged = consecutive_unchanged + 1,
                         last_checked_at = $2, last_signal_state = $3,
                         last_signal_summary = $4,
                         checks_run = checks_run + 1
                     WHERE id = $1",
                )
                .bind(schedule_id)
                .bind(now)
                .bind(signal_state)
                .bind(&summary)
                .execute(&mut *tx)
                .await?;
            }
            ScriptDecision::Failed => {
                sqlx::query(
                    "UPDATE schedules
                     SET run_id = NULL, consecutive_unchanged = 0,
                         last_checked_at = $2, last_signal_state = $3,
                         last_signal_at = $2,
                         last_signal_summary = $4,
                         checks_run = checks_run + 1,
                         wakes_triggered = wakes_triggered + 1
                     WHERE id = $1",
                )
                .bind(schedule_id)
                .bind(now)
                .bind(signal_state)
                .bind(&summary)
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query(
            "UPDATE agent_sessions SET status = 'archived', updated_at = NOW()
             WHERE id = (SELECT session_id FROM session_runs WHERE id = $1) AND role = 'script'",
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        let mut payload = json!({
            "schedule_id": schedule_id,
            "name": name,
            "label": spec.display_label(),
            "command": spec.command,
            "prompt": prompt,
            "exit_code": result.exit_code,
            "timed_out": result.timed_out,
            "truncated": result.truncated,
            "output_hash": result.output_hash,
            "previous_hash": previous_hash,
            "decision": decision,
        });
        if decision.wakes_agent() {
            payload["output"] = json!(result.output);
            if let Some(err) = &result.error {
                payload["error"] = json!(err);
            }
        } else {
            payload["quiet"] = json!(true);
        }
        let event = NewEvent::new(decision.event())
            .agent(agent_id)
            .run(run_id)
            .payload(payload);
        let wake = decision.wakes_agent().then_some((agent_id, decision.event()));
        crate::world::emit_in(&mut tx, &event, wake).await?;
        tx.commit().await?;
        Ok(Some((spec, decision)))
    }

    pub async fn record_tick_outcome(&self, schedule_id: Uuid, unchanged: bool) -> Result<Option<i32>> {
        let count = sqlx::query_scalar::<_, i32>(
            "UPDATE schedules
             SET consecutive_unchanged = CASE WHEN $2 THEN consecutive_unchanged + 1 ELSE 0 END
             WHERE id = $1 AND kind IN ('routine', 'heartbeat')
             RETURNING consecutive_unchanged",
        )
        .bind(schedule_id)
        .bind(unchanged)
        .fetch_optional(self.pool())
        .await?;
        Ok(count)
    }

    pub async fn record_tick_outcomes(&self, items: &[InboxItem], unchanged: bool) -> Result<()> {
        for item in items {
            if item.kind != "tick" {
                continue;
            }
            if let Some(id) = item
                .payload
                .get("schedule_id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<Uuid>().ok())
            {
                let _ = self.record_tick_outcome(id, unchanged).await;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_suppresses_baseline_and_unchanged_and_wakes_on_diff_or_error() {
        let h1 = output_hash("ok\n");
        let h2 = output_hash("changed\n");
        let ok1 = ScriptResult { exit_code: 0, output: "ok\n".into(), output_hash: h1.clone(), timed_out: false, truncated: false, error: None, terminal: false };
        assert_eq!(decide(None, &ok1), ScriptDecision::Baseline);
        assert!(!ScriptDecision::Baseline.wakes_agent());
        assert_eq!(decide(Some(&h1), &ok1), ScriptDecision::Unchanged);
        assert!(!ScriptDecision::Unchanged.wakes_agent());

        let ok2 = ScriptResult { exit_code: 0, output: "changed\n".into(), output_hash: h2, timed_out: false, truncated: false, error: None, terminal: false };
        assert_eq!(decide(Some(&h1), &ok2), ScriptDecision::Changed);
        assert!(ScriptDecision::Changed.wakes_agent());

        let fail_code = ScriptResult { exit_code: 2, output: "boom".into(), output_hash: h1.clone(), timed_out: false, truncated: false, error: None, terminal: false };
        assert_eq!(decide(Some(&h1), &fail_code), ScriptDecision::Failed);
        assert!(ScriptDecision::Failed.wakes_agent());

        let timed_out = ScriptResult { exit_code: 0, output: String::new(), output_hash: h1.clone(), timed_out: true, truncated: false, error: Some("timed out".into()), terminal: false };
        assert_eq!(decide(Some(&h1), &timed_out), ScriptDecision::Failed);
    }

    #[test]
    fn output_hash_normalizes_line_endings_and_trailing_whitespace() {
        assert_eq!(output_hash("a\r\nb\r\n"), output_hash("a\nb\n"));
        assert_eq!(output_hash("hello   \n\n"), output_hash("hello"));
        assert_ne!(output_hash("hello"), output_hash("world"));
    }

    #[test]
    fn script_spec_validates_bounds() {
        assert!(ScriptSpec::validated("", None, None, None).is_err());
        assert!(ScriptSpec::validated("echo hi", None, Some(1), None).is_err());
        assert!(ScriptSpec::validated("echo hi", None, Some(999), None).is_err());
        assert!(ScriptSpec::validated("echo hi", Some("bad\npath"), None, None).is_err());
        let ok = ScriptSpec::validated("echo hi", Some("/tmp"), Some(30), Some("Health")).unwrap();
        assert_eq!(ok.timeout_secs, 30);
        assert_eq!(ok.display_label(), "Health");
    }

    #[test]
    fn resolve_script_cwd_normalizes_session_relative_and_repo_tail_paths() {
        let quest = "tasks/f5c9204f-5eb5-4fdb-b9bf-682216fcaac1/infra";
        assert_eq!(resolve_script_cwd(None, Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(resolve_script_cwd(Some("."), Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(resolve_script_cwd(Some("./"), Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(resolve_script_cwd(Some("infra"), Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(resolve_script_cwd(Some("./infra"), Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(
            resolve_script_cwd(Some("deploy/k8s"), Some(quest)).unwrap().as_deref(),
            Some("tasks/f5c9204f-5eb5-4fdb-b9bf-682216fcaac1/infra/deploy/k8s")
        );
        assert_eq!(resolve_script_cwd(Some(quest), Some(quest)).unwrap().as_deref(), Some(quest));
        assert_eq!(
            resolve_script_cwd(Some("agents/abc"), Some(quest)).unwrap().as_deref(),
            Some("agents/abc")
        );
        #[cfg(unix)]
        assert_eq!(resolve_script_cwd(Some("/abs/work"), Some(quest)).unwrap().as_deref(), Some("/abs/work"));
        #[cfg(windows)]
        {
            assert_eq!(resolve_script_cwd(Some(r"C:\abs\work"), Some(quest)).unwrap().as_deref(), Some(r"C:\abs\work"));
            assert!(resolve_script_cwd(Some(r"\work"), Some(quest)).is_err());
            assert!(resolve_script_cwd(Some("/work"), Some(quest)).is_err());
            assert!(resolve_script_cwd(Some(r"C:work"), Some(quest)).is_err());
        }
        assert_eq!(resolve_script_cwd(None, None).unwrap(), None);
        assert_eq!(resolve_script_cwd(Some("./subdir"), None).unwrap().as_deref(), Some("subdir"));
        assert!(resolve_script_cwd(Some("../etc"), Some(quest)).is_err());
        assert!(resolve_script_cwd(Some("a/../../etc"), None).is_err());
    }

    #[tokio::test]
    async fn script_schedule_wakes_only_on_diff_or_failure_and_tracks_tick_noops() -> Result<()> {
        let Some(pool) = crate::test_db::connect_with_max(1).await? else {
            return Ok(());
        };
        let store = WorldStore::new(pool.clone());
        let user: Uuid = sqlx::query_scalar("INSERT INTO users (email) VALUES ($1) RETURNING id")
            .bind(format!("{}@script.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let slug = format!("s{}", &Uuid::new_v4().simple().to_string()[..10]);
        let agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'ScriptAgent', 'claude', 'opus', $2) RETURNING id",
        )
        .bind(&slug)
        .bind(user)
        .fetch_one(&pool)
        .await?;
        let spec = ScriptSpec::validated("echo healthy", None, Some(30), Some("Health check"))?;
        let sched = store
            .create_script_schedule(user, agent, "Health check", "Investigate if health changes", Some("*/5 * * * *"), None, &spec)
            .await?;
        assert!(sched.is_script());
        assert!(!crate::run_recording::accounts_spend(KIND));

        let inbox_count = |kind: &'static str| {
            let pool = &pool;
            async move {
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM agent_inbox WHERE agent_id = $1 AND kind = $2")
                    .bind(agent)
                    .bind(kind)
                    .fetch_one(pool)
                    .await
            }
        };

        let run1 = store.queue_script_schedule(&sched).await?.expect("queued 1");
        let working_dir: Option<String> = sqlx::query_scalar(
            "SELECT s.working_dir FROM session_runs r JOIN agent_sessions s ON s.id = r.session_id WHERE r.id = $1",
        )
        .bind(run1)
        .fetch_one(&pool)
        .await?;
        assert_eq!(working_dir.as_deref(), Some(format!("agents/{agent}").as_str()));
        let res1 = ScriptResult { exit_code: 0, output: "healthy\n".into(), output_hash: output_hash("healthy\n"), timed_out: false, truncated: false, error: None, terminal: false };
        let (_, dec1) = store.settle_script_schedule(run1, &res1).await?.expect("settled 1");
        assert_eq!(dec1, ScriptDecision::Baseline);
        assert_eq!(inbox_count("script.changed").await?, 0);
        assert_eq!(inbox_count("script.failed").await?, 0);

        let run2 = store.queue_script_schedule(&sched).await?.expect("queued 2");
        let (_, dec2) = store.settle_script_schedule(run2, &res1).await?.expect("settled 2");
        assert_eq!(dec2, ScriptDecision::Unchanged);
        assert_eq!(store.schedule_by_id(sched.id).await?.unwrap().consecutive_unchanged, 1);
        assert_eq!(inbox_count("script.changed").await?, 0);

        let run3 = store.queue_script_schedule(&sched).await?.expect("queued 3");
        let res3 = ScriptResult { exit_code: 0, output: "degraded\n".into(), output_hash: output_hash("degraded\n"), timed_out: false, truncated: false, error: None, terminal: false };
        let (_, dec3) = store.settle_script_schedule(run3, &res3).await?.expect("settled 3");
        assert_eq!(dec3, ScriptDecision::Changed);
        assert_eq!(store.schedule_by_id(sched.id).await?.unwrap().consecutive_unchanged, 0);
        assert_eq!(inbox_count("script.changed").await?, 1);

        let run4 = store.queue_script_schedule(&sched).await?.expect("queued 4");
        let res4 = ScriptResult { exit_code: 1, output: "connection refused".into(), output_hash: output_hash("connection refused"), timed_out: false, truncated: false, error: None, terminal: false };
        let (_, dec4) = store.settle_script_schedule(run4, &res4).await?.expect("settled 4");
        assert_eq!(dec4, ScriptDecision::Failed);
        assert_eq!(inbox_count("script.failed").await?, 1);

        let hb = store
            .create_agent_schedule(user, agent, "Heartbeat", "Check queue", Some("*/15 * * * *"), None, "heartbeat")
            .await?;
        assert_eq!(store.record_tick_outcome(hb.id, true).await?, Some(1));
        assert_eq!(store.record_tick_outcome(hb.id, true).await?, Some(2));
        assert_eq!(store.record_tick_outcome(hb.id, true).await?, Some(3));
        assert_eq!(store.record_tick_outcome(hb.id, false).await?, Some(0));

        store
            .emit(
                NewEvent::new("message").agent(agent).actor(Some(user)).payload(json!({ "body": "hello" })),
                Some((agent, "message")),
            )
            .await?;
        let first_turn: Vec<String> = store.take_pending_inbox(agent, 20).await?.into_iter().map(|i| i.kind).collect();
        assert_eq!(first_turn, vec!["message"], "owner message never shares a turn with script.* events");
        assert!(store.owner_asked_now(agent).await? && !store.outside_led_now(agent).await?);
        sqlx::query("UPDATE agent_inbox SET status = 'done' WHERE agent_id = $1 AND status = 'processing'")
            .bind(agent)
            .execute(&pool)
            .await?;
        let second_turn: Vec<String> = store.take_pending_inbox(agent, 20).await?.into_iter().map(|i| i.kind).collect();
        assert_eq!(second_turn, vec!["script.changed", "script.failed"], "script.* events run in their own outside-led turn");
        assert!(store.outside_led_now(agent).await? && !store.owner_asked_now(agent).await?);
        Ok(())
    }
}
