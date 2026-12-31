#[allow(unused_imports)]
use super::*;

fn format_effort_note(requested: Option<&Value>, previous: Option<&str>, applied: Option<&str>, target_cli: &str) -> String {
    if let Some(raw) = requested {
        let req_level = raw
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| loka_shared::backends::AGENT_REASONING_EFFORTS.contains(&s.as_str()));
        return match (req_level.as_deref(), applied) {
            (Some(req), Some(actual)) if req == actual => format!(" Reasoning effort: {actual}."),
            (Some(req), Some(actual)) => format!(" Reasoning effort: {actual} (clamped from {req})."),
            (Some(req), None) => format!(" Reasoning effort: default ({target_cli} does not support {req})."),
            (None, None) => " Reasoning effort: default.".to_string(),
            (None, Some(actual)) => format!(" Reasoning effort: {actual}."),
        };
    }
    if applied != previous {
        return match applied {
            Some(actual) => format!(" Reasoning effort adjusted to {actual}."),
            None => " Reasoning effort reset to default.".to_string(),
        };
    }
    String::new()
}

impl Server {
    pub(super) async fn call_agents(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        match name {
            "world_agents" => {
                let mut out = Vec::new();
                let mut archived = Vec::new();
                let reach = self.admin_reach().await;
                for a in self
                    .store
                    .list_agents_in(self.caller.org_id)
                    .await?
                    .into_iter()
                    .filter(|a| reach || agent_visible_to(self.caller.owner_user_id, a.owner_user_id, &a.visibility))
                {
                    if a.archived_at.is_some() {
                        archived.push(match a.archive_delete_at {
                            Some(at) => format!("{} ({}, deleted on {})", a.name, a.slug, at.format("%Y-%m-%d")),
                            None => format!("{} ({})", a.name, a.slug),
                        });
                        continue;
                    }
                    let open = self.store.agent_tasks(Some(a.id), true, 50).await?.len();
                    let effort_note = a.reasoning_effort.as_deref().map(|e| format!(" (effort: {e})")).unwrap_or_default();
                    out.push(format!(
                        "- {} (@{}) {} runs on {} {}{} on {} [{}]{} open tasks: {}{}",
                        a.name,
                        a.slug,
                        a.avatar_emoji,
                        a.cli,
                        a.model,
                        effort_note,
                        device_label(&a),
                        if a.paused_reason.is_some() { "paused" } else { a.status.as_str() },
                        a.status_detail.as_ref().map(|d| format!(" {d}")).unwrap_or_default(),
                        open,
                        if a.tags.is_empty() { String::new() } else { format!(" tags: {}", a.tags.join(", ")) }
                    ));
                }
                if !archived.is_empty() {
                    out.push(format!("Archived (not working, hidden in the app; unarchive_agent brings one back): {}", archived.join(", ")));
                }
                if let Some(org) = self.caller.org_id {
                    let people = self.store.people_in(org).await?;
                    let lines = format_org_people(&people, self.caller.owner_user_id);
                    if !lines.is_empty() {
                        out.push("People in this organization:".to_string());
                        out.extend(lines);
                    }
                }
                Ok(out.join("\n"))
            }
            "agent_activity" => {
                let a = self.agent(need("agent")?).await?;
                let tasks = self.store.agent_tasks(Some(a.id), false, 10).await?;
                let sessions = self.store.list_sessions(a.id).await?;
                let events = self.store.agent_feed(None, Some(a.id), &[], 15).await?;
                let device = device_label(&a);
                let mut out = vec![format!(
                    "{} ({}) is {}{}",
                    a.name,
                    a.slug,
                    a.status,
                    a.status_detail.map(|d| format!(": {d}")).unwrap_or_default()
                )];
                let effort_note = a.reasoning_effort.as_deref().map(|e| format!(" (effort: {e})")).unwrap_or_default();
                out.push(format!("Runs on {} {}{} on {}", a.cli, a.model, effort_note, device));
                out.push("Tasks:".into());
                for t in tasks {
                    out.push(format!(
                        "- [{}] {}{}{}",
                        t.status,
                        t.title,
                        t.pr_url.map(|u| format!(" PR {u}")).unwrap_or_default(),
                        t.result_content.map(|r| format!(" :: {}", short(&r, 200))).unwrap_or_default()
                    ));
                }
                out.push("Recent sessions:".into());
                for s in sessions
                    .iter()
                    .filter(|s| s.role != "main" && (a.owner_user_id == self.caller.owner_user_id || !loka_shared::guests::CHAT_SESSIONS.contains(&s.role.as_str())))
                    .take(8)
                {
                    out.push(format!(
                        "- {} {} {}{}",
                        s.role,
                        s.status,
                        s.updated_at.format("%b %d %H:%M"),
                        s.summary.as_deref().map(|x| format!(" :: {}", short(x, 300))).unwrap_or_default()
                    ));
                }
                out.push("Recent events:".into());
                for e in events {
                    out.push(format!("- {} {}", e.created_at.format("%H:%M"), e.event_type));
                }
                Ok(out.join("\n"))
            }
            "message_agent" => {
                let to = self.agent(need("agent")?).await?;
                if to.id == self.caller.id {
                    bail!("that is you");
                }
                let text = &self.store.expand_message_links(&super::prompts::plain_dashes(need("text")?), self.caller.id).await;
                let msg = self
                    .store
                    .insert_message(NewMessage {
                        agent_id: to.id,
                        author_kind: "agent",
                        author_user_id: None,
                        author_agent_id: Some(self.caller.id),
                        body: text,
                        session_id: None,
                        run_id: None,
                        meta: serde_json::Value::Null,
                    })
                    .await?;
                self.store
                    .emit(
                        NewEvent::new("message.created").agent(to.id).payload(json!({
                            "message_id": msg.id,
                            "author": self.caller.name,
                            "author_kind": "agent",
                            "author_agent_id": self.caller.id,
                            "author_slug": self.caller.slug,
                            "body": text,
                        })),
                        Some((to.id, "message")),
                    )
                    .await?;
                if to.paused_reason.is_some() {
                    return Ok(format!(
                        "Sent to {} as msg:{}, but {} is paused, so it will only read it once its owner resumes it.",
                        to.name,
                        loka_shared::links::short_ref(msg.id),
                        to.name
                    ));
                }
                Ok(format!(
                    "Sent to {} as msg:{}. Their reply will arrive as a message event.",
                    to.name,
                    loka_shared::links::short_ref(msg.id)
                ))
            }
            "ask_aside" => {
                let a = self.agent(need("agent")?).await?;
                if !agent_manageable_by(self.caller.owner_user_id, a.owner_user_id) {
                    bail!("{} works for someone else, so you cannot pull it aside; use send_message instead", a.name);
                }
                let choice = loka_shared::world::AsideChoice::parse(
                    args.get("cli").and_then(Value::as_str),
                    args.get("model").and_then(Value::as_str),
                )?;
                let run = self
                    .store
                    .start_aside(
                        a.id,
                        need("question")?,
                        json!({ "kind": "agent", "agent_id": self.caller.id, "name": self.caller.name }),
                        &choice,
                    )
                    .await?;
                Ok(format!("Pulled {} aside (session {}). The answer arrives as an aside.answered event.", a.name, run.session_id))
            }
            "recent_events" => {
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 100);
                let types: Vec<String> = args
                    .get("types")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you are not in an organization"))?;
                let names = self.store.list_agents_in(Some(org)).await?;
                let owner = self.caller.owner_user_id;
                let owned: std::collections::HashSet<Uuid> = names
                    .iter()
                    .filter(|agent| agent.id == self.caller.id || owner.is_some() && agent.owner_user_id == owner)
                    .map(|agent| agent.id)
                    .collect();
                let mut allowed_agents = owned.iter().copied().collect::<Vec<_>>();
                if !allowed_agents.contains(&self.caller.id) {
                    allowed_agents.push(self.caller.id);
                }
                let events = self
                    .store
                    .mcp_agent_feed(org, self.caller.id, owner, &allowed_agents, &types, limit)
                    .await?;
                let channels = self.store.hidden_channels_among(owner, Some(self.caller.id), &events).await?;
                let visible = events.into_iter().filter(|event| {
                    let owner_can_read = owner.map_or(!event.event_type.starts_with(loka_shared::slack::WATCH_PREFIX), |o| {
                        !loka_shared::slack::hidden_from(event, o) && !loka_shared::loka::hidden_from(event, o)
                    });
                    let scope_can_read = match owner {
                        Some(o) => !loka_shared::event_scope::private_from(event, o, loka_shared::access::Role::Read, &owned),
                        None => {
                            let own_tombstone = event.event_type == "task.deleted" && event.agent_id == Some(self.caller.id);
                            (!loka_shared::event_scope::audience_scoped_card_invalidation(event) || own_tombstone)
                                && (loka_shared::event_scope::org_visible(&event.event_type) || event.agent_id == Some(self.caller.id))
                        }
                    };
                    owner_can_read
                        && scope_can_read
                        && event.agent_id.is_none_or(|agent| agent == self.caller.id || owned.contains(&agent))
                        && !event.in_channel(&channels)
                });
                Ok(visible
                    .map(|e| {
                        let who = e
                            .agent_id
                            .and_then(|id| names.iter().find(|a| a.id == id))
                            .map(|a| a.name.clone())
                            .unwrap_or_default();
                        format!("- {} {} {who} {}", e.created_at.format("%H:%M"), e.event_type, short(&e.payload.to_string(), 160))
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "update_my_profile" => {
                let add: Vec<String> = args
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
                    .unwrap_or_default();
                let replace = args.get("replace").and_then(Value::as_bool).unwrap_or(false);
                let base: Vec<String> = if replace { Vec::new() } else { self.caller.tags.clone() };
                let max = loka_shared::expertise::MAX_TAGS;
                if !replace && !add.is_empty() && base.len() >= max {
                    bail!("you already have {max} tags ({}); keep them, or pass replace: true with your best {max}", base.join(", "));
                }
                let tags = loka_shared::expertise::merge_tags(&base, &add);
                self.store.set_expertise(self.caller.id, &tags, arg("expertise")).await?;
                Ok(format!("Your tags: {}", if tags.is_empty() { "(none)".into() } else { tags.join(", ") }))
            }
            "read_my_notes" => {
                let owner = self.caller.owner_user_id;
                match self.store.own_notes_skill(self.caller.id, owner).await? {
                    Some(skill) if !skill.body.trim().is_empty() => Ok(format_skill_markdown(&skill)),
                    Some(skill) => Ok(format!("Your notes ({}) are empty.", skill.name)),
                    None => Ok(format!(
                        "You have no notes yet. Save them with update_my_notes using frontmatter name: {}-notes.",
                        self.caller.slug
                    )),
                }
            }
            "read_skill" => {
                let wanted = validate_skill_name(need("name")?)?;
                let skills = self.store.skills_for(self.caller.id).await?;
                let own_notes_id = self
                    .store
                    .own_notes_skill(self.caller.id, self.caller.owner_user_id)
                    .await?
                    .map(|skill| skill.id);
                let skill = select_readable_skill(&skills, &wanted, own_notes_id)?;
                Ok(format_skill_markdown(skill))
            }
            "update_my_notes" => {
                let markdown = need("body")?;
                let owner = self.caller.owner_user_id;
                let existing = self.store.own_notes_skill(self.caller.id, owner).await?;
                let name = existing.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| format!("{}-notes", self.caller.slug));
                let description = loka_shared::world::check_notes(&name, markdown)?;
                let skill = self
                    .store
                    .save_own_notes(self.caller.id, owner, existing.as_ref().map(|s| s.id), &name, &description, markdown)
                    .await?;
                let created = existing.is_none();
                self.store
                    .emit(
                        NewEvent::new("skill.updated")
                            .agent(self.caller.id)
                            .payload(json!({ "skill": skill.name, "skill_id": skill.id, "created": created, "bytes": markdown.len() })),
                        None,
                    )
                    .await?;
                Ok(format!("{} {} ({} bytes). Your next job reads it.", if created { "Created" } else { "Updated" }, skill.name, markdown.len()))
            }
            "set_reviewer" => {
                let target = match arg("agent") {
                    Some(n) => self.managed_agent(n).await?,
                    None => self.caller.clone(),
                };
                if target.id != self.caller.id {
                    self.require(powers::MANAGE_AGENTS)?;
                }
                let choice = match arg("model") {
                    Some(model) => Some(ReviewerChoice::new(arg("cli"), model).map_err(|e| anyhow!(e))?),
                    None => None,
                };
                self.ensure_cli_allowed(choice.as_ref().and_then(|c| c.cli.as_deref()), &target).await?;
                let update = AgentUpdate {
                    reviewer: Some(choice.as_ref().map(ReviewerChoice::to_value).unwrap_or(Value::Null)),
                    ..Default::default()
                };
                self.store.update_agent(target.id, &update).await?;
                let whose = if target.id == self.caller.id { "Your".to_string() } else { format!("{}'s", target.name) };
                Ok(match choice {
                    Some(c) => format!("{whose} quests are now reviewed by {}.", c.label()),
                    None => format!("{whose} quests are now reviewed with their own model."),
                })
            }
            "find_expert" => {
                let topic = need("topic")?;
                let agents: Vec<WorldAgent> = self
                    .store
                    .list_agents_in(self.caller.org_id)
                    .await?
                    .into_iter()
                    .filter(|a| a.id != self.caller.id)
                    .filter(|a| a.visibility == "public" || a.owner_user_id == self.caller.owner_user_id)
                    .collect();
                let ranked = self.store.find_experts(topic, &agents).await?;
                if ranked.is_empty() {
                    return Ok(format!("Nobody has tags or past work matching \"{topic}\" yet. Pick whoever is free, or create a specialist."));
                }
                Ok(ranked
                    .into_iter()
                    .take(5)
                    .map(|m| {
                        format!(
                            "- {} (score {:.1}, {}, {} open tasks) tags: {}{}",
                            m.name,
                            m.score,
                            m.status,
                            m.open_tasks,
                            if m.tags.is_empty() { "none".into() } else { m.tags.join(", ") },
                            if m.evidence.is_empty() { String::new() } else { format!("\n  did: {}", m.evidence.join("; ")) }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "tidy_history" => {
                let target = self.other_managed(arg("agent")).await?;
                let id = target.as_ref().map_or(self.caller.id, |a| a.id);
                let whose = target.as_ref().map_or("your".to_string(), |a| format!("{}'s", a.name));
                let removed = self.store.tidy_failed_turns(Some(id), 0).await?;
                Ok(match removed {
                    0 => "Nothing to tidy: no empty failed turns.".to_string(),
                    n => format!("Removed {n} empty failed turns from {whose} history."),
                })
            }
            "reset_context" => {
                let target = self.other_managed(arg("agent")).await?;
                let (id, origin) = match &target {
                    Some(a) => (a.id, json!({ "origin": "agent", "by": self.caller.name })),
                    None => (self.caller.id, json!({ "origin": "self" })),
                };
                let queued = self.store.request_context_reset(id, origin).await?;
                Ok(match (queued, &target) {
                    (true, None) => "Reset queued. Your next idle moment gives you one turn to rewrite your notes with update_my_notes; once they save, your mind starts fresh.".to_string(),
                    (true, Some(a)) => format!("Reset queued for {}. Their next idle moment gives them one turn to rewrite their notes; once those save, their mind starts fresh.", a.name),
                    (false, _) => "A reset is already queued.".to_string(),
                })
            }
            "my_sessions" => {
                let rows = self.store.session_briefs(Some(self.caller.id), None, 30).await?;
                let session_ids: Vec<Uuid> = rows.iter().map(|s| s.id).collect();
                let waiting = self.store.disk_waiting(loka_shared::world::DiskWaitKey::Session, &session_ids).await?;
                let session_waits = self.store.active_quest_waits_for_sessions(&session_ids).await?;
                let mut rooms = std::collections::HashMap::new();
                for task in rows.iter().filter_map(|s| s.task_id) {
                    if let std::collections::hash_map::Entry::Vacant(slot) = rooms.entry(task) {
                        if let Some(room) = self.store.room_asking(task).await? {
                            slot.insert(room.room);
                        }
                    }
                }
                let room_ids: Vec<Uuid> = rooms.values().copied().collect::<std::collections::HashSet<_>>().into_iter().collect();
                let mut open = self.store.open_questions_by_quest(&room_ids).await?;
                let lines: Vec<String> = rows
                    .into_iter()
                    .filter(|s| s.role == "task" || s.role == "review")
                    .map(|s| {
                        let state = if let Some(wait) = session_waits.get(&s.id) {
                            let last = wait
                                .last_checked_at
                                .map(|t| format!(", last checked {} UTC", t.format("%H:%M")))
                                .unwrap_or_default();
                            format!(
                                ", waiting on condition: \"{}\" ({} checks, 0 AI turns{last}, expires {} UTC)",
                                short(&wait.reason, 80),
                                wait.checks_run,
                                wait.expires_at.format("%H:%M")
                            )
                        } else if waiting.contains(&s.id) {
                            format!(", {}", loka_shared::world::WAITING_FOR_DISK_NOTE)
                        } else if s.running {
                            ", working".to_string()
                        } else {
                            String::new()
                        };
                        let questions = s
                            .task_id
                            .and_then(|t| rooms.get(&t))
                            .and_then(|room| open.remove(room))
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(id, body)| format!("\n    open question {}: {}", &id.to_string()[..8], short(&body, 200)))
                            .collect::<String>();
                        format!(
                            "- {} {} on {} {} [{}{}] {}{}{questions}",
                            &s.id.to_string()[..8],
                            s.role,
                            s.backend,
                            s.model,
                            s.status,
                            state,
                            s.task_title.unwrap_or_default(),
                            s.summary.map(|x| format!(" :: {}", short(&x, 240))).unwrap_or_default()
                        )
                    })
                    .collect();
                Ok(if lines.is_empty() { "No executor sessions yet.".into() } else { format!("{}{}", lines.join("\n"), if lines.iter().any(|l| l.contains("open question")) { "\nDecide open questions with answer_question, or pass_up the ones that are your person's." } else { "" }) })
            }
            "message_session" if arg("answers").is_some() => {
                self.answer_question(need("answers")?, need("text")?, Vec::new()).await
            }
            "message_session" => {
                let session = self.session_or_quest_session(need("session")?).await?;
                let interrupt = args.get("interrupt").and_then(Value::as_bool).unwrap_or(false);
                let run = self.store.start_followup(&session, need("text")?, &self.caller.name, interrupt).await?;
                Ok(format!("Sent. Session {} will reply as a session.replied event (run {}).", &session.id.to_string()[..8], &run.id.to_string()[..8]))
            }
            "create_agent" => {
                self.require(powers::MANAGE_AGENTS)?;
                let name = need("name")?;
                let base = slugify(name);
                let mut slug = base.clone();
                let mut n = 2;
                while self.store.slug_taken(self.caller.org_id, &slug).await? {
                    slug = format!("{base}-{n}");
                    n += 1;
                }
                let cli = arg("cli").unwrap_or("claude");
                let model = arg("model").unwrap_or(loka_shared::backends::default_model(cli));
                let mut catalog = loka_shared::effort::EffortCatalog::default();
                if let Some(owner) = self.caller.owner_user_id {
                    let runners = RunnerStore::new(self.store.pool().clone());
                    for runner in runners.list(owner).await.unwrap_or_default() {
                        catalog.merge_capabilities(&runner.capabilities);
                    }
                }
                let parsed_effort = loka_shared::effort::parse_agent_reasoning_effort_with_catalog(
                    args.get("reasoning_effort"),
                    cli,
                    model,
                    &catalog,
                )
                .map_err(|e| anyhow!(e))?;
                let requested_powers: Vec<String> = args
                    .get("powers")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                let revoked_powers = if requested_powers.is_empty() {
                    None
                } else {
                    self.require(powers::MANAGE_POWERS)?;
                    if let Some(bad) = requested_powers.iter().find(|p| !powers::is_power(p)) {
                        bail!(
                            "{bad} is not a power; powers are {}",
                            powers::ALL.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(", ")
                        );
                    }
                    if let Some(missing) = requested_powers.iter().find(|p| !self.can(p)) {
                        bail!("you do not hold {missing}, so you cannot grant it");
                    }
                    Some(powers::revoked_except(&requested_powers))
                };
                let mut agent = self
                    .store
                    .create_agent(NewAgent {
                        slug: &slug,
                        name,
                        avatar_emoji: arg("avatar_emoji").unwrap_or("🦊"),
                        cli,
                        model,
                        persona: arg("persona"),
                        role: "worker",
                        look: args.get("look").cloned().unwrap_or(json!({})),
                        gear: args.get("gear").cloned().unwrap_or(json!({})),
                        visibility: match arg("visibility") {
                            Some(v @ ("public" | "private")) => v,
                            Some(_) => bail!("visibility must be private or public"),
                            None => "private",
                        },
                        owner_user_id: self.caller.owner_user_id,
                        org_id: self.caller.org_id,
                        revoked_powers,
                    })
                    .await?;
                if let Some(Some(level)) = parsed_effort {
                    if let Some(updated) = self
                        .store
                        .update_agent(
                            agent.id,
                            &AgentUpdate { reasoning_effort: Some(Value::String(level)), ..Default::default() },
                        )
                        .await?
                    {
                        agent = updated;
                    }
                }
                self.store
                    .emit(
                        NewEvent::new("agent.created")
                            .agent(agent.id)
                            .payload(json!({ "name": agent.name, "slug": agent.slug, "created_by": self.caller.name })),
                        None,
                    )
                    .await?;
                let effort_note = format_effort_note(
                    args.get("reasoning_effort"),
                    None,
                    agent.reasoning_effort.as_deref(),
                    &agent.cli,
                );
                Ok(format!("{} ({}) has moved into the world.{effort_note}", agent.name, agent.slug))
            }
            "world_usage" => {
                let owner = self
                    .caller
                    .owner_user_id
                    .ok_or_else(|| anyhow!("you do not work for anyone, so there is no usage to show"))?;
                let agent = match arg("agent") {
                    Some(name) => {
                        let a = self.agent(name).await?;
                        if !agent_manageable_by(Some(owner), a.owner_user_id) {
                            bail!("{} works for someone else", a.name);
                        }
                        Some(a.id)
                    }
                    None => None,
                };
                let days = args.get("days").and_then(Value::as_i64).unwrap_or(7).clamp(1, 90) as i32;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                let report = self.store.usage_report(owner, org, agent, days).await?;
                let mine: Vec<WorldAgent> = self
                    .store
                    .list_agents_in(self.caller.org_id)
                    .await?
                    .into_iter()
                    .filter(|a| a.owner_user_id == Some(owner) && agent.is_none_or(|id| id == a.id))
                    .collect();
                let ids = mine.iter().map(|a| a.id).collect::<Vec<_>>();
                let spent = self.store.spent_today(&ids).await?;
                let used = self.store.tokens_today(&ids).await?;
                let budgets = mine
                    .iter()
                    .map(|a| {
                        let today = spent.iter().find(|(id, _)| *id == a.id).map(|(_, usd)| *usd).unwrap_or(0.0);
                        let tokens = used.iter().find(|(id, _)| *id == a.id).map(|(_, n)| *n).unwrap_or(0);
                        budget_line(&a.name, today, a.daily_budget_usd, tokens, a.daily_token_budget)
                    })
                    .collect::<Vec<_>>();
                Ok(format!(
                    "{}\nToday (UTC) and daily budgets, set by your person only. Every CLI counts: dollars are reported or priced from list prices, tokens are new input plus output (cached reads are not counted):\n{}",
                    loka_shared::usage::render(&report),
                    budgets.join("\n")
                ))
            }
            "setup_status" => {
                let owner = self.owner()?;
                let org = self.caller.org_id.unwrap_or(loka_shared::orgs::DEFAULT_ORG);
                let mut signals = loka_shared::readiness::gather_in(self.store.pool(), owner, Some(org)).await?;
                signals.fal_key = std::env::var("FAL_KEY").is_ok_and(|k| !k.trim().is_empty())
                    || self.store.list_environment(owner, org).await.unwrap_or_default().iter().any(|e| e.name == "FAL_KEY");
                Ok(loka_shared::readiness::summary(&loka_shared::readiness::evaluate(&signals)))
            }
            "devices" => {
                let runners = RunnerStore::new(self.store.pool().clone());
                let owner = self.owner()?;
                let here = runners.agent_runner(owner, self.caller.id).await?.map(|r| r.id);
                let agents = self.store.list_agents_in(self.caller.org_id).await?;
                let residents = |runner: Option<Uuid>| {
                    let names: Vec<String> = agents
                        .iter()
                        .filter(|a| a.owner_user_id == Some(owner) && a.runner_id == runner)
                        .map(|a| format!("{} ({})", a.name, a.slug))
                        .collect();
                    if names.is_empty() { String::new() } else { format!(" agents: {}", names.join(", ")) }
                };
                let cloud = if runners.cloud_online().await? { "online" } else { "offline, no world server is running, do not move agents here" };
                let mut out = vec![format!("- cloud (the world server) {cloud}{}{}", if here.is_none() { " <- you are here" } else { "" }, residents(None))];
                let org = self.caller.org_id.unwrap_or(loka_shared::orgs::DEFAULT_ORG);
                for r in runners.list_in(owner, org).await? {
                    let clis = r
                        .capabilities
                        .get("backends")
                        .and_then(Value::as_object)
                        .map(|b| b.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", "))
                        .unwrap_or_default();
                    let folders = control::folder_lines(&r.capabilities);
                    out.push(format!(
                        "- {} ({}, id {}) {}{}{}{}{}",
                        r.name,
                        r.platform,
                        r.id,
                        r.status,
                        if clis.is_empty() { String::new() } else { format!(" clis: {clis}") },
                        if here == Some(r.id) { " <- you are here" } else { "" },
                        residents(Some(r.id)),
                        if folders.is_empty() { String::new() } else { format!(" shared folders: {}", folders.join(", ")) }
                    ));
                }
                Ok(out.join("\n"))
            }
            "list_devices" => {
                let runners = RunnerStore::new(self.store.pool().clone());
                let owner = self.owner()?;
                let org = self.caller.org_id.unwrap_or(loka_shared::orgs::DEFAULT_ORG);
                let here = runners.agent_runner(owner, self.caller.id).await?.map(|r| r.id);
                let agents = self.store.list_agents_in(self.caller.org_id).await?;
                let cloud_online = runners.cloud_online().await?;
                let list = runners.list_in(owner, org).await?;
                let names_by_id: std::collections::HashMap<Uuid, String> = list.iter().map(|r| (r.id, r.name.clone())).collect();
                let devices: Vec<Value> = list
                    .iter()
                    .map(|r| {
                        let mut providers: Vec<String> = r
                            .capabilities
                            .get("backends")
                            .and_then(Value::as_object)
                            .map(|b| b.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect())
                            .unwrap_or_default();
                        providers.sort();
                        let models = r
                            .capabilities
                            .get("models")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        let projects = r
                            .capabilities
                            .get("projects")
                            .cloned()
                            .unwrap_or_else(|| json!([]));
                        let bridge_name = r
                            .capabilities
                            .get("bridge_name")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| r.bridge_runner_id.and_then(|id| names_by_id.get(&id).cloned()));
                        let status_reason = r
                            .capabilities
                            .get("t3_error")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string)
                            .or_else(|| {
                                if r.status != "online" {
                                    r.capabilities
                                        .get("t3_status")
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.trim().is_empty())
                                        .map(str::to_string)
                                } else {
                                    None
                                }
                            });
                        let resident_agents: Vec<String> = agents
                            .iter()
                            .filter(|a| a.owner_user_id == Some(owner) && a.runner_id == Some(r.id))
                            .map(|a| format!("{} ({})", a.name, a.slug))
                            .collect();
                        json!({
                            "id": r.id,
                            "ref": format!("device:{}", r.id),
                            "name": r.name,
                            "platform": r.platform,
                            "status": r.status,
                            "online": r.status == "online",
                            "status_reason": status_reason,
                            "bridge_runner_id": r.bridge_runner_id,
                            "bridge_name": bridge_name,
                            "remote_url": r.remote_url,
                            "providers": providers,
                            "models": models,
                            "projects": projects,
                            "shared_folders": control::folder_lines(&r.capabilities),
                            "agents": resident_agents,
                            "is_current": here == Some(r.id),
                        })
                    })
                    .collect();
                Ok(serde_json::to_string_pretty(&json!({
                    "cloud_online": cloud_online,
                    "current_device_id": here,
                    "devices": devices,
                    "setup_hint": "setup:t3code",
                }))?)
            }
            "move_to_device" => {
                self.require(powers::MANAGE_AGENTS)?;
                let a = self.managed_agent(need("agent")?).await?;
                let owner = a.owner_user_id.ok_or_else(|| anyhow!("{} has no owner, so it cannot move", a.name))?;
                let runners = RunnerStore::new(self.store.pool().clone());
                let device = need("device")?;
                let wanted = device.to_lowercase();
                let target = if matches!(wanted.as_str(), "cloud" | "server" | "world" | "none") {
                    None
                } else {
                    let list = runners.list_in(owner, a.org_id.unwrap_or(loka_shared::orgs::DEFAULT_ORG)).await?;
                    let exact = list.iter().find(|r| r.name.to_lowercase() == wanted || r.id.to_string().starts_with(&wanted)).cloned();
                    let target = match exact {
                        Some(r) => r,
                        None => {
                            let partial: Vec<_> = list.iter().filter(|r| r.name.to_lowercase().contains(&wanted)).collect();
                            match partial.as_slice() {
                                [one] => (*one).clone(),
                                [] => bail!("no device called {device}; use devices to see them"),
                                _ => bail!("{device} matches more than one device; use its id from devices"),
                            }
                        }
                    };
                    Some(target)
                };
                let target_id = target.as_ref().map(|r| r.id);
                let place = target.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| "the cloud".into());
                let cli = arg("cli").unwrap_or(&a.cli).to_string();
                let model = arg("model").unwrap_or(&a.model).to_string();
                if let Some(r) = &target {
                    if r.capabilities.get("backends").and_then(|b| b.get(&cli)).and_then(Value::as_bool) == Some(false) {
                        bail!("{} does not have the {cli} CLI installed; use devices to see what it has", r.name);
                    }
                }
                if runners.agent_runner(owner, a.id).await?.map(|r| r.id) == target_id {
                    if cli == a.cli && model == a.model {
                        if runners.drop_in_place_move(a.id).await? {
                            return Ok(format!("Cancelled the queued switch; {} stays on {cli} {model} on {place}.", a.name));
                        }
                        return Ok(format!("{} already runs on {place} with {cli} {model}.", a.name));
                    }
                    if let Some(queued) = runners.move_queued_elsewhere(a.id).await? {
                        bail!("a move to {queued} is queued; cancel it or change the CLI there");
                    }
                    if runners.backend_change_requires_handoff(a.id, &cli).await? {
                        return self.hand_off(&a, owner, target_id, &place, cli, model, arg("memory"), None).await;
                    }
                    runners.drop_in_place_move(a.id).await?;
                    let update = AgentUpdate { cli: Some(cli.clone()), model: Some(model.clone()), ..Default::default() };
                    self.store.update_agent(a.id, &update).await?;
                    self.store
                        .emit(
                            NewEvent::new("agent.updated").agent(a.id).payload(json!({
                                "cli": cli, "model": model, "previous": { "cli": a.cli, "model": a.model }, "by": self.caller.name,
                            })),
                            None,
                        )
                        .await?;
                    return Ok(format!("{} now uses {cli} {model} on {place}; the next turn uses it.", a.name));
                }
                if target_id.is_none() && !runners.cloud_online().await? {
                    bail!("{}", loka_shared::runners::CLOUD_OFFLINE);
                }
                match runners.assign_agent(owner, a.id, target_id).await {
                    Ok(()) => {
                        if cli != a.cli || model != a.model {
                            let update = AgentUpdate { cli: Some(cli.clone()), model: Some(model.clone()), ..Default::default() };
                            self.store.update_agent(a.id, &update).await?;
                        }
                        self.store
                            .emit(
                                NewEvent::new("agent.updated").agent(a.id).payload(json!({
                                    "runner_id": target_id, "cli": cli, "model": model, "by": self.caller.name,
                                })),
                                None,
                            )
                            .await?;
                        return Ok(format!("{} now runs on {place} with {cli} {model}.", a.name));
                    }
                    Err(AssignRunnerError::ActiveHistory) => {}
                    Err(_) => bail!("could not find that agent or device"),
                }
                self.hand_off(&a, owner, target_id, &place, cli, model, arg("memory"), None).await
            }
            "remove_agent" => {
                self.require(powers::MANAGE_AGENTS)?;
                let a = self.managed_agent(need("agent")?).await?;
                if a.id == self.caller.id {
                    bail!("you cannot remove yourself");
                }
                if a.is_main {
                    bail!("{} is someone's main agent; they have to make another agent main first", a.name);
                }
                self.store.delete_agent(a.id).await?;
                self.store
                    .emit(
                        NewEvent::new("agent.removed").payload(json!({ "agent_id": a.id, "name": a.name, "by": self.caller.name })),
                        None,
                    )
                    .await?;
                Ok(format!("Removed {} from the world.", a.name))
            }
            "update_agent" => {
                self.require(powers::MANAGE_AGENTS)?;
                let a = self.managed_agent(need("agent")?).await?;
                if arg("cli").is_some_and(|c| c != a.cli) {
                    self.ensure_cli_allowed(arg("cli"), &a).await?;
                }
                let renamed = match arg("handle") {
                    Some(raw) => match self.store.rename_handle(a.id, raw).await {
                        Ok(HandleRename::Unchanged) => None,
                        Ok(renamed @ HandleRename::Renamed { .. }) => Some(renamed),
                        Err(RenameHandleError::Invalid) => bail!("handles use lowercase letters, digits and dashes"),
                        Err(e @ RenameHandleError::Taken(_)) => bail!("{e}"),
                        Err(RenameHandleError::NotFound) => bail!("agent vanished"),
                        Err(RenameHandleError::Internal(e)) => return Err(e),
                    },
                    None => None,
                };
                let cli = arg("cli");
                if cli.is_some_and(|c| !loka_shared::backends::is_agent_cli(c)) {
                    bail!("cli must be {}", loka_shared::backends::cli_list_here());
                }
                let runners = RunnerStore::new(self.store.pool().clone());
                let handoff = match cli {
                    Some(cli) => runners.backend_change_requires_handoff(a.id, cli).await?,
                    None => false,
                };
                if cli.is_some() || arg("model").is_some() {
                    if let Some(queued) = runners.move_queued_elsewhere(a.id).await? {
                        bail!("a move to {queued} is queued; cancel it or change the CLI there");
                    }
                }
                let next_model = arg("model").unwrap_or(&a.model).trim();
                if (handoff || arg("model").is_some()) && (next_model.is_empty() || next_model.chars().count() > 200) {
                    bail!("model must be between 1 and 200 characters");
                }
                if handoff && a.id == self.caller.id && arg("memory").is_none() {
                    bail!("memory is required when you change your own CLI: write everything your next self needs to stay you");
                }
                let switch_on = match (handoff, cli, a.owner_user_id) {
                    (true, Some(cli), Some(owner)) => {
                        let runner = runners.agent_runner(owner, a.id).await?.ok_or_else(|| anyhow!("{} has no device", a.name))?;
                        if runner.capabilities.get("backends").and_then(|b| b.get(cli)).and_then(Value::as_bool) == Some(false) {
                            bail!("{} does not have the {cli} CLI installed; use devices to see what it has", runner.name);
                        }
                        Some((owner, runner))
                    }
                    _ => None,
                };
                let target_cli = cli.unwrap_or(a.cli.as_str());
                let caps = match &switch_on {
                    Some((_, runner)) => Some(runner.capabilities.clone()),
                    None => runners.agent_capabilities(&a).await?,
                };
                let effort_catalog = self.store.effort_catalog_for(a.id, caps.as_ref()).await?;
                let parsed_effort = loka_shared::effort::parse_agent_reasoning_effort_with_catalog(
                    args.get("reasoning_effort"),
                    target_cli,
                    next_model,
                    &effort_catalog,
                )
                .map_err(|e| anyhow!(e))?;
                let effort_value = parsed_effort.as_ref().map(|level| level.clone().map(Value::String).unwrap_or(Value::Null));
                let pending_effort = if switch_on.is_some() { effort_value.clone() } else { None };
                if !handoff && (cli.is_some() || arg("model").is_some()) {
                    runners.drop_in_place_move(a.id).await?;
                }
                let update = AgentUpdate {
                    handle: None,
                    name: arg("name").map(String::from),
                    persona: arg("persona").map(String::from),
                    cli: cli.filter(|_| !handoff).map(String::from),
                    model: arg("model").filter(|_| !handoff).map(String::from),
                    avatar_emoji: arg("avatar_emoji").map(String::from),
                    look: args.get("look").map(|patch| merge_look(&a.look, patch)),
                    gear: args.get("gear").cloned(),
                    visibility: match arg("visibility") {
                        Some(v @ ("public" | "private")) => Some(v.to_string()),
                        Some(_) => bail!("visibility must be private or public"),
                        None => None,
                    },
                    tags: None,
                    expertise: None,
                    revoked_powers: None,
                    approval_mode: None,
                    reviewer: None,
                    paused: None,
                    archived: None,
                    delete_after_days: None,
                    daily_budget_usd: None,
                    daily_token_budget: None,
                    quest_context: match arg("quest_context") {
                        Some(raw) => Some(loka_shared::context::QuestContext::parse(raw).map_err(|e| anyhow!(e))?.as_str().to_string()),
                        None => None,
                    },
                    asking: match arg("asking") {
                        Some(raw) => Some(loka_shared::quest_questions::Asking::parse(raw).map_err(|e| anyhow!(e))?.as_str().to_string()),
                        None => None,
                    },
                    crew_variants: match args.get("crew_variants").and_then(Value::as_array) {
                        Some(items) => {
                            loka_shared::quest_questions::clean_crew_variants(items, None).map_err(|e| anyhow!(e))?;
                            Some(items.clone())
                        }
                        None => None,
                    },
                    reasoning_effort: if switch_on.is_some() { None } else { effort_value },
                };
                let updated = self.store.update_agent(a.id, &update).await?.ok_or_else(|| anyhow!("agent vanished"))?;
                let new_tags: Option<Vec<String>> = args
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|list| loka_shared::expertise::merge_tags(&[], &list.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>()));
                if new_tags.is_some() || arg("expertise").is_some() {
                    self.store.set_expertise(a.id, new_tags.as_ref().unwrap_or(&updated.tags), arg("expertise")).await?;
                }
                let vertex_note = if (cli.is_some() || arg("model").is_some())
                    && loka_shared::backends::supports_vertex_keys(cli.unwrap_or(a.cli.as_str()))
                    && next_model.starts_with("google-vertex/")
                {
                    self.wire_vertex_keys(&a).await?
                } else {
                    String::new()
                };
                if let (Some((owner, runner)), Some(cli)) = (switch_on, cli) {
                    let model = arg("model").unwrap_or(&a.model).to_string();
                    let handed = self
                        .hand_off(&updated, owner, Some(runner.id), &runner.name, cli.to_string(), model.clone(), arg("memory"), pending_effort)
                        .await?;
                    let applied_effort = if runners.has_pending_move(a.id).await? {
                        match parsed_effort {
                            Some(level) => level,
                            None => loka_shared::effort::clamp_effort_with_catalog(cli, &model, a.reasoning_effort.as_deref(), &effort_catalog),
                        }
                    } else {
                        self.store.get_agent(a.id).await?.and_then(|after| after.reasoning_effort)
                    };
                    let effort_note = format_effort_note(
                        args.get("reasoning_effort"),
                        a.reasoning_effort.as_deref(),
                        applied_effort.as_deref(),
                        cli,
                    );
                    return Ok(format!("{handed}{effort_note}{vertex_note}"));
                }
                let mut payload = json!({
                    "name": updated.name, "cli": updated.cli, "model": updated.model, "handle": updated.slug,
                    "previous": { "cli": a.cli, "model": a.model }, "by": self.caller.name,
                });
                if updated.reasoning_effort != a.reasoning_effort || args.get("reasoning_effort").is_some() {
                    payload["reasoning_effort"] = json!(updated.reasoning_effort);
                }
                let renamed_text = match &renamed {
                    Some(HandleRename::Renamed { from, to }) => {
                        payload["previous_handle"] = json!(from);
                        format!(" They are now @{to} (was @{from}); the old handle keeps working as an alias.")
                    }
                    _ => String::new(),
                };
                let effort_note = format_effort_note(
                    args.get("reasoning_effort"),
                    a.reasoning_effort.as_deref(),
                    updated.reasoning_effort.as_deref(),
                    &updated.cli,
                );
                self.store
                    .emit(
                        NewEvent::new("agent.updated").agent(a.id).payload(payload),
                        None,
                    )
                    .await?;
                Ok(format!("{} now runs on {} {}; the next turn uses it.{effort_note}{renamed_text}{vertex_note}", updated.name, updated.cli, updated.model))
            }
            "set_powers" => {
                self.require(powers::MANAGE_POWERS)?;
                let a = self.managed_agent(need("agent")?).await?;
                let list = |k: &str| -> Vec<String> {
                    args.get(k)
                        .and_then(Value::as_array)
                        .map(|v| v.iter().filter_map(Value::as_str).map(|x| x.trim().to_string()).collect())
                        .unwrap_or_default()
                };
                let (revoke, grant) = (list("revoke"), list("grant"));
                if let Some(bad) = revoke.iter().chain(grant.iter()).find(|p| !powers::is_power(p)) {
                    bail!("{bad} is not a power; powers are {}", powers::ALL.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(", "));
                }
                if let Some(missing) = grant.iter().find(|p| !self.can(p)) {
                    bail!("you cannot grant {missing} because you do not hold it");
                }
                let mut revoked: Vec<String> = a.revoked_powers.iter().filter(|p| !grant.contains(p)).cloned().collect();
                revoked.extend(revoke.into_iter().filter(|p| !grant.contains(p)));
                let update = AgentUpdate { revoked_powers: Some(revoked), ..Default::default() };
                let updated = self.store.update_agent(a.id, &update).await?.ok_or_else(|| anyhow!("agent vanished"))?;
                self.store
                    .emit(
                        NewEvent::new("agent.updated").agent(a.id).payload(json!({
                            "name": updated.name, "revoked_powers": updated.revoked_powers, "by": self.caller.name,
                        })),
                        None,
                    )
                    .await?;
                let held = powers::held(&updated.revoked_powers);
                Ok(format!(
                    "{} now holds: {}.",
                    updated.name,
                    if held.is_empty() { "no powers".to_string() } else { held.join(", ") }
                ))
            }
            other => bail!("unknown tool {other}"),
        }
    }

}
