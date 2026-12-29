use anyhow::Result;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::live_stream::LiveTextFilter;
use crate::world::{AgentMessage, AgentSession, InboxItem, NewEvent, NewMessage, SessionRun, WorldAgent, WorldStore};

pub const REPLY_KINDS: [&str; 2] = ["turn", "quick"];
const RECENT_STOPS: i64 = 3;

pub struct StoppedTurn {
    pub run_id: Uuid,
    pub by: String,
    pub shown: Option<String>,
    pub items: Vec<InboxItem>,
}

#[derive(Clone, Copy, Default)]
pub struct ReplyPlace {
    pub thread: Option<Uuid>,
    pub reply_to: Option<Uuid>,
}

pub fn is_reply(kind: &str) -> bool {
    REPLY_KINDS.contains(&kind)
}

pub fn shown_text(kind: &str, output: &str) -> String {
    let mut filter = LiveTextFilter::new(kind == "turn");
    let mut text = filter.push(output);
    text.push_str(&filter.finish());
    text.trim().to_string()
}

pub fn stopped_note(by: &str) -> String {
    format!("{by} stopped this reply.")
}

impl WorldStore {
    pub async fn live_reply(&self, session_id: Uuid) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM session_runs
             WHERE session_id = $1 AND kind = ANY($2) AND status IN ('queued', 'running')
             ORDER BY (status = 'running') DESC, created_at LIMIT 1",
        )
        .bind(session_id)
        .bind(REPLY_KINDS)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn withdraw_reply(&self, run_id: Uuid, by: &str, error: &str) -> Result<bool> {
        let runner = sqlx::query_scalar::<_, Option<Uuid>>(
            "UPDATE session_runs SET status = 'cancelled', finished_at = NOW(), waiting_for = NULL, stop_requested_by = $2, error = $3
             WHERE id = $1 AND status = 'queued' AND kind = ANY($4)
             RETURNING runner_id",
        )
        .bind(run_id)
        .bind(by)
        .bind(error)
        .bind(REPLY_KINDS)
        .fetch_optional(self.pool())
        .await?;
        let Some(runner) = runner else {
            return Ok(false);
        };
        crate::withdraw::announce_stopped(
            self.pool(),
            &crate::withdraw::StoppedWork { runs: vec![run_id], runners: runner.into_iter().collect(), ..Default::default() },
        )
        .await;
        Ok(true)
    }

    pub async fn settle_stopped_inbox(&self, run_id: Uuid, started: bool) -> Result<()> {
        sqlx::query(
            "UPDATE agent_inbox SET
               status = CASE WHEN $2 OR kind = 'message' THEN 'done' ELSE 'pending' END,
               attempts = CASE WHEN $2 OR kind = 'message' THEN attempts ELSE GREATEST(attempts - 1, 0) END,
               done_at = CASE WHEN $2 OR kind = 'message' THEN NOW() ELSE done_at END,
               error = CASE WHEN $2 OR kind = 'message' THEN 'stopped' ELSE NULL END
             WHERE id IN (SELECT inbox_id FROM runner_run_inbox WHERE run_id = $1) AND status = 'processing'",
        )
        .bind(run_id)
        .bind(started)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn stopped_output(&self, run_id: Uuid) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, Option<String>>("SELECT output FROM session_runs WHERE id = $1")
            .bind(run_id)
            .fetch_optional(self.pool())
            .await?
            .flatten())
    }

    pub async fn keep_stopped_output(&self, run_id: Uuid, output: &str) -> Result<bool> {
        let kept = sqlx::query(
            "UPDATE session_runs SET output = $2
             WHERE id = $1 AND kind = ANY($3) AND status IN ('failed', 'cancelled') AND stop_requested_by IS NOT NULL AND output IS NULL",
        )
        .bind(run_id)
        .bind(output)
        .bind(REPLY_KINDS)
        .execute(self.pool())
        .await?;
        Ok(kept.rows_affected() > 0)
    }

    pub async fn record_stopped_reply(
        &self,
        agent: &WorldAgent,
        session: &AgentSession,
        run: &SessionRun,
        by: &str,
        shown: &str,
        place: ReplyPlace,
    ) -> Result<AgentMessage> {
        let note = stopped_note(by);
        let mut meta = json!({ "stopped": true, "stopped_by": by });
        if shown.is_empty() {
            meta["system"] = json!(true);
        }
        let body = if shown.is_empty() { note.as_str() } else { shown };
        if run.kind == "quick" {
            return self.post_quick_message(agent, session, None, body, Some(run.id), meta).await;
        }
        let from_agent = !shown.is_empty();
        let message = self
            .insert_reply(
                NewMessage {
                    agent_id: agent.id,
                    author_kind: if from_agent { "agent" } else { "system" },
                    author_user_id: None,
                    author_agent_id: from_agent.then_some(agent.id),
                    body,
                    session_id: Some(session.id),
                    run_id: Some(run.id),
                    meta: crate::guests::in_thread(meta, place.thread),
                },
                place.reply_to,
            )
            .await?;
        self.announce_stopped_message(agent, &message, "message.created", place.thread).await?;
        Ok(message)
    }

    pub async fn extend_stopped_reply(&self, agent: &WorldAgent, run_id: Uuid, shown: &str) -> Result<()> {
        if shown.is_empty() {
            return Ok(());
        }
        let message = sqlx::query_as::<_, AgentMessage>(
            "UPDATE agent_messages SET body = $2, author_kind = 'agent', author_agent_id = agent_id, meta = meta - 'system'
             WHERE run_id = $1 AND meta->>'stopped' = 'true' AND (author_kind = 'system' OR length(body) < length($2))
             RETURNING *",
        )
        .bind(run_id)
        .bind(shown)
        .fetch_optional(self.pool())
        .await?;
        if let Some(message) = message {
            let thread = message.meta.get("thread_user_id").and_then(Value::as_str).and_then(|id| id.parse().ok());
            self.announce_stopped_message(agent, &message, "message.edited", thread).await?;
        }
        Ok(())
    }

    async fn announce_stopped_message(&self, agent: &WorldAgent, message: &AgentMessage, kind: &str, thread: Option<Uuid>) -> Result<()> {
        let mut event = NewEvent::new(kind).agent(agent.id);
        if let Some(session) = message.session_id {
            event = event.session(session);
        }
        if let Some(run) = message.run_id {
            event = event.run(run);
        }
        let mut payload = json!({
            "message_id": message.id,
            "author": agent.name,
            "author_kind": message.author_kind,
            "body": crate::links::excerpt(&message.body, 400),
            "reply_to": message.reply_to,
            "quiet": true,
        });
        if let Some(quick) = message.meta.get("quick").filter(|id| id.is_string()) {
            payload["quick_session_id"] = quick.clone();
        }
        self.emit(event.payload(crate::guests::in_thread(payload, thread)), None).await?;
        Ok(())
    }

    pub async fn recently_stopped_turns(&self, session_id: Uuid) -> Result<Vec<StoppedTurn>> {
        let runs = sqlx::query_as::<_, (Uuid, String, Option<String>)>(
            "SELECT r.id, r.stop_requested_by,
                    (SELECT m.body FROM agent_messages m WHERE m.run_id = r.id AND m.author_kind = 'agent' AND m.meta->>'stopped' = 'true' LIMIT 1)
             FROM session_runs r
             WHERE r.session_id = $1 AND r.kind = 'turn' AND r.status IN ('failed', 'cancelled') AND r.stop_requested_by IS NOT NULL
               AND r.created_at > COALESCE((SELECT MAX(d.created_at) FROM session_runs d WHERE d.session_id = $1 AND d.kind = 'turn' AND d.status = 'completed'), '-infinity')
             ORDER BY r.created_at DESC LIMIT $2",
        )
        .bind(session_id)
        .bind(RECENT_STOPS)
        .fetch_all(self.pool())
        .await?;
        let mut turns = Vec::new();
        for (run_id, by, shown) in runs.into_iter().rev() {
            let items = sqlx::query_as::<_, InboxItem>(
                "SELECT i.id, i.agent_id, i.kind, i.event_seq, i.payload, i.status, i.attempts, i.created_at
                 FROM agent_inbox i JOIN runner_run_inbox x ON x.inbox_id = i.id
                 WHERE x.run_id = $1 AND i.status = 'done' AND i.error = 'stopped'
                   AND (i.kind <> 'message' OR EXISTS (SELECT 1 FROM agent_messages m WHERE m.id::text = i.payload->>'message_id'))
                 ORDER BY i.id",
            )
            .bind(run_id)
            .fetch_all(self.pool())
            .await?;
            if !items.is_empty() {
                turns.push(StoppedTurn { run_id, by, shown, items });
            }
        }
        Ok(turns)
    }
}

#[cfg(test)]
mod tests {
    use super::shown_text;

    #[test]
    fn a_stopped_reply_keeps_only_what_the_reader_saw() {
        assert_eq!(shown_text("quick", "  Half an answer"), "Half an answer");
        assert_eq!(shown_text("turn", "Looking now.\n<!-- report {\"status\":\"do"), "Looking now.");
        assert_eq!(shown_text("turn", "<!-- actions [{\"type\":\"reply\",\"text\":\"The build is gre"), "The build is gre");
        assert_eq!(shown_text("turn", "<!-- actions [{\"type\":\"start_task\",\"task_id\":\"x\""), "", "work it had not started is never shown as a reply");
        assert_eq!(shown_text("turn", ""), "");
    }
}
