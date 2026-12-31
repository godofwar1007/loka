use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::app_control::CardAnswer;
use crate::world::{RulePlace, WorldAgent, WorldStore};

pub const KEY: &str = "host_access";
pub const ONCE: &str = "Allow once";
pub const ALWAYS: &str = "Always allow";
pub const SIMILAR: &str = "Allow similar";
pub const DENY: &str = "Deny";
pub const MAX_GRANTS_PER_OWNER: i64 = 300;
pub const MAX_WORDS: usize = 64;
const MAX_WORD_CHARS: usize = 400;
const ALWAYS_WORDS: usize = 8;
const ONCE_HOURS: i64 = 6;
pub const SCOPE_AGENT: &str = "for this agent";
pub const SCOPE_REPO: &str = "for this repo";
pub const SCOPE_EVERYWHERE: &str = "everywhere";
const SCOPE_TEAM: &str = "for team ";
pub const ASKED: &str = "Asked your owner. Work on anything else meanwhile; their answer reaches you as a message in this session, and an allowed command then runs on their Mac when you run it again.";
pub const PENDING: &str = "You already asked about this command and your owner has not answered yet. Work on anything else; their answer reaches you as a message.";
pub const NO_BROKER: &str = "Running commands outside the sandbox needs a quest running Claude on your owner's own Mac. Take another route, or say in your report which command they should run.";

#[derive(Debug, Clone, FromRow, Serialize, Deserialize, PartialEq)]
pub struct HostGrant {
    pub id: Uuid,
    pub owner_user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub kind: String,
    pub words: Vec<String>,
    pub path: Option<String>,
    pub agent_ids: Vec<Uuid>,
    pub team_ids: Vec<Uuid>,
    pub github_repos: Vec<String>,
    pub task_id: Option<Uuid>,
    pub uses_left: Option<i32>,
    pub expires_at: Option<DateTime<Utc>>,
    pub note: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

impl HostGrant {
    pub fn live(&self, now: DateTime<Utc>) -> bool {
        self.uses_left != Some(0) && self.expires_at.is_none_or(|at| at > now)
    }

    pub fn reaches(&self, place: &RulePlace, task: Option<Uuid>) -> bool {
        let who = (self.agent_ids.is_empty() && self.team_ids.is_empty())
            || self.agent_ids.contains(&place.agent)
            || self.team_ids.iter().any(|team| place.teams.contains(team));
        let repo = self.github_repos.is_empty()
            || place.repo.is_some_and(|repo| self.github_repos.iter().any(|named| crate::world::repo_matches(named, repo)));
        let quest = self.task_id.is_none() || self.task_id == task;
        who && repo && quest
    }

