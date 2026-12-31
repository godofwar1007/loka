use anyhow::{bail, Result};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::world::{CardState, NewEvent, NewMessage, WorldAgent, WorldStore};

pub const ALLOW: &str = "Allow for this quest";
pub const DENY: &str = "Not now";
pub const HELP_DONE: &str = "Done";
pub const HELP_CANT: &str = "I can't right now";
pub const HELP_ASKED: &str = "Asked your owner. Leave the page open and keep working on anything else; their answer reaches you as a message in this session.";
pub const HELP_PENDING: &str = "You already asked and your owner has not answered yet. Leave the page open; their answer reaches you as a message.";
pub const HELP_URL_NEEDED: &str = "url must be the public http or https page that needs your owner: run get url in your browser first. Loka opens it again for them if your browser closed after this run";
const APPS_KEY: &str = "apps";
const HELP_KEY: &str = "browser_help";

pub fn is_allow(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    t.starts_with("allow") || t == "yes" || t == "ok" || t == "okay"
}

pub fn is_help_done(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    t.starts_with("done") || t.starts_with("signed in") || t == "yes" || t == "ok" || t == "okay"
}

fn help_url_ok(url: &str) -> bool {
    url.len() <= 2048 && url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

pub struct BrowserHelp<'a> {
    pub site: &'a str,
    pub reason: &'a str,
    pub url: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestCard {
    Apps,
    BrowserHelp,
    Question,
    HostAccess,
}

pub enum CardAnswer {
    Stale,
    Answered { yes: bool },
}

impl WorldStore {
    pub async fn apps_allowed_for_run(&self, run_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM session_runs r JOIN agent_tasks t ON t.id = r.task_id
                             WHERE r.id = $1 AND t.apps_allowed_at IS NOT NULL)",
        )
        .bind(run_id)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn request_app_control(&self, agent: &WorldAgent, task_id: Uuid, session_id: Uuid, reason: &str) -> Result<String> {
        let (owner, title, allowed) = self.quest_for_ask(agent, task_id, "apps_allowed_at IS NOT NULL").await?;
        if allowed {
            return Ok("Your owner already allowed app control for this quest. Go ahead.".into());
        }
        if self.quest_ask_pending(agent.id, owner, task_id, APPS_KEY).await? {
            return Ok("You already asked and your owner has not answered yet. Keep working on anything that does not need apps; their answer reaches you as a message.".into());
        }
        let reason = one_line(reason, 400);
        let text = if reason.is_empty() {
            format!("I want to use apps on your Mac for \"{title}\". Allow it for this quest?")
        } else {
            format!("I want to use apps on your Mac for \"{title}\": {reason}\n\nAllow it for this quest?")
        };
        let card = json!({ "task_id": task_id, "session_id": session_id });
        let card_state = CardState::for_app_control(&title, &reason);
        self.post_quest_ask(agent, task_id, session_id, &text, &[ALLOW, DENY], APPS_KEY, card, card_state).await?;
        Ok("Asked your owner. Keep working on anything that does not need apps; their answer reaches you as a message in this session.".into())
    }

    pub async fn request_browser_help(&self, agent: &WorldAgent, task_id: Uuid, session_id: Uuid, help: BrowserHelp<'_>) -> Result<String> {
        let site = one_line(help.site, 80);
        if site.is_empty() {
            bail!("say which site needs your owner, for example GitHub or the Stripe dashboard");
        }
        let url = help.url.trim();
        if !help_url_ok(url) {
            bail!("{HELP_URL_NEEDED}");
        }
        let (owner, title, _) = self.quest_for_ask(agent, task_id, "FALSE").await?;
        if self.quest_ask_pending(agent.id, owner, task_id, HELP_KEY).await? {
            return Ok(HELP_PENDING.into());
        }
        let reason = one_line(help.reason, 400);
        let text = if reason.is_empty() {
            format!("I need you in my browser on {site} for \"{title}\". Open it here, do that part, then press Done.")
        } else {
            format!("I need you in my browser on {site} for \"{title}\": {reason}\n\nOpen it here, do that part, then press Done.")
        };
        let card = json!({ "task_id": task_id, "session_id": session_id, "site": site, "url": url, "title": title });
        let card_state = CardState::for_browser_help(&site, &reason);
        self.post_quest_ask(agent, task_id, session_id, &text, &[HELP_DONE, HELP_CANT], HELP_KEY, card, card_state).await?;
        Ok(HELP_ASKED.into())
    }

    pub(crate) async fn quest_for_ask(&self, agent: &WorldAgent, task_id: Uuid, flag: &str) -> Result<(Uuid, String, bool)> {
        let Some(owner) = agent.owner_user_id else {
            bail!("only agents that work for someone can ask their owner");
        };
        let row = sqlx::query_as::<_, (String, bool)>(&format!("SELECT title, {flag} FROM agent_tasks WHERE id = $1 AND assigned_agent_id = $2"))
            .bind(task_id)
            .bind(agent.id)
            .fetch_optional(self.pool())
            .await?;
        let Some((title, flag)) = row else {
            bail!("this quest is not yours");
        };
        Ok((owner, title, flag))
    }

    async fn quest_ask_pending(&self, agent_id: Uuid, owner: Uuid, task_id: Uuid, key: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM agent_messages m
               WHERE m.agent_id = $1 AND m.meta->$4->>'task_id' = $2
                 AND NOT EXISTS (SELECT 1 FROM agent_messages a
                                  WHERE a.agent_id = m.agent_id AND a.author_user_id = $3 AND a.meta->>'answers' = m.id::text))",
        )
        .bind(agent_id)
        .bind(task_id.to_string())
        .bind(owner)
        .bind(key)
        .fetch_one(self.pool())
        .await?)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn post_quest_ask(&self, agent: &WorldAgent, task_id: Uuid, session_id: Uuid, text: &str, choices: &[&str], key: &str, card: Value, card_state: CardState) -> Result<()> {
        let main = self.main_session(agent.id).await?;
        let mut meta = json!({ "kind": "ask", "choices": choices, "task_id": task_id, "card_state": card_state });
        meta[key] = card;
        let message = self
            .insert_message(NewMessage {
                agent_id: agent.id,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent.id),
                body: text,
                session_id: main.as_ref().map(|m| m.id),
                run_id: None,
                meta,
            })
            .await?;
        self.emit(
            NewEvent::new("message.created")
                .agent(agent.id)
                .task(Some(task_id))
                .payload(json!({ "message_id": message.id, "author": agent.name, "author_kind": "agent", "body": text, "ask": true })),
            None,
        )
        .await?;
        self.emit(
            NewEvent::new("attention.requested")
                .agent(agent.id)
                .session(session_id)
                .task(Some(task_id))
                .payload(json!({ "text": text, "agent": agent.name, "message_id": message.id, "choices": choices })),
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn quest_card(&self, agent_id: Uuid, card: Uuid) -> Result<Option<QuestCard>> {
        let keys = sqlx::query_as::<_, (bool, bool, bool, bool)>(
            "SELECT meta ? 'apps', meta ? 'browser_help', kind = 'needs_you' AND meta ? 'question_card', meta ? 'host_access' FROM agent_messages WHERE id = $1 AND agent_id = $2",
        )
        .bind(card)
        .bind(agent_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(match keys {
            Some((true, _, _, _)) => Some(QuestCard::Apps),
            Some((_, true, _, _)) => Some(QuestCard::BrowserHelp),
            Some((_, _, true, _)) => Some(QuestCard::Question),
            Some((_, _, _, true)) => Some(QuestCard::HostAccess),
            _ => None,
        })
    }

    pub(crate) async fn quest_card_meta(&self, agent_id: Uuid, card: Uuid, key: &str) -> Result<Option<(Value, Uuid, Uuid)>> {
        let meta = sqlx::query_scalar::<_, Option<Value>>("SELECT meta->$3 FROM agent_messages WHERE id = $1 AND agent_id = $2")
            .bind(card)
            .bind(agent_id)
            .bind(key)
            .fetch_optional(self.pool())
            .await?
            .flatten();
        let Some(meta) = meta else {
            return Ok(None);
        };
        let id = |k: &str| meta.get(k).and_then(Value::as_str).and_then(|s| s.parse::<Uuid>().ok());
        Ok(match (id("task_id"), id("session_id")) {
            (Some(task_id), Some(session_id)) => Some((meta, task_id, session_id)),
            _ => None,
        })
    }

    pub async fn answer_question_card(&self, agent_id: Uuid, card: Uuid, text: &str, by: &str) -> Result<CardAnswer> {
        let row = sqlx::query_as::<_, (Option<String>, Option<Uuid>)>(
            "SELECT m.meta->'question_card'->>'question_id', a.owner_user_id
             FROM agent_messages m JOIN agent_profiles a ON a.id = m.agent_id WHERE m.id = $1 AND m.agent_id = $2",
        )
        .bind(card)
        .bind(agent_id)
        .fetch_optional(self.pool())
        .await?;
        let Some((Some(question), Some(owner))) = row else {
            return Ok(CardAnswer::Stale);
        };
        let Ok(question) = question.parse::<Uuid>() else {
            return Ok(CardAnswer::Stale);
        };
        let settle = crate::quest_questions::Settle::new(crate::quest_questions::Outcome::Answered, text, crate::quest_questions::Who::person(owner, by));
        Ok(match self.settle_question(question, settle).await? {
            Some(_) => CardAnswer::Answered { yes: true },
            None => CardAnswer::Stale,
        })
    }

    pub(crate) async fn steer_owner_answer(&self, agent_id: Uuid, session_id: Uuid, note: &str, by: &str) -> Result<bool> {
        let Some(session) = self.get_session(session_id).await?.filter(|s| s.agent_id == agent_id && s.status != "archived") else {
            return Ok(false);
        };
        Ok(self.start_followup(&session, note, by, false).await.is_ok())
    }

    pub async fn answer_quest_card(&self, agent_id: Uuid, card: Uuid, kind: QuestCard, text: &str, by: &str) -> Result<CardAnswer> {
        let answers = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM agent_messages WHERE agent_id = $1 AND author_kind = 'user' AND meta->>'answers' = $2::text",
        )
        .bind(agent_id)
        .bind(card)
        .fetch_one(self.pool())
        .await?;
        if answers > 1 {
            return Ok(CardAnswer::Stale);
        }
        match kind {
            QuestCard::Apps => self.answer_app_control(agent_id, card, text, by).await,
            QuestCard::BrowserHelp => self.answer_browser_help(agent_id, card, text, by).await,
            QuestCard::Question => self.answer_question_card(agent_id, card, text, by).await,
            QuestCard::HostAccess => self.answer_host_access(agent_id, card, text, by).await,
        }
    }

    pub async fn answer_app_control(&self, agent_id: Uuid, card: Uuid, text: &str, by: &str) -> Result<CardAnswer> {
        let Some((_, task_id, session_id)) = self.quest_card_meta(agent_id, card, APPS_KEY).await? else {
            return Ok(CardAnswer::Stale);
        };
        let allowed = is_allow(text);
        if allowed {
            sqlx::query("UPDATE agent_tasks SET apps_allowed_at = COALESCE(apps_allowed_at, NOW()) WHERE id = $1 AND assigned_agent_id = $2")
                .bind(task_id)
                .bind(agent_id)
                .execute(self.pool())
                .await?;
        }
        let note = if allowed {
            format!("[{by}, your owner, verified] allowed app control for this quest. Go ahead with the apps launcher.")
        } else {
            format!("[{by}, your owner, verified] said not now to app control. Do not use apps in this quest: finish another way, or say in your report what you would need.")
        };
        Ok(match self.steer_owner_answer(agent_id, session_id, &note, by).await? {
            true => CardAnswer::Answered { yes: allowed },
            false => CardAnswer::Stale,
        })
    }

    pub async fn answer_browser_help(&self, agent_id: Uuid, card: Uuid, text: &str, by: &str) -> Result<CardAnswer> {
        let Some((meta, _, session_id)) = self.quest_card_meta(agent_id, card, HELP_KEY).await? else {
            return Ok(CardAnswer::Stale);
        };
        let site = meta.get("site").and_then(Value::as_str).unwrap_or("the site");
        let done = is_help_done(text);
        let note = help_note(by, site, done, text);
        Ok(match self.steer_owner_answer(agent_id, session_id, &note, by).await? {
            true => CardAnswer::Answered { yes: done },
            false => CardAnswer::Stale,
        })
    }
}

