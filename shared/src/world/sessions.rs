#[allow(unused_imports)]
use super::*;

pub fn resume_prompt(from: &str, brief: Option<&str>) -> String {
    let brief = brief.map(str::trim).filter(|b| !b.is_empty());
    format!(
        "[follow-up from {from}]\nPick this quest back up in this same session and quest folder. Check what is already done (diff, commits, branch, PR) before changing anything, and keep what works.{}\n\nWhen it is finished, or you are blocked, end with the full report block as the task prompt describes.",
        brief.map(|b| format!("\n\n{b}")).unwrap_or_default()
    )
}

pub(super) fn strip_followup_ask(prompt: &str) -> (&str, Option<&'static str>) {
    for ask in [
        FOLLOWUP_ASK,
        REOPENED_ASK,
        crate::quests::PLAN_AGAIN,
        crate::quests::PLAN_SKIPPED,
    ] {
        if let Some(body) = prompt.strip_suffix(ask) {
            return (body.trim_end(), Some(ask));
        }
    }
    (prompt.trim_end(), None)
}

pub(super) fn merge_followup_prompt(existing: &str, from: &str, text: &str, ask: &str) -> String {
    if is_step_stop_prompt(existing) {
        return format!("[follow-up from {from}]\n{text}\n\n{ask}");
    }
    let (body, existing_ask) = strip_followup_ask(existing);
    let suffix = if ask != FOLLOWUP_ASK {
        ask
    } else {
        existing_ask.unwrap_or(ask)
    };
    format!("{body}\n\n[follow-up from {from}]\n{text}\n\n{suffix}")
}

pub(super) fn append_queued_run_prompt(existing: &str, from: &str, text: &str) -> String {
    format!("{}\n\n[follow-up from {from}]\n{text}", existing.trim_end())
}

impl WorldStore {
    pub async fn handoff_memory(&self, agent_id: Uuid, intro: &str) -> Result<String> {
        self.recent_quests_memory(agent_id, intro, HANDOFF_RECENT_QUESTS).await
    }

    async fn recent_quests_memory(&self, agent_id: Uuid, intro: &str, limit: i64) -> Result<String> {
        let mut lines = vec![format!("{intro} Your recent quests:")];
        for t in self.agent_tasks(Some(agent_id), false, limit).await? {
            let result = t
                .result_content
                .map(|r| format!(" :: {}", r.chars().take(300).collect::<String>()))
                .unwrap_or_default();
            lines.push(format!("- [{}] {}{result}", t.status, t.title));
        }
        Ok(lines.join("\n"))
    }

    pub async fn fresh_start_memory(&self, agent: &WorldAgent, intro: &str) -> Result<String> {
        let notes = self.own_notes_skill(agent.id, agent.owner_user_id).await.ok().flatten().map(|skill| skill.body);
        Ok(with_notes(self.recent_quests_memory(agent.id, intro, FRESH_START_RECENT_QUESTS).await?, notes.as_deref()))
    }

    pub async fn set_session_asked_by(&self, id: Uuid, asked_by: Value) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET asked_by = $2 WHERE id = $1")
            .bind(id)
            .bind(asked_by)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn start_aside(
        &self,
        agent_id: Uuid,
        question: &str,
        asked_by: Value,
        choice: &AsideChoice,
    ) -> Result<SessionRun> {
        self.start_aside_with(agent_id, question, asked_by, None, choice).await
    }

    pub async fn start_aside_with(
        &self,
        agent_id: Uuid,
        question: &str,
        asked_by: Value,
        prompt: Option<String>,
        choice: &AsideChoice,
    ) -> Result<SessionRun> {
        let guest = prompt.is_some();
        self.open_aside(agent_id, question, asked_by, prompt, guest, choice).await
    }

