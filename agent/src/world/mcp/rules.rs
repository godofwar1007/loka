#[allow(unused_imports)]
use super::*;

pub(super) fn rule_reach(rule: &loka_shared::world::WorldRule, names: &std::collections::HashMap<Uuid, String>) -> String {
    let named = |ids: &[Uuid]| ids.iter().map(|id| names.get(id).cloned().unwrap_or_else(|| "a removed one".into())).collect::<Vec<_>>().join(", ");
    let mut parts = Vec::new();
    if let Some(domain) = rule.domain.as_deref() {
        parts.push(format!("domain {domain}"));
    }
    if !rule.agent_ids.is_empty() {
        parts.push(format!("agents {}", named(&rule.agent_ids)));
    }
    if !rule.team_ids.is_empty() {
        parts.push(format!("teams {}", named(&rule.team_ids)));
    }
    if !rule.github_repos.is_empty() {
        parts.push(format!("repos {}", rule.github_repos.join(", ")));
    }
    if !rule.task_kinds.is_empty() {
        parts.push(format!("kinds {}", rule.task_kinds.join(", ")));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" (only for {})", parts.join("; "))
    }
}

impl Server {
    pub(super) async fn save_rule_targets(&self, rule: Uuid, owner: Uuid, args: &Value) -> Result<()> {
        let mut agents = None;
        if let Some(names) = string_list(args.get("agents")) {
            let mut ids = Vec::new();
            for name in names {
                ids.push(self.managed_agent(&name).await?.id);
            }
            agents = Some(ids);
        }
        let mut teams = None;
        if let Some(names) = string_list(args.get("teams")) {
            let mut ids = Vec::new();
            for name in names {
                ids.push(super::teams_tools::resolve_team(&self.store, owner, self.caller.org_id, &name).await?.id);
            }
            teams = Some(ids);
        }
        if agents.is_none() && teams.is_none() {
            return Ok(());
        }
        let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
        match self.store.set_rule_targets(rule, owner, org, false, agents.as_deref(), teams.as_deref()).await? {
            loka_shared::world::RuleTargets::Saved(_) => Ok(()),
            loka_shared::world::RuleTargets::Missing => bail!("that rule is gone"),
            loka_shared::world::RuleTargets::Refused(why) => bail!("{why}"),
        }
    }

    pub(super) async fn rule_target_names(&self, rules: &[loka_shared::world::WorldRule]) -> Result<std::collections::HashMap<Uuid, String>> {
        let ids: Vec<Uuid> = rules.iter().flat_map(|r| r.agent_ids.iter().chain(r.team_ids.iter()).copied()).collect();
        if ids.is_empty() {
            return Ok(Default::default());
        }
        Ok(sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, name FROM agent_profiles WHERE id = ANY($1) UNION ALL SELECT id, name FROM agent_teams WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(self.store.pool())
        .await?
        .into_iter()
        .collect())
    }