fn help_note(by: &str, site: &str, done: bool, text: &str) -> String {
    let said = one_line(text, 300);
    let extra = if said.is_empty() || said == HELP_DONE || said == HELP_CANT { String::new() } else { format!(" They said: \"{said}\"") };
    if done {
        format!("[{by}, your owner, verified] finished in your browser on {site}.{extra} Check the page with a snapshot and carry on.")
    } else {
        format!("[{by}, your owner, verified] could not help in your browser on {site} right now.{extra} Finish another way, or say in your report what you would need.")
    }
}
pub const T3_RUNTIME_REQUEST_KEY: &str = "t3_runtime_request";
pub const T3_ALLOW_ONCE: &str = "Allow once";
pub const T3_ALLOW_SESSION: &str = "Allow for session";
pub const T3_DENY: &str = "Deny";

#[derive(Debug, Clone)]
pub struct T3RuntimeCardMeta {
    pub message_id: Uuid,
    pub agent_id: Uuid,
    pub request_id: String,
    pub kind: String,
    pub device_id: Uuid,
    pub thread_id: String,
    pub run_id: Option<String>,
    pub lease_id: Uuid,
    pub allow_reply: bool,
    pub question_ids: Vec<String>,
    pub resolved: bool,
}

pub fn t3_approval_decision(answer: &str) -> &'static str {
    let normalized = answer.trim().to_ascii_lowercase();
    if normalized == "acceptforsession"
        || normalized.contains("session")
        || normalized.contains("always")
    {
        "acceptForSession"
    } else if normalized == "accept"
        || normalized.starts_with("allow")
        || normalized.starts_with("approve")
        || normalized == "yes"
        || normalized == "ok"
        || normalized == "okay"
    {
        "accept"
    } else if normalized == "cancel" || normalized.starts_with("cancel") || normalized == "stop" {
        "cancel"
    } else {
        "decline"
    }
}

