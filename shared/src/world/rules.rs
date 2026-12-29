#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct WorldRule {
    pub id: Uuid,
    pub user_id: Option<Uuid>,
    pub scope: String,
    pub body: String,
    pub enabled: bool,
    pub position: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[sqlx(default)]
    #[serde(default)]
    pub github_repos: Vec<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub agent_ids: Vec<Uuid>,
    #[sqlx(default)]
    #[serde(default)]
    pub team_ids: Vec<Uuid>,
    #[sqlx(default)]
    #[serde(default)]
    pub task_kinds: Vec<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub default_key: Option<String>,
    #[sqlx(default)]
    #[serde(default)]
    pub stock: bool,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Value>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

pub fn normalize_domain_slug(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_whitespace() { '-' } else { c })
        .collect();
    let mut collapsed = String::with_capacity(cleaned.len());
    let mut prev_dash = false;
    for ch in cleaned.chars() {
        if ch == '-' {
            if !prev_dash && !collapsed.is_empty() {
                collapsed.push('-');
                prev_dash = true;
            }
        } else {
            collapsed.push(ch);
            prev_dash = false;
        }
    }
    let slug = collapsed.trim_end_matches('-');
    if slug.is_empty() || slug.len() > 64 {
        return None;
    }
    let bytes = slug.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return None;
    }
    if bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_') {
        Some(slug.to_string())
    } else {
        None
    }
}

pub fn clean_rule_domain(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = raw.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_');
    if valid {
        Ok(Some(lower))
    } else {
        Err(anyhow::anyhow!(
            "rule domain must be 1 to 64 lowercase letters, digits, hyphens or underscores (for example ops-fleet or loka)"
        ))
    }
}

pub fn active_rule_domains(agent_tags: &[String], agent_slug: &str, team_names: &[&str], repo: Option<&str>) -> Vec<String> {
    let mut domains = Vec::new();
    let mut push = |raw: &str| {
        if let Some(slug) = normalize_domain_slug(raw) {
            if !domains.iter().any(|existing: &String| existing == &slug) {
                domains.push(slug);
            }
        }
    };
    for tag in agent_tags {
        push(tag);
    }
    push(agent_slug);
    for name in team_names {
        push(name);
    }
    if let Some(repo) = repo.map(str::trim).filter(|r| !r.is_empty()) {
        if let Some((owner, name)) = repo.split_once('/') {
            push(owner);
            push(name);
            push(&format!("{owner}-{name}"));
        } else {
            push(repo);
        }
    }
    domains
}

pub const RULE_TASK_KINDS: &[&str] = &["task", "review", "quick", "direct"];

pub fn clean_task_kinds(kinds: &[String]) -> Result<Vec<String>> {
    let mut clean: Vec<String> = Vec::new();
    for raw in kinds.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
        let canonical = match raw.to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "task" | "quest" | "quests" => "task",
            "review" | "reviews" => "review",
            "quick" | "quick_chat" | "quick_chats" => "quick",
            "direct" | "folder" | "folders" => "direct",
            _ => anyhow::bail!("{raw} is not a work kind (use task, review, quick or direct)."),
        };
        if !clean.iter().any(|known| known == canonical) {
            clean.push(canonical.to_string());
        }
    }
    Ok(clean)
}

pub fn repo_matches(pattern: &str, repo: &str) -> bool {
    let pattern = pattern.trim();
    let repo = repo.trim();
    if pattern.eq_ignore_ascii_case(repo) {
        return true;
    }
    if let Some(org) = pattern.strip_suffix("/*") {
        if let Some((repo_org, repo_name)) = repo.split_once('/') {
            return !repo_name.is_empty() && repo_org.eq_ignore_ascii_case(org);
        }
    }
    false
}

#[derive(Debug, Clone, Copy)]
pub struct RulePlace<'a> {
    pub agent: Uuid,
    pub teams: &'a [Uuid],
    pub repo: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub domains: &'a [String],
}

impl WorldRule {
    pub fn names_who(&self) -> bool {
        !self.agent_ids.is_empty() || !self.team_ids.is_empty()
    }

    pub fn reaches_who(&self, place: &RulePlace) -> bool {
        !self.names_who() || self.agent_ids.contains(&place.agent) || self.team_ids.iter().any(|team| place.teams.contains(team))
    }

    pub fn reaches_repo(&self, repo: Option<&str>) -> bool {
        self.github_repos.is_empty()
            || repo.is_some_and(|repo| self.github_repos.iter().any(|named| repo_matches(named, repo)))
    }

