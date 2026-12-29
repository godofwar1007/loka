#[allow(unused_imports)]
use super::*;

pub(super) fn vertex_keys_note(agent: &str, wired: &[&str], left: &[&str]) -> String {
    let mut note = String::new();
    if !wired.is_empty() {
        note.push_str(&format!(" Granted {} to {agent} for Google Vertex.", wired.join(", ")));
    }
    if !left.is_empty() {
        let location = if left.contains(&"GOOGLE_CLOUD_LOCATION") { ", GOOGLE_CLOUD_LOCATION set to global" } else { "" };
        note.push_str(&format!(
            " {agent} cannot reach Google Vertex until it holds {}. Your owner stores them in Settings > Keys{location} and grants them to {agent}; an agent with manage_powers grants stored ones with grant_environment_key.",
            left.join(", ")
        ));
    }
    note
}

pub(super) fn validate_skill_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("skill name is required");
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
    {
        bail!("pass an exact skill name from your skills list, not a file path");
    }
    let normalized = trimmed
        .strip_suffix(".md")
        .or_else(|| trimmed.strip_suffix(".MD"))
        .unwrap_or(trimmed)
        .trim();
    if normalized.is_empty() || normalized.starts_with('.') || normalized.contains("..") {
        bail!("pass an exact skill name from your skills list, not a file path");
    }
    Ok(normalized.to_string())
}

pub(super) fn select_readable_skill<'a>(
    skills: &'a [loka_shared::world::SkillEntry],
    wanted: &str,
    own_notes_id: Option<Uuid>,
) -> Result<&'a loka_shared::world::SkillEntry> {
    let readable = |skill: &&loka_shared::world::SkillEntry| {
        !skill.name.ends_with("-notes") || own_notes_id == Some(skill.id)
    };
    if let Some(found) = skills.iter().find(|skill| skill.name.eq_ignore_ascii_case(wanted)) {
        if found.name.ends_with("-notes") && own_notes_id != Some(found.id) {
            bail!("you can read only your own notes skill with read_my_notes");
        }
        return Ok(found);
    }
    let available: Vec<&str> = skills.iter().filter(readable).map(|skill| skill.name.as_str()).collect();
    if available.is_empty() {
        bail!("no skill named \"{wanted}\" is available to you (you have no skills assigned)");
    }
    bail!(
        "no skill named \"{wanted}\" is available to you. Available skills: {}",
        available.join(", ")
    )
}

pub(super) fn format_skill_markdown(skill: &loka_shared::world::SkillEntry) -> String {
    let trimmed = skill.body.trim_start();
    let has_frontmatter = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
        .is_some_and(|rest| rest.lines().any(|line| line.trim_end_matches('\r') == "---"));
    if has_frontmatter {
        skill.body.clone()
    } else {
        format!(
            "---\nname: {}\ndescription: {}\n---\n{}",
            serde_json::to_string(&skill.name).unwrap_or_else(|_| format!("\"{}\"", skill.name)),
            serde_json::to_string(&skill.description).unwrap_or_else(|_| format!("\"{}\"", skill.description)),
            skill.body
        )
    }
}

impl Server {
    pub(super) async fn wire_vertex_keys(&self, agent: &WorldAgent) -> Result<String> {
        let granted: std::collections::BTreeSet<String> = self.store.environment_names_for_agent(agent.id).await?.into_iter().collect();
        let missing: Vec<&str> = loka_shared::runners::VERTEX_FILE_ENV.into_iter().filter(|name| !granted.contains(*name)).collect();
        if missing.is_empty() {
            return Ok(String::new());
        }
        let owner = self.owner()?;
        let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
        let stored = self.store.list_environment(owner, org).await?;
        let (mut wired, mut left) = (Vec::new(), Vec::new());
        for name in missing {
            match stored.iter().find(|entry| entry.name == name && !entry.vault).filter(|_| self.can(powers::MANAGE_POWERS)) {
                Some(entry) => {
                    let ids: Vec<Uuid> = entry.agent_ids.iter().copied().chain([agent.id]).collect();
                    self.store.set_environment_agents(owner, org, name, &ids).await?;
                    wired.push(name);
                }
                None => left.push(name),
            }
        }
        Ok(vertex_keys_note(&agent.name, &wired, &left))
    }