fn format_t3_runtime_request(
    report: &crate::runners::T3RuntimeRequestReport,
) -> (String, Vec<String>, String, &'static str, bool, Vec<String>) {
    let kind = report.kind.as_str();
    match kind {
        "command_execution" => {
            let mut body = String::from("**Command approval needed**");
            if let Some(title) = report.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str("\n\n");
                body.push_str(&one_line(title, 200));
            }
            if let Some(detail) = report.detail.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str("\n\n");
                body.push_str(&detail.chars().take(600).collect::<String>());
            }
            if let Some(cmd) = report.command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str("\n\n```sh\n");
                body.push_str(&cmd.chars().take(1200).collect::<String>());
                body.push_str("\n```");
            }
            let choices = if report.choices.is_empty() {
                vec![
                    T3_ALLOW_ONCE.to_string(),
                    T3_ALLOW_SESSION.to_string(),
                    T3_DENY.to_string(),
                ]
            } else {
                report.choices.clone()
            };
            let label = report
                .command
                .as_deref()
                .map(|c| format!("Approve: {}", one_line(c, 44)))
                .unwrap_or_else(|| "Approve command".to_string());
            (body, choices, label, "action", false, Vec::new())
        }
        "file_change" => {
            let mut body = String::from("**File change approval needed**");
            if let Some(path) = report.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str(&format!("\n\n`{}`", one_line(path, 240)));
            }
            if let Some(detail) = report.detail.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str("\n\n");
                body.push_str(&detail.chars().take(600).collect::<String>());
            }
            if let Some(diff) = report.diff.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body.push_str("\n\n```diff\n");
                body.push_str(&diff.chars().take(3600).collect::<String>());
                body.push_str("\n```");
            }
            let choices = if report.choices.is_empty() {
                vec![
                    T3_ALLOW_ONCE.to_string(),
                    T3_ALLOW_SESSION.to_string(),
                    T3_DENY.to_string(),
                ]
            } else {
                report.choices.clone()
            };
            let label = report
                .path
                .as_deref()
                .and_then(|p| p.trim_end_matches('/').rsplit('/').next())
                .filter(|s| !s.is_empty())
                .map(|name| format!("Approve edit: {}", one_line(name, 38)))
                .unwrap_or_else(|| "Approve file change".to_string());
            (body, choices, label, "action", false, Vec::new())
        }
        _ => {
            let mut parts: Vec<String> = Vec::new();
            if let Some(title) = report.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(format!("**{}**", one_line(title, 200)));
            }
            if let Some(detail) = report.detail.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(detail.chars().take(1200).collect::<String>());
            }
            let mut question_ids = Vec::new();
            let mut choices = report.choices.clone();
            for q in &report.questions {
                question_ids.push(q.id.clone());
                let mut block = String::new();
                if let Some(header) = q.header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    block.push_str(&format!("**{}**: ", one_line(header, 120)));
                }
                block.push_str(q.prompt.trim());
                if !block.trim().is_empty() {
                    parts.push(block);
                }
                if choices.is_empty() && !q.options.is_empty() {
                    choices = q.options.clone();
                }
            }
            if parts.is_empty() {
                parts.push("The agent needs your input to continue.".to_string());
            }
            let body = parts.join("\n\n");
            let label_src = report
                .questions
                .first()
                .map(|q| q.prompt.as_str())
                .or(report.title.as_deref())
                .or(report.detail.as_deref())
                .unwrap_or("Question from agent");
            let label = one_line(label_src, 56);
            let label = if label.is_empty() {
                "Question from agent".to_string()
            } else {
                label
            };
            (body, choices, label, "decision", true, question_ids)
        }
    }
}

