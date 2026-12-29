use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::world::{AgentMessage, NewEvent, NewMessage, RuleTargets, WorldAgent, WorldRule, WorldStore};

pub const CAPABILITIES: &[&str] = &["quest", "rules", "schedules", "pages", "tools"];

pub const RULE_OFFER_MAX_CHARS: usize = 500;
pub const RULE_REASON_MAX_CHARS: usize = 140;

pub const OUTCOME_KEY_MAX_CHARS: usize = 48;
pub const OUTCOME_TITLE_MAX_CHARS: usize = 80;
pub const OUTCOME_SUMMARY_MAX_CHARS: usize = 200;
pub const OUTCOME_LABEL_MAX_CHARS: usize = 32;
pub const OUTCOME_MESSAGE_MAX_CHARS: usize = 300;
pub const OUTCOME_OFFERS_OPEN_MAX: i64 = 2;

const TOOL_JARGON: &[&str] = &[
    "create_schedule",
    "update_schedule",
    "delete_schedule",
    "set_reviewer",
    "set_rule",
    "create_task",
    "start_task",
    "update_task",
    "create_agent",
    "update_agent",
    "install_skill",
    "install_mcp_server",
    "add_feed",
    "update_feed",
    "offer_rule",
    "offer_outcome",
    "offer_memory",
    "show_ui",
    "show_media",
    "write_report",
    "set_up_starter_team",
    "find_tools",
    "use_tool",
    "setup_status",
    "manage_tabs",
    "subscribe_watch",
    "add_todo",
    "set_timer",
    "make_list",
    "mcp_",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserProgress {
    pub tried: Vec<String>,
    pub untried: Vec<String>,
    pub teach_me_dismissed: bool,
    pub offers_seen: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredProgress {
    #[serde(default)]
    tried: Vec<String>,
    #[serde(default)]
    teach_me_dismissed: bool,
    #[serde(default)]
    offers_seen: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleOffer {
    pub body: String,
    pub scope: String,
    pub target: String,
    pub agent_id: Uuid,
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleOfferAnswer {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct RuleOfferOutcome {
    pub message: AgentMessage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<WorldRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutcomeOffer {
    pub key: String,
    pub title: String,
    pub summary: String,
    pub accept_label: String,
    pub accept_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutcomeOfferAnswer {
    pub status: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutcomeOfferOutcome {
    pub message: AgentMessage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<AgentMessage>,
}

fn plain(text: &str) -> String {
    text.replace('\u{2014}', " - ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn canonical_capability(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_ascii_lowercase();
    CAPABILITIES.iter().copied().find(|&known| known == key)
}

pub fn merge_progress(stored: &Value, inferred: &[&str]) -> UserProgress {
    let parsed: StoredProgress = serde_json::from_value(stored.clone()).unwrap_or_default();
    let mut tried = Vec::new();
    for &cap in CAPABILITIES {
        let has_inferred = inferred.contains(&cap);
        let has_stored = parsed.tried.iter().any(|item| canonical_capability(item) == Some(cap));
        if has_inferred || has_stored {
            tried.push(cap.to_string());
        }
    }
    let untried = CAPABILITIES
        .iter()
        .filter(|&&cap| !tried.iter().any(|seen| seen == cap))
        .map(|cap| (*cap).to_string())
        .collect();
    let mut offers_seen = Vec::new();
    for item in parsed.offers_seen {
        if let Ok(clean) = clean_outcome_key(&item) {
            if !offers_seen.iter().any(|seen| seen == &clean) {
                offers_seen.push(clean);
            }
        }
    }
    UserProgress {
        tried,
        untried,
        teach_me_dismissed: parsed.teach_me_dismissed,
        offers_seen,
    }
}

pub fn clean_rule_offer_body(raw: &str) -> Result<String> {
    let text = plain(raw);
    let text = text.trim().trim_start_matches(['-', '*', ' ']).trim().to_string();
    if text.is_empty() {
        bail!("Rule text cannot be empty.");
    }
    if text.chars().count() > RULE_OFFER_MAX_CHARS {
        bail!("Keep the rule under {RULE_OFFER_MAX_CHARS} characters.");
    }
    Ok(text)
}

pub fn clean_rule_offer_reason(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let text = plain(raw);
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > RULE_REASON_MAX_CHARS {
        bail!("Keep the reason under {RULE_REASON_MAX_CHARS} characters.");
    }
    Ok(Some(text))
}

pub fn clean_rule_scope(raw: Option<&str>) -> Result<&'static str> {
    match raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("all") {
        "all" => Ok("all"),
        "talk" => Ok("talk"),
        "work" => Ok("work"),
        _ => bail!("Rule scope must be all, talk or work."),
    }
}

pub fn clean_rule_target(raw: Option<&str>) -> Result<&'static str> {
    match raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("agent") {
        "agent" => Ok("agent"),
        "all" => Ok("all"),
        "org" => Ok("org"),
        _ => bail!("Rule target must be agent, all or org."),
    }
}

pub fn clean_outcome_key(raw: &str) -> Result<String> {
    let key: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let key = key.trim_matches(['_', '-']).to_string();
    if key.is_empty() || key.len() > OUTCOME_KEY_MAX_CHARS {
        bail!("Offer key must be 1 to {OUTCOME_KEY_MAX_CHARS} characters.");
    }
    Ok(key)
}

pub fn has_tool_jargon(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if TOOL_JARGON.iter().any(|term| lower.contains(term)) {
        return true;
    }
    lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|word| {
        word.contains('_')
            && word.len() >= 5
            && word.starts_with(|c: char| c.is_ascii_lowercase())
            && word.ends_with(|c: char| c.is_ascii_lowercase())
    })
}

pub fn validate_outcome_offer(
    key: &str,
    title: &str,
    summary: &str,
    accept_label: Option<&str>,
    accept_message: &str,
) -> Result<OutcomeOffer> {
    let key = clean_outcome_key(key)?;
    let title = plain(title);
    let summary = plain(summary);
    let accept_label = plain(accept_label.unwrap_or("Set this up"));
    let accept_message = plain(accept_message);
    if title.is_empty() || title.chars().count() > OUTCOME_TITLE_MAX_CHARS {
        bail!("Offer title must be 1 to {OUTCOME_TITLE_MAX_CHARS} characters.");
    }
    if summary.is_empty() || summary.chars().count() > OUTCOME_SUMMARY_MAX_CHARS {
        bail!("Offer summary must be 1 to {OUTCOME_SUMMARY_MAX_CHARS} characters.");
    }
    if accept_label.is_empty() || accept_label.chars().count() > OUTCOME_LABEL_MAX_CHARS {
        bail!("Accept label must be 1 to {OUTCOME_LABEL_MAX_CHARS} characters.");
    }
    if accept_message.is_empty() || accept_message.chars().count() > OUTCOME_MESSAGE_MAX_CHARS {
        bail!("Accept message must be 1 to {OUTCOME_MESSAGE_MAX_CHARS} characters.");
    }
    if has_tool_jargon(&title) || has_tool_jargon(&summary) || has_tool_jargon(&accept_label) {
        bail!("Write outcome offers in plain language for people, without internal tool names.");
    }
    Ok(OutcomeOffer {
        key,
        title,
        summary,
        accept_label,
        accept_message,
    })
}

pub fn onboarding_offer_hint(progress: &UserProgress) -> String {
    if progress.untried.is_empty() {
        return String::new();
    }
    let untried = progress
        .untried
        .iter()
        .map(|cap| match cap.as_str() {
            "quest" => "delegated quests",
            "rules" => "saved preferences",
            "schedules" => "automatic watches or schedules",
            "pages" => "pages or shared workspaces",
            "tools" => "Run commands or live terminal",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(", ");
    let skip = if progress.offers_seen.is_empty() {
        String::new()
    } else {
        format!(" Already offered (never repeat): {}.", progress.offers_seen.join(", "))
    };
    format!(
        "[untried Loka flows: {untried}] Only when it directly fits this turn, you may call offer_outcome once in plain outcome words (zero tool names) or offer_rule when your person states a standing preference.{skip}"
    )
}

impl WorldStore {
    pub async fn user_progress(&self, user_id: Uuid, org: Option<Uuid>) -> Result<UserProgress> {
        let stored: Option<Value> = sqlx::query_scalar("SELECT COALESCE(loka_progress, '{}'::jsonb) FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(self.pool())
            .await?;
        let Some(stored) = stored else {
            return Ok(UserProgress::default());
        };
        let current = merge_progress(&stored, &[]);
        if current.untried.is_empty() {
            return Ok(current);
        }
        let check_quest = current.untried.iter().any(|c| c == "quest");
        let check_rules = current.untried.iter().any(|c| c == "rules");
        let check_schedules = current.untried.iter().any(|c| c == "schedules");
        let check_pages = current.untried.iter().any(|c| c == "pages");
        let check_tools = current.untried.iter().any(|c| c == "tools");
        let (has_quest, has_rules, has_schedules, has_pages, has_tools): (bool, bool, bool, bool, bool) = sqlx::query_as(
            "SELECT
               $3::bool AND (
                 EXISTS (SELECT 1 FROM agent_tasks WHERE user_id = $1)
                 OR EXISTS (
                   SELECT 1 FROM agent_tasks t
                   JOIN agent_profiles a ON a.id = t.assigned_agent_id
                   WHERE a.owner_user_id = $1
                 )
               ),
               $4::bool AND EXISTS (
                 SELECT 1 FROM world_rules WHERE user_id = $1
               ),
               $5::bool AND (
                 EXISTS (SELECT 1 FROM schedules s JOIN agent_profiles a ON a.id = s.agent_id WHERE a.owner_user_id = $1)
                 OR EXISTS (SELECT 1 FROM agent_feeds f JOIN agent_profiles a ON a.id = f.agent_id WHERE a.owner_user_id = $1)
                 OR EXISTS (SELECT 1 FROM agent_subscriptions w JOIN agent_profiles a ON a.id = w.agent_id WHERE a.owner_user_id = $1 AND (w.match <> '{}'::jsonb OR w.task_id IS NOT NULL))
               ),
               $6::bool AND EXISTS (
                 SELECT 1 FROM world_reports WHERE owner_user_id = $1 AND ($2::uuid IS NULL OR org_id = $2)
                   AND NOT (author_agent_id IS NOT NULL AND $8 = ANY(tags) AND title = $9)
               ),
               $7::bool AND (
                 EXISTS (SELECT 1 FROM shell_runs WHERE owner_user_id = $1)
                 OR EXISTS (SELECT 1 FROM terminal_sessions WHERE owner_user_id = $1)
                 OR EXISTS (SELECT 1 FROM world_host_grants WHERE owner_user_id = $1)
               )",
        )
        .bind(user_id)
        .bind(org)
        .bind(check_quest)
        .bind(check_rules)
        .bind(check_schedules)
        .bind(check_pages)
        .bind(check_tools)
        .bind(crate::onboarding::WELCOME_TAG)
        .bind(crate::onboarding::WELCOME_TITLE)
        .fetch_one(self.pool())
        .await?;
        let mut inferred = Vec::new();
        if has_quest {
            inferred.push("quest");
        }
        if has_rules {
            inferred.push("rules");
        }
        if has_schedules {
            inferred.push("schedules");
        }
        if has_pages {
            inferred.push("pages");
        }
        if has_tools {
            inferred.push("tools");
        }
        if !inferred.is_empty() {
            for cap in &inferred {
                let _ = self.record_tried_feature(user_id, cap).await;
            }
        }
        Ok(merge_progress(&stored, &inferred))
    }

    pub async fn set_teach_me_dismissed(&self, user_id: Uuid, dismissed: bool) -> Result<()> {
        sqlx::query(
            "UPDATE users
             SET loka_progress = jsonb_set(COALESCE(loka_progress, '{}'::jsonb), '{teach_me_dismissed}', to_jsonb($2::bool), true)
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(dismissed)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn record_tried_feature(&self, user_id: Uuid, feature: &str) -> Result<bool> {
        let Some(cap) = canonical_capability(feature) else {
            return Ok(false);
        };
        sqlx::query(
            "UPDATE users
             SET loka_progress = jsonb_set(
               COALESCE(loka_progress, '{}'::jsonb),
               '{tried}',
               CASE
                 WHEN COALESCE(loka_progress->'tried', '[]'::jsonb) @> to_jsonb(ARRAY[$2::text])
                   THEN COALESCE(loka_progress->'tried', '[]'::jsonb)
                 ELSE COALESCE(loka_progress->'tried', '[]'::jsonb) || to_jsonb($2::text)
               END,
               true
             )
             WHERE id = $1",
        )
        .bind(user_id)
        .bind(cap)
        .execute(self.pool())
        .await?;
        Ok(true)
    }

    pub async fn mark_offer_seen(&self, user_id: Uuid, key: &str) -> Result<bool> {
        let key = clean_outcome_key(key)?;
        let inserted: Option<bool> = sqlx::query_scalar(
            "UPDATE users
             SET loka_progress = jsonb_set(
               COALESCE(loka_progress, '{}'::jsonb),
               '{offers_seen}',
               COALESCE(loka_progress->'offers_seen', '[]'::jsonb) || to_jsonb($2::text),
               true
             )
             WHERE id = $1
               AND NOT (COALESCE(loka_progress->'offers_seen', '[]'::jsonb) @> to_jsonb(ARRAY[$2::text]))
             RETURNING true",
        )
        .bind(user_id)
        .bind(&key)
        .fetch_optional(self.pool())
        .await?;
        Ok(inserted.unwrap_or(false))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn offer_rule(
        &self,
        agent: &WorldAgent,
        body: &str,
        scope: Option<&str>,
        target: Option<&str>,
        reason: Option<&str>,
        domain: Option<&str>,
    ) -> Result<AgentMessage> {
        let owner = agent.owner_user_id.ok_or_else(|| anyhow!("only an owned agent can offer a rule"))?;
        let text = clean_rule_offer_body(body)?;
        let scope = clean_rule_scope(scope)?;
        let target = clean_rule_target(target)?;
        let reason = clean_rule_offer_reason(reason)?;
        let domain = crate::world::clean_rule_domain(domain)?;
        let duplicate: bool = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT 1 FROM agent_messages
               WHERE agent_id = $1
                 AND (meta->>'thread_user_id' IS NULL OR meta->>'thread_user_id' = $2::text)
                 AND meta ? 'rule_offer' AND NOT meta ? 'rule_offer_answered'
                 AND lower(COALESCE(meta->'rule_offer'->>'body', '')) = lower($3)
             )",
        )
        .bind(agent.id)
        .bind(owner)
        .bind(&text)
        .fetch_one(self.pool())
        .await?;
        if duplicate {
            bail!("That rule suggestion is already open for your person.");
        }
        let offer = RuleOffer {
            body: text.clone(),
            scope: scope.to_string(),
            target: target.to_string(),
            agent_id: agent.id,
            agent_name: agent.name.clone(),
            reason,
            domain,
        };
        let msg = self
            .insert_message(NewMessage {
                agent_id: agent.id,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent.id),
                session_id: None,
                run_id: None,
                body: &format!("Save as rule: {text}"),
                meta: json!({
                    "kind": "rule_offer",
                    "rule_offer": offer,
                    "card_state": crate::world::CardState::for_rule_offer(&text, target),
                }),
            })
            .await?;
        self.emit(
            NewEvent::new("message.created")
                .agent(agent.id)
                .payload(json!({
                    "message_id": msg.id,
                    "author": agent.name,
                    "author_kind": "agent",
                    "kind": "rule_offer",
                    "body": msg.body,
                    "thread": owner,
                })),
            None,
        )
        .await?;
        Ok(msg)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn answer_rule_offer(
        &self,
        agent: &WorldAgent,
        owner: Uuid,
        org: Option<Uuid>,
        admin: bool,
        message_id: Uuid,
        action: &str,
        edited_body: Option<&str>,
        scope: Option<&str>,
        target: Option<&str>,
        domain: Option<&str>,
    ) -> Result<Option<RuleOfferOutcome>> {
        if agent.owner_user_id != Some(owner) {
            bail!("Only this agent's owner can act on a rule suggestion.");
        }
        let existing: Option<AgentMessage> = sqlx::query_as(
            "SELECT * FROM agent_messages
             WHERE id = $1 AND agent_id = $2 AND meta ? 'rule_offer' AND NOT meta ? 'rule_offer_answered'",
        )
        .bind(message_id)
        .bind(agent.id)
        .fetch_optional(self.pool())
        .await?;
        let Some(existing) = existing else {
            return Ok(None);
        };
        let offer: RuleOffer = serde_json::from_value(existing.meta.get("rule_offer").cloned().unwrap_or(Value::Null))
            .map_err(|_| anyhow!("Invalid rule offer metadata."))?;
        match action {
            "dismiss" => {
                let answer = RuleOfferAnswer {
                    status: "dismissed".to_string(),
                    rule_id: None,
                    body: None,
                    scope: None,
                    target: None,
                    domain: None,
                };
                let mut card_state = crate::world::CardState::for_rule_offer(&offer.body, &offer.target);
                card_state.apply_settlement("Dismiss", true, None, chrono::Utc::now());
                let updated: Option<AgentMessage> = sqlx::query_as(
                    "UPDATE agent_messages
                     SET meta = meta || jsonb_build_object('rule_offer_answered', $3::jsonb, 'card_state', $4::jsonb),
                         edited_at = NOW()
                     WHERE id = $1 AND agent_id = $2 AND NOT meta ? 'rule_offer_answered'
                     RETURNING *",
                )
                .bind(message_id)
                .bind(agent.id)
                .bind(serde_json::to_value(&answer)?)
                .bind(serde_json::to_value(&card_state)?)
                .fetch_optional(self.pool())
                .await?;
                let Some(message) = updated else {
                    return Ok(None);
                };
                self.emit(
                    NewEvent::new("message.edited")
                        .agent(agent.id)
                        .actor(Some(owner))
                        .payload(json!({
                            "message_id": message.id,
                            "body": message.body,
                            "meta": message.meta,
                            "edited_at": message.edited_at,
                            "quiet": true,
                            "thread": owner,
                        })),
                    None,
                )
                .await?;
                let _ = self
                    .resolve_message_input(message_id, Some(agent.id), crate::world::INPUT_RESOLUTION_DISMISSED, Some(owner))
                    .await;
                Ok(Some(RuleOfferOutcome { message, rule: None }))
            }
            "save" => {
                let final_body = clean_rule_offer_body(edited_body.unwrap_or(&offer.body))?;
                let final_scope = clean_rule_scope(scope.or(Some(offer.scope.as_str())))?;
                let final_target = clean_rule_target(target.or(Some(offer.target.as_str())))?;
                let final_domain = match domain {
                    Some(raw) => crate::world::clean_rule_domain(Some(raw))?,
                    None => offer.domain.clone(),
                };
                let org_id = org.unwrap_or(crate::orgs::DEFAULT_ORG);
                let org_wide = final_target == "org" && admin && org.is_some();
                let rule_owner = if org_wide { None } else { Some(owner) };
                let mut rule = self.create_rule(rule_owner, Some(org_id), final_scope, &final_body).await?;
                if let Some(slug) = final_domain.as_deref() {
                    if let Some(saved) = self.set_rule_domain(rule.id, owner, org_id, org_wide, Some(slug)).await? {
                        rule = saved;
                    }
                }
                if final_target == "agent" {
                    let ids = [agent.id];
                    match self.set_rule_targets(rule.id, owner, org_id, org_wide, Some(&ids), None).await? {
                        RuleTargets::Saved(saved) => rule = *saved,
                        RuleTargets::Missing | RuleTargets::Refused(_) => {}
                    }
                }
                let answer = RuleOfferAnswer {
                    status: "saved".to_string(),
                    rule_id: Some(rule.id),
                    body: Some(final_body.clone()),
                    scope: Some(final_scope.to_string()),
                    target: Some(if org_wide { "org" } else if final_target == "agent" { "agent" } else { "all" }.to_string()),
                    domain: rule.domain.clone(),
                };
                let mut card_state = crate::world::CardState::for_rule_offer(&final_body, final_target);
                card_state.apply_settlement("Save as rule", false, None, chrono::Utc::now());
                let updated: Option<AgentMessage> = sqlx::query_as(
                    "UPDATE agent_messages
                     SET meta = meta || jsonb_build_object('rule_offer_answered', $3::jsonb, 'card_state', $4::jsonb),
                         edited_at = NOW()
                     WHERE id = $1 AND agent_id = $2 AND NOT meta ? 'rule_offer_answered'
                     RETURNING *",
                )
                .bind(message_id)
                .bind(agent.id)
                .bind(serde_json::to_value(&answer)?)
                .bind(serde_json::to_value(&card_state)?)
                .fetch_optional(self.pool())
                .await?;
                let Some(message) = updated else {
                    self.delete_rule(rule.id, owner, org_id, org_wide).await?;
                    return Ok(None);
                };
                let _ = self.record_tried_feature(owner, "rules").await;
                self.emit(
                    NewEvent::new("message.edited")
                        .agent(agent.id)
                        .actor(Some(owner))
                        .payload(json!({
                            "message_id": message.id,
                            "body": message.body,
                            "meta": message.meta,
                            "edited_at": message.edited_at,
                            "quiet": true,
                            "thread": owner,
                        })),
                    None,
                )
                .await?;
                let _ = self
                    .resolve_message_input(message_id, Some(agent.id), crate::world::INPUT_RESOLUTION_ANSWERED, Some(owner))
                    .await;
                Ok(Some(RuleOfferOutcome { message, rule: Some(rule) }))
            }
            _ => bail!("Action must be save or dismiss."),
        }
    }

    pub async fn offer_outcome(
        &self,
        agent: &WorldAgent,
        key: &str,
        title: &str,
        summary: &str,
        accept_label: Option<&str>,
        accept_message: &str,
    ) -> Result<AgentMessage> {
        let owner = agent.owner_user_id.ok_or_else(|| anyhow!("only an owned agent can post an offer"))?;
        let offer = validate_outcome_offer(key, title, summary, accept_label, accept_message)?;
        let open: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_messages
             WHERE agent_id = $1
               AND (meta->>'thread_user_id' IS NULL OR meta->>'thread_user_id' = $2::text)
               AND meta ? 'outcome_offer' AND NOT meta ? 'outcome_offer_answered'",
        )
        .bind(agent.id)
        .bind(owner)
        .fetch_one(self.pool())
        .await?;
        if open >= OUTCOME_OFFERS_OPEN_MAX {
            bail!("There are already {open} open offers waiting in chat. Do not stack more.");
        }
        if !self.mark_offer_seen(owner, &offer.key).await? {
            bail!("That offer ({}) was already shown before; never repeat an offer.", offer.key);
        }
        let msg = self
            .insert_message(NewMessage {
                agent_id: agent.id,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent.id),
                session_id: None,
                run_id: None,
                body: &format!("{}: {}", offer.title, offer.summary),
                meta: json!({
                    "kind": "outcome_offer",
                    "outcome_offer": offer,
                    "card_state": crate::world::CardState::for_outcome_offer(&offer.title),
                }),
            })
            .await?;
        self.emit(
            NewEvent::new("message.created")
                .agent(agent.id)
                .payload(json!({
                    "message_id": msg.id,
                    "author": agent.name,
                    "author_kind": "agent",
                    "kind": "outcome_offer",
                    "body": msg.body,
                    "thread": owner,
                })),
            None,
        )
        .await?;
        Ok(msg)
    }

    pub async fn answer_outcome_offer(
        &self,
        agent: &WorldAgent,
        owner: Uuid,
        author_name: &str,
        message_id: Uuid,
        action: &str,
    ) -> Result<Option<OutcomeOfferOutcome>> {
        if agent.owner_user_id != Some(owner) {
            bail!("Only this agent's owner can answer an offer.");
        }
        let existing: Option<AgentMessage> = sqlx::query_as(
            "SELECT * FROM agent_messages
             WHERE id = $1 AND agent_id = $2 AND meta ? 'outcome_offer' AND NOT meta ? 'outcome_offer_answered'",
        )
        .bind(message_id)
        .bind(agent.id)
        .fetch_optional(self.pool())
        .await?;
        let Some(existing) = existing else {
            return Ok(None);
        };
        let offer: OutcomeOffer = serde_json::from_value(existing.meta.get("outcome_offer").cloned().unwrap_or(Value::Null))
            .map_err(|_| anyhow!("Invalid outcome offer metadata."))?;
        let status = match action {
            "accept" => "accepted",
            "dismiss" => "dismissed",
            _ => bail!("Action must be accept or dismiss."),
        };
        let answer = OutcomeOfferAnswer {
            status: status.to_string(),
            key: offer.key.clone(),
        };
        let mut card_state = crate::world::CardState::for_outcome_offer(&offer.title);
        card_state.apply_settlement(
            if action == "accept" { &offer.accept_label } else { "Not now" },
            action == "dismiss",
            None,
            chrono::Utc::now(),
        );
        let updated: Option<AgentMessage> = sqlx::query_as(
            "UPDATE agent_messages
             SET meta = meta || jsonb_build_object('outcome_offer_answered', $3::jsonb, 'card_state', $4::jsonb),
                 edited_at = NOW()
             WHERE id = $1 AND agent_id = $2 AND NOT meta ? 'outcome_offer_answered'
             RETURNING *",
        )
        .bind(message_id)
        .bind(agent.id)
        .bind(serde_json::to_value(&answer)?)
        .bind(serde_json::to_value(&card_state)?)
        .fetch_optional(self.pool())
        .await?;
        let Some(message) = updated else {
            return Ok(None);
        };
        let _ = self.mark_offer_seen(owner, &offer.key).await;
        self.emit(
            NewEvent::new("message.edited")
                .agent(agent.id)
                .actor(Some(owner))
                .payload(json!({
                    "message_id": message.id,
                    "body": message.body,
                    "meta": message.meta,
                    "edited_at": message.edited_at,
                    "quiet": true,
                    "thread": owner,
                })),
            None,
        )
        .await?;
        let reply = if action == "accept" {
            let reply_msg = self
                .insert_message(NewMessage {
                    agent_id: agent.id,
                    author_kind: "user",
                    author_user_id: Some(owner),
                    author_agent_id: None,
                    session_id: None,
                    run_id: None,
                    body: &offer.accept_message,
                    meta: json!({ "answers": message_id, "outcome_key": offer.key }),
                })
                .await?;
            self.emit(
                NewEvent::new("message.created")
                    .agent(agent.id)
                    .actor(Some(owner))
                    .payload(json!({
                        "message_id": reply_msg.id,
                        "author": author_name,
                        "author_kind": "user",
                        "body": offer.accept_message,
                        "answers": offer.title,
                        "answer_card": message_id,
                        "thread": owner,
                    })),
                Some((agent.id, "message")),
            )
                .await?;
            let _ = self.settle_answered_message_input(agent.id, message_id, Some(owner)).await;
            Some(reply_msg)
        } else {
            let _ = self
                .resolve_message_input(message_id, Some(agent.id), crate::world::INPUT_RESOLUTION_DISMISSED, Some(owner))
                .await;
            None
        };
        Ok(Some(OutcomeOfferOutcome { message, reply }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_merges_stored_and_inferred_capabilities_in_order() {
        let stored = json!({
            "tried": ["pages", "unknown", "PAGES"],
            "teach_me_dismissed": true,
            "offers_seen": ["dedicated_reviewer", "dedicated_reviewer", "auto_watch"]
        });
        let merged = merge_progress(&stored, &["quest", "rules"]);
        assert_eq!(merged.tried, vec!["quest", "rules", "pages"]);
        assert_eq!(merged.untried, vec!["schedules", "tools"]);
        assert!(merged.teach_me_dismissed);
        assert_eq!(merged.offers_seen, vec!["dedicated_reviewer", "auto_watch"]);
    }

    #[test]
    fn rule_offer_validators_keep_text_plain_and_scoped() {
        assert_eq!(
            clean_rule_offer_body("  - Always run tests \u{2014} before replying  ").unwrap(),
            "Always run tests - before replying"
        );
        assert!(clean_rule_offer_body("   ").is_err());
        assert!(clean_rule_offer_body(&"a".repeat(RULE_OFFER_MAX_CHARS + 1)).is_err());
        assert_eq!(clean_rule_scope(None).unwrap(), "all");
        assert_eq!(clean_rule_scope(Some("talk")).unwrap(), "talk");
        assert_eq!(clean_rule_scope(Some("work")).unwrap(), "work");
        assert!(clean_rule_scope(Some("allow")).is_err());
        assert_eq!(clean_rule_target(None).unwrap(), "agent");
        assert_eq!(clean_rule_target(Some("all")).unwrap(), "all");
        assert_eq!(clean_rule_target(Some("org")).unwrap(), "org");
        assert!(clean_rule_target(Some("other")).is_err());
    }

    #[test]
    fn outcome_offers_reject_raw_tool_jargon_and_em_dashes() {
        assert!(has_tool_jargon("Use create_schedule to watch PRs"));
        assert!(has_tool_jargon("Call set_reviewer for this repo"));
        assert!(has_tool_jargon("Run some_internal_tool on every check"));
        assert!(!has_tool_jargon("Add a dedicated pull request reviewer for this repo."));
        assert!(!has_tool_jargon("Watch open pull requests and report back every morning."));

        let ok = validate_outcome_offer(
            "Dedicated Reviewer!",
            "Add a dedicated PR reviewer",
            "Have a second agent check risky pull requests \u{2014} automatically.",
            Some("Add reviewer"),
            "Set up a dedicated PR reviewer for my repos.",
        )
        .unwrap();
        assert_eq!(ok.key, "dedicated_reviewer");
        assert!(!ok.summary.contains('\u{2014}'));
        assert!(validate_outcome_offer("watch", "Run create_schedule", "Auto watch.", None, "yes").is_err());
    }

    #[test]
    fn offer_hint_stays_empty_for_experienced_users_and_concise_for_new_users() {
        let experienced = UserProgress {
            tried: CAPABILITIES.iter().map(|c| (*c).to_string()).collect(),
            untried: Vec::new(),
            teach_me_dismissed: false,
            offers_seen: vec!["dedicated_reviewer".into()],
        };
        assert!(onboarding_offer_hint(&experienced).is_empty());

        let newer = UserProgress {
            tried: vec!["quest".into()],
            untried: vec!["rules".into(), "schedules".into()],
            teach_me_dismissed: false,
            offers_seen: vec!["dedicated_reviewer".into()],
        };
        let hint = onboarding_offer_hint(&newer);
        assert!(hint.contains("saved preferences"));
        assert!(hint.contains("automatic watches or schedules"));
        assert!(hint.contains("dedicated_reviewer"));
        assert!(!hint.contains('\u{2014}'));
        assert!(hint.len() < 400);
    }

    #[tokio::test]
    async fn onboarding_guide_db_lifecycle() -> Result<()> {
        let Some(pool) = crate::test_db::connect().await? else {
            return Ok(());
        };
        let store = WorldStore::new(pool.clone());
        let org_slug = format!("onboard-{}", &Uuid::new_v4().to_string()[..8]);
        let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name) VALUES ($1, 'Onboarding Test') RETURNING id")
            .bind(&org_slug)
            .fetch_one(&pool)
            .await?;
        let user: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Alex') RETURNING id")
            .bind(format!("{}@onboarding.test", Uuid::new_v4()))
            .fetch_one(&pool)
            .await?;
        let slug = format!("guide-{}", &Uuid::new_v4().to_string()[..8]);
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, 'Abhi', 'claude', 'sonnet', $2, $3) RETURNING id",
        )
        .bind(&slug)
        .bind(user)
        .bind(org)
        .fetch_one(&pool)
        .await?;
        let agent = store.get_agent(agent_id).await?.expect("agent");

        let initial = store.user_progress(user, Some(org)).await?;
        assert!(initial.tried.is_empty());
        assert_eq!(initial.untried.len(), CAPABILITIES.len());
        assert!(!initial.teach_me_dismissed);

        store.set_teach_me_dismissed(user, true).await?;
        assert!(store.user_progress(user, Some(org)).await?.teach_me_dismissed);

        let page = |title: &str, tags: Vec<String>| crate::reports::NewReport {
            owner_user_id: user,
            by: crate::reports::ReportActor::Agent(agent_id),
            title: title.to_string(),
            body: "Hello".to_string(),
            folder: None,
            tags,
            visibility: None,
            pinned: false,
            task_id: None,
        };
        store.create_report(page(crate::onboarding::WELCOME_TITLE, vec![crate::onboarding::WELCOME_TAG.to_string()])).await?;
        assert!(
            store.user_progress(user, Some(org)).await?.untried.iter().any(|c| c == "pages"),
            "the welcome page written at setup is not the person trying pages"
        );
        store.create_report(page("Weekly plan", Vec::new())).await?;
        assert!(store.user_progress(user, Some(org)).await?.tried.iter().any(|c| c == "pages"));

        let offered = store
            .offer_rule(&agent, "Keep answers under three bullets.", Some("talk"), Some("agent"), Some("From your reply"), Some("loka"))
            .await?;
        assert!(store.offer_rule(&agent, "Keep answers under three bullets.", Some("talk"), Some("agent"), None, None).await.is_err());
        let second_offer = store
            .offer_rule(&agent, "Prefer plain words.", Some("all"), Some("all"), None, None)
            .await?;
        let third_offer = store
            .offer_rule(&agent, "Use emojis everywhere.", Some("talk"), Some("agent"), None, None)
            .await?;
        let fourth_offer = store
            .offer_rule(&agent, "Show git diff stats before pushing.", Some("work"), Some("agent"), None, None)
            .await?;
        assert!(
            store
                .offer_rule(&agent, "show git diff stats before pushing.", Some("work"), Some("agent"), None, None)
                .await
                .is_err(),
            "duplicate open rule suggestion is still rejected"
        );
        let listed = store.list_messages(agent.id, user, 20).await?;
        let open_offers = listed.iter().filter(|m| m.meta.get("rule_offer").is_some() && m.meta.get("rule_offer_answered").is_none()).count();
        assert_eq!(open_offers, 4);
        let saved = store
            .answer_rule_offer(
                &agent,
                user,
                Some(org),
                false,
                offered.id,
                "save",
                Some("Keep answers to three short bullets."),
                Some("talk"),
                Some("agent"),
                None,
            )
            .await?
            .expect("rule saved");
        let rule = saved.rule.expect("created rule");
        assert_eq!(rule.body, "Keep answers to three short bullets.");
        assert_eq!(rule.scope, "talk");
        assert_eq!(rule.agent_ids, vec![agent.id]);
        assert_eq!(rule.domain.as_deref(), Some("loka"));
        assert!(store.answer_rule_offer(&agent, user, Some(org), false, offered.id, "dismiss", None, None, None, None).await?.is_none());

        let after_rule = store.user_progress(user, Some(org)).await?;
        assert!(after_rule.tried.contains(&"rules".to_string()));
        assert!(!after_rule.untried.contains(&"rules".to_string()));

        let broad_saved = store
            .answer_rule_offer(&agent, user, Some(org), false, second_offer.id, "save", None, Some("all"), Some("all"), None)
            .await?
            .expect("broad rule saved");
        assert!(broad_saved.rule.expect("broad rule").agent_ids.is_empty());

        let dismissed = store
            .answer_rule_offer(&agent, user, Some(org), false, third_offer.id, "dismiss", None, None, None, None)
            .await?
            .expect("dismissed");
        assert!(dismissed.rule.is_none());

        let fourth_dismissed = store
            .answer_rule_offer(&agent, user, Some(org), false, fourth_offer.id, "dismiss", None, None, None, None)
            .await?
            .expect("fourth dismissed");
        assert!(fourth_dismissed.rule.is_none());

        let outcome = store
            .offer_outcome(
                &agent,
                "dedicated_reviewer",
                "Add a dedicated pull request reviewer",
                "Have a second agent check risky pull requests automatically.",
                Some("Add reviewer"),
                "Set up a dedicated pull request reviewer for my repos.",
            )
            .await?;
        assert!(
            store
                .offer_outcome(&agent, "dedicated_reviewer", "Add a reviewer again", "Second try.", None, "Yes")
                .await
                .is_err(),
            "once-only memory prevents duplicate offers"
        );
        let accepted = store
            .answer_outcome_offer(&agent, user, "Alex", outcome.id, "accept")
            .await?
            .expect("accepted");
        assert_eq!(accepted.reply.expect("reply").body, "Set up a dedicated pull request reviewer for my repos.");
        assert!(store.user_progress(user, Some(org)).await?.offers_seen.contains(&"dedicated_reviewer".to_string()));

        sqlx::query("DELETE FROM users WHERE id = $1").bind(user).execute(&pool).await?;
        sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
        Ok(())
    }
}
