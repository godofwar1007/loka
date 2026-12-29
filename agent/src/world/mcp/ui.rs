#[allow(unused_imports)]
use super::*;

pub(super) fn docs_path(page: &str) -> Result<String> {
    let page = page.trim();
    let tail = match page.find("/docs") {
        Some(at) => page[at + 5..].split(['?', '#']).next().unwrap_or("").trim_start_matches('/'),
        None => page,
    };
    let tail = tail.trim_end_matches('/').trim_end_matches(".md").to_ascii_lowercase();
    Ok(match tail.as_str() {
        "" | "index" | "list" => "/llms.txt".into(),
        "all" | "full" => "/llms-full.txt".into(),
        "features" => "/features.txt".into(),
        "introduction" => "/docs.md".into(),
        slug if slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => format!("/docs/{slug}.md"),
        _ => bail!("not a Loka docs page: {page}. Leave page empty to see the list."),
    })
}

pub(super) async fn read_docs(page: &str) -> Result<String> {
    let path = docs_path(page)?;
    if path == "/features.txt" {
        return Ok(loka_shared::features::docs("your person"));
    }
    let url = format!("{}{}", loka_shared::app_links::docs_url(), path);
    let res = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .get(&url)
        .header("Accept", "text/markdown, text/plain")
        .send()
        .await
        .map_err(|e| anyhow!("could not reach the docs at {url}: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("no docs page at {url}. Leave page empty to see the list.");
    }
    if !res.status().is_success() {
        bail!("the docs at {url} answered {}", res.status());
    }
    let mut bytes = Vec::new();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len().saturating_add(chunk.len()) > tool_results::MAX_STORED_BYTES {
            bail!("the docs page is larger than Loka's {} byte retrieval limit", tool_results::MAX_STORED_BYTES);
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(Into::into)
}

impl Server {
    pub(super) async fn share_link(&self, kind: &str, raw: &str) -> Result<String> {
        use loka_shared::app_links;
        let strip = |prefix: &str| raw.strip_prefix(prefix).unwrap_or(raw).trim().to_string();
        let owner = self.caller.owner_user_id;
        let url = match kind.to_ascii_lowercase().as_str() {
            "message" | "msg" => {
                let key = strip("msg:");
                let found = self
                    .store
                    .resolve_message(&key, Some(self.caller.id))
                    .await?
                    .ok_or_else(|| anyhow!("no message you can see matches {key}; find_messages shows refs"))?;
                app_links::message_url(&found.reference)
            }
            "quest" | "task" => app_links::quest_url(self.reachable_quest(&strip("quest:"), "link").await?.id),
            "quest-diff" | "diff" => {
                let task = self.reachable_quest(&strip("quest:"), "open the changes for").await?;
                let sessions = self.store.quest_sessions(task.id).await?;
                app_links::workshop_diff_url(quest_diff_session(&sessions)?)
            }
            "report" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose reports you can link"))?;
                let full = strip("report:");
                let (key, item) = match full.split_once('#') {
                    Some((key, item)) => (key.trim().to_string(), Some(item.trim().to_string())),
                    None => (full.clone(), None),
                };
                let report = self.store.find_report(owner, self.caller.org_id.unwrap_or_default(), &key).await?.ok_or_else(|| anyhow!("no report matches {key}; see list_reports"))?;
                match item {
                    Some(item) => {
                        let canvas = loka_shared::canvas::Canvas::parse(report.canvas.as_ref())?;
                        if !canvas.items.iter().any(|i| i.id == item) {
                            bail!("\"{}\" has no item {item}; read_canvas lists them", report.title);
                        }
                        app_links::canvas_item_url(report.id, &item)
                    }
                    None => app_links::report_url(report.id),
                }
            }
            "workspace" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose workspaces you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you are not in an organization"))?;
                let report = if raw.trim().starts_with("quest:") {
                    let task = self.reachable_quest(&strip("quest:"), "link the workspace for").await?;
                    self.store.quest_workspace(owner, org, task.id).await?.ok_or_else(|| anyhow!("that quest does not have a workspace yet"))?
                } else {
                    let key = strip("report:");
                    self.store.find_report(owner, org, &key).await?.ok_or_else(|| anyhow!("no workspace matches {key}; see search_canvases"))?
                };
                if report.kind != "canvas" {
                    bail!("\"{}\" is a written report; only a workspace board opens in Workspaces", report.title);
                }
                app_links::workspace_url(report.id)
            }
            "todo" | "to-do" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose list you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you have no organization whose list you can link"))?;
                let key = strip("todo:");
                let todo = self.store.find_todo(owner, org, &key).await?.ok_or_else(|| anyhow!("no to-do matches {key}; see list_todos"))?;
                app_links::todo_url(todo.id)
            }
            "list" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose lists you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you have no organization whose lists you can link"))?;
                let key = strip("list:");
                if key.is_empty() {
                    bail!("list ref is empty; see list_items");
                }
                let id = match Uuid::parse_str(&key) {
                    Ok(id) => Some(id),
                    Err(_) => match self.store.find_item(Some(owner), Some(org), Some("list"), &key).await? {
                        Some(item) => Some(item.id),
                        None => self.store.find_item(Some(owner), Some(org), Some("timer"), &key).await?.map(|item| item.id),
                    },
                }
                .ok_or_else(|| anyhow!("no list matches {key}; see list_items"))?;
                let item = self
                    .store
                    .item_for_viewer(id, owner, org, false)
                    .await?
                    .filter(|item| matches!(item.kind.as_str(), "list" | "timer"))
                    .ok_or_else(|| anyhow!("no list matches {key}; see list_items"))?;
                app_links::list_url(item.id)
            }
            "team" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose teams you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you have no organization whose teams you can link"))?;
                let key = strip("team:");
                if key.is_empty() {
                    bail!("team ref is empty; see list_teams");
                }
                let team = self.store.find_visible_team(owner, org, &key).await?.ok_or_else(|| anyhow!("no team matches {key}; see list_teams"))?;
                app_links::team_url(team.id)
            }
            "region" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose regions you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you have no organization whose regions you can link"))?;
                let key = strip("region:");
                if key.is_empty() {
                    bail!("region ref is empty; see list_regions");
                }
                let region = match Uuid::parse_str(&key) {
                    Ok(id) => self.store.region_for(owner, Some(org), false, id).await?.map(|detail| detail.region),
                    Err(_) => {
                        let normalized = key.to_ascii_lowercase();
                        self.store.regions_for(owner, Some(org), false).await?.into_iter().find(|region| {
                            region.slug == normalized
                                || region.name.eq_ignore_ascii_case(&key)
                                || (key.len() >= 6 && region.id.to_string().starts_with(&normalized))
                        })
                    }
                }
                .ok_or_else(|| anyhow!("no region matches {key}; see list_regions"))?;
                app_links::region_url(region.id)
            }
            "place" => {
                let owner = owner.ok_or_else(|| anyhow!("you have no person whose places you can link"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("you have no organization whose places you can link"))?;
                let key = strip("place:");
                if key.is_empty() {
                    bail!("place ref is empty; see list_items");
                }
                let id = match Uuid::parse_str(&key) {
                    Ok(id) => Some(id),
                    Err(_) => match self.store.find_item(Some(owner), Some(org), Some("building"), &key).await? {
                        Some(item) => Some(item.id),
                        None => self.store.find_item(Some(owner), Some(org), Some("npc"), &key).await?.map(|item| item.id),
                    },
                }
                .ok_or_else(|| anyhow!("no place matches {key}; see list_items"))?;
                let item = self
                    .store
                    .item_for_viewer(id, owner, org, false)
                    .await?
                    .filter(|item| matches!(item.kind.as_str(), "building" | "npc"))
                    .ok_or_else(|| anyhow!("no place matches {key}; see list_items"))?;
                app_links::place_url(item.id)
            }
            "agent" => app_links::agent_url(&self.agent(raw.trim_start_matches('@')).await?.slug),
            other => bail!("unknown kind {other}; use message, quest, quest-diff, report, workspace, todo, list, team, region, place or agent"),
        };
        Ok(format!("{url}\nOnly people who can see it in Loka can open it."))
    }

    pub(super) async fn show_media(&self, args: &Value) -> Result<String> {
        let list = |k: &str| -> Vec<String> {
            args.get(k)
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(String::from).collect())
                .unwrap_or_default()
        };
        if !list("files").is_empty() {
            bail!("files can only be shown from a quest running on a device. Pass urls instead, or show them from the quest.");
        }
        let urls = list("urls");
        let mut ids: Vec<Uuid> = Vec::new();
        for raw in list("upload_ids") {
            ids.push(raw.trim_start_matches("upload:").parse().map_err(|_| anyhow!("{raw} is not an upload id"))?);
        }
        if ids.is_empty() && urls.is_empty() {
            bail!("pass files, urls or upload_ids");
        }
        if ids.len() + urls.len() > loka_shared::media::MAX_PER_CALL {
            bail!("show at most {} at a time", loka_shared::media::MAX_PER_CALL);
        }
        let mut fetched = Vec::with_capacity(urls.len());
        for url in &urls {
            let (name, bytes) = loka_shared::media::fetch(url).await.map_err(|e| anyhow!("could not fetch {url}: {e}"))?;
            loka_shared::media::checked(&bytes).map_err(|e| anyhow!("{url}: {e}"))?;
            fetched.push((name, bytes));
        }
        let mut fetched_ids = Vec::with_capacity(fetched.len());
        for (name, bytes) in fetched {
            match self.store.store_agent_media(&self.caller, &name, &bytes).await {
                Ok(upload) => {
                    fetched_ids.push(upload.id);
                    ids.push(upload.id);
                }
                Err(err) => {
                    let _ = self.store.rollback_agent_media(&self.caller, &fetched_ids).await;
                    return Err(err);
                }
            }
        }
        let uploads = match self.store.agent_media(&self.caller, &ids).await {
            Ok(uploads) if uploads.len() == ids.len() => uploads,
            Ok(_) => {
                let _ = self.store.rollback_agent_media(&self.caller, &fetched_ids).await;
                bail!("some upload_ids are not pictures or videos your owner can see");
            }
            Err(err) => {
                let _ = self.store.rollback_agent_media(&self.caller, &fetched_ids).await;
                return Err(err);
            }
        };
        let quest = match (self.quest, args.get("quest").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())) {
            (Some(id), _) => Some(id),
            (None, Some(prefix)) => match self.reachable_quest(prefix.trim_start_matches("quest:"), "show media in").await {
                Ok(q) => Some(q.id),
                Err(err) => {
                    let _ = self.store.rollback_agent_media(&self.caller, &fetched_ids).await;
                    return Err(err);
                }
            },
            (None, None) => None,
        };
        let videos = uploads.iter().filter(|u| loka_shared::media::is_video(&u.mime)).count();
        let pictures = uploads.len() - videos;
        let counted = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let fallback = [counted(pictures, "picture", "pictures"), counted(videos, "video", "videos")].into_iter().flatten().collect::<Vec<_>>().join(" and ");
        let caption: String = args.get("caption").and_then(Value::as_str).map(super::prompts::plain_dashes).unwrap_or_default().trim().chars().take(400).collect();
        let body = if caption.is_empty() { fallback } else { caption };
        let collapsed = args.get("collapsed").and_then(Value::as_bool).unwrap_or(false);
        let attachments: Vec<Value> = uploads.iter().map(|u| json!({ "id": u.id, "mime": u.mime, "name": u.name, "url": format!("/api/world/uploads/{}", u.id) })).collect();
        let mut meta = json!({ "attachments": attachments, "media": { "collapsed": collapsed } });
        if let Some(task) = quest {
            meta["task_id"] = json!(task);
        }
        let me = self.caller.clone();
        let msg = match self
            .store
            .insert_message(NewMessage {
                agent_id: me.id,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(me.id),
                body: &body,
                session_id: None,
                run_id: None,
                meta,
            })
            .await
        {
            Ok(msg) => msg,
            Err(err) => {
                let _ = self.store.rollback_agent_media(&self.caller, &fetched_ids).await;
                return Err(err);
            }
        };
        let mut payload = json!({
            "message_id": msg.id,
            "author": me.name,
            "author_kind": "agent",
            "author_agent_id": me.id,
            "author_slug": me.slug,
            "body": body,
        });
        if let Some(task) = quest {
            payload["task_id"] = json!(task);
        }
        self.store.emit(NewEvent::new("message.created").agent(me.id).payload(payload), None).await?;
        let listed = uploads.iter().map(|u| format!("{} {}", u.id, u.name)).collect::<Vec<_>>().join(", ");
        Ok(format!(
            "Showed {} in your owner's chat as msg:{}{}. Upload ids: {listed}. Do not describe them again in your reply.",
            if uploads.len() == 1 { "it".to_string() } else { format!("all {}", uploads.len()) },
            &msg.id.to_string()[..8],
            if collapsed { ", folded" } else { "" },
        ))
    }

    pub(super) async fn call_ui(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        match name {
            "share_link" => self.share_link(need("kind")?, need("ref")?).await,
            "read_docs" => read_docs(arg("page").unwrap_or("")).await,
            "read_tool_result" => {
                let handle = need("handle")?.parse().map_err(|_| anyhow!("handle is not a tool result id"))?;
                let full = match args.get("full") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(full)) => *full,
                    Some(_) => bail!("full must be true or false"),
                };
                if full && (args.get("offset").is_some() || args.get("limit").is_some()) {
                    bail!("full cannot be combined with offset or limit");
                }
                let offset = tool_result_number(args, "offset", 0)?;
                let limit = tool_result_number(args, "limit", tool_results::RANGE_BYTES)?;
                if !(4..=tool_results::MAX_RANGE_BYTES).contains(&limit) {
                    bail!("limit must be between 4 and {} bytes", tool_results::MAX_RANGE_BYTES);
                }
                tool_results::read(&self.store, self.tool_result_scope(), handle, offset, limit, full).await
            }
            "features" => self.feature_guide(arg("feature")),
            "show_media" => self.show_media(args).await,
            "get_upload" => Err(anyhow!("get_upload only works in a quest running on your owner's own device")),
            "ask_for_browser_help" => match (self.quest, self.session) {
                (Some(task), Some(session)) => {
                    let url = arg("url").ok_or_else(|| anyhow!("{}", loka_shared::app_control::HELP_URL_NEEDED))?;
                    let help = loka_shared::app_control::BrowserHelp { site: need("site")?, reason: arg("reason").unwrap_or(""), url };
                    self.store.request_browser_help(&self.caller, task, session, help).await
                }
                _ => Err(anyhow!("ask_for_browser_help only works inside a quest running on a Mac. Say in your report what your owner needs to do in the browser")),
            },
            "ask_to_run" => match (self.quest, self.session) {
                (Some(task), Some(session)) => self.store.request_host_access(&self.caller, task, session, need("command")?, arg("why").unwrap_or(""), arg("similar")).await,
                _ => Err(anyhow!("{}", loka_shared::host_grants::NO_BROKER)),
            },
            "ask_to_use_apps" => match (self.quest, self.session) {
                (Some(task), Some(session)) => self.store.request_app_control(&self.caller, task, session, arg("reason").unwrap_or("")).await,
                _ => Err(anyhow!("ask_to_use_apps only works inside a quest running on a Mac")),
            },
            "show_ui" => {
                let summary = need("summary")?.trim();
                if summary.is_empty() {
                    bail!("summary is required");
                }
                let spec = loka_shared::ui_cards::normalize(args.get("spec").ok_or_else(|| anyhow!("spec is required"))?)?;
                let me = self.caller.clone();
                let msg = self
                    .store
                    .insert_message(NewMessage {
                        agent_id: me.id,
                        author_kind: "agent",
                        author_user_id: None,
                        author_agent_id: Some(me.id),
                        body: summary,
                        session_id: None,
                        run_id: self.run,
                        meta: json!({ "kind": "ui", "ui": spec }),
                    })
                    .await?;
                self.store
                    .emit(
                        NewEvent::new("message.created").agent(me.id).payload(json!({
                            "message_id": msg.id,
                            "author": me.name,
                            "author_kind": "agent",
                            "author_agent_id": me.id,
                            "author_slug": me.slug,
                            "body": summary,
                        })),
                        None,
                    )
                    .await?;
                Ok(format!("Showed the card in your chat as msg:{}. When they answer, it reaches you as a reply quoting your summary. Do not repeat its content in your reply.", &msg.id.to_string()[..8]))
            }
            other => bail!("unknown tool {other}"),
        }
    }

}