    pub async fn open_aside(
        &self,
        agent_id: Uuid,
        question: &str,
        asked_by: Value,
        prompt: Option<String>,
        guest: bool,
        choice: &AsideChoice,
    ) -> Result<SessionRun> {
        let mut tx = self.pool.begin().await?;
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM agent_profiles WHERE id = $1 FOR SHARE")
            .bind(agent_id)
            .fetch_one(&mut *tx)
            .await?;
        let main = sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions
             WHERE agent_id = $1 AND role = 'main' AND status = 'active' FOR SHARE",
        )
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .filter(|m| {
            guest
                || m.cli_session_id.is_some()
                || choice.cli.as_deref().is_some_and(|cli| cli != m.backend)
        })
        .ok_or_else(|| anyhow::anyhow!("this agent has no memory yet; message them first"))?;
        let asker = asked_by
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("someone")
            .to_string();
        let asker_user = asked_by
            .get("user_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok());
        let spoken = asked_by.get("spoken").and_then(Value::as_bool) == Some(true);
        let mut asked_by = asked_by;
        if let Some(obj) = asked_by.as_object_mut() {
            obj.insert("question".into(), Value::String(question.to_string()));
            if !guest {
                if let Some(effort) = choice.effort.as_deref() {
                    obj.insert("effort".into(), Value::String(effort.to_string()));
                }
            }
        }
        let switches_cli = !guest && choice.cli.as_deref().is_some_and(|cli| cli != main.backend);
        if switches_cli && choice.model.is_none() {
            anyhow::bail!("pick a model for {}", choice.cli.as_deref().unwrap_or_default());
        }
        let forks = !switches_cli && (!guest || TOOLLESS_BACKENDS.contains(&main.backend.as_str()));
        let (backend, model, baseline) = if switches_cli {
            (choice.cli.clone().unwrap_or_default(), choice.model.clone().unwrap_or_default(), json!({}))
        } else if forks {
            let model = if guest { None } else { choice.model.clone() };
            (main.backend.clone(), model.unwrap_or_else(|| main.model.clone()), main.usage_baseline.clone())
        } else {
            (GUEST_BACKEND.to_string(), GUEST_MODEL.to_string(), json!({}))
        };
        let persona: Option<(String, Option<String>)> = if forks {
            None
        } else {
            sqlx::query_as("SELECT name, persona FROM agent_profiles WHERE id = $1")
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await?
        };
        let session = sqlx::query_as::<_, AgentSession>(
            "INSERT INTO agent_sessions
               (agent_id, role, backend, model, parent_session_id, working_dir, usage_baseline, asked_by)
             VALUES ($1, 'aside', $2, $3, $4, $5, $6, $7)
             RETURNING *",
        )
        .bind(agent_id)
        .bind(&backend)
        .bind(&model)
        .bind(main.id)
        .bind(main.working_dir.as_deref())
        .bind(&baseline)
        .bind(asked_by)
        .fetch_one(&mut *tx)
        .await?;
        if let Some(user_id) = asker_user {
            sqlx::query(
                "INSERT INTO agent_messages (agent_id, author_kind, author_user_id, body, session_id, meta)
                 VALUES ($1, 'user', $2, $3, $4, $5)",
            )
            .bind(agent_id)
            .bind(user_id)
            .bind(question)
            .bind(session.id)
            .bind(if spoken { json!({ "spoken": true }) } else { json!({}) })
            .execute(&mut *tx)
            .await?;
        }
        let prompt = prompt.unwrap_or_else(|| {
            let source = if switches_cli {
                "This is a quick side conversation on another model, so you only have the notes below, not your full memory"
            } else {
                "This is a side conversation forked from your memory"
            };
            format!(
                "[aside] {asker} pulled you aside and asks:\n{question}\n\n{source}. Answer in your own voice, in a few sentences. Your Loka tools work here as in your main conversation: when asked, you can create and assign quests, message agents, check on work or change settings within your powers. Do not do coding or long work yourself in this aside; hand it off with create_task. Do not add an actions block, it is ignored here."
            )
        });
        let prompt = crate::voice::with_note(prompt, &json!({ "spoken": spoken }));
        let memory = if switches_cli {
            let notes = self.handoff_memory(agent_id, "Your notes from your main mind.").await?;
            format!("\n\n{notes}")
        } else {
            String::new()
        };
        let prompt = match persona {
            Some((name, persona)) => format!(
                "You are {name}, a resident of the Loka. {}\nYou do not have your usual memory in this conversation.{memory}\n\n{prompt}",
                persona.unwrap_or_default()
            ),
            None => prompt,
        };
        let run = sqlx::query_as::<_, SessionRun>(
            "INSERT INTO session_runs
               (session_id, agent_id, kind, status, fork_from, prompt, timeout_secs, request)
             VALUES ($1, $2, 'aside', 'queued', $3, $4, 600, $5)
             RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                       timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                       created_at, started_at, finished_at, request",
        )
        .bind(session.id)
        .bind(agent_id)
        .bind(forks.then_some(main.id))
        .bind(prompt)
        .bind(crate::run_request::RunRequest::asked(&asker, Some(question)).value())
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(run)
    }

    pub async fn start_lean_aside(&self, agent_id: Uuid, asked_by: Value, prompt: &str) -> Result<SessionRun> {
        self.start_lean_aside_with(agent_id, asked_by, prompt, false).await
    }

    pub async fn start_room_aside(&self, agent_id: Uuid, asked_by: Value, prompt: &str) -> Result<SessionRun> {
        self.start_lean_aside_with(agent_id, asked_by, prompt, true).await
    }