    pub(super) async fn call_kit(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        match name {
            "environment_keys" => {
                if self.can(powers::OVERSEE) {
                    let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                    let agents = self.store.list_agents_in(self.caller.org_id).await?;
                    let entries = self.store.list_environment(self.owner()?, org).await?;
                    let wanted = self
                        .store
                        .wanted_keys(self.owner()?, org)
                        .await?
                        .into_iter()
                        .map(|w| format!("\n{} wants: {}", w.agent_name, w.keys.join(", ")))
                        .collect::<String>();
                    if entries.is_empty() {
                        return Ok(format!("No environment keys are configured. Add them in Settings > Keys, then grant them to an agent.{wanted}"));
                    }
                    Ok(entries
                        .into_iter()
                        .map(|entry| {
                            let granted = entry
                                .agent_ids
                                .iter()
                                .filter_map(|id| agents.iter().find(|agent| agent.id == *id))
                                .map(|agent| agent.name.as_str())
                                .collect::<Vec<_>>();
                            format!(
                                "- {}: {}",
                                entry.name,
                                if granted.is_empty() {
                                    "not granted".to_string()
                                } else {
                                    format!("granted to {}", granted.join(", "))
                                }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + &wanted)
                } else {
                    let names = self.store.environment_names_for_agent(self.caller.id).await?;
                    Ok(if names.is_empty() {
                        "No environment keys are granted to you.".into()
                    } else {
                        names.into_iter().map(|name| format!("- {name}")).collect::<Vec<_>>().join("\n")
                    })
                }
            }
            "install_skill" => {
                self.require(powers::INSTALL)?;
                let global = args.get("global").and_then(Value::as_bool).unwrap_or(false);
                self.require_global_install_access(global).await?;
                let target = match arg("agent") {
                    Some(agent) => Some(self.managed_agent(agent).await?),
                    None => None,
                };
                let (front_name, front_desc, body) = match (arg("body"), arg("url"), arg("builtin")) {
                    (Some(b), _, _) => loka_shared::world::parse_skill_markdown(b),
                    (None, Some(url), _) => loka_shared::world::fetch_skill(url).await?,
                    (None, None, Some(name)) => loka_shared::world::parse_skill_markdown(
                        loka_shared::world::builtin_skill(name).ok_or_else(|| anyhow!("no built-in skill named {name}"))?,
                    ),
                    (None, None, None) => bail!("give a url, a body or a builtin"),
                };
                let name = arg("name").map(String::from).or(front_name).ok_or_else(|| anyhow!("name is required"))?;
                let description = arg("description").map(String::from).or(front_desc).unwrap_or_default();
                let skill = self
                    .store
                    .upsert_skill(&name, &description, &body, arg("url"), if global { "global" } else { "agent" }, self.caller.owner_user_id, self.caller.org_id)
                    .await?;
                match target {
                    Some(a) => {
                        self.store.attach_skill(a.id, skill.id, true).await?;
                        Ok(format!("Installed skill {} for {}.", skill.name, a.name))
                    }
                    None => Ok(format!("Installed skill {}{}.", skill.name, if global { " for everyone" } else { "; attach it to an agent to use it" })),
                }
            }
            "kit" => {
                let owner = self.caller.owner_user_id;
                let mine: Vec<WorldAgent> = self
                    .store
                    .list_agents_in(self.caller.org_id)
                    .await?
                    .into_iter()
                    .filter(|a| agent_manageable_by(owner, a.owner_user_id))
                    .collect();
                let listed = self.store.list_mcp_servers(self.caller.org_id).await?;
                let duplicates: Vec<String> = listed
                    .iter()
                    .filter_map(|s| s.duplicate_of.as_ref().map(|of| format!("- {} has the same definition as {of}; agents get it once, so uninstall one of them", s.name)))
                    .collect();
                let mut servers: Vec<(String, String, Vec<String>)> = listed.into_iter().map(|s| (s.name, s.scope, Vec::new())).collect();
                let mut skills: Vec<(String, String, Vec<String>)> = self
                    .store
                    .visible_skills(self.caller.owner_user_id, self.admin_reach().await, self.caller.org_id)
                    .await?
                    .into_iter()
                    .map(|s| (s.name, s.scope, Vec::new()))
                    .collect();
                for a in &mine {
                    for s in self.store.mcp_servers_for(a.id).await? {
                        if let Some(entry) = servers.iter_mut().find(|(name, scope, _)| *name == s.name && scope != "global") {
                            entry.2.push(a.name.clone());
                        }
                    }
                    for s in self.store.skills_for(a.id).await? {
                        if let Some(entry) = skills.iter_mut().find(|(name, scope, _)| *name == s.name && scope != "global") {
                            entry.2.push(a.name.clone());
                        }
                    }
                }
                let render = |title: &str, items: Vec<(String, String, Vec<String>)>| {
                    let lines = items
                        .into_iter()
                        .map(|(name, scope, who)| {
                            let reach = if scope == "global" {
                                "everyone".to_string()
                            } else if who.is_empty() {
                                "nobody yet".to_string()
                            } else {
                                who.join(", ")
                            };
                            format!("- {name}: {reach}")
                        })
                        .collect::<Vec<_>>();
                    format!("{title}:\n{}", if lines.is_empty() { "- none".to_string() } else { lines.join("\n") })
                };
                let mut text = format!("{}\n{}", render("MCP servers", servers), render("Skills", skills));
                if !duplicates.is_empty() {
                    text.push_str(&format!("\nDuplicates:\n{}", duplicates.join("\n")));
                }
                Ok(text)
            }
            "search_catalog" => {
                let category = match arg("category") {
                    Some(raw) if !raw.eq_ignore_ascii_case("all") => Some(
                        loka_shared::kit_catalog::CatalogCategory::parse(raw)
                            .ok_or_else(|| anyhow!("unknown catalog category {raw}"))?,
                    ),
                    _ => None,
                };
                let kind = match arg("kind") {
                    Some(raw) => Some(
                        loka_shared::marketplace::MarketplaceKindFilter::parse(raw)
                            .ok_or_else(|| anyhow!("unknown catalog kind {raw}"))?,
                    ),
                    None => None,
                };
                let source = match arg("source") {
                    Some(raw) => Some(
                        loka_shared::marketplace::MarketplaceSourceFilter::parse(raw)
                            .ok_or_else(|| anyhow!("unknown catalog source {raw}"))?,
                    ),
                    None => None,
                };
                let items = self
                    .store
                    .list_marketplace(&loka_shared::marketplace::MarketplaceQuery {
                        q: arg("query").map(str::to_string),
                        kind,
                        category,
                        source,
                        sort: Some(loka_shared::marketplace::MarketplaceSort::Featured),
                    })
                    .await?;
                if items.is_empty() {
                    return Ok("No Marketplace tools, skills, or kits matched that search. Try broader words or leave query empty to browse everything.".into());
                }
                let official_status: std::collections::HashMap<String, loka_shared::kit_catalog::CatalogItemView> = self
                    .store
                    .kit_catalog_for(
                        self.caller.owner_user_id,
                        self.caller.org_id,
                        self.admin_reach().await,
                        None,
                        None,
                        None,
                    )
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|v| (v.slug.clone(), v))
                    .collect();
                let lines: Vec<String> = items
                    .into_iter()
                    .take(12)
                    .map(|item| {
                        let kind_label = match item.kind.as_str() {
                            "mcp_server" => "MCP server",
                            "skill" => "Skill",
                            "agent" => "Agent setup",
                            "team" => "Team setup",
                            other => other,
                        };
                        let source_label = match item.source {
                            loka_shared::marketplace::MarketplaceItemSource::Official => "Official",
                            loka_shared::marketplace::MarketplaceItemSource::Community => "Community",
                        };
                        let state = if let Some(slug) = item.slug.as_deref() {
                            if let Some(view) = official_status.get(slug) {
                                if view.installed {
                                    "installed".to_string()
                                } else if !view.missing_keys.is_empty() {
                                    format!("needs key: {}", view.missing_keys.join(", "))
                                } else if view.auth_kind == loka_shared::kit_catalog::CatalogAuthKind::Oauth {
                                    "1-click OAuth".to_string()
                                } else {
                                    "ready to install".to_string()
                                }
                            } else {
                                item.safety_label.clone()
                            }
                        } else {
                            format!("{}, by {}", item.safety_label, item.author)
                        };
                        format!(
                            "- {} | {} ({}, {}, {}, {}) - {}",
                            item.canonical_ref,
                            item.title,
                            source_label,
                            kind_label,
                            item.category.as_str(),
                            state,
                            item.summary
                        )
                    })
                    .collect();
                Ok(format!(
                    "{}\n\nPut catalog:<slug> or kit:<token> alone on its own line in your reply to show a 1-click install or preview card, or call install_catalog_item / install_kit.",
                    lines.join("\n")
                ))
            }
            "install_catalog_item" => {
                self.require(powers::INSTALL)?;
                let owner = self.owner()?;
                let slug = need("slug")?;
                let global = args.get("global").and_then(Value::as_bool).unwrap_or(false);
                self.require_global_install_access(global).await?;
                let target = match arg("agent") {
                    Some(agent) => Some(self.managed_agent(agent).await?),
                    None => None,
                };
                let res = self
                    .store
                    .install_catalog_item(
                        owner,
                        self.caller.org_id,
                        self.admin_reach().await,
                        slug,
                        target.as_ref().map(|a| a.id),
                        global,
                        false,
                    )
                    .await?;
                match res.status {
                    loka_shared::kit_catalog::CatalogInstallStatus::Installed => {
                        let who = target
                            .as_ref()
                            .map(|a| format!(" Allowed on {}.", a.name))
                            .unwrap_or_default();
                        Ok(format!("{}{who}", res.message))
                    }
                    loka_shared::kit_catalog::CatalogInstallStatus::AlreadyInstalled => Ok(res.message),
                    loka_shared::kit_catalog::CatalogInstallStatus::NeedsOauth => Ok(format!(
                        "{} Put catalog:{} alone on a line in your reply so your person can connect it in one click.",
                        res.message, res.slug
                    )),
                    loka_shared::kit_catalog::CatalogInstallStatus::NeedsKeys => Ok(format!(
                        "{} Never ask for key values in chat. Put catalog:{} alone on a line in your reply so your person can open Settings > Keys and install it in one click.",
                        res.message, res.slug
                    )),
                }
            }
            "list_kits" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("no owner for this agent"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("no organization for this agent"))?;
                let kits = self.store.list_kits(owner, org, self.admin_reach().await).await?;
                if kits.is_empty() {
                    return Ok("No published kits yet. Use publish_kit to share an agent or team setup.".into());
                }
                let lines: Vec<String> = kits
                    .into_iter()
                    .map(|k| {
                        let state = if k.revoked_at.is_some() {
                            "revoked"
                        } else if k.expires_at.is_some_and(|e| e <= chrono::Utc::now()) {
                            "expired"
                        } else {
                            "active"
                        };
                        format!("- {} [{} v{}, {}, {} installs] id={} {}", k.title, k.kind, k.version, state, k.install_count, k.id, k.url)
                    })
                    .collect();
                Ok(lines.join("\n"))
            }
            "publish_kit" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("no owner for this agent"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("no organization for this agent"))?;
                let kind = match arg("kind") {
                    Some(raw) => loka_shared::kits::KitKind::parse(raw)?,
                    None if arg("skill").is_some() => loka_shared::kits::KitKind::Skill,
                    None if arg("team").is_some() => loka_shared::kits::KitKind::Team,
                    None => loka_shared::kits::KitKind::Agent,
                };
                let source_id = match kind {
                    loka_shared::kits::KitKind::Agent => match arg("agent") {
                        Some(name) => self.managed_agent(name).await?.id,
                        None => self.caller.id,
                    },
                    loka_shared::kits::KitKind::Team => {
                        let key = need("team")?;
                        self.store
                            .find_team(owner, Some(org), key)
                            .await?
                            .ok_or_else(|| anyhow!("no team called {key}; list_teams shows your person's teams"))?
                            .id
                    }
                    loka_shared::kits::KitKind::Skill => {
                        let key = need("skill")?;
                        let skills = self
                            .store
                            .visible_skills(Some(owner), self.admin_reach().await, Some(org))
                            .await?;
                        let wanted = key.trim();
                        skills
                            .into_iter()
                            .find(|s| {
                                s.id.to_string().eq_ignore_ascii_case(wanted)
                                    || s.name.eq_ignore_ascii_case(wanted)
                                    || s.name.replace('_', "-").eq_ignore_ascii_case(&wanted.replace('_', "-"))
                            })
                            .ok_or_else(|| anyhow!("no skill called {key}; call kit to list installed skills"))?
                            .id
                    }
                };
                let req = loka_shared::kits::PublishKitRequest {
                    kind,
                    source_id,
                    title: arg("title").map(str::to_string),
                    summary: arg("summary").map(str::to_string),
                    expires_in_days: args.get("expires_in_days").and_then(Value::as_i64),
                };
                match self.store.publish_kit(owner, org, req).await {
                    Ok(published) => {
                        let mut out = format!(
                            "Published {} setup \"{}\" (v{}).\nPreview & 1-click install link: {}\nCard ref: kit:{}\nSetup id: {}",
                            published.kind, published.title, published.version, published.url, published.token, published.id
                        );
                        if let Some(error) = published.share_error.as_deref() {
                            out.push_str(&format!("\n{error}"));
                        }
                        if loka_shared::kits::is_local_origin(&published.url) {
                            out.push_str("\nNote: this Loka runs locally on this Mac, so the link only opens here. Download the setup file from Settings > Shared setups to share it with someone else.");
                        }
                        if !published.needs.is_empty() {
                            let items: Vec<String> = published.needs.iter().map(|n| format!("- {} ({}): {}", n.name, n.kind, n.detail)).collect();
                            out.push_str(&format!("\nInstallers will need:\n{}", items.join("\n")));
                        }
                        Ok(out)
                    }
                    Err(loka_shared::kits::KitError::SecretsDetected(report)) => {
                        let locs: Vec<String> = report.findings.iter().map(|f| format!("- {}: {}", f.location, f.reason)).collect();
                        Err(anyhow!(
                            "Blocked publishing: found {} possible secret{}.\n{}\nReplace literal values with ${{secret:KEY}} and try again.",
                            report.findings_count,
                            if report.findings_count == 1 { "" } else { "s" },
                            locs.join("\n")
                        ))
                    }
                    Err(err) => Err(anyhow!("{err}")),
                }
            }
            "revoke_kit" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("no owner for this agent"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("no organization for this agent"))?;
                let key = need("kit")?;
                let admin = self.admin_reach().await;
                let found = self
                    .store
                    .get_kit_by_ref(owner, org, admin, key)
                    .await?
                    .ok_or_else(|| anyhow!("no kit matches {key}; check list_kits"))?;
                let revoked = self.store.revoke_kit(owner, org, admin, found.id).await.map_err(|e| anyhow!("{e}"))?;
                Ok(format!(
                    "Revoked kit \"{}\" ({}). Its preview link and new installs are now disabled; already-installed copies stay untouched.",
                    revoked.title, revoked.id
                ))
            }
            "install_kit" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("no owner for this agent"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("no organization for this agent"))?;
                let raw = need("kit")?;
                let resolved = self
                    .store
                    .resolve_public_kit(raw)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                let preview = resolved.preview;
                let url = resolved.source_url;
                let requires_manual_review = preview.manifest.has_stdio_or_schedule_actions();
                let confirm = args.get("confirm").and_then(Value::as_bool).unwrap_or(false);
                if !confirm || requires_manual_review {
                    let mut lines = vec![
                        format!("Setup: {} ({} setup, v{})", preview.title, preview.kind, preview.version),
                        format!("Preview & 1-click install: {url}"),
                    ];
                    if let Some(author) = preview.author.as_deref() {
                        lines.push(format!("Author: {author}"));
                    }
                    if !preview.summary.is_empty() {
                        lines.push(format!("Summary: {}", preview.summary));
                    }
                    lines.push(format!(
                        "Includes: {} agent(s), {} skill(s), {} MCP server(s), {} rule(s), {} schedule(s), {} watch(es){}",
                        preview.manifest.agents.len(),
                        preview.manifest.skills.len(),
                        preview.manifest.mcp_servers.len(),
                        preview.manifest.rules.len(),
                        preview.manifest.schedules.len(),
                        preview.manifest.watches.len(),
                        if preview.manifest.team.is_some() { ", 1 team" } else { "" }
                    ));
                    if !preview.needs.is_empty() {
                        lines.push(format!(
                            "Keys & requirements: {}",
                            preview.needs.iter().map(|n| format!("{} ({})", n.name, n.detail)).collect::<Vec<_>>().join("; ")
                        ));
                    }
                    if requires_manual_review {
                        let mut items = Vec::new();
                        for cmd in &preview.stdio_commands {
                            items.push(format!("- MCP stdio ({}): `{}`", cmd.server_name, cmd.display));
                        }
                        for act in &preview.schedule_actions {
                            let label = if act.kind == loka_shared::script_schedules::KIND { "Script schedule" } else { "HTTP schedule" };
                            items.push(format!("- {label} ({}): `{}` (installs paused)", act.schedule_name, act.display));
                        }
                        lines.push(format!(
                            "Preview only - requires manual review in Loka before install:\n{}\nOpen the preview link above (click Open in Loka for the Mac app) or paste the link in Settings > Shared setups to review these exact commands and URLs and click Install.",
                            items.join("\n")
                        ));
                    } else {
                        lines.push("Open the preview link above (or paste it in Settings > Shared setups) for 1-click install, or call install_kit again with confirm true once your owner agrees.".into());
                    }
                    return Ok(lines.join("\n"));
                }
                self.require(powers::MANAGE_AGENTS)?;
                self.require(powers::INSTALL)?;
                let installed = self
                    .store
                    .install_kit_from_preview(owner, org, preview, resolved.local, loka_shared::kits::InstallKitOptions::default())
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                let mut out = format!(
                    "Installed setup \"{}\" (v{}): created {} agent(s){}. Agents start in read_only approval mode with no elevated permissions.",
                    installed.title,
                    installed.version,
                    installed.created_agent_ids.len(),
                    if installed.created_team_id.is_some() { " and 1 team" } else { "" }
                );
                if !installed.summary.renamed.is_empty() {
                    out.push_str(&format!("\nRenamed: {}", installed.summary.renamed.join(", ")));
                }
                if !installed.needs.is_empty() {
                    out.push_str(&format!(
                        "\nKeys to add in Settings > Keys: {}",
                        installed.needs.iter().filter(|n| n.kind == "secret").map(|n| n.name.as_str()).collect::<Vec<_>>().join(", ")
                    ));
                }
                if !installed.summary.notes.is_empty() {
                    out.push_str(&format!("\nNotes: {}", installed.summary.notes.join(" ")));
                }
                Ok(out)
            }
            "equip" => {
                self.require(powers::INSTALL)?;
                let target = self.managed_agent(need("agent")?).await?;
                let remove = args.get("remove").and_then(Value::as_bool).unwrap_or(false);
                let mut done = Vec::new();
                if let Some(name) = arg("mcp_server") {
                    let server = self
                        .store
                        .list_mcp_servers(self.caller.org_id)
                        .await?
                        .into_iter()
                        .find(|s| s.name.eq_ignore_ascii_case(name))
                        .ok_or_else(|| anyhow!("no MCP server named {name}; check kit"))?;
                    if !remove {
                        if !self.store.mcp_server_usable_by(server.id, target.owner_user_id, target.org_id).await? {
                            bail!("{} was installed by someone else; install your own copy with install_mcp_server", server.name);
                        }
                        let secrets = loka_shared::environment::secret_reference_names(&server.definition)?;
                        let granted = self.store.environment_names_for_agent(target.id).await?;
                        let missing = secrets.into_iter().filter(|n| !granted.contains(n)).collect::<Vec<_>>();
                        if !missing.is_empty() {
                            bail!("{} needs {} granted to {} first (grant_environment_key)", server.name, missing.join(", "), target.name);
                        }
                    }
                    self.store.attach_mcp_server(target.id, server.id, !remove).await?;
                    done.push(format!("MCP server {}", server.name));
                }
                if let Some(name) = arg("skill") {
                    let skill = self
                        .store
                        .visible_skills(self.caller.owner_user_id, false, self.caller.org_id)
                        .await?
                        .into_iter()
                        .find(|s| s.name.eq_ignore_ascii_case(name))
                        .ok_or_else(|| anyhow!("no skill named {name}; check kit"))?;
                    if skill.name.ends_with("-notes") && !remove {
                        bail!("{} is an agent's notes; each agent keeps its own with update_my_notes", skill.name);
                    }
                    self.store.attach_skill(target.id, skill.id, !remove).await?;
                    done.push(format!("skill {}", skill.name));
                }
                if done.is_empty() {
                    bail!("name an mcp_server or a skill");
                }
                Ok(format!(
                    "{} {} {}. It applies from their next session.",
                    if remove { "Took" } else { "Gave" },
                    done.join(" and "),
                    if remove { format!("away from {}", target.name) } else { format!("to {}", target.name) }
                ))
            }
            "grant_environment_key" => {
                self.require(powers::MANAGE_POWERS)?;
                let key = need("key")?;
                let target = self.managed_agent(need("agent")?).await?;
                let owner = self.owner()?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                let entry = self
                    .store
                    .list_environment(owner, org)
                    .await?
                    .into_iter()
                    .find(|e| e.name == key)
                    .ok_or_else(|| anyhow!("no environment key named {key}; your owner adds keys in Settings > Keys"))?;
                let revoke = args.get("revoke").and_then(Value::as_bool).unwrap_or(false);
                let mut ids: Vec<Uuid> = entry.agent_ids.into_iter().filter(|id| *id != target.id).collect();
                if !revoke {
                    ids.push(target.id);
                }
                self.store.set_environment_agents(owner, org, key, &ids).await?;
                Ok(format!(
                    "{} {key} {} {}. It applies from their next session.",
                    if revoke { "Took" } else { "Granted" },
                    if revoke { "away from" } else { "to" },
                    target.name
                ))
            }
            "set_omp_models" => {
                self.require(powers::INSTALL)?;
                let target = match arg("agent") {
                    Some(agent) => self.managed_agent(agent).await?,
                    None => self.caller.clone(),
                };
                if args.get("clear").and_then(Value::as_bool) == Some(true) {
                    self.store.set_omp_config(target.id, None).await?;
                    return Ok(format!("Cleared {}'s omp model config; it uses the default models from the next run.", target.name));
                }
                let previous = self.store.omp_config(target.id).await?;
                let config = loka_shared::omp_config::unmask(need("config")?, previous.as_deref())?;
                self.store.set_omp_config(target.id, Some(&config)).await?;
                let granted: std::collections::BTreeSet<String> =
                    self.store.environment_names_for_agent(target.id).await?.into_iter().collect();
                let missing: Vec<String> = loka_shared::omp_config::secret_names(&config)?
                    .difference(&granted)
                    .cloned()
                    .collect();
                let models = loka_shared::omp_config::models(&config)
                    .into_iter()
                    .map(|m| m.id)
                    .collect::<Vec<_>>()
                    .join(", ");
                if missing.is_empty() {
                    return Ok(format!("Saved {}'s omp model config. Models: {models}.", target.name));
                }
                let body = format!(
                    "I found these keys in my omp model config: {}. Equip them to me?",
                    missing.join(", ")
                );
                let msg = self
                    .store
                    .insert_message(NewMessage {
                        agent_id: target.id,
                        author_kind: "agent",
                        author_user_id: None,
                        author_agent_id: Some(target.id),
                        body: &body,
                        session_id: None,
                        run_id: None,
                        meta: json!({ "kind": "equip", "keys": missing }),
                    })
                    .await?;
                self.store
                    .emit(
                        NewEvent::new("message.created").agent(target.id).payload(json!({
                            "message_id": msg.id,
                            "author": target.name,
                            "author_kind": "agent",
                            "author_agent_id": target.id,
                            "author_slug": target.slug,
                            "body": body,
                        })),
                        None,
                    )
                    .await?;
                Ok(format!(
                    "Saved {}'s omp model config. Models: {models}. Not equipped yet: {}. Your owner now sees an Equip card in chat; providers that need those keys are skipped until then.",
                    target.name,
                    missing.join(", ")
                ))
            }
            "install_mcp_server" => {
                self.require(powers::INSTALL)?;
                let name = need("name")?;
                let definition = args.get("definition").cloned().ok_or_else(|| anyhow!("definition is required"))?;
                loka_shared::environment::validate_mcp_transport(&definition)?;
                if name == "world" {
                    bail!("that name is reserved");
                }
                let global = args.get("global").and_then(Value::as_bool).unwrap_or(false);
                self.require_global_install_access(global).await?;
                let secret_names = loka_shared::environment::secret_reference_names(&definition)?;
                let has_secrets = !secret_names.is_empty();
                if has_secrets && global {
                    bail!("MCP servers with environment secret references cannot be global");
                }
                let target = match arg("agent") {
                    Some(agent) => Some(self.managed_agent(agent).await?),
                    None if has_secrets => bail!("choose an agent after granting the environment key in Settings > Keys"),
                    None => None,
                };
                if let Some(target) = target.as_ref() {
                    if has_secrets {
                        let granted = self.store.environment_names_for_agent(target.id).await?;
                        let missing = secret_names
                            .iter()
                            .filter(|name| !granted.contains(name))
                            .cloned()
                            .collect::<Vec<_>>();
                        if !missing.is_empty() {
                            bail!(
                                "grant {} to {} in Settings > Keys first",
                                missing.join(", "),
                                target.name
                            );
                        }
                    }
                }
                let server = self
                    .store
                    .upsert_mcp_server(name, &definition, if global { "global" } else { "agent" }, self.caller.owner_user_id, self.caller.org_id)
                    .await?;
                match target {
                    Some(a) => {
                        self.store.attach_mcp_server(a.id, server.id, true).await?;
                        Ok(format!("Installed MCP server {} for {}. It is available from their next session.", server.name, a.name))
                    }
                    None => Ok(format!("Installed MCP server {}{}.", server.name, if global { " for everyone" } else { "" })),
                }
            }
            other => bail!("unknown tool {other}"),
        }
    }

}