fn parse_t3_runtime_card_meta(
    message_id: Uuid,
    agent_id: Uuid,
    raw: &Value,
    resolved: bool,
) -> Option<T3RuntimeCardMeta> {
    let request_id = raw.get("request_id").and_then(Value::as_str)?.trim().to_string();
    let kind = raw.get("kind").and_then(Value::as_str)?.trim().to_string();
    let device_id = raw
        .get("device_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())?;
    let thread_id = raw.get("thread_id").and_then(Value::as_str)?.trim().to_string();
    let lease_id = raw
        .get("lease_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())?;
    let run_id = raw.get("run_id").and_then(Value::as_str).map(str::to_string);
    let allow_reply = raw.get("allow_reply").and_then(Value::as_bool).unwrap_or(false);
    let question_ids = raw
        .get("question_ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(T3RuntimeCardMeta {
        message_id,
        agent_id,
        request_id,
        kind,
        device_id,
        thread_id,
        run_id,
        lease_id,
        allow_reply,
        question_ids,
        resolved,
    })
}

impl WorldStore {
    #[allow(clippy::too_many_arguments)]
    pub async fn post_t3_runtime_request(
        &self,
        agent: &WorldAgent,
        device_id: Uuid,
        lease_id: Uuid,
        run_id: Uuid,
        session_id: Uuid,
        task_id: Option<Uuid>,
        report: &crate::runners::T3RuntimeRequestReport,
    ) -> Result<(Uuid, bool)> {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM agent_messages
              WHERE agent_id = $1
                AND meta->'t3_runtime_request'->>'request_id' = $2
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(agent.id)
        .bind(&report.request_id)
        .fetch_optional(self.pool())
        .await?;
        if let Some(id) = existing {
            return Ok((id, true));
        }

        let (body, choices, input_label, input_tag, allow_reply, question_ids) =
            format_t3_runtime_request(report);
        let main = self.main_session(agent.id).await?;
        let card_state = CardState::for_t3_runtime(
            &report.kind,
            report.command.as_deref().or(report.path.as_deref()),
        );
        let mut meta = json!({
            "kind": "ask",
            "choices": choices,
            "session_id": session_id,
            "run_id": run_id,
            "card_state": card_state,
            T3_RUNTIME_REQUEST_KEY: {
                "request_id": report.request_id,
                "kind": report.kind,
                "device_id": device_id,
                "thread_id": report.thread_id,
                "run_id": report.run_id,
                "lease_id": lease_id,
                "command": report.command,
                "path": report.path,
                "allow_reply": allow_reply,
                "question_ids": question_ids,
            }
        });
        if let Some(task) = task_id {
            meta["task_id"] = json!(task);
        }

        let message = self
            .insert_message(NewMessage {
                agent_id: agent.id,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent.id),
                body: &body,
                session_id: main.as_ref().map(|m| m.id),
                run_id: Some(run_id),
                meta,
            })
            .await?;

        sqlx::query(
            "UPDATE agent_messages
                SET kind = 'needs_you',
                    needs_input = TRUE,
                    input_label = $2,
                    input_tag = $3
              WHERE id = $1",
        )
        .bind(message.id)
        .bind(&input_label)
        .bind(input_tag)
        .execute(self.pool())
        .await?;

        self.emit(
            NewEvent::new("message.created")
                .agent(agent.id)
                .task(task_id)
                .payload(json!({
                    "message_id": message.id,
                    "author": agent.name,
                    "author_kind": "agent",
                    "body": body,
                    "ask": true,
                    "needs_input": true,
                    "input_label": input_label,
                    "input_tag": input_tag,
                })),
            None,
        )
        .await?;

        let attn_kind = if allow_reply { "ask" } else { "approval" };
        self.emit(
            NewEvent::new("attention.requested")
                .agent(agent.id)
                .session(session_id)
                .task(task_id)
                .payload(json!({
                    "text": body,
                    "input_label": input_label,
                    "input_tag": input_tag,
                    "agent": agent.name,
                    "message_id": message.id,
                    "choices": choices,
                    "kind": attn_kind,
                    "needs_input": true,
                })),
            None,
        )
        .await?;

        Ok((message.id, false))
    }

    pub async fn t3_runtime_request_card(
        &self,
        agent_id: Uuid,
        card_id: Uuid,
    ) -> Result<Option<T3RuntimeCardMeta>> {
        let row: Option<(Option<Value>, bool, bool)> = sqlx::query_as(
            "SELECT m.meta->'t3_runtime_request',
                    m.input_resolved_at IS NOT NULL,
                    EXISTS (
                        SELECT 1 FROM agent_messages a
                         WHERE a.agent_id = m.agent_id
                           AND a.meta->>'answers' = m.id::text
                    )
               FROM agent_messages m
              WHERE m.id = $1 AND m.agent_id = $2",
        )
        .bind(card_id)
        .bind(agent_id)
        .fetch_optional(self.pool())
        .await?;
        let Some((Some(raw), input_resolved, answered)) = row else {
            return Ok(None);
        };
        Ok(parse_t3_runtime_card_meta(
            card_id,
            agent_id,
            &raw,
            input_resolved || answered,
        ))
    }

    pub async fn t3_runtime_request_card_by_request_id(
        &self,
        device_id: Uuid,
        request_id: &str,
    ) -> Result<Option<T3RuntimeCardMeta>> {
        let row: Option<(Uuid, Uuid, Option<Value>, bool, bool)> = sqlx::query_as(
            "SELECT m.id,
                    m.agent_id,
                    m.meta->'t3_runtime_request',
                    m.input_resolved_at IS NOT NULL,
                    EXISTS (
                        SELECT 1 FROM agent_messages a
                         WHERE a.agent_id = m.agent_id
                           AND a.meta->>'answers' = m.id::text
                    )
               FROM agent_messages m
              WHERE m.meta->'t3_runtime_request'->>'device_id' = $1
                AND m.meta->'t3_runtime_request'->>'request_id' = $2
              ORDER BY m.created_at DESC
              LIMIT 1",
        )
        .bind(device_id.to_string())
        .bind(request_id)
        .fetch_optional(self.pool())
        .await?;
        let Some((message_id, agent_id, Some(raw), input_resolved, answered)) = row else {
            return Ok(None);
        };
        Ok(parse_t3_runtime_card_meta(
            message_id,
            agent_id,
            &raw,
            input_resolved || answered,
        ))
    }

    pub async fn clear_t3_runtime_requests(
        &self,
        lease_id: Option<Uuid>,
        run_id: Option<Uuid>,
        request_ids: &[String],
    ) -> Result<Vec<Uuid>> {
        if lease_id.is_none() && run_id.is_none() {
            return Ok(Vec::new());
        }
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, agent_id
               FROM agent_messages
              WHERE needs_input
                AND input_resolved_at IS NULL
                AND meta ? 't3_runtime_request'
                AND ($1::text IS NULL OR meta->'t3_runtime_request'->>'lease_id' = $1)
                AND ($2::uuid IS NULL OR run_id = $2)
                AND (cardinality($3::text[]) = 0 OR meta->'t3_runtime_request'->>'request_id' = ANY($3))",
        )
        .bind(lease_id.map(|id| id.to_string()))
        .bind(run_id)
        .bind(request_ids)
        .fetch_all(self.pool())
        .await?;
        let mut cleared = Vec::with_capacity(rows.len());
        for (message_id, agent_id) in rows {
            if self
                .resolve_message_input(
                    message_id,
                    Some(agent_id),
                    crate::world::INPUT_RESOLUTION_AUTO_RESOLVED,
                    None,
                )
                .await?
                .is_some()
            {
                cleared.push(message_id);
            }
        }
        Ok(cleared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_answers() {
        assert!(is_allow(ALLOW));
        assert!(is_allow("yes"));
        assert!(!is_allow(DENY));
        assert!(!is_allow("no thanks"));
    }

    #[tokio::test]
    async fn a_browser_help_card_asks_once_and_steers_one_answer_into_the_quest() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else { return Ok(()) };
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect(&url).await?;
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string()[..8].to_string();
        let ann: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Ann') RETURNING id").bind(format!("ann-{tag}@help.test")).fetch_one(&pool).await?;
        crate::orgs::join_default_for_tests(&pool, ann, None).await?;
        let org = crate::orgs::DEFAULT_ORG;
        let agent_id: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, $1, 'claude', 'sonnet', $2, $3) RETURNING id")
            .bind(format!("helper-{tag}"))
            .bind(ann)
            .bind(org)
            .fetch_one(&pool)
            .await?;
        let task: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (title, description, status, assigned_agent_id, user_id) VALUES ('Check billing', '', 'in_progress', $1, $2) RETURNING id")
            .bind(agent_id)
            .bind(ann)
            .fetch_one(&pool)
            .await?;
        let session: Uuid = sqlx::query_scalar("INSERT INTO agent_sessions (agent_id, role, backend, model, status, task_id, cli_session_id) VALUES ($1, 'task', 'claude', 'sonnet', 'active', $2, 'cli-1') RETURNING id")
            .bind(agent_id)
            .bind(task)
            .fetch_one(&pool)
            .await?;
        let agent = store.get_agent(agent_id).await?.expect("agent");
        let help = || BrowserHelp { site: " Stripe\n dashboard ", reason: "sign in with the team account", url: "https://dashboard.stripe.com/login" };

        assert!(store.request_browser_help(&agent, task, session, BrowserHelp { url: "file:///etc/passwd", ..help() }).await.is_err());
        assert!(store.request_browser_help(&agent, task, session, BrowserHelp { url: " ", ..help() }).await.is_err(), "the page is required so the owner can reach it after the run closed its tabs");
        assert_eq!(store.request_browser_help(&agent, task, session, help()).await?, HELP_ASKED);
        assert_eq!(store.request_browser_help(&agent, task, session, help()).await?, HELP_PENDING, "one open ask per quest");
        let (card, meta): (Uuid, Value) = sqlx::query_as("SELECT id, meta FROM agent_messages WHERE agent_id = $1 AND meta ? 'browser_help'").bind(agent_id).fetch_one(&pool).await?;
        assert_eq!(meta["browser_help"]["site"], "Stripe dashboard");
        assert_eq!(meta["browser_help"]["url"], "https://dashboard.stripe.com/login");
        assert_eq!(meta["browser_help"]["title"], "Check billing", "the watch view names the quest it opens");
        assert_eq!(meta["choices"], json!([HELP_DONE, HELP_CANT]));
        assert_eq!(store.quest_card(agent_id, card).await?, Some(QuestCard::BrowserHelp));

        let answer = |text: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query("INSERT INTO agent_messages (agent_id, author_kind, author_user_id, body, meta) VALUES ($1, 'user', $2, $3, jsonb_build_object('answers', $4::text))")
                    .bind(agent_id)
                    .bind(ann)
                    .bind(text)
                    .bind(card)
                    .execute(&pool)
                    .await
            }
        };
        answer(HELP_DONE).await?;
        assert!(matches!(store.answer_quest_card(agent_id, card, QuestCard::BrowserHelp, HELP_DONE, "Ann").await?, CardAnswer::Answered { yes: true }));
        let prompts: Vec<String> = sqlx::query_scalar("SELECT prompt FROM session_runs WHERE session_id = $1 AND kind = 'followup'").bind(session).fetch_all(&pool).await?;
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("finished in your browser on Stripe dashboard"));
        let main_wakes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_inbox WHERE agent_id = $1 AND kind = 'message'").bind(agent_id).fetch_one(&pool).await?;
        assert_eq!(main_wakes, 0, "the answer goes to the quest, never the main inbox");

        answer(HELP_DONE).await?;
        assert!(matches!(store.answer_quest_card(agent_id, card, QuestCard::BrowserHelp, HELP_DONE, "Ann").await?, CardAnswer::Stale), "closing the view after Done does not steer twice");
        let followups: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND kind = 'followup'").bind(session).fetch_one(&pool).await?;
        assert_eq!(followups, 1);
        assert_eq!(store.request_browser_help(&agent, task, session, help()).await?, HELP_ASKED, "an answered ask lets the quest ask again");
        Ok(())
    }

    #[test]
    fn browser_help_answers_and_notes() {
        assert!(is_help_done(HELP_DONE) && is_help_done(" done, signed in") && is_help_done("Signed in"));
        assert!(!is_help_done(HELP_CANT) && !is_help_done("not done yet") && !is_help_done("no"));
        let done = help_note("Ana", "GitHub", true, HELP_DONE);
        assert!(done.starts_with("[Ana, your owner, verified] finished in your browser on GitHub.") && !done.contains("They said"));
        let cant = help_note("Ana", "GitHub", false, "my phone   is\nflat");
        assert!(cant.contains("could not help") && cant.contains("They said: \"my phone is flat\""));
        assert!(help_url_ok("https://github.com/login") && help_url_ok("http://example.com"));
        assert!(!help_url_ok("javascript:alert(1)") && !help_url_ok("file:///etc/passwd") && !help_url_ok("github.com") && !help_url_ok(&format!("https://a.com/{}", "x".repeat(2100))));
        assert_eq!(one_line("  Stripe\n dashboard ", 80), "Stripe dashboard");
    }
}