    async fn start_lean_aside_with(&self, agent_id: Uuid, asked_by: Value, prompt: &str, own_model: bool) -> Result<SessionRun> {
        let mut tx = self.pool.begin().await?;
        let main = sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions
             WHERE agent_id = $1 AND role = 'main' AND status = 'active' FOR SHARE",
        )
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("your main agent has not started yet; say hello to it first"))?;
        let (backend, model) = match (own_model, main.backend.as_str()) {
            (true, backend) if TOOLLESS_BACKENDS.contains(&backend) => (main.backend.clone(), main.model.clone()),
            (_, "omp") => ("omp".to_string(), main.model.clone()),
            _ => (GUEST_BACKEND.to_string(), GUEST_MODEL.to_string()),
        };
        let mut asked_by = asked_by;
        if let Some(obj) = asked_by.as_object_mut() {
            obj.insert("lean".into(), Value::Bool(true));
        }
        let session_id = Uuid::new_v4();
        let working_dir = if own_model { Some(room_answer_workspace(session_id)) } else { main.working_dir.clone() };
        let session = sqlx::query_as::<_, AgentSession>(
            "INSERT INTO agent_sessions
               (id, agent_id, role, backend, model, parent_session_id, working_dir, usage_baseline, asked_by)
             VALUES ($1, $2, 'aside', $3, $4, $5, $6, '{}'::jsonb, $7)
             RETURNING *",
        )
        .bind(session_id)
        .bind(agent_id)
        .bind(&backend)
        .bind(&model)
        .bind(main.id)
        .bind(working_dir)
        .bind(asked_by)
        .fetch_one(&mut *tx)
        .await?;
        let run = sqlx::query_as::<_, SessionRun>(
            "INSERT INTO session_runs
               (session_id, agent_id, kind, status, fork_from, prompt, timeout_secs)
             VALUES ($1, $2, 'aside', 'queued', NULL, $3, 600)
             RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                       timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                       created_at, started_at, finished_at",
        )
        .bind(session.id)
        .bind(agent_id)
        .bind(prompt)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(run)
    }

    pub async fn set_session_model(&self, id: Uuid, model: &str) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET model = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(model)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn session_briefs(&self, agent_id: Option<Uuid>, session_id: Option<Uuid>, limit: i64) -> Result<Vec<SessionBrief>> {
        self.session_briefs_within(agent_id, session_id, None, limit).await
    }

    pub async fn session_briefs_within(&self, agent_id: Option<Uuid>, session_id: Option<Uuid>, scope: Option<SessionScope<'_>>, limit: i64) -> Result<Vec<SessionBrief>> {
        let usable = scope.map(|s| s.usable.to_vec());
        let managed = scope.map(|s| s.managed.to_vec());
        let chat_roles: Vec<String> = crate::guests::CHAT_SESSIONS.iter().map(|r| r.to_string()).collect();
        let agent_kind_r = agent_run_kind_sql("r");
        Ok(sqlx::query_as::<_, SessionBrief>(&format!(
            "SELECT s.id, s.agent_id, s.role, s.backend, s.model, s.status, s.task_id, t.title AS task_title,
                    COALESCE(s.title, t.title) AS title, s.summary,
                    u.cost_usd, u.tokens, u.input_tokens, u.cached_input_tokens, u.runs, u.running,
                    s.created_at, s.updated_at, s.working_dir, t.target_branch AS base_branch
             FROM agent_sessions s LEFT JOIN agent_tasks t ON t.id = s.task_id
             LEFT JOIN LATERAL (
                 SELECT COALESCE(SUM(r.cost_usd), 0)::float8 AS cost_usd,
                        COALESCE(SUM(r.input_tokens + r.cached_input_tokens + r.output_tokens), 0)::int8 AS tokens,
                        COALESCE(SUM(r.input_tokens) FILTER (WHERE r.cache_usage_measured), 0)::int8 AS input_tokens,
                        COALESCE(SUM(r.cached_input_tokens) FILTER (WHERE r.cache_usage_measured), 0)::int8 AS cached_input_tokens,
                        COUNT(*) FILTER (WHERE {agent_kind_r})::int8 AS runs,
                        COALESCE(BOOL_OR(r.status IN ('queued', 'running') AND {agent_kind_r}), false) AS running
                 FROM session_runs r WHERE r.session_id = s.id
             ) u ON TRUE
             WHERE ($1::uuid IS NULL OR s.agent_id = $1)
               AND ($2::uuid IS NULL OR s.id = $2)
               AND ($2::uuid IS NOT NULL OR s.role NOT IN {INTERNAL_CHECK_RUN_KINDS_SQL})
               AND ($4::uuid[] IS NULL OR s.agent_id = ANY($4))
               AND ($5::uuid[] IS NULL OR s.agent_id = ANY($5) OR s.role <> ALL($6::text[]))
             ORDER BY s.updated_at DESC LIMIT $3",
        ))
        .bind(agent_id)
        .bind(session_id)
        .bind(limit)
        .bind(usable)
        .bind(managed)
        .bind(chat_roles)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn find_session_for(&self, agent_id: Option<Uuid>, owner: Option<Uuid>, id_or_prefix: &str) -> Result<Option<AgentSession>> {
        Ok(sqlx::query_as::<_, AgentSession>(
            "SELECT s.* FROM agent_sessions s
             WHERE ($1::uuid IS NULL OR s.agent_id = $1)
               AND ($2::uuid IS NULL OR EXISTS (SELECT 1 FROM agent_profiles p WHERE p.id = s.agent_id AND p.owner_user_id = $2))
               AND s.id::text LIKE $3 || '%'
             ORDER BY s.updated_at DESC LIMIT 1",
        )
        .bind(agent_id)
        .bind(owner)
        .bind(id_or_prefix.trim().to_lowercase())
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn find_quest_session_for(&self, caller: Uuid, owner: Option<Uuid>, quest_prefix: &str) -> Result<Option<(Uuid, Option<AgentSession>)>> {
        let prefix = quest_prefix.trim().to_lowercase();
        if prefix.is_empty() {
            return Ok(None);
        }
        let quests = sqlx::query_scalar::<_, Uuid>(
            "SELECT t.id FROM agent_tasks t
             WHERE t.id::text LIKE $3 || '%'
               AND (t.assigned_agent_id = $1
                 OR $2::uuid IS NOT NULL AND EXISTS (SELECT 1 FROM agent_profiles p WHERE p.id = t.assigned_agent_id AND p.owner_user_id = $2))
             LIMIT 2",
        )
        .bind(caller)
        .bind(owner)
        .bind(&prefix)
        .fetch_all(&self.pool)
        .await?;
        let [quest] = quests[..] else {
            return Ok(None);
        };
        let session = sqlx::query_as::<_, AgentSession>(
            "SELECT s.* FROM agent_sessions s
             WHERE s.task_id = $1 AND s.role = 'task' AND s.status <> 'archived'
               AND s.attempt_state IS DISTINCT FROM 'lost'
             ORDER BY (s.attempt_state = 'won') DESC NULLS LAST, s.updated_at DESC LIMIT 1",
        )
        .bind(quest)
        .fetch_optional(&self.pool)
        .await?;
        Ok(Some((quest, session)))
    }

    pub async fn start_direct(
        &self,
        agent_id: Uuid,
        folder: Uuid,
        runner: Uuid,
        folder_name: &str,
        asked_by: Value,
        choice: &AsideChoice,
    ) -> Result<AgentSession> {
        let (cli, model): (String, String) = sqlx::query_as("SELECT cli, model FROM agent_profiles WHERE id = $1")
            .bind(agent_id)
            .fetch_one(&self.pool)
            .await?;
        let (backend, model) = match (&choice.cli, &choice.model) {
            (Some(other), None) if *other != cli => anyhow::bail!("pick a model for {other}"),
            (Some(other), Some(model)) => (other.clone(), model.clone()),
            (None, Some(model)) => (cli, model.clone()),
            _ => (cli, model),
        };
        let title: String = folder_name.trim().chars().take(80).collect();
        let mut asked_by = asked_by;
        if let Some(obj) = asked_by.as_object_mut() {
            let mut folder_obj = match obj.remove("folder") {
                Some(Value::Object(existing)) => existing,
                _ => serde_json::Map::new(),
            };
            folder_obj.insert("id".into(), json!(folder));
            folder_obj.insert("name".into(), json!(title));
            folder_obj.insert("runner_id".into(), json!(runner));
            obj.insert("folder".into(), Value::Object(folder_obj));
        }
        Ok(sqlx::query_as::<_, AgentSession>(
            "INSERT INTO agent_sessions
               (agent_id, role, backend, model, working_dir, usage_baseline, asked_by, title, runner_id)
             VALUES ($1, 'direct', $2, $3, $4, '{}'::jsonb, $5, $6, $7)
             RETURNING *",
        )
        .bind(agent_id)
        .bind(&backend)
        .bind(&model)
        .bind(direct_key(folder))
        .bind(asked_by)
        .bind(if title.is_empty() { None } else { Some(title) })
        .bind(runner)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn start_followup(&self, session: &AgentSession, text: &str, from: &str, interrupt: bool) -> Result<SessionRun> {
        if session.role == "direct" {
            return self.queue_direct(session, text, interrupt).await;
        }
        if !matches!(session.role.as_str(), "task" | "review") {
            anyhow::bail!("you can only talk to task or review sessions");
        }
        let mut tx = self.pool.begin().await?;
        let locked_task_status = if let Some(task_id) = session.task_id {
            let status = sqlx::query_scalar::<_, String>("SELECT status FROM agent_tasks WHERE id = $1 FOR NO KEY UPDATE")
                .bind(task_id)
                .fetch_one(&mut *tx)
                .await?;
            (session.role == "task").then_some(status)
        } else {
            None
        };
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM agent_profiles WHERE id = $1 FOR SHARE")
            .bind(session.agent_id)
            .fetch_one(&mut *tx)
            .await?;
        let task_id = sqlx::query_scalar::<_, Option<Uuid>>("SELECT task_id FROM agent_sessions WHERE id = $1")
            .bind(session.id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session not found"))?;
        if let Some(task_id) = task_id {
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM agent_tasks WHERE id = $1 FOR UPDATE")
                .bind(task_id)
                .fetch_optional(&mut *tx)
                .await?;
        }
        let current = sqlx::query_as::<_, (String, Option<String>, String, Option<Uuid>, Option<bool>)>(
            "SELECT role, cli_session_id, status, task_id, (asked_by->>'manual')::boolean
             FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(session.id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("session not found"))?;
        let clarification = sqlx::query_scalar::<_, Option<String>>("SELECT plan_state FROM agent_sessions WHERE id = $1")
            .bind(session.id)
            .fetch_one(&mut *tx)
            .await?;
        if clarification.as_deref() == Some("clarifying") {
            anyhow::bail!("that quest is waiting for answers to its clarification card. Answer the card instead of messaging the session");
        }
        if current.2 == "archived" {
            match current.3 {
                Some(task_id) => anyhow::bail!(
                    "archived sessions cannot receive follow-ups. Resume the quest instead: start_task on task_id {task_id} continues it in a fresh session on the same branch, with the last report handed over"
                ),
                None => anyhow::bail!("archived sessions cannot receive follow-ups"),
            }
        }
        let publishing = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM session_runs
               WHERE kind = 'publish' AND status IN ('queued', 'running')
                 AND (session_id = $1 OR task_id = $2)
             )",
        )
        .bind(session.id)
        .bind(current.3)
        .fetch_one(&mut *tx)
        .await?;
        if publishing {
            anyhow::bail!("that quest's work is being published; wait for the publish to finish, then message it again");
        }
        let waiting_on_siblings = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM agent_sessions s
               JOIN agent_sessions o ON o.task_id = s.task_id AND o.id <> s.id
                 AND o.attempt IS NOT NULL AND o.attempt_state = 'running'
               WHERE s.id = $1 AND s.attempt_state = 'finished'
             )",
        )
        .bind(session.id)
        .fetch_one(&mut *tx)
        .await?;
        if waiting_on_siblings {
            anyhow::bail!("that attempt already finished and the other attempts are still running; wait for the best one to be picked, then message it again");
        }
        let running = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM session_runs
               WHERE session_id = $1 AND status = 'running' AND kind IN ($2, 'followup')
             )",
        )
        .bind(session.id)
        .bind(&current.0)
        .fetch_one(&mut *tx)
        .await?;
        let task_finished = match current.3 {
            Some(task_id) => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM agent_tasks WHERE id = $1 AND status <> 'in_progress')",
            )
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?,
            None => false,
        };
        let review_active = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM session_runs r
               WHERE r.kind = 'review' AND r.status IN ('queued', 'running')
                 AND (r.task_id = $2 OR r.session_id IN (SELECT id FROM agent_sessions WHERE parent_session_id = $1))
             )",
        )
        .bind(session.id)
        .bind(current.3)
        .fetch_one(&mut *tx)
        .await?;
        let queued_primary = sqlx::query_as::<_, (Uuid, String, Option<Value>, Option<Uuid>)>(
            "SELECT id, prompt, request, runner_id FROM session_runs
             WHERE session_id = $1 AND kind = $2 AND status = 'queued'
             ORDER BY created_at, id LIMIT 1 FOR UPDATE",
        )
        .bind(session.id)
        .bind(&current.0)
        .fetch_optional(&mut *tx)
        .await?;
        let starting = queued_primary.is_some();
        let ready = if current.0 == "review" {
            (current.4 == Some(true) || task_finished) && (running || starting || current.1.is_some())
        } else {
            running || starting || current.1.is_some() && (current.2 == "active" || task_finished || !review_active)
        };
        if !ready {
            if current.1.is_some() || current.0 == "review" && (running || starting) {
                anyhow::bail!("that session is being reviewed; wait for the review to finish or stop the review run, then message it again");
            }
            match current.3 {
                Some(task_id) => anyhow::bail!(
                    "that session has not started yet. If the quest stalled before it began, start_task on task_id {task_id} opens a fresh session for it"
                ),
                None => anyhow::bail!("that session has not started yet"),
            }
        }
        if !running {
            if let Some((run_id, existing_prompt, existing_request, runner_id)) = queued_primary {
                let updated_prompt = append_queued_run_prompt(&existing_prompt, from, text);
                let updated_request = crate::run_request::RunRequest::from_value(existing_request.as_ref())
                    .append_followup(from, text)
                    .value();
                let run = sqlx::query_as::<_, SessionRun>(
                    "UPDATE session_runs
                     SET prompt = $2, request = $3, interrupt = interrupt OR $4
                     WHERE id = $1
                     RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                               timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                               created_at, started_at, finished_at, request",
                )
                .bind(run_id)
                .bind(updated_prompt)
                .bind(updated_request)
                .bind(interrupt)
                .fetch_one(&mut *tx)
                .await?;
                notify_run_channels(&mut tx, run.id, runner_id).await?;
                tx.commit().await?;
                return Ok(run);
            }
        }
        let reopened_session = current.0 == "task" && current.2 == "failed" && reopen_failed_session(&mut tx, session.id).await?;
        let reopened = reopened_session && locked_task_status.as_deref() == Some("failed");
        let (plan_state, plan_first, asked_by) = sqlx::query_as::<_, (Option<String>, bool, Option<Value>)>(
            "SELECT s.plan_state, COALESCE(t.plan_first, FALSE), s.asked_by
             FROM agent_sessions s LEFT JOIN agent_tasks t ON t.id = s.task_id WHERE s.id = $1",
        )
        .bind(session.id)
        .fetch_one(&mut *tx)
        .await?;
        let plan_first = plan_first || crate::quests::is_best_of_prework(asked_by.as_ref());
        let plan_run_active = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM session_runs WHERE session_id = $1 AND kind IN ('task', 'followup') AND status IN ('queued', 'running'))",
        )
        .bind(session.id)
        .fetch_one(&mut *tx)
        .await?;
        let plan_skipped = !plan_first && !plan_run_active && matches!(plan_state.as_deref(), Some("awaiting" | "planning"));
        let replan = !plan_skipped
            && sqlx::query("UPDATE agent_sessions SET plan_state = 'planning' WHERE id = $1 AND plan_state = 'awaiting'")
                .bind(session.id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
        if plan_skipped {
            sqlx::query("UPDATE agent_sessions SET plan_state = 'approved' WHERE id = $1")
                .bind(session.id)
                .execute(&mut *tx)
                .await?;
            crate::quests::finish_single_prework_in(&mut tx, session.id).await?;
        }
        let ask = if plan_skipped {
            crate::quests::PLAN_SKIPPED
        } else if replan {
            crate::quests::PLAN_AGAIN
        } else if reopened {
            REOPENED_ASK
        } else {
            FOLLOWUP_ASK
        };
        let queued_followup = sqlx::query_as::<_, (Uuid, String, Option<Value>, Option<Uuid>)>(
            "SELECT id, prompt, request, runner_id FROM session_runs
             WHERE session_id = $1 AND kind = 'followup' AND status = 'queued' AND heartbeat_at IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM runner_run_inbox x JOIN agent_inbox i ON i.id = x.inbox_id
                 WHERE x.run_id = session_runs.id AND i.payload ? 'clarification_continuation'
               )
             ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
        )
        .bind(session.id)
        .fetch_optional(&mut *tx)
        .await?;
        let run = if let Some((run_id, existing_prompt, existing_request, runner_id)) = queued_followup {
            let updated_prompt = merge_followup_prompt(&existing_prompt, from, text, ask);
            let updated_request = if is_step_stop_prompt(&existing_prompt) {
                crate::run_request::RunRequest::asked(from, Some(text)).value()
            } else {
                crate::run_request::RunRequest::from_value(existing_request.as_ref())
                    .append_followup(from, text)
                    .value()
            };
            let run = sqlx::query_as::<_, SessionRun>(
                "UPDATE session_runs
                 SET prompt = $2, interrupt = interrupt OR $3, request = $4
                 WHERE id = $1
                 RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                           timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                           created_at, started_at, finished_at, request",
            )
            .bind(run_id)
            .bind(updated_prompt)
            .bind(interrupt)
            .bind(updated_request)
            .fetch_one(&mut *tx)
            .await?;
            notify_run_channels(&mut tx, run.id, runner_id).await?;
            run
        } else {
            let prompt = format!("[follow-up from {from}]\n{text}\n\n{ask}");
            sqlx::query_as::<_, SessionRun>(
                "INSERT INTO session_runs
                   (session_id, agent_id, task_id, kind, status, prompt, timeout_secs, interrupt, request)
                 VALUES ($1, $2, $3, 'followup', 'queued', $4, 3600, $5, $6)
                 RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                           timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                           created_at, started_at, finished_at, request",
            )
            .bind(session.id)
            .bind(session.agent_id)
            .bind(current.3)
            .bind(prompt)
            .bind(interrupt)
            .bind(crate::run_request::RunRequest::asked(from, Some(text)).value())
            .fetch_one(&mut *tx)
            .await?
        };
        if current.0 == "task" {
            if let Some(task_id) = current.3 {
                adopt_saved_clarifications(&mut tx, run.id, session.id, session.agent_id, task_id).await?;
            }
        }
        if current.0 == "task" {
            if let Some(task_id) = current.3 {
                crate::conditional_schedules::cancel_quest_waits_in(&mut tx, task_id, Some(session.id), &format!("Resumed manually by {from}")).await?;
            }
        }
        if reopened_session {
            reopen_quest(&mut tx, current.3).await?;
        }
        tx.commit().await?;
        if plan_skipped {
            self.announce_plan_skipped(session.agent_id, session.id, run.id, session.task_id).await?;
        } else if replan {
            self.settle_plan_cards(session.agent_id, session.id, crate::quests::PLAN_REVISING_NOTE).await?;
            self.clear_plan_waiting(session.agent_id).await?;
        }
        Ok(run)
    }

    pub async fn resume_after_update(&self, run_id: Uuid) -> Result<bool> {
        let run = sqlx::query_as::<_, (Uuid, String, String, Option<Uuid>)>(
            "SELECT session_id, kind, prompt, fork_from FROM session_runs WHERE id = $1",
        )
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((session_id, kind, prompt, fork_from)) = run else {
            return Ok(false);
        };
        if !matches!(kind.as_str(), "direct" | "aside" | "quick") {
            return Ok(false);
        }
        let mut tx = self.pool.begin().await?;
        let session = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT status, cli_session_id FROM agent_sessions WHERE id = $1 FOR UPDATE",
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((status, cli_session_id)) = session else {
            return Ok(false);
        };
        if status == "archived" {
            return Ok(false);
        }
        let resume = matches!(kind.as_str(), "direct" | "quick") && cli_session_id.is_some();
        let prompt = if resume { crate::run_causes::RESUME_DIRECT_AFTER_UPDATE.to_string() } else { prompt };
        clone_run(
            &mut tx,
            run_id,
            RunClone {
                kind: None,
                fork_from: if resume { None } else { fork_from },
                prompt: &prompt,
                activity: Some("Picking up after the update"),
                retry_cause: Some("update"),
                not_before: None,
                retry: false,
            },
        )
        .await?;
        sqlx::query("UPDATE agent_sessions SET status = 'active', updated_at = NOW() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn queue_direct(&self, session: &AgentSession, text: &str, interrupt: bool) -> Result<SessionRun> {
        let mut tx = self.pool.begin().await?;
        let status = sqlx::query_scalar::<_, String>("SELECT status FROM agent_sessions WHERE id = $1 FOR UPDATE")
            .bind(session.id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session not found"))?;
        if status == "archived" {
            anyhow::bail!("archived sessions cannot receive messages");
        }
        let run = sqlx::query_as::<_, SessionRun>(
            "INSERT INTO session_runs
               (session_id, agent_id, kind, status, prompt, timeout_secs, interrupt)
             VALUES ($1, $2, 'direct', 'queued', $3, $4, $5)
             RETURNING id, session_id, agent_id, task_id, kind, status, fork_from, prompt, output, error,
                       timeout_secs, cost_usd, input_tokens, cached_input_tokens, cache_usage_measured, cache_write_input_tokens, output_tokens, stable_head_fingerprint,
                       created_at, started_at, finished_at",
        )
        .bind(session.id)
        .bind(session.agent_id)
        .bind(text)
        .bind(default_task_timeout_secs())
        .bind(interrupt)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE agent_sessions SET status = 'active', updated_at = NOW() WHERE id = $1")
            .bind(session.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(run)
    }

    pub async fn get_session(&self, id: Uuid) -> Result<Option<AgentSession>> {
        Ok(sqlx::query_as::<_, AgentSession>("SELECT * FROM agent_sessions WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list_sessions(&self, agent_id: Uuid) -> Result<Vec<AgentSession>> {
        Ok(sqlx::query_as::<_, AgentSession>(
            "SELECT * FROM agent_sessions WHERE agent_id = $1 ORDER BY created_at DESC LIMIT 100",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn create_session(&self, new: NewSession<'_>) -> Result<AgentSession> {
        let mut tx = self.pool.begin().await?;
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM agent_profiles WHERE id = $1 FOR SHARE")
            .bind(new.agent_id)
            .fetch_one(&mut *tx)
            .await?;
        let session = sqlx::query_as::<_, AgentSession>(
            "INSERT INTO agent_sessions
               (agent_id, role, backend, model, parent_session_id, task_id, working_dir, usage_baseline)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING *",
        )
        .bind(new.agent_id)
        .bind(new.role)
        .bind(new.backend)
        .bind(new.model)
        .bind(new.parent_session_id)
        .bind(new.task_id)
        .bind(new.working_dir)
        .bind(new.usage_baseline)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(session)
    }

    pub async fn set_session_review(&self, id: Uuid, review: bool, reviewer: Option<&ReviewerChoice>) -> Result<AgentSession> {
        Ok(sqlx::query_as::<_, AgentSession>(
            "UPDATE agent_sessions SET review = $2, reviewer = $3, updated_at = NOW() WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(review)
        .bind(reviewer.map(ReviewerChoice::to_value))
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn reset_session_review_rounds(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET review_rounds = 0, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn take_fork_baseline(&self, child: Uuid, parent: Uuid) -> Result<Option<Value>> {
        Ok(sqlx::query_scalar::<_, Value>(
            "UPDATE agent_sessions c SET usage_baseline = p.usage_baseline, updated_at = NOW()
             FROM agent_sessions p
             WHERE c.id = $1 AND p.id = $2 AND c.cli_session_id IS NULL AND c.backend = p.backend
             RETURNING c.usage_baseline",
        )
        .bind(child)
        .bind(parent)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn update_session_after_run(
        &self,
        id: Uuid,
        cli_session_id: Option<&str>,
        usage_baseline: Value,
        context_tokens: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        crate::run_recording::raise_session_baseline(&mut tx, id, &usage_baseline).await?;
        crate::run_recording::write_session_after_run(&mut tx, id, cli_session_id, Some(context_tokens)).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_session_cli_id(&self, id: Uuid, cli_session_id: &str) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET cli_session_id = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(cli_session_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_session_status(&self, id: Uuid, status: &str, summary: Option<&str>) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query(
            "UPDATE agent_sessions SET status = $2, summary = COALESCE($3, summary), updated_at = NOW()
             WHERE id = $1 AND (status <> 'archived' OR $2 = 'archived')",
        )
        .bind(id)
        .bind(status)
        .bind(summary)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if status == "archived" {
            let dropped = sqlx::query_as::<_, (Uuid, Option<Uuid>)>(
                "UPDATE session_runs
                 SET status = 'cancelled', error = 'Session archived', finished_at = NOW(), waiting_for = NULL
                 WHERE session_id = $1 AND status = 'queued' AND kind IN ('task', 'followup', 'review', 'publish')
                 RETURNING id, runner_id",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
            if let Some((first_id, _)) = dropped.first() {
                let runner_id = dropped.iter().find_map(|(_, r)| *r);
                notify_run_channels(&mut tx, *first_id, runner_id).await?;
            }
        }
        tx.commit().await?;
        Ok(changed)
    }

    pub async fn set_session_summary(&self, id: Uuid, summary: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE agent_sessions SET summary = $2, updated_at = NOW()
             WHERE id = $1 AND status <> 'archived'",
        )
        .bind(id)
        .bind(summary)
        .execute(&self.pool)
        .await?
        .rows_affected()
            > 0)
    }

    pub async fn record_submitted_report(
        &self,
        agent_id: Uuid,
        session_id: Uuid,
        run_id: Uuid,
        task_id: Option<Uuid>,
        report: &Value,
    ) -> Result<()> {
        let event = NewEvent::new(REPORT_SUBMITTED_EVENT)
            .agent(agent_id)
            .session(session_id)
            .run(run_id)
            .task(task_id)
            .payload(json!({ "report": report, "quiet": true }));
        self.emit(event, None).await?;
        Ok(())
    }

    pub async fn submitted_run_report(&self, run_id: Uuid) -> Result<Option<Value>> {
        Ok(sqlx::query_scalar::<_, Option<Value>>(
            "SELECT payload->'report'
             FROM world_events
             WHERE run_id = $1 AND type = $2
             ORDER BY seq DESC
             LIMIT 1",
        )
        .bind(run_id)
        .bind(REPORT_SUBMITTED_EVENT)
        .fetch_optional(&self.pool)
        .await?
        .flatten())
    }

    pub async fn record_submitted_verdict(
        &self,
        agent_id: Uuid,
        session_id: Uuid,
        run_id: Uuid,
        task_id: Option<Uuid>,
        verdict: &Value,
    ) -> Result<()> {
        let event = NewEvent::new(VERDICT_SUBMITTED_EVENT)
            .agent(agent_id)
            .session(session_id)
            .run(run_id)
            .task(task_id)
            .payload(json!({ "verdict": verdict, "quiet": true }));
        self.emit(event, None).await?;
        Ok(())
    }

    pub async fn submitted_run_verdict(&self, run_id: Uuid) -> Result<Option<Value>> {
        Ok(sqlx::query_scalar::<_, Option<Value>>(
            "SELECT payload->'verdict'
             FROM world_events
             WHERE run_id = $1 AND type = $2
             ORDER BY seq DESC
             LIMIT 1",
        )
        .bind(run_id)
        .bind(VERDICT_SUBMITTED_EVENT)
        .fetch_optional(&self.pool)
        .await?
        .flatten())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn record_harness_issue(
        &self,
        agent_id: Uuid,
        session_id: Option<Uuid>,
        run_id: Option<Uuid>,
        task_id: Option<Uuid>,
        owner_user_id: Option<Uuid>,
        category: &str,
        summary: &str,
        repro: Option<&str>,
        exit_code: Option<i64>,
        fingerprint: &str,
    ) -> Result<Option<i64>> {
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT seq
             FROM world_events
             WHERE type = $1
               AND agent_id = $2
               AND created_at > NOW() - INTERVAL '24 hours'
               AND payload->>'fingerprint' = $3
             ORDER BY seq DESC
             LIMIT 1",
        )
        .bind(HARNESS_ISSUE_EVENT)
        .bind(agent_id)
        .bind(fingerprint)
        .fetch_optional(&self.pool)
        .await?;
        if existing.is_some() {
            return Ok(None);
        }
        let mut payload = json!({
            "category": category,
            "summary": summary,
            "fingerprint": fingerprint,
            "quiet": true,
        });
        if let Some(owner) = owner_user_id {
            payload["owner_user_id"] = json!(owner);
        }
        if let Some(repro) = repro {
            payload["repro"] = json!(repro);
        }
        if let Some(code) = exit_code {
            payload["exit_code"] = json!(code);
        }
        let mut event = NewEvent::new(HARNESS_ISSUE_EVENT).agent(agent_id).task(task_id).payload(payload);
        if let Some(session_id) = session_id {
            event = event.session(session_id);
        }
        if let Some(run_id) = run_id {
            event = event.run(run_id);
        }
        let seq = self.emit(event, None).await?;
        Ok(Some(seq))
    }

    pub async fn bump_review_round(&self, id: Uuid) -> Result<i32> {
        Ok(sqlx::query_scalar::<_, i32>(
            "UPDATE agent_sessions SET review_rounds = review_rounds + 1, updated_at = NOW()
             WHERE id = $1 RETURNING review_rounds",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn latest_review_output(&self, task_session_id: Uuid) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, Option<String>>(
            "SELECT r.output FROM session_runs r
             JOIN agent_sessions s ON s.id = r.session_id
             WHERE s.parent_session_id = $1 AND s.role = 'review' AND r.kind = 'review'
               AND (r.status = 'completed' OR r.cause = 'no_verdict')
               AND COALESCE((s.asked_by->>'manual')::boolean, false) = false
               AND r.created_at > COALESCE(
                 (SELECT MAX(created_at) FROM session_runs
                  WHERE session_id = $1 AND kind IN ('task', 'followup') AND NOT unchanged_work),
                 '-infinity')
             ORDER BY r.created_at DESC, r.id DESC LIMIT 1",
        )
        .bind(task_session_id)
        .fetch_optional(&self.pool)
        .await?
        .flatten())
    }

    pub async fn mark_unchanged_work(&self, run_id: Uuid) -> Result<()> {
        sqlx::query("UPDATE session_runs SET unchanged_work = TRUE WHERE id = $1 AND kind = 'followup'")
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

}