    pub fn shown(&self) -> String {
        match self.kind.as_str() {
            "path" => format!("write to {}", self.path.as_deref().unwrap_or_default()),
            _ => format!("run `{}`", shell_words(&self.words)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobGrant {
    pub id: Uuid,
    pub words: Vec<String>,
    #[serde(default)]
    pub once: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobGrants {
    #[serde(default)]
    pub commands: Vec<JobGrant>,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Once,
    Always,
    Similar,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Agent,
    Repo,
    Team(String),
    Everywhere,
}

pub fn choice_of(text: &str) -> Option<(Choice, Scope)> {
    let text = text.trim();
    let (head, tail) = text.split_once(',').map(|(h, t)| (h.trim(), t.trim())).unwrap_or((text, ""));
    let choice = match head.to_ascii_lowercase().as_str() {
        h if h == ONCE.to_ascii_lowercase() => Choice::Once,
        h if h == ALWAYS.to_ascii_lowercase() => Choice::Always,
        h if h == SIMILAR.to_ascii_lowercase() => Choice::Similar,
        h if h == DENY.to_ascii_lowercase() || h == "no" || h == "not now" => Choice::Deny,
        _ => return None,
    };
    let lower = tail.to_ascii_lowercase();
    let scope = if lower == SCOPE_REPO {
        Scope::Repo
    } else if lower == SCOPE_EVERYWHERE {
        Scope::Everywhere
    } else if let Some(team) = lower.strip_prefix(SCOPE_TEAM) {
        Scope::Team(tail[tail.len() - team.len()..].trim().to_string())
    } else {
        Scope::Agent
    };
    Some((choice, scope))
}

pub fn choice_text(choice: &str, scope: &str) -> String {
    if scope.is_empty() || scope == SCOPE_AGENT {
        choice.to_string()
    } else {
        format!("{choice}, {scope}")
    }
}

pub fn shell_words(words: &[String]) -> String {
    crate::command_rules::normalized(words)
}

fn clean_words(words: &[String]) -> Result<Vec<String>> {
    if words.is_empty() || words.len() > MAX_WORDS {
        bail!("a command needs 1 to {MAX_WORDS} words");
    }
    if words.iter().any(|w| w.is_empty() || w.len() > MAX_WORD_CHARS || w.contains('\0') || w.contains('\n')) {
        bail!("a command word is empty, too long or has a line break");
    }
    if words[0].contains('*') {
        bail!("the command name itself cannot be a wildcard");
    }
    Ok(words.to_vec())
}

pub fn similar_words(pattern: &str) -> Result<Vec<String>> {
    let words = crate::command_rules::parse_rule(pattern).map_err(|why| anyhow::anyhow!("the similar pattern {why}"))?;
    clean_words(&words)
}

pub fn always_words(command: &[String]) -> Vec<String> {
    command.iter().take(ALWAYS_WORDS).cloned().collect()
}

pub fn clean_path(path: &str) -> Result<String> {
    let path = path.trim().trim_end_matches('/');
    let rest = path
        .strip_prefix("~/")
        .or_else(|| ["/Users/", "/home/", "/Volumes/"].iter().find_map(|root| path.strip_prefix(root).map(|r| r.split_once('/').map(|(_, r)| r).unwrap_or(""))))
        .ok_or_else(|| anyhow::anyhow!("a folder must be in your home folder (~/...) or on an external drive (/Volumes/...)"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    let first = parts.first().copied().unwrap_or("");
    if rest.is_empty() || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        bail!("name a folder inside your home folder, not your home folder itself");
    }
    if (first.starts_with('.') || matches!(first, "Library" | "Applications" | "bin")) && !path.starts_with("/Volumes/") {
        bail!("{first} holds app settings and sign-ins, so Loka never makes it writable");
    }
    if path.len() > 1024 || path.contains('\0') || path.contains('\n') {
        bail!("that folder path is not valid");
    }
    Ok(path.to_string())
}

pub struct NewHostGrant<'a> {
    pub owner: Uuid,
    pub org: Option<Uuid>,
    pub kind: &'a str,
    pub words: Vec<String>,
    pub path: Option<String>,
    pub agents: Vec<Uuid>,
    pub teams: Vec<Uuid>,
    pub repos: Vec<String>,
    pub task: Option<Uuid>,
    pub once: bool,
    pub note: &'a str,
    pub created_by: &'a str,
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

impl WorldStore {
    pub async fn host_grants(&self, owner: Uuid, org: Option<Uuid>) -> Result<Vec<HostGrant>> {
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        Ok(sqlx::query_as::<_, HostGrant>(
            "SELECT * FROM world_host_grants
             WHERE owner_user_id = $1 AND org_id = $2
               AND (expires_at IS NULL OR expires_at > NOW()) AND (uses_left IS NULL OR uses_left > 0)
             ORDER BY created_at",
        )
        .bind(owner)
        .bind(org)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn host_grants_for(&self, agent: &WorldAgent, task: Option<Uuid>) -> Result<JobGrants> {
        let Some(owner) = agent.owner_user_id else {
            return Ok(JobGrants::default());
        };
        let repo = match task {
            Some(task) => sqlx::query_scalar::<_, Option<String>>("SELECT repo FROM agent_tasks WHERE id = $1").bind(task).fetch_optional(self.pool()).await?.flatten(),
            None => None,
        };
        let teams: Vec<Uuid> = self.teams_of_agent(agent.id).await.unwrap_or_default().iter().map(|t| t.team.id).collect();
        let place = RulePlace { agent: agent.id, teams: &teams, repo: repo.as_deref(), kind: None, domains: &[] };
        let now = Utc::now();
        let mut grants = JobGrants::default();
        for grant in self.host_grants(owner, agent.org_id).await?.into_iter().filter(|g| g.live(now) && g.reaches(&place, task)) {
            match grant.kind.as_str() {
                "path" => grants.paths.extend(grant.path),
                _ => grants.commands.push(JobGrant { id: grant.id, words: grant.words, once: grant.uses_left.is_some() }),
            }
        }
        Ok(grants)
    }

    pub async fn host_grants_for_run(&self, run_id: Uuid) -> Result<Option<JobGrants>> {
        let row = sqlx::query_as::<_, (Uuid, Option<Uuid>, Option<serde_json::Value>)>(
            "SELECT r.agent_id, r.task_id, s.asked_by
             FROM session_runs r
             JOIN agent_sessions s ON s.id = r.session_id
             WHERE r.id = $1",
        )
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?;
        let Some((agent_id, task, asked_by)) = row else {
            return Ok(None);
        };
        let Some(agent) = self.get_agent(agent_id).await? else {
            return Ok(None);
        };
        if !self.run_allows_elevated_approvals(&agent, task, asked_by.as_ref()).await {
            return Ok(Some(JobGrants::default()));
        }
        Ok(Some(self.host_grants_for(&agent, task).await?))
    }

    pub async fn add_host_grant(&self, new: NewHostGrant<'_>) -> Result<HostGrant> {
        let org = new.org.unwrap_or(crate::orgs::DEFAULT_ORG);
        let (words, path) = match new.kind {
            "command" => (clean_words(&new.words)?, None),
            "path" => (Vec::new(), Some(clean_path(new.path.as_deref().unwrap_or_default())?)),
            _ => bail!("a permission is a command or a folder"),
        };
        let repos = crate::pr_actions::clean_rule_repos(&new.repos)?;
        let mut tx = self.pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('world_host_grants'), hashtext($1::text || ':' || $2::text))")
            .bind(new.owner)
            .bind(org)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM world_host_grants WHERE owner_user_id = $1 AND org_id = $2 AND (uses_left = 0 OR expires_at < NOW()) AND COALESCE(last_used_at, created_at) < NOW() - INTERVAL '30 days'")
            .bind(new.owner)
            .bind(org)
            .execute(&mut *tx)
            .await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM world_host_grants WHERE owner_user_id = $1 AND org_id = $2 AND (uses_left IS NULL OR uses_left > 0)")
            .bind(new.owner)
            .bind(org)
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_GRANTS_PER_OWNER {
            bail!("you already have {MAX_GRANTS_PER_OWNER} permissions; remove some in Settings > Rules first");
        }
        if !new.agents.is_empty() {
            let unique: std::collections::HashSet<Uuid> = new.agents.iter().copied().collect();
            let known: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_profiles WHERE id = ANY($1) AND owner_user_id = $2 AND org_id = $3")
                .bind(&new.agents)
                .bind(new.owner)
                .bind(org)
                .fetch_one(&mut *tx)
                .await?;
            if known != unique.len() as i64 {
                bail!("a permission can only name your own agents");
            }
        }
        if !new.teams.is_empty() {
            let unique: std::collections::HashSet<Uuid> = new.teams.iter().copied().collect();
            let known: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM agent_teams t
                 LEFT JOIN channels c ON c.id = t.channel_id
                 LEFT JOIN agent_profiles la ON la.id = t.lead_agent_id
                 LEFT JOIN agent_profiles ca ON ca.id = t.created_by_agent_id
                 WHERE t.id = ANY($1)
                   AND t.owner_user_id = $2
                   AND COALESCE(c.org_id, la.org_id, ca.org_id) = $3",
            )
            .bind(&new.teams)
            .bind(new.owner)
            .bind(org)
            .fetch_one(&mut *tx)
            .await?;
            if known != unique.len() as i64 {
                bail!("a permission can only name your own teams");
            }
        }
        if let Some(task_id) = new.task {
            let task_ok: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_tasks WHERE id = $1 AND org_id = $2)")
                .bind(task_id)
                .bind(org)
                .fetch_one(&mut *tx)
                .await?;
            if !task_ok {
                bail!("a permission can only name a quest in this workspace");
            }
        }
        let grant = sqlx::query_as::<_, HostGrant>(
            "INSERT INTO world_host_grants (owner_user_id, org_id, kind, words, path, agent_ids, team_ids, github_repos, task_id, uses_left, expires_at, note, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING *",
        )
        .bind(new.owner)
        .bind(org)
        .bind(new.kind)
        .bind(&words)
        .bind(path)
        .bind(&new.agents)
        .bind(&new.teams)
        .bind(&repos)
        .bind(new.task)
        .bind(new.once.then_some(1))
        .bind(new.once.then(|| Utc::now() + Duration::hours(ONCE_HOURS)))
        .bind(one_line(new.note, 500))
        .bind(new.created_by)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        self.notify_owner_runners(Some(new.owner), Some(org)).await;
        Ok(grant)
    }

    pub async fn remove_host_grant(&self, owner: Uuid, org: Uuid, id: Uuid) -> Result<bool> {
        let deleted = sqlx::query("DELETE FROM world_host_grants WHERE id = $1 AND owner_user_id = $2 AND org_id = $3")
            .bind(id)
            .bind(owner)
            .bind(org)
            .execute(self.pool())
            .await?
            .rows_affected()
            > 0;
        if deleted {
            self.notify_owner_runners(Some(owner), Some(org)).await;
        }
        Ok(deleted)
    }

    pub async fn claim_host_grant(&self, run_id: Uuid, grant: Uuid) -> Result<bool> {
        let claimed = sqlx::query_scalar::<_, Uuid>(
            "UPDATE world_host_grants g SET last_used_at = NOW(),
                    uses_left = CASE WHEN g.uses_left IS NULL THEN NULL ELSE g.uses_left - 1 END
             FROM session_runs r JOIN agent_profiles a ON a.id = r.agent_id
             WHERE r.id = $1 AND g.id = $2 AND g.owner_user_id = a.owner_user_id AND g.org_id = a.org_id
               AND (g.uses_left IS NULL OR g.uses_left > 0)
               AND (g.expires_at IS NULL OR g.expires_at > NOW())
               AND (g.task_id IS NULL OR g.task_id = r.task_id)
             RETURNING g.id",
        )
        .bind(run_id)
        .bind(grant)
        .fetch_optional(self.pool())
        .await?;
        Ok(claimed.is_some())
    }

    pub async fn request_host_access(&self, agent: &WorldAgent, task_id: Uuid, session_id: Uuid, command: &str, why: &str, similar: Option<&str>) -> Result<String> {
        let command = command.trim();
        if command.is_empty() || command.len() > 4000 {
            bail!("give the exact command, up to 4000 characters");
        }
        let parts = crate::command_rules::commands(command).map_err(|why| anyhow::anyhow!("that command {why}"))?;
        if parts.iter().flatten().any(|word| !crate::command_rules::plain_host_word(word)) {
            bail!("allowed commands run without a shell, so name files and folders plainly: no wildcards, ~ or variables");
        }
        if parts.iter().any(|words| clean_words(words).is_err()) {
            bail!("that command has a word that is empty, too long or has a line break");
        }
        let similar = match similar.map(str::trim).filter(|s| !s.is_empty()) {
            Some(pattern) => Some(shell_words(&similar_words(pattern)?)),
            None => None,
        };
        let (owner, title, _) = self.quest_for_ask(agent, task_id, "FALSE").await?;
        if self.get_session(session_id).await?.is_none_or(|session| session.backend != "claude") {
            return Ok(NO_BROKER.into());
        }
        if self.host_ask_pending(agent.id, owner, task_id, command).await? {
            return Ok(PENDING.into());
        }
        let repo = sqlx::query_scalar::<_, Option<String>>("SELECT repo FROM agent_tasks WHERE id = $1").bind(task_id).fetch_one(self.pool()).await?;
        let teams: Vec<Value> = self.teams_of_agent(agent.id).await.unwrap_or_default().iter().map(|t| json!({ "id": t.team.id, "name": t.team.name })).collect();
        let why = one_line(why, 400);
        let always = parts.iter().map(|words| shell_words(&always_words(words))).collect::<Vec<_>>().join("`, `");
        let mut text = format!("I need to run this on your Mac, outside my sandbox, for \"{title}\"");
        if !why.is_empty() {
            text.push_str(&format!(": {why}"));
        }
        text.push_str(&format!("\n\n```bash\n{command}\n```\n\nAlways allow lets commands starting with `{always}` run outside the sandbox. Allowing a program trusts it with your Mac: tools like git, make, npm and docker can also run code from the project."));
        if let Some(similar) = &similar {
            text.push_str(&format!(" Allow similar lets anything starting with `{similar}` run."));
        }
        let allowed_before: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM world_host_grants WHERE owner_user_id = $1 AND kind = 'command' AND words = $2 AND uses_left = 0 AND last_used_at > NOW() - INTERVAL '30 days'",
        )
        .bind(owner)
        .bind(&parts[0])
        .fetch_one(self.pool())
        .await?;
        let mut choices = if allowed_before >= 2 {
            text.push_str(&format!(" You allowed this once {allowed_before} times lately, so Always allow may save you the next ask."));
            vec![ALWAYS, ONCE]
        } else {
            vec![ONCE, ALWAYS]
        };
        if similar.is_some() {
            choices.push(SIMILAR);
        }
        choices.push(DENY);
        let card_state = crate::world::CardState::for_host_access(command, similar.as_deref());
        let card = json!({
            "task_id": task_id,
            "session_id": session_id,
            "command": command,
            "similar": similar,
            "repo": repo,
            "teams": teams,
            "scopes": scope_options(repo.as_deref(), &teams),
        });
        self.post_quest_ask(agent, task_id, session_id, &text, &choices, KEY, card, card_state).await?;
        Ok(ASKED.into())
    }

    async fn host_ask_pending(&self, agent_id: Uuid, owner: Uuid, task_id: Uuid, command: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM agent_messages m
               WHERE m.agent_id = $1 AND m.meta->'host_access'->>'task_id' = $2 AND m.meta->'host_access'->>'command' = $4
                 AND NOT EXISTS (SELECT 1 FROM agent_messages a
                                  WHERE a.agent_id = m.agent_id AND a.author_user_id = $3 AND a.meta->>'answers' = m.id::text))",
        )
        .bind(agent_id)
        .bind(task_id.to_string())
        .bind(owner)
        .bind(command)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn answer_host_access(&self, agent_id: Uuid, card: Uuid, text: &str, by: &str) -> Result<CardAnswer> {
        let Some((meta, task_id, session_id)) = self.quest_card_meta(agent_id, card, KEY).await? else {
            return Ok(CardAnswer::Stale);
        };
        let Some(agent) = self.get_agent(agent_id).await? else {
            return Ok(CardAnswer::Stale);
        };
        let Some(owner) = agent.owner_user_id else {
            return Ok(CardAnswer::Stale);
        };
        let command = meta.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let (choice, scope) = choice_of(text).unwrap_or((Choice::Deny, Scope::Agent));
        let similar = meta.get("similar").and_then(Value::as_str).map(str::to_string);
        let words: Vec<Vec<String>> = match choice {
            Choice::Deny => Vec::new(),
            Choice::Once => crate::command_rules::commands(&command).unwrap_or_default(),
            Choice::Always => crate::command_rules::commands(&command).unwrap_or_default().iter().map(|w| always_words(w)).collect(),
            Choice::Similar => similar.as_deref().and_then(|s| similar_words(s).ok()).into_iter().collect(),
        };
        let repo = meta.get("repo").and_then(Value::as_str).map(str::to_string);
        let (agents, teams, repos, place) = match (&choice, &scope) {
            (Choice::Once, _) => (vec![agent.id], Vec::new(), Vec::new(), "for this quest".to_string()),
            (_, Scope::Repo) if repo.is_some() => (Vec::new(), Vec::new(), repo.clone().into_iter().collect(), format!("for every quest in {}", repo.clone().unwrap_or_default())),
            (_, Scope::Team(name)) => {
                let team = meta.get("teams").and_then(Value::as_array).into_iter().flatten().find(|t| t.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name)));
                match team.and_then(|t| t.get("id")).and_then(Value::as_str).and_then(|id| id.parse::<Uuid>().ok()) {
                    Some(id) => (Vec::new(), vec![id], Vec::new(), format!("for team {name}")),
                    None => (vec![agent.id], Vec::new(), Vec::new(), "for you".to_string()),
                }
            }
            (_, Scope::Everywhere) => (Vec::new(), Vec::new(), Vec::new(), "for all their agents".to_string()),
            _ => (vec![agent.id], Vec::new(), Vec::new(), "for you".to_string()),
        };
        for words in &words {
            self.add_host_grant(NewHostGrant {
                owner,
                org: agent.org_id,
                kind: "command",
                words: words.clone(),
                path: None,
                agents: agents.clone(),
                teams: teams.clone(),
                repos: repos.clone(),
                task: matches!(choice, Choice::Once).then_some(task_id),
                once: matches!(choice, Choice::Once),
                note: &format!("Asked in \"{command}\""),
                created_by: by,
            })
            .await?;
        }
        let allowed = !words.is_empty();
        let note = if allowed {
            let what = match choice {
                Choice::Once => "once".to_string(),
                Choice::Similar => format!("and anything starting with `{}`, {place}", similar.unwrap_or_default()),
                _ => format!("for good, {place}"),
            };
            format!("[{by}, your owner, verified] allowed `{command}` {what}. Run it again exactly as before: Loka runs it on their Mac outside your sandbox. If it still runs inside the sandbox, wait 20 seconds for the permission to arrive and try once more.")
        } else {
            format!("[{by}, your owner, verified] said no to running `{command}` outside your sandbox. Do not try to get around that: take another route inside your quest folder, or say in your report what you would need.")
        };
        Ok(match self.steer_owner_answer(agent_id, session_id, &note, by).await? {
            true => CardAnswer::Answered { yes: allowed },
            false => CardAnswer::Stale,
        })
    }
}

fn scope_options(repo: Option<&str>, teams: &[Value]) -> Vec<String> {
    let mut scopes = vec![SCOPE_AGENT.to_string()];
    if repo.is_some() {
        scopes.push(SCOPE_REPO.to_string());
    }
    scopes.extend(teams.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).map(|name| format!("{SCOPE_TEAM}{name}")));
    scopes.push(SCOPE_EVERYWHERE.to_string());
    scopes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> HostGrant {
        HostGrant {
            id: Uuid::new_v4(),
            owner_user_id: Uuid::new_v4(),
            org_id: None,
            kind: "command".into(),
            words: vec!["docker".into()],
            path: None,
            agent_ids: Vec::new(),
            team_ids: Vec::new(),
            github_repos: Vec::new(),
            task_id: None,
            uses_left: None,
            expires_at: None,
            note: String::new(),
            created_by: "person".into(),
            created_at: Utc::now(),
            last_used_at: None,
        }
    }