    pub fn reaches_kind(&self, kind: Option<&str>) -> bool {
        self.task_kinds.is_empty()
            || kind.is_none()
            || kind.is_some_and(|kind| self.task_kinds.iter().any(|named| named.eq_ignore_ascii_case(kind.trim())))
    }

    pub fn reaches_domain(&self, domains: &[String]) -> bool {
        let Some(domain) = self.domain.as_deref() else {
            return true;
        };
        domains.iter().any(|active| active.eq_ignore_ascii_case(domain))
    }

    pub fn reaches(&self, place: &RulePlace) -> bool {
        self.reaches_who(place) && self.reaches_repo(place.repo) && self.reaches_kind(place.kind) && self.reaches_domain(place.domains)
    }
}

#[derive(Debug)]
pub enum RuleTargets {
    Saved(Box<WorldRule>),
    Missing,
    Refused(String),
}

pub fn rules_reaching(rules: Vec<WorldRule>, place: &RulePlace) -> Vec<WorldRule> {
    rules.into_iter().filter(|rule| rule.reaches(place)).collect()
}

pub async fn materialize_default_with<'e, E: sqlx::PgExecutor<'e>>(executor: E, id: Uuid, user_id: Uuid, org: Uuid) -> Result<()> {
    let Some(rule) = crate::default_rules::for_id(user_id, org, id) else {
        return Ok(());
    };
    let index = crate::default_rules::DEFAULTS.iter().position(|d| d.key == rule.key).unwrap_or(0) as i32;
    sqlx::query(
        "INSERT INTO world_rules (id, user_id, org_id, scope, body, position, default_key, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, '2026-12-09T00:00:00Z') ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(user_id)
    .bind(org)
    .bind(rule.scope)
    .bind(rule.body)
    .bind(-1000 + index)
    .bind(rule.key)
    .execute(executor)
    .await?;
    Ok(())
}

pub fn without_repo_rules(rules: &[WorldRule]) -> Vec<WorldRule> {
    rules.iter().filter(|rule| rule.github_repos.is_empty()).cloned().collect()
}

pub fn rules_for_main(rules: Vec<WorldRule>, agent: Uuid, teams: &[Uuid]) -> Vec<WorldRule> {
    let place = RulePlace { agent, teams, repo: None, kind: Some("talk"), domains: &[] };
    rules
        .into_iter()
        .filter(|rule| rule.reaches_who(&place) && rule.reaches_repo(None) && rule.reaches_kind(Some("talk")))
        .collect()
}

pub fn split_domain_rules(rules: Vec<WorldRule>, domains: &[String]) -> (Vec<WorldRule>, Vec<WorldRule>) {
    let mut matching = Vec::new();
    let mut other_domains = Vec::new();
    for rule in rules {
        if rule.reaches_domain(domains) {
            matching.push(rule);
        } else {
            other_domains.push(rule);
        }
    }
    (matching, other_domains)
}

pub const MAX_RULE_TARGETS: usize = 50;

impl WorldStore {
    pub async fn rules_for(&self, owner: Option<Uuid>, org: Option<Uuid>) -> Result<Vec<WorldRule>> {
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        let rules = sqlx::query_as::<_, WorldRule>(
            "SELECT * FROM world_rules
             WHERE org_id = $2 AND (user_id IS NULL OR user_id = $1)
             ORDER BY position, created_at",
        )
        .bind(owner)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        Ok(crate::default_rules::with_defaults(rules, owner, Some(org)).into_iter().filter(|rule| rule.enabled).collect())
    }

    pub async fn care_for(&self, agent: &WorldAgent, repo: Option<&str>) -> crate::care::Care {
        let (rules, teams) = match tokio::try_join!(self.rules_for(agent.owner_user_id, agent.org_id), self.teams_of_agent(agent.id)) {
            Ok(found) => found,
            Err(_) => return crate::care::Care::default(),
        };
        let team_ids: Vec<Uuid> = teams.iter().map(|t| t.team.id).collect();
        let team_names: Vec<&str> = teams.iter().map(|t| t.team.name.as_str()).collect();
        let domains = active_rule_domains(&agent.tags, &agent.slug, &team_names, repo);
        crate::care::level(&rules_reaching(rules, &RulePlace { agent: agent.id, teams: &team_ids, repo, kind: Some("task"), domains: &domains }))
    }

    pub async fn care_for_task(&self, agent: &WorldAgent, task: Uuid) -> crate::care::Care {
        let repo = sqlx::query_scalar::<_, Option<String>>("SELECT repo FROM agent_tasks WHERE id = $1").bind(task).fetch_optional(&self.pool).await.ok().flatten().flatten();
        self.care_for(agent, repo.as_deref()).await
    }

    pub async fn materialize_default(&self, id: Uuid, user_id: Uuid, org: Uuid) -> Result<()> {
        materialize_default_with(&self.pool, id, user_id, org).await
    }

    pub async fn untargeted_care_rule(&self, user_id: Uuid, org: Option<Uuid>) -> Result<Option<WorldRule>> {
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        Ok(sqlx::query_as::<_, WorldRule>(
            "SELECT * FROM world_rules WHERE user_id = $1 AND org_id = $2 AND scope = 'care'
               AND cardinality(agent_ids) = 0 AND cardinality(team_ids) = 0 AND cardinality(github_repos) = 0 AND cardinality(task_kinds) = 0
               AND domain IS NULL
             ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(user_id)
        .bind(org)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn list_rules(&self, user_id: Uuid, org: Option<Uuid>) -> Result<Vec<WorldRule>> {
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        let rules = sqlx::query_as::<_, WorldRule>(
            "SELECT * FROM world_rules WHERE org_id = $2 AND (user_id IS NULL OR user_id = $1) ORDER BY position, created_at",
        )
        .bind(user_id)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        Ok(crate::default_rules::with_defaults(rules, Some(user_id), Some(org)))
    }

    pub async fn create_rule(&self, user_id: Option<Uuid>, org: Option<Uuid>, scope: &str, body: &str) -> Result<WorldRule> {
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        let rule = sqlx::query_as::<_, WorldRule>(
            "INSERT INTO world_rules (user_id, scope, body, position, org_id)
             VALUES ($1, $2, $3, COALESCE((SELECT MAX(position) FROM world_rules WHERE org_id = $4), 0) + 10, $4)
             RETURNING *",
        )
        .bind(user_id)
        .bind(scope)
        .bind(body)
        .bind(org)
        .fetch_one(&self.pool)
        .await?;
        self.notify_owner_runners(user_id, Some(org)).await;
        Ok(rule)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_rule(
        &self,
        id: Uuid,
        user_id: Uuid,
        org: Uuid,
        admin: bool,
        scope: Option<&str>,
        body: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<Option<WorldRule>> {
        self.materialize_default(id, user_id, org).await?;
        let updated = sqlx::query_as::<_, WorldRule>(
            "UPDATE world_rules
             SET scope = COALESCE($5, scope), body = COALESCE($6, body),
                 enabled = COALESCE($7, enabled), updated_at = NOW()
             WHERE id = $1 AND org_id = $3 AND (user_id = $2 OR ($4 AND user_id IS NULL))
             RETURNING *",
        )
        .bind(id)
        .bind(user_id)
        .bind(org)
        .bind(admin)
        .bind(scope)
        .bind(body)
        .bind(enabled)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(rule) = &updated {
            self.notify_owner_runners(rule.user_id, Some(org)).await;
        }
        Ok(updated)
    }

    pub async fn set_rule_task_kinds(
        &self,
        id: Uuid,
        user_id: Uuid,
        org: Uuid,
        admin: bool,
        kinds: &[String],
    ) -> Result<Option<WorldRule>> {
        let kinds = clean_task_kinds(kinds)?;
        self.materialize_default(id, user_id, org).await?;
        let updated = sqlx::query_as::<_, WorldRule>(
            "UPDATE world_rules SET task_kinds = $5, updated_at = NOW()
             WHERE id = $1 AND org_id = $3 AND (user_id = $2 OR ($4 AND user_id IS NULL))
             RETURNING *",
        )
        .bind(id)
        .bind(user_id)
        .bind(org)
        .bind(admin)
        .bind(kinds)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(rule) = &updated {
            self.notify_owner_runners(rule.user_id, Some(org)).await;
        }
        Ok(updated)
    }

    pub async fn set_rule_domain(
        &self,
        id: Uuid,
        user_id: Uuid,
        org: Uuid,
        admin: bool,
        domain: Option<&str>,
    ) -> Result<Option<WorldRule>> {
        let domain = clean_rule_domain(domain)?;
        self.materialize_default(id, user_id, org).await?;
        let updated = sqlx::query_as::<_, WorldRule>(
            "UPDATE world_rules SET domain = $5, updated_at = NOW()
             WHERE id = $1 AND org_id = $3 AND (user_id = $2 OR ($4 AND user_id IS NULL))
             RETURNING *",
        )
        .bind(id)
        .bind(user_id)
        .bind(org)
        .bind(admin)
        .bind(domain)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(rule) = &updated {
            self.notify_owner_runners(rule.user_id, Some(org)).await;
        }
        Ok(updated)
    }

    pub async fn set_rule_targets(
        &self,
        id: Uuid,
        user_id: Uuid,
        org: Uuid,
        admin: bool,
        agents: Option<&[Uuid]>,
        teams: Option<&[Uuid]>,
    ) -> Result<RuleTargets> {
        let dedup = |ids: &[Uuid]| {
            let mut seen: Vec<Uuid> = Vec::new();
            for id in ids {
                if !seen.contains(id) {
                    seen.push(*id);
                }
            }
            seen
        };
        let agents = agents.map(dedup);
        let teams = teams.map(dedup);
        if agents.as_ref().is_some_and(|ids| ids.len() > MAX_RULE_TARGETS) || teams.as_ref().is_some_and(|ids| ids.len() > MAX_RULE_TARGETS) {
            return Ok(RuleTargets::Refused(format!("A rule can name at most {MAX_RULE_TARGETS} agents and {MAX_RULE_TARGETS} teams.")));
        }
        let mut tx = self.pool.begin().await?;
        materialize_default_with(&mut *tx, id, user_id, org).await?;
        let rule = sqlx::query_as::<_, WorldRule>(
            "SELECT * FROM world_rules WHERE id = $1 AND org_id = $3 AND (user_id = $2 OR ($4 AND user_id IS NULL)) FOR UPDATE",
        )
        .bind(id)
        .bind(user_id)
        .bind(org)
        .bind(admin)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(rule) = rule else {
            return Ok(RuleTargets::Missing);
        };
        let global = rule.user_id.is_none();
        if let Some(agents) = agents.as_deref().filter(|ids| !ids.is_empty()) {
            let known: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM agent_profiles
                 WHERE id = ANY($1) AND org_id = $3 AND ($4 OR owner_user_id = $2)",
            )
            .bind(agents)
            .bind(user_id)
            .bind(org)
            .bind(global)
            .fetch_one(&mut *tx)
            .await?;
            if known != agents.len() as i64 {
                return Ok(RuleTargets::Refused("A rule can only name your own agents, or for a rule for everyone, agents of this organization.".into()));
            }
        }
        if let Some(teams) = teams.as_deref().filter(|ids| !ids.is_empty()) {
            let known: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM agent_teams t LEFT JOIN channels c ON c.id = t.channel_id
                 WHERE t.id = ANY($1) AND ($4 OR t.owner_user_id = $2)
                   AND (c.org_id = $3 OR (t.channel_id IS NULL AND NOT $4))",
            )
            .bind(teams)
            .bind(user_id)
            .bind(org)
            .bind(global)
            .fetch_one(&mut *tx)
            .await?;
            if known != teams.len() as i64 {
                return Ok(RuleTargets::Refused("A rule can only name your own teams, or for a rule for everyone, teams of this organization.".into()));
            }
        }
        let updated = sqlx::query_as::<_, WorldRule>(
            "UPDATE world_rules SET agent_ids = COALESCE($2, agent_ids), team_ids = COALESCE($3, team_ids), updated_at = NOW()
             WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(agents)
        .bind(teams)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        self.notify_owner_runners(updated.user_id, Some(org)).await;
        Ok(RuleTargets::Saved(Box::new(updated)))
    }

    pub async fn delete_rule(&self, id: Uuid, user_id: Uuid, org: Uuid, admin: bool) -> Result<u64> {
        let deleted = sqlx::query_as::<_, (Option<Uuid>, Uuid)>(
            "DELETE FROM world_rules WHERE id = $1 AND org_id = $3 AND (user_id = $2 OR ($4 AND user_id IS NULL)) RETURNING user_id, org_id",
        )
        .bind(id)
        .bind(user_id)
        .bind(org)
        .bind(admin)
        .fetch_optional(&self.pool)
        .await?;
        if let Some((owner, org)) = deleted {
            self.notify_owner_runners(owner, Some(org)).await;
            return Ok(1);
        }
        Ok(0)
    }
}