    pub(super) async fn call_rules(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        match name {
            "offer_memory" => match self.quick {
                Some(session) => {
                    self.store.offer_memory(&self.caller, session, need("line")?).await?;
                    Ok("Offered. They decide with the Remember button; do not save it any other way. Now write your full answer to everything they asked as your last message: text from before this call is not shown.".to_string())
                }
                None => Err(anyhow!("offer_memory only works in a quick chat")),
            },
            "offer_rule" => {
                if self.quick.is_some() || self.aside || self.read_only {
                    bail!("offer_rule only works in main chat");
                }
                self.store
                    .offer_rule(&self.caller, need("body")?, arg("scope"), arg("target"), arg("reason"), arg("domain"))
                    .await?;
                Ok("Posted the Save as rule card. Your person can edit it, pick the scope, and save or dismiss it.".to_string())
            }
            "offer_outcome" => {
                if self.quick.is_some() || self.aside || self.read_only {
                    bail!("offer_outcome only works in main chat");
                }
                self.store
                    .offer_outcome(
                        &self.caller,
                        need("key")?,
                        need("title")?,
                        need("summary")?,
                        arg("accept_label"),
                        need("accept_message")?,
                    )
                    .await?;
                Ok("Posted the outcome offer card. Remembered once-only so it will not be repeated.".to_string())
            }
            "rules" => {
                let rules = self.store.list_rules(self.owner()?, self.caller.org_id).await?;
                let names = self.rule_target_names(&rules).await?;
                if let Some(prefix) = arg("id") {
                    let rule = rules.iter().find(|r| r.id.to_string().starts_with(prefix)).ok_or_else(|| anyhow!("no rule with id {prefix}; check rules"))?;
                    return Ok(format!("{} [{}{}]{}\n{}", rule.id, rule.scope, if rule.enabled { "" } else { ", off" }, rule_reach(rule, &names), rule.body.trim()));
                }
                let domain_filter = loka_shared::world::clean_rule_domain(arg("domain"))?;
                let rules: Vec<_> = match domain_filter.as_deref() {
                    Some(domain) => rules.into_iter().filter(|r| r.domain.as_deref() == Some(domain)).collect(),
                    None => rules,
                };
                if rules.is_empty() {
                    return Ok(match domain_filter {
                        Some(domain) => format!("No rules in domain {domain}."),
                        None => "No rules.".into(),
                    });
                }
                Ok(rules
                    .into_iter()
                    .map(|r| {
                        format!(
                            "- {} [{}{}{}{}]{} {}",
                            &r.id.to_string()[..8],
                            r.scope,
                            if r.user_id.is_none() { ", global" } else { "" },
                            match (&r.default_key, r.stock) { (Some(_), true) => ", Loka default", (Some(_), false) => ", changed Loka default", _ => "" },
                            if r.enabled { "" } else { ", off" },
                            rule_reach(&r, &names),
                            short(&r.body, 300),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "read_rules" => {
                let owner = self.owner()?;
                let (rules, teams) = tokio::try_join!(
                    self.store.rules_for(Some(owner), self.caller.org_id),
                    self.store.teams_of_agent(self.caller.id)
                )?;
                let team_ids: Vec<Uuid> = teams.iter().map(|t| t.team.id).collect();
                let place = loka_shared::world::RulePlace {
                    agent: self.caller.id,
                    teams: &team_ids,
                    repo: None,
                    kind: None,
                    domains: &[],
                };
                let visible: Vec<_> = rules
                    .into_iter()
                    .filter(|r| r.enabled && r.reaches_who(&place))
                    .collect();
                let names = self.rule_target_names(&visible).await?;
                let mut domains: std::collections::BTreeMap<String, Vec<&loka_shared::world::WorldRule>> = std::collections::BTreeMap::new();
                for rule in &visible {
                    if let Some(domain) = rule.domain.as_ref() {
                        domains.entry(domain.clone()).or_default().push(rule);
                    }
                }
                let requested = loka_shared::world::clean_rule_domain(arg("domain"))?;
                let Some(domain) = requested else {
                    if domains.is_empty() {
                        return Ok("No domain-scoped rules are configured. All enabled rules are already included in your prompt.".into());
                    }
                    let lines: Vec<String> = domains
                        .iter()
                        .map(|(slug, list)| {
                            let preview = list.first().map(|r| short(&r.body, 90)).unwrap_or_default();
                            format!("- {slug} ({} rule{}): {preview}", list.len(), if list.len() == 1 { "" } else { "s" })
                        })
                        .collect();
                    return Ok(format!(
                        "Available rule domains (call read_rules with domain to read any in full):\n{}",
                        lines.join("\n")
                    ));
                };
                let Some(matching) = domains.get(&domain) else {
                    if domains.is_empty() {
                        return Ok(format!("No rules in domain {domain}. No domain-scoped rules are configured."));
                    }
                    let available: Vec<&str> = domains.keys().map(String::as_str).collect();
                    return Ok(format!("No rules in domain {domain}. Available domains: {}.", available.join(", ")));
                };
                let lines: Vec<String> = matching
                    .iter()
                    .map(|r| {
                        format!(
                            "- {} [{}{}]{}\n  {}",
                            &r.id.to_string()[..8],
                            r.scope,
                            if r.user_id.is_none() { ", global" } else { "" },
                            rule_reach(r, &names),
                            r.body.trim(),
                        )
                    })
                    .collect();
                Ok(format!("Rules in domain {domain} ({}):\n{}", matching.len(), lines.join("\n")))
            }
            "set_rule" => {
                self.require(powers::MANAGE_POWERS)?;
                let owner = self.owner()?;
                let scope = arg("scope");
                if let Some(scope) = scope {
                    if !matches!(scope, "talk" | "work" | "all" | "allow" | "care") {
                        bail!("scope must be talk, work, all, care or allow");
                    }
                }
                let care_body = |scope: Option<&str>, body: Option<&str>| -> Result<Option<String>> {
                    match (scope, body) {
                        (Some("care"), Some(body)) => loka_shared::care::Care::parse(body).map(|c| Some(c.as_str().to_string())).ok_or_else(|| anyhow!("a care rule's body is careful, balanced or fun")),
                        (_, body) => Ok(body.map(str::to_string)),
                    }
                };
                if scope == Some(loka_shared::approvals::SCOPE) {
                    self.require_owner_asked().await?;
                }
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                let Some(prefix) = arg("id") else {
                    let body = care_body(scope, Some(need("body")?))?.unwrap_or_default();
                    let body = body.as_str();
                    let pin = args.get("model").map(loka_shared::variety::rule_model).transpose().map_err(|e| anyhow!(e))?;
                    if pin.is_some() {
                        self.require_owner_asked().await?;
                    }
                    let domain = loka_shared::world::clean_rule_domain(arg("domain"))?;
                    let targeted = domain.is_some()
                        || ["agents", "teams", "github_repos", "task_kinds"].iter().any(|key| string_list(args.get(*key)).is_some_and(|list| !list.is_empty()));
                    if scope == Some(loka_shared::care::SCOPE) && !targeted {
                        if let Some(existing) = self.store.untargeted_care_rule(owner, Some(org)).await? {
                            self.store.update_rule(existing.id, owner, org, false, None, Some(body), Some(true)).await?;
                            return Ok(format!("Set how careful everywhere to {body}. {RULE_TIMING}"));
                        }
                    }
                    let rule = self.store.create_rule(Some(owner), Some(org), scope.unwrap_or("all"), body).await?;
                    if let Some(pin) = pin.flatten() {
                        self.store.set_rule_model(rule.id, owner, org, false, Some(&pin)).await?.ok_or_else(|| anyhow!("{RULE_MODEL_ON_ALLOW}"))?;
                    }
                    if let Some(slug) = domain.as_deref() {
                        self.store.set_rule_domain(rule.id, owner, org, false, Some(slug)).await?.ok_or_else(|| anyhow!("could not set that rule's domain"))?;
                    }
                    if let Some(repos) = string_list(args.get("github_repos")) {
                        if rule.scope == loka_shared::approvals::SCOPE {
                            self.require_owner_asked().await?;
                        }
                        self.store.set_rule_repos(rule.id, owner, org, false, &repos).await?.ok_or_else(|| anyhow!("could not limit that rule to repos"))?;
                    }
                    if let Some(kinds) = string_list(args.get("task_kinds")) {
                        if rule.scope == loka_shared::approvals::SCOPE {
                            self.require_owner_asked().await?;
                        }
                        self.store.set_rule_task_kinds(rule.id, owner, org, false, &kinds).await?.ok_or_else(|| anyhow!("could not limit that rule to work kinds"))?;
                    }
                    self.save_rule_targets(rule.id, owner, args).await?;
                    if !targeted && rule.scope != loka_shared::care::SCOPE {
                        return Ok(format!(
                            "Added rule {} ({}, applies to all agents). Tip: narrow it with domain, agents, teams, or github_repos if it only applies to part of the work. {RULE_TIMING}",
                            &rule.id.to_string()[..8],
                            rule.scope
                        ));
                    }
                    return Ok(format!("Added rule {} ({}). {RULE_TIMING}", &rule.id.to_string()[..8], rule.scope));
                };
                let rule = self
                    .store
                    .list_rules(owner, Some(org))
                    .await?
                    .into_iter()
                    .find(|r| r.id.to_string().starts_with(prefix))
                    .ok_or_else(|| anyhow!("no rule with id {prefix}; check rules"))?;
                if rule.user_id.is_none() {
                    bail!("that is a global rule; only an admin can change it in the app");
                }
                if args.get("delete").and_then(Value::as_bool) == Some(true) {
                    if rule.stock {
                        bail!("that is a Loka default your owner has not changed; turn it off with enabled false instead");
                    }
                    self.store.delete_rule(rule.id, owner, org, false).await?;
                    return Ok(if rule.default_key.is_some() {
                        format!("Reset rule {} to the Loka default.", &rule.id.to_string()[..8])
                    } else {
                        format!("Deleted rule {}.", &rule.id.to_string()[..8])
                    });
                }
                let enabled = args.get("enabled").and_then(Value::as_bool);
                let repos = string_list(args.get("github_repos"));
                let kinds = string_list(args.get("task_kinds"));
                let domain_update: Option<Option<String>> = match args.get("domain") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(Value::String(raw)) => Some(loka_shared::world::clean_rule_domain(Some(raw))?),
                    Some(_) => bail!("domain must be a lowercase slug string or empty"),
                };
                let pin = args.get("model").map(loka_shared::variety::rule_model).transpose().map_err(|e| anyhow!(e))?;
                let approval = rule.scope == loka_shared::approvals::SCOPE || scope == Some(loka_shared::approvals::SCOPE);
                let widens = enabled == Some(true) || arg("body").is_some() || args.get("agents").is_some() || args.get("teams").is_some() || repos.is_some() || kinds.is_some() || domain_update.is_some();
                if pin.is_some() || (approval && widens) {
                    self.require_owner_asked().await?;
                }
                let updated = self
                    .store
                    .update_rule(rule.id, owner, org, false, scope, care_body(scope.or(Some(rule.scope.as_str())), arg("body"))?.as_deref(), enabled)
                    .await?
                    .ok_or_else(|| anyhow!("could not change that rule"))?;
                if let Some(domain) = domain_update {
                    self.store.set_rule_domain(updated.id, owner, org, false, domain.as_deref()).await?.ok_or_else(|| anyhow!("could not set that rule's domain"))?;
                }
                if let Some(repos) = repos {
                    self.store.set_rule_repos(updated.id, owner, org, false, &repos).await?.ok_or_else(|| anyhow!("could not limit that rule to repos"))?;
                }
                if let Some(kinds) = kinds {
                    self.store.set_rule_task_kinds(updated.id, owner, org, false, &kinds).await?.ok_or_else(|| anyhow!("could not limit that rule to work kinds"))?;
                }
                if let Some(pin) = pin {
                    self.store.set_rule_model(updated.id, owner, org, false, pin.as_ref()).await?.ok_or_else(|| anyhow!("{RULE_MODEL_ON_ALLOW}"))?;
                }
                self.save_rule_targets(updated.id, owner, args).await?;
                Ok(format!("Updated rule {} ({}). {RULE_TIMING}", &updated.id.to_string()[..8], updated.scope))
            }
            other => bail!("unknown tool {other}"),
        }
    }

}