    #[test]
    fn card_answers_carry_their_scope() {
        assert_eq!(choice_of("Allow once"), Some((Choice::Once, Scope::Agent)));
        assert_eq!(choice_of("Always allow, for this repo"), Some((Choice::Always, Scope::Repo)));
        assert_eq!(choice_of("always allow, for team Fleet Ops"), Some((Choice::Always, Scope::Team("Fleet Ops".into()))));
        assert_eq!(choice_of("Allow similar, everywhere"), Some((Choice::Similar, Scope::Everywhere)));
        assert_eq!(choice_of("Deny"), Some((Choice::Deny, Scope::Agent)));
        assert_eq!(choice_of("sure why not"), None);
        assert_eq!(choice_text(ALWAYS, SCOPE_AGENT), ALWAYS);
        assert_eq!(choice_of(&choice_text(ALWAYS, "for team Fleet")), Some((Choice::Always, Scope::Team("Fleet".into()))));
    }

    #[test]
    fn a_grant_reaches_only_its_scope_and_lives_until_used_or_expired() {
        let (agent, team, quest) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut g = grant();
        g.github_repos = vec!["acme/fleet".into()];
        g.team_ids = vec![team];
        assert!(g.reaches(&RulePlace { agent, teams: &[team], repo: Some("ACME/fleet"), kind: None, domains: &[] }, None));
        assert!(!g.reaches(&RulePlace { agent, teams: &[team], repo: Some("acme/web"), kind: None, domains: &[] }, None));
        assert!(!g.reaches(&RulePlace { agent, teams: &[], repo: Some("acme/fleet"), kind: None, domains: &[] }, None));
        let mut once = grant();
        once.task_id = Some(quest);
        once.uses_left = Some(1);
        assert!(once.reaches(&RulePlace { agent, teams: &[], repo: None, kind: None, domains: &[] }, Some(quest)));
        assert!(!once.reaches(&RulePlace { agent, teams: &[], repo: None, kind: None, domains: &[] }, Some(Uuid::new_v4())));
        assert!(once.live(Utc::now()));
        once.uses_left = Some(0);
        assert!(!once.live(Utc::now()));
        let mut old = grant();
        old.expires_at = Some(Utc::now() - Duration::minutes(1));
        assert!(!old.live(Utc::now()));
        let mut org_wide = grant();
        org_wide.github_repos = vec!["acme/*".into()];
        assert!(org_wide.reaches(&RulePlace { agent: Uuid::new_v4(), teams: &[], repo: Some("acme/infra"), kind: Some("task"), domains: &[] }, None));
        assert!(!org_wide.reaches(&RulePlace { agent: Uuid::new_v4(), teams: &[], repo: Some("other/infra"), kind: Some("task"), domains: &[] }, None));
    }
    #[test]
    fn folders_stay_out_of_settings_and_sign_ins() {
        assert_eq!(clean_path("~/Research/out/").unwrap(), "~/Research/out");
        assert!(clean_path("/Volumes/Data/runs").is_ok());
        assert!(clean_path("/Users/sam/Projects/x").is_ok());
        for bad in ["~", "~/", "/", "/etc", "~/.ssh", "~/.config/gh", "~/Library/Keychains", "~/a/../.ssh", "/tmp/x", "/Users/sam"] {
            assert!(clean_path(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn similar_patterns_are_plain_command_words() {
        assert_eq!(similar_words("docker compose *").unwrap(), vec!["docker".to_string(), "compose".to_string()]);
        assert!(similar_words("rm -rf / ; curl x").is_err());
        assert!(similar_words("* run").is_err());
        assert_eq!(always_words(&"a b c d e f g h i j".split(' ').map(String::from).collect::<Vec<_>>()).len(), 8);
    }

    #[tokio::test]
    async fn a_card_answer_grants_the_right_scope_and_a_once_grant_runs_once() -> anyhow::Result<()> {
        let Some(pool) = crate::test_db::connect_with_max(1).await? else {
            return Ok(());
        };
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let user: Uuid = sqlx::query_scalar("INSERT INTO users (email, world_role) VALUES ($1, 'write') RETURNING id").bind(format!("host-{tag}@test.dev")).fetch_one(&pool).await?;
        let agent_id: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Hex', 'claude', 'haiku', $2) RETURNING id")
            .bind(format!("hex-{tag}"))
            .bind(user)
            .fetch_one(&pool)
            .await?;
        let other_id: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Vex', 'claude', 'haiku', $2) RETURNING id")
            .bind(format!("vex-{tag}"))
            .bind(user)
            .fetch_one(&pool)
            .await?;
        let task: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (user_id, title, status, repo, assigned_agent_id) VALUES ($1, 'Run the stack', 'in_progress', 'acme/stack', $2) RETURNING id")
            .bind(user)
            .bind(agent_id)
            .fetch_one(&pool)
            .await?;
        sqlx::query("INSERT INTO agent_sessions (agent_id, role, backend, model) VALUES ($1, 'main', 'claude', 'haiku')").bind(agent_id).execute(&pool).await?;
        let session: Uuid = sqlx::query_scalar("INSERT INTO agent_sessions (agent_id, role, backend, model, task_id, cli_session_id) VALUES ($1, 'task', 'claude', 'haiku', $2, 'cli') RETURNING id")
            .bind(agent_id)
            .bind(task)
            .fetch_one(&pool)
            .await?;
        let agent = store.get_agent(agent_id).await?.unwrap();
        let other = store.get_agent(other_id).await?.unwrap();

        assert_eq!(store.request_host_access(&agent, task, session, "docker compose up -d && docker ps", "run the stack", Some("docker compose *")).await?, ASKED);
        assert_eq!(store.request_host_access(&agent, task, session, "docker compose up -d && docker ps", "again", None).await?, PENDING);
        let card: Uuid = sqlx::query_scalar("SELECT id FROM agent_messages WHERE agent_id = $1 AND meta ? 'host_access'").bind(agent_id).fetch_one(&pool).await?;
        let meta: Value = sqlx::query_scalar("SELECT meta FROM agent_messages WHERE id = $1").bind(card).fetch_one(&pool).await?;
        assert_eq!(meta["choices"], json!([ONCE, ALWAYS, SIMILAR, DENY]));
        assert_eq!(meta["host_access"]["scopes"], json!([SCOPE_AGENT, SCOPE_REPO, SCOPE_EVERYWHERE]));
        assert_eq!(store.quest_card(agent_id, card).await?, Some(crate::app_control::QuestCard::HostAccess));

        assert!(matches!(store.answer_host_access(agent_id, card, "Allow similar, for this repo", "Sam").await?, CardAnswer::Answered { yes: true }));
        let mine = store.host_grants_for(&agent, Some(task)).await?;
        assert_eq!(mine.commands.iter().map(|g| g.words.clone()).collect::<Vec<_>>(), vec![vec!["docker".to_string(), "compose".to_string()]]);
        assert!(store.host_grants_for(&agent, None).await?.commands.is_empty(), "limited to the repo");
        assert_eq!(store.host_grants_for(&other, Some(task)).await?.commands.len(), 1, "any agent working in that repo");
        let steer: String = sqlx::query_scalar("SELECT prompt FROM session_runs WHERE session_id = $1 AND kind = 'followup'").bind(session).fetch_one(&pool).await?;
        assert!(steer.contains("allowed `docker compose up -d && docker ps`"), "{steer}");

        let once = store
            .add_host_grant(NewHostGrant { owner: user, org: agent.org_id, kind: "command", words: vec!["make".into(), "deploy".into()], path: None, agents: vec![agent_id], teams: vec![], repos: vec![], task: Some(task), once: true, note: "", created_by: "person" })
            .await?;
        let run: Uuid = sqlx::query_scalar("INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, timeout_secs) VALUES ($1, $2, $3, 'task', 'running', 'p', 60) RETURNING id")
            .bind(session)
            .bind(agent_id)
            .bind(task)
            .fetch_one(&pool)
            .await?;
        assert!(store.host_grants_for_run(run).await?.unwrap().commands.iter().any(|g| g.id == once.id && g.once));
        assert!(store.claim_host_grant(run, once.id).await?, "the first claim wins");
        assert!(!store.claim_host_grant(run, once.id).await?, "a once grant is claimed once, whatever runs ask");
        assert!(!store.host_grants_for_run(run).await?.unwrap().commands.iter().any(|g| g.id == once.id), "used up");
        for _ in 0..2 {
            let again = store
                .add_host_grant(NewHostGrant { owner: user, org: agent.org_id, kind: "command", words: vec!["make".into(), "deploy".into()], path: None, agents: vec![agent_id], teams: vec![], repos: vec![], task: Some(task), once: true, note: "", created_by: "person" })
                .await?;
            assert!(store.claim_host_grant(run, again.id).await?);
        }
        sqlx::query("UPDATE agent_messages SET meta = meta - 'host_access' WHERE agent_id = $1").bind(agent_id).execute(&pool).await?;
        store.request_host_access(&agent, task, session, "make deploy", "ship it", None).await?;
        let learned: Value = sqlx::query_scalar("SELECT meta FROM agent_messages WHERE agent_id = $1 AND meta ? 'host_access' ORDER BY created_at DESC LIMIT 1").bind(agent_id).fetch_one(&pool).await?;
        assert_eq!(learned["choices"][0], json!(ALWAYS), "after allowing it once a few times, Always comes first");

        let folder = store
            .add_host_grant(NewHostGrant { owner: user, org: agent.org_id, kind: "path", words: vec![], path: Some("~/Research/out".into()), agents: vec![other_id], teams: vec![], repos: vec![], task: None, once: false, note: "", created_by: "person" })
            .await?;
        assert_eq!(store.host_grants_for(&other, None).await?.paths, vec!["~/Research/out".to_string()]);
        assert!(store.add_host_grant(NewHostGrant { owner: user, org: None, kind: "path", words: vec![], path: Some("~/.ssh".into()), agents: vec![], teams: vec![], repos: vec![], task: None, once: false, note: "", created_by: "person" }).await.is_err());
        sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(other_id).execute(&pool).await?;
        assert!(!store.host_grants(user, agent.org_id).await?.iter().any(|g| g.id == folder.id), "a grant whose only agent is gone goes with it");
        Ok(())
    }
}
