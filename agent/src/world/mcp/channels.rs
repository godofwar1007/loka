#[allow(unused_imports)]
use super::*;

pub(super) const SCOPE_KEYS: &[&str] = &["match", "pr", "repo", "number", "slack_channel", "slack_thread"];

pub(super) fn has_scope(args: &Value) -> bool {
    SCOPE_KEYS.iter().any(|k| args.get(*k).is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())))
}

pub(super) struct ScopedWatch {
    matcher: Value,
    note: Option<String>,
    slack: bool,
}

pub(super) fn channel_link(link: &str, channel: &str) -> Option<String> {
    let base = link.split("/archives/").next()?;
    base.starts_with("https://").then(|| format!("{base}/archives/{channel}"))
}

pub(super) fn scoped_watch(args: &Value) -> Result<Option<Value>> {
    let mut fields = serde_json::Map::new();
    if let Some(extra) = args.get("match").filter(|m| !m.is_null()) {
        match extra.as_object() {
            Some(map) => fields.extend(map.clone()),
            None => bail!("match must be an object"),
        }
    }
    if let Some(pr) = args.get("pr").and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty()) {
        let Some((repo, number)) = loka_shared::watches::parse_pr_ref(pr) else {
            bail!("{pr:?} is not a pull request; use owner/repo#123 or its GitHub link");
        };
        fields.insert("repo".into(), json!(repo));
        fields.insert("number".into(), json!(number));
    }
    if let Some(repo) = args.get("repo").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()) {
        fields.insert("repo".into(), json!(repo.trim_start_matches("https://github.com/").trim_end_matches('/')));
    }
    if let Some(number) = args.get("number").and_then(Value::as_i64) {
        if !fields.contains_key("repo") {
            bail!("number needs repo too (or use pr: owner/repo#123)");
        }
        fields.insert("number".into(), json!(number));
    }
    if fields.is_empty() {
        return Ok(None);
    }
    Ok(Some(loka_shared::watches::check_match(&Value::Object(fields))?))
}

pub(super) fn post_to_channel_text(args: &Value) -> Result<&str> {
    args.get("text")
        .or_else(|| args.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("text is required"))
}

impl Server {
    pub(super) async fn github_feed_note(&self, agent: &WorldAgent) -> Result<&'static str> {
        let on = match (agent.owner_user_id, agent.org_id) {
            (Some(owner), Some(org)) => self.store.github_feed_settings(owner, org).await?.enabled,
            _ => false,
        };
        Ok(if on {
            "\nGitHub events come from your person's GitHub notifications, read on their Mac, so you hear about threads they are part of (authored, review requests, mentions, comments, CI, subscriptions). Bursts are grouped into one turn. To follow one pull request instead of everything, subscribe with pr: owner/repo#123."
        } else {
            "\nYour person's GitHub feed is off, so no GitHub events arrive yet. Ask them to turn it on in Settings, under GitHub (it reads their notifications on their Mac with its gh login)."
        })
    }

    pub(super) async fn slack_channel_id(&self, agent: &WorldAgent, name: &str) -> Result<String> {
        if let (Some(owner), Some(org)) = (agent.owner_user_id, agent.org_id) {
            if let Some(id) = self.store.slack_channel_named(owner, org, name).await? {
                return Ok(id);
            }
        }
        bail!("could not find the Slack channel #{name}; pass its id (C...) or a link to it (in Slack: channel name > Copy link)")
    }

    pub(super) async fn scoped_watch(&self, args: &Value, agent: &WorldAgent) -> Result<Option<ScopedWatch>> {
        use loka_shared::slack::{parse_slack_ref, watch_match, SlackRef};
        let thread = arg_text(args, "slack_thread");
        let channel = arg_text(args, "slack_channel");
        let thread_ts = arg_text(args, "thread_ts");
        if thread_ts.is_some_and(|t| !loka_shared::slack::slack_ts(t)) {
            bail!("thread_ts must look like 1760800000.123456");
        }
        let slack = match (thread, channel) {
            (None, None) => None,
            (Some(raw), _) => {
                let parsed = parse_slack_ref(raw).ok_or_else(|| anyhow!("{raw:?} is not a Slack thread; pass a link to a message in it"))?;
                let (id, root, note) = match &parsed {
                    SlackRef::Message { channel, link, .. } => (channel.clone(), parsed.thread_root().map(str::to_string), Some(link.clone())),
                    SlackRef::Channel(id) => (id.clone(), thread_ts.map(str::to_string), None),
                    SlackRef::Name(name) => (self.slack_channel_id(agent, name).await?, thread_ts.map(str::to_string), Some(format!("#{name}"))),
                };
                let Some(root) = root else {
                    bail!("slack_thread needs a message link, or a channel with thread_ts");
                };
                Some((watch_match(&id, Some(&root)), note))
            }
            (None, Some(raw)) => {
                let parsed = parse_slack_ref(raw).ok_or_else(|| anyhow!("{raw:?} is not a Slack channel; use #name, its id (C...) or its link"))?;
                let (id, note) = match &parsed {
                    SlackRef::Channel(id) => (id.clone(), None),
                    SlackRef::Message { channel, link, .. } => (channel.clone(), channel_link(link, channel)),
                    SlackRef::Name(name) => (self.slack_channel_id(agent, name).await?, Some(format!("#{name}"))),
                };
                Some((watch_match(&id, thread_ts), note))
            }
        };
        let Some((slack_match, note)) = slack else {
            return Ok(scoped_watch(args)?.map(|matcher| ScopedWatch { matcher, note: None, slack: false }));
        };
        let mut fields = slack_match.as_object().cloned().unwrap_or_default();
        if let Some(extra) = args.get("match").filter(|m| !m.is_null()) {
            match extra.as_object() {
                Some(map) => fields.extend(map.clone()),
                None => bail!("match must be an object"),
            }
        }
        let matcher = loka_shared::watches::check_match(&Value::Object(fields))?;
        Ok(Some(ScopedWatch { matcher, note, slack: true }))
    }

    pub(super) async fn subscription_target(&self, args: &Value, change: bool) -> Result<WorldAgent> {
        let Some(name) = args.get("agent").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(self.caller.clone());
        };
        let agent = self.managed_agent(name).await?;
        if change && agent.id != self.caller.id {
            self.require(powers::MANAGE_AGENTS)?;
        }
        Ok(agent)
    }

    pub(super) async fn call_channels(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        match name {
            "subscriptions" => {
                let agent = self.subscription_target(args, false).await?;
                let current = self.store.subscriptions(agent.id).await?;
                let who = if agent.id == self.caller.id { "You are".to_string() } else { format!("{} is", agent.name) };
                let watches = self.store.watches(agent.id).await?;
                let watched = if watches.is_empty() {
                    String::new()
                } else {
                    format!("\nScoped watches:\n{}", watches.iter().map(|w| format!("- {}", w.label())).collect::<Vec<_>>().join("\n"))
                };
                if current.is_empty() && watches.is_empty() {
                    return Ok(format!("{who} not subscribed to anything. Use subscribe, e.g. [\"slack.notification\"]."));
                }
                Ok(format!("{who} subscribed to: {}{watched}", if current.is_empty() { "nothing broad".to_string() } else { current.join(", ") }))
            }
            "test_watch" => {
                let agent = self.subscription_target(args, false).await?;
                let watch = match arg("watch") {
                    Some(key) => {
                        let key = key.to_lowercase();
                        Some(self.store.watches(agent.id).await?.into_iter().find(|w| w.id.to_string().starts_with(&key)).ok_or_else(|| anyhow!("no watch {key}; use subscriptions"))?)
                    }
                    None => None,
                };
                let gate = match loka_shared::wake_gates::WakeGate::from_args(args)? {
                    Some(Some(gate)) => gate,
                    Some(None) => bail!("give a condition to try"),
                    None => watch.as_ref().and_then(|w| w.gate.gate()).ok_or_else(|| anyhow!("give condition, or a watch that has one"))?,
                };
                let event_type = arg("event_type").map(String::from).or_else(|| watch.as_ref().map(|w| w.event_type.clone())).unwrap_or_else(|| loka_shared::github_feed::PREFIX.to_string());
                let events: Vec<(String, Value)> = match args.get("sample").filter(|v| !v.is_null()) {
                    Some(sample) => vec![(event_type.clone(), sample.clone())],
                    None => {
                        let org = self.caller.org_id.ok_or_else(|| anyhow!("you are not in an organization"))?;
                        let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(10).clamp(1, 50);
                        let owned: Vec<Uuid> = self.store.list_agents_in(Some(org)).await?.into_iter().filter(|a| a.id == agent.id || a.owner_user_id.is_some() && a.owner_user_id == agent.owner_user_id).map(|a| a.id).collect();
                        let matcher = watch.as_ref().map(|w| w.matcher.clone()).unwrap_or(Value::Null);
                        let wanted = |payload: &Value| matcher.as_object().is_none_or(|m| m.iter().all(|(k, v)| payload.get(k) == Some(v)));
                        let found: Vec<(String, Value)> = self
                            .store
                            .mcp_agent_feed(org, self.caller.id, agent.owner_user_id, &owned, std::slice::from_ref(&event_type), limit * 4)
                            .await?
                            .into_iter()
                            .filter(|e| wanted(&e.payload))
                            .map(|e| (e.event_type, e.payload))
                            .collect();
                        found[found.len().saturating_sub(limit as usize)..].to_vec()
                    }
                };
                if events.is_empty() {
                    return Ok(format!("No recent {event_type} events to replay. Pass sample with an example payload to try {}.", gate.summary()));
                }
                let mut state = watch.as_ref().map(|w| w.gate.clone()).unwrap_or_else(|| loka_shared::wake_gates::WakeGateState { last_signal_state: "ok".into(), ..Default::default() });
                let now = Utc::now();
                let mut lines = Vec::new();
                let mut wakes = 0;
                for (kind, payload) in &events {
                    let outcome = loka_shared::wake_gates::outcome_of(kind, loka_shared::wake_gates::event_fields(kind, payload));
                    let r = gate.decide(&state, &outcome, now);
                    wakes += r.action.wakes_agent() as usize;
                    lines.push(format!("- {kind}: {} -> {}", short(&outcome.output.replace('\n', " "), 120), if r.action.wakes_agent() { "wakes you" } else if r.matched { "matches, held by the transition or cooldown rule" } else { "no match, no wake" }));
                    state.last_signal_state = r.next_state.as_str().into();
                    state.last_output_hash = Some(outcome.output_hash);
                    if r.action.wakes_agent() {
                        state.last_signal_at = Some(now);
                    }
                }
                let fields = loka_shared::wake_gates::event_fields(&events[0].0, &events[0].1);
                Ok(format!(
                    "Dry run ({}): {wakes} of {} events would wake you.\n{}\nFields a condition can read, from the first event:\n{}",
                    gate.summary(),
                    events.len(),
                    lines.join("\n"),
                    short(&fields.to_string(), 1500)
                ))
            }
            "subscribe" | "unsubscribe" if has_scope(args) => {
                let agent = self.subscription_target(args, true).await?;
                let Some(scope) = self.scoped_watch(args, &agent).await? else {
                    bail!("say what to watch: pr, repo, slack_channel, slack_thread or match");
                };
                let matcher = scope.matcher;
                let mut wanted = Vec::new();
                for raw in args.get("event_types").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    match loka_shared::world::normalize_event_type(raw) {
                        Some(t) => wanted.push(t),
                        None => bail!("{raw:?} is not an event type; use letters, digits, dots and underscores, e.g. github. or github.comment"),
                    }
                }
                let who = if agent.id == self.caller.id { "You".to_string() } else { agent.name.clone() };
                if name == "unsubscribe" {
                    let mut removed = 0;
                    if wanted.is_empty() {
                        removed += self.store.remove_watches(agent.id, "", Some(&matcher)).await?;
                    }
                    for t in &wanted {
                        removed += self.store.remove_watches(agent.id, t, Some(&matcher)).await?;
                    }
                    return Ok(if removed == 0 {
                        format!("{who} had no watch like that. Quest pull requests stop being watched on their own when they merge or close, and threads you posted in stop after {} quiet days.", loka_shared::slack::POST_WATCH_DAYS)
                    } else {
                        format!("Stopped {removed} watch{}.", if removed == 1 { "" } else { "es" })
                    });
                }
                if wanted.is_empty() {
                    wanted.push(if scope.slack { loka_shared::slack::WATCH_PREFIX } else { loka_shared::github_feed::PREFIX }.to_string());
                }
                let days = args.get("days").and_then(Value::as_i64);
                let change_only = args.get("change_only").and_then(Value::as_bool).unwrap_or(false);
                let gate = loka_shared::wake_gates::WakeGate::from_args(args)?;
                let mut made = Vec::new();
                for t in &wanted {
                    made.push(self.store.add_watch_with_options(agent.id, t, matcher.clone(), days, scope.note.as_deref(), change_only, gate.as_ref().map(Option::as_ref)).await?.label());
                }
                let mut out = format!("{who} now watch{}: {}.", if agent.id == self.caller.id { "" } else { "es" }, made.join("; "));
                if wanted.iter().any(|t| t.starts_with("github")) {
                    out.push_str(self.github_feed_note(&agent).await?);
                }
                if scope.slack {
                    out.push_str("\nNew messages there arrive while your person runs Slack capture in the Loka desktop app. Your own posts never come back to you.");
                }
                Ok(out)
            }
            "subscribe" | "unsubscribe" => {
                if loka_shared::wake_gates::WakeGate::from_args(args)?.is_some() {
                    bail!("condition narrows a scoped watch: add pr, repo, slack_channel, slack_thread or match");
                }
                let agent = self.subscription_target(args, true).await?;
                let mut wanted = Vec::new();
                for raw in args.get("event_types").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    match loka_shared::world::normalize_event_type(raw) {
                        Some(t) => wanted.push(t),
                        None => bail!("{raw:?} is not an event type; use letters, digits, dots and underscores, e.g. slack.notification or task."),
                    }
                }
                if wanted.is_empty() {
                    bail!("give at least one event type");
                }
                let current = if name == "subscribe" {
                    self.store.set_subscriptions(agent.id, &wanted, &[]).await?
                } else {
                    self.store.set_subscriptions(agent.id, &[], &wanted).await?
                };
                let who = if agent.id == self.caller.id { "You are".to_string() } else { format!("{} is", agent.name) };
                let mut out = if current.is_empty() { format!("{who} not subscribed to anything now.") } else { format!("{who} now subscribed to: {}", current.join(", ")) };
                if name == "subscribe" && wanted.iter().any(|t| t == "slack.notification" || t == "slack.") {
                    out.push_str("\nSlack notifications arrive while your person runs Slack capture in the Loka desktop app, or from the Loka Slack workspace app when it is set up and they linked their Slack; bursts are grouped into one turn.");
                }
                if name == "subscribe" && wanted.iter().any(|t| t.starts_with("github")) {
                    out.push_str(self.github_feed_note(&agent).await?);
                }
                Ok(out)
            }
            "list_channels" => {
                let rows = self.store.channels_for_agent(self.caller.id).await?;
                Ok(if rows.is_empty() {
                    "You are not in any channels yet. You join one when someone mentions you there.".into()
                } else {
                    rows.into_iter()
                        .map(|c| format!("- #{} ({}){}", c.name, c.id, c.topic.map(|t| format!(": {t}")).unwrap_or_default()))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            "read_channel" => {
                let channel = self.store.find_channel(self.caller.org_id, need("channel")?).await?.ok_or_else(|| anyhow!("no such channel"))?;
                self.check_channel_reach(channel.id).await?;
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 100);
                let msgs = self.store.channel_messages(channel.id, None, limit).await?;
                Ok(msgs
                    .into_iter()
                    .map(|m| {
                        let replies = match m.reply_count {
                            0 => String::new(),
                            1 => " (1 reply, read_thread to see it)".to_string(),
                            n => format!(" ({n} replies, read_thread to see them)"),
                        };
                        format!("[msg:ch{}] {} {}: {}{replies}", m.id, m.created_at.format("%H:%M"), speaker(&m.author_kind, m.author_name), m.body)
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "read_thread" => {
                let reference = need("message")?.trim().trim_start_matches("msg:").to_string();
                let found = self.store.resolve_message(&reference, Some(self.caller.id)).await?.ok_or_else(|| anyhow!("no message msg:{reference}"))?;
                if let Some(channel_id) = found.channel_id {
                    let channel = self.store.get_channel(channel_id).await?.filter(|c| c.org_id == self.caller.org_id).ok_or_else(|| anyhow!("no message msg:{reference}"))?;
                    self.check_channel_reach(channel.id).await?;
                    let id = loka_shared::replies::channel_reply_ref(&found.reference).ok_or_else(|| anyhow!("no message msg:{reference}"))?;
                    let root = self.store.channel_thread_root(channel.id, id).await?.ok_or_else(|| anyhow!("no message msg:{reference}"))?;
                    let msgs = self.store.channel_thread(channel.id, root, 200).await?;
                    return Ok(msgs
                        .into_iter()
                        .map(|m| format!("[msg:ch{}] {} {}: {}", m.id, m.created_at.format("%b %d %H:%M"), speaker(&m.author_kind, m.author_name), m.body))
                        .collect::<Vec<_>>()
                        .join("\n"));
                }
                let id = found.reference.parse::<uuid::Uuid>().map_err(|_| anyhow!("no message msg:{reference}"))?;
                let root = self.store.agent_own_thread_root(self.caller.id, id).await?.ok_or_else(|| anyhow!("msg:{reference} is not in your chat"))?;
                Ok(self.store.agent_thread_transcript(self.caller.id, root, 200).await?)
            }
            "create_channel" | "add_to_channel" => {
                let channel = if name == "create_channel" {
                    let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you need a person to create channels for"))?;
                    let channel = self.store.create_channel(self.caller.org_id, need("name")?, arg("topic").filter(|t| !t.trim().is_empty()), owner).await
                        .map_err(|_| anyhow!("a channel with that name already exists; pick another name or use add_to_channel"))?;
                    self.store.add_member(channel.id, "agent", self.caller.id).await?;
                    channel
                } else {
                    let channel = self.store.find_channel(self.caller.org_id, need("channel")?).await?.ok_or_else(|| anyhow!("no such channel"))?;
                    if channel.kind != "channel" || !self.store.is_member(channel.id, "agent", self.caller.id).await? {
                        bail!("you can only add members to public channels you are in");
                    }
                    channel
                };
                let list = |key: &str| -> Vec<String> {
                    args.get(key).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
                };
                let mut added = Vec::new();
                let mut missing = Vec::new();
                if !list("people").is_empty() {
                    let org = self.caller.org_id.ok_or_else(|| anyhow!("you are not in an organization"))?;
                    let people = self.store.people_in(org).await?;
                    for wanted in list("people") {
                        match loka_shared::channels::resolve_person(&people, &wanted) {
                            Ok(p) => {
                                self.store.add_member(channel.id, "user", p.id).await?;
                                added.push(person_label(p));
                            }
                            Err(loka_shared::channels::PersonMatchError::NotFound) => missing.push(wanted),
                            Err(loka_shared::channels::PersonMatchError::Ambiguous) => {
                                missing.push(format!("{wanted} (more than one person matches; use their @handle or email from world_agents)"));
                            }
                        }
                    }
                }
                for wanted in list("agents") {
                    match self.agent(&wanted).await {
                        Ok(a) => {
                            self.store.add_member(channel.id, "agent", a.id).await?;
                            added.push(a.name);
                        }
                        Err(_) => missing.push(wanted),
                    }
                }
                let mut out = if name == "create_channel" { format!("Created #{} (id {}).", channel.name, channel.id) } else { format!("Updated #{}.", channel.name) };
                if !added.is_empty() {
                    out.push_str(&format!(" Added {}.", added.join(", ")));
                }
                if !missing.is_empty() {
                    out.push_str(&format!(" Could not find {}.", missing.join(", ")));
                }
                Ok(out)
            }
            "post_to_channel" => {
                let channel = self.store.find_channel(self.caller.org_id, need("channel")?).await?.ok_or_else(|| anyhow!("no such channel"))?;
                self.check_channel_reach(channel.id).await?;
                let raw_text = post_to_channel_text(args)?;
                let text = self.store.expand_message_links(&super::prompts::plain_dashes(raw_text), self.caller.id).await;
                let root = match arg("thread").map(str::trim).filter(|t| !t.is_empty()) {
                    Some("main") => None,
                    Some(t) => Some(loka_shared::replies::channel_reply_ref(t).ok_or_else(|| anyhow!("thread should be msg:chN or main"))?),
                    None if follows_open_thread(self.read_only) => self.store.open_channel_thread(self.caller.id, channel.id).await?,
                    None => None,
                };
                let posted = self
                    .store
                    .post_channel_reply(&channel, loka_shared::channels::Author::Agent(self.caller.id), &text, serde_json::Value::Null, root)
                    .await?;
                Ok(match posted.reply_to {
                    Some(root) => format!("Posted in the thread under msg:ch{root} in #{} as msg:ch{}.", channel.name, posted.id),
                    None => format!("Posted in #{} as msg:ch{}.", channel.name, posted.id),
                })
            }
            "find_messages" => {
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(10).clamp(1, 40);
                let kind = arg("kind").map(str::to_ascii_lowercase);
                if kind.as_deref().is_some_and(|k| !["question", "decision", "needs_you", "assumed"].contains(&k)) {
                    bail!("kind must be question, decision, needs_you or assumed");
                }
                let found = self.store.find_messages_of(self.caller.id, arg("query").unwrap_or(""), kind.as_deref(), limit).await?;
                Ok(if found.is_empty() {
                    "No messages matched.".into()
                } else {
                    found
                        .into_iter()
                        .map(|m| {
                            format!(
                                "- msg:{} {} in {}, {}: {}",
                                m.reference,
                                m.created_at.format("%b %d %H:%M"),
                                m.place,
                                m.author,
                                loka_shared::links::excerpt(&m.body, 240)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            "require_user_input" => {
                if self.quick.is_some() || self.aside || self.read_only {
                    bail!("require_user_input only works in main chat");
                }
                let raw_label = arg("label").ok_or_else(|| anyhow!("label is required"))?;
                let label = loka_shared::world::clean_input_label(raw_label)
                    .ok_or_else(|| anyhow!("label must be a short 4-6 word summary"))?;
                let tag = if let Some(owner_id) = self.caller.owner_user_id {
                    match self
                        .store
                        .resolve_owner_input_tag(owner_id, self.caller.org_id, arg("tag"))
                        .await?
                    {
                        Ok(resolved) => resolved,
                        Err(valid) => {
                            let asked = arg("tag").unwrap_or("");
                            bail!(
                                "Unknown tag \"{asked}\". Use one of your owner's configured Needs-you tags: {}.",
                                valid.join(", ")
                            );
                        }
                    }
                } else {
                    arg("tag").and_then(loka_shared::world::clean_input_tag_slug)
                };
                if let Some(raw_id) = arg("message_id") {
                    let target = self
                        .store
                        .resolve_agent_message_id(self.caller.id, raw_id)
                        .await?
                        .ok_or_else(|| anyhow!("no message matching {raw_id} in this chat"))?;
                    let marked = self
                        .store
                        .mark_message_needs_input(self.caller.id, Some(target), &label, tag.as_deref())
                        .await?
                        .ok_or_else(|| anyhow!("message {raw_id} cannot be marked for user input"))?;
                    return Ok(format!(
                        "Marked msg:{} as needing your person's input{}: \"{}\".",
                        loka_shared::links::short_ref(marked.id),
                        marked.input_tag.as_deref().map(|t| format!(" [{t}]")).unwrap_or_default(),
                        marked.input_label.as_deref().unwrap_or(&label)
                    ));
                }
                if let Some(run_id) = self.run {
                    if self.store.run_has_open_anchor(self.caller.id, run_id).await? {
                        return Ok("This turn already has an open input anchor; keeping a single anchor per turn.".to_string());
                    }
                    let ui_target = self
                        .store
                        .latest_run_ui_message(self.caller.id, run_id)
                        .await?
                        .and_then(|(id, meta)| {
                            meta.get("ui")
                                .filter(|spec| loka_shared::ui_cards::is_interactive(spec))
                                .map(|_| id)
                        });
                    let existing = match ui_target {
                        Some(id) => Some(id),
                        None => self.store.latest_run_agent_message(self.caller.id, run_id).await?,
                    };
                    if let Some(existing) = existing {
                        let marked = self
                            .store
                            .mark_message_needs_input(self.caller.id, Some(existing), &label, tag.as_deref())
                            .await?
                            .ok_or_else(|| anyhow!("latest reply cannot be marked for user input"))?;
                        return Ok(format!(
                            "Marked msg:{} as needing your person's input{}: \"{}\".",
                            loka_shared::links::short_ref(marked.id),
                            marked.input_tag.as_deref().map(|t| format!(" [{t}]")).unwrap_or_default(),
                            marked.input_label.as_deref().unwrap_or(&label)
                        ));
                    }
                    if self
                        .store
                        .set_run_pending_input_label(run_id, &label, tag.as_deref())
                        .await?
                    {
                        return Ok(format!(
                            "Queued: your reply in this turn will be marked as needing your person's input{} with label \"{label}\".",
                            tag.as_deref().map(|t| format!(" [{t}]")).unwrap_or_default(),
                        ));
                    }
                }
                bail!("require_user_input needs a message_id or an active turn; send your reply with needs_input and input_label instead")
            }
            "resolve_user_input" => {
                if self.quick.is_some() || self.aside || self.read_only {
                    bail!("resolve_user_input only works in main chat");
                }
                let raw_id = arg("message_id").ok_or_else(|| anyhow!("message_id is required"))?;
                let target = self
                    .store
                    .resolve_agent_message_id(self.caller.id, raw_id)
                    .await?
                    .ok_or_else(|| anyhow!("no message matching {raw_id} in this chat"))?;
                let resolved = self
                    .store
                    .resolve_message_input(target, Some(self.caller.id), loka_shared::world::INPUT_RESOLUTION_AGENT_RESOLVED, None)
                    .await?;
                match resolved {
                    Some(msg) => Ok(format!(
                        "Resolved input anchor on msg:{}.",
                        loka_shared::links::short_ref(msg.id)
                    )),
                    None => Ok(format!("msg:{} was not open for user input.", loka_shared::links::short_ref(target))),
                }
            }
            other => bail!("unknown tool {other}"),
        }
    }

}
