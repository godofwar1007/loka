#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod docs_tests {
    use super::docs_path;

    #[test]
    fn docs_links_map_to_markdown() {
        assert_eq!(docs_path("").unwrap(), "/llms.txt");
        assert_eq!(docs_path("all").unwrap(), "/llms-full.txt");
        assert_eq!(docs_path("quests").unwrap(), "/docs/quests.md");
        assert_eq!(docs_path("features").unwrap(), "/features.txt");
        assert_eq!(docs_path("https://loka.ygpt.dev/docs/devices#pairing").unwrap(), "/docs/devices.md");
        assert_eq!(docs_path("https://loka.ygpt.dev/docs").unwrap(), "/llms.txt");
        assert_eq!(docs_path("/docs/sandbox-and-safety.md").unwrap(), "/docs/sandbox-and-safety.md");
        assert!(docs_path("../etc/passwd").is_err());
    }
}

#[cfg(test)]
mod stdio_concurrency_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn serve_stdio_dispatches_parallel_tool_calls_without_head_of_line_blocking() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"canvas_add_items"}}"#, "\n",
        );
        let (client_out, mut server_read) = tokio::io::duplex(64 * 1024);
        let started = Instant::now();
        serve_stdio(std::io::Cursor::new(input.as_bytes()), client_out, |msg| async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            Some(json!({ "jsonrpc": "2.0", "id": msg["id"], "result": { "ok": true } }))
        })
        .await
        .unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_millis(300), "parallel requests serialized ({elapsed:?})");

        let mut raw = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut server_read, &mut raw).await.unwrap();
        let mut ids: Vec<i64> = raw
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("valid non-interleaved JSON line")["id"].as_i64().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3]);
    }
}

#[test]
fn switching_to_vertex_names_every_key_it_could_not_grant() {
    assert_eq!(vertex_keys_note("Medic", &[], &[]), "");
    assert_eq!(
        vertex_keys_note("Medic", &["GOOGLE_CLOUD_PROJECT"], &[]),
        " Granted GOOGLE_CLOUD_PROJECT to Medic for Google Vertex."
    );
    let note = vertex_keys_note("Medic", &["GOOGLE_CLOUD_PROJECT"], &["GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_CLOUD_LOCATION"]);
    assert!(note.contains("Granted GOOGLE_CLOUD_PROJECT"), "{note}");
    assert!(note.contains("until it holds GOOGLE_APPLICATION_CREDENTIALS, GOOGLE_CLOUD_LOCATION."), "{note}");
    assert!(note.contains("Settings > Keys, GOOGLE_CLOUD_LOCATION set to global") && note.contains("grant_environment_key"), "{note}");
    assert!(!vertex_keys_note("Medic", &[], &["GOOGLE_CLOUD_PROJECT"]).contains("set to global"));
}

#[test]
fn org_people_and_person_task_formatting() {
    let alice = loka_shared::access::Person {
        id: Uuid::new_v4(),
        name: Some("Alice Kim".into()),
        email: Some("alice@example.com".into()),
        world_role: Some("admin".into()),
        avatar_at: None,
    };
    let bob = loka_shared::access::Person {
        id: Uuid::new_v4(),
        name: None,
        email: Some("bob.lee@example.com".into()),
        world_role: Some("write".into()),
        avatar_at: None,
    };
    let lines = format_org_people(&[alice.clone(), bob.clone()], Some(alice.id));
    assert_eq!(lines[0], "- Alice Kim (@alice-kim) [admin, your owner]");
    assert_eq!(lines[1], "- bob.lee (@boblee) [write]");

    let task = loka_shared::world::TaskBrief {
        id: Uuid::new_v4(),
        title: "Approve staging rollout".into(),
        status: "todo".into(),
        repo: None,
        pr_url: None,
        assigned_agent_id: None,
        assignee_user_id: Some(alice.id),
        result_content: None,
        updated_at: None,
        user_id: Some(bob.id),
        plan_first: false,
        attempts: None,
        plan_waiting: false,
        pace: None,
        handoff_note: Some("Checks are green on staging".into()),
        asking: None,
        milestones: Vec::new(),
        decisions: None,
        active_wait: None,
        persistent_summary: None,
    };
    let rendered = format_task_brief_line(&task, &[], &[alice, bob], false);
    assert!(rendered.contains("(Alice Kim (@alice-kim))"), "{rendered}");
    assert!(rendered.contains(":: handoff: Checks are green on staging"), "{rendered}");
    assert!(!rendered.contains("(unassigned)"), "{rendered}");
}

#[test]
fn local_tool_results_use_their_execution_scope() {
    let main = Uuid::new_v4();
    let task = Uuid::new_v4();
    let quick = Uuid::new_v4();
    let aside = Uuid::new_v4();
    assert_eq!(local_result_scope(Some(task), None, false, None, Some(main)), task);
    assert_eq!(local_result_scope(None, Some(quick), false, None, Some(main)), quick);
    assert_eq!(local_result_scope(None, None, true, Some(aside), Some(main)), aside);
    assert_ne!(local_result_scope(None, None, true, None, Some(main)), main);
    assert_eq!(local_result_scope(None, None, false, None, Some(main)), main);
}

#[test]
fn look_guide_lists_every_species_and_the_human_fallback() {
    let guide = look_guide("Appearance.");
    for name in ["octopus", "bunny", "crown", "wizard", "headphones", "cape"] {
        assert!(guide.contains(name), "{name}");
    }
    assert!(guide.contains("person and any other species draw a human"));
    let looks = include_str!("../../../../../frontend/lib/looks.ts");
    for name in LOOK_SPECIES.iter().chain(LOOK_ACCESSORIES) {
        assert!(looks.contains(&format!("\"{name}\"")), "{name} is missing from frontend/lib/looks.ts");
    }
    let options = looks.split("SPECIES_OPTIONS").nth(1).and_then(|rest| rest.split("];").next()).unwrap_or_default();
    assert_eq!(options.matches('"').count() / 2, LOOK_SPECIES.len());
}

#[test]
fn cron_gaps_bound_follow_up_checks() {
    assert_eq!(cron_gap_minutes("* * * * *"), Some(1));
    assert_eq!(cron_gap_minutes("*/10 * * * *"), Some(10));
    assert_eq!(cron_gap_minutes("0,30 * * * *"), Some(30));
    assert_eq!(cron_gap_minutes("0,2,50 * * * *"), Some(2));
    assert_eq!(cron_gap_minutes("0-5 * * * *"), Some(1));
    assert_eq!(cron_gap_minutes("15 * * * *"), None);
}

#[test]
fn slack_scopes_are_noticed() {
    assert!(has_scope(&json!({ "slack_channel": "#ops" })));
    assert!(has_scope(&json!({ "slack_thread": "https://acme.slack.com/archives/C1ABC/p1760800000123456" })));
    assert!(!has_scope(&json!({ "slack_channel": "  ", "event_types": ["slack."] })));
    assert_eq!(channel_link("https://acme.slack.com/archives/C1ABC/p1760800000123456", "C1ABC").as_deref(), Some("https://acme.slack.com/archives/C1ABC"));
}

#[test]
fn get_upload_is_for_quest_sessions_on_the_owners_own_device() {
    assert!(get_upload_reaches(true, false));
    assert!(!get_upload_reaches(true, true));
    assert!(!get_upload_reaches(false, false));
    assert!(!get_upload_reaches(false, true));
}

#[test]
fn read_only_sessions_get_only_lookup_tools() {
    for name in ["list_tasks", "agent_activity", "world_agents", "list_items", "read_channel", "post_to_channel", "read_my_notes", "read_skill"] {
        assert!(tool_allowed(true, name), "{name}");
    }
    for name in ["write_report", "update_report", "get_report", "list_reports", "message_agent", "get_upload"] {
        assert!(tool_allowed(true, name), "{name}");
    }
    for name in ["delete_report", "read_thread", "find_messages", "recent_events", "list_todos", "kit", "create_task", "environment_keys", "grant_environment_key", "add_todo", "slack_post", "update_my_notes", "list_feeds", "cancel_task", "approve_plan"] {
        assert!(!tool_allowed(true, name), "{name}");
        assert!(tool_allowed(false, name), "{name}");
    }
}

#[tokio::test]
async fn post_to_channel_schema_and_handler_agree_across_delivery_modes() {
    let quest = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    for delivery in [Delivery::Full, Delivery::Native, Delivery::Index] {
        let catalog = quest.catalog(Some(delivery));
        let schema = if delivery == Delivery::Index {
            let found = catalog.find("select:post_to_channel");
            assert!(found.contains("\"text\""), "index find_tools must show text: {found}");
            assert!(!found.contains("\"message\""), "index find_tools must not advertise message: {found}");
            quest.listed_tools().into_iter().find(|t| t["name"] == "post_to_channel").unwrap()
        } else {
            catalog.listed().into_iter().find(|t| t["name"] == "post_to_channel").expect("post_to_channel in quest list")
        };
        let props = schema["inputSchema"]["properties"].as_object().unwrap();
        assert!(props.contains_key("channel"));
        assert!(props.contains_key("text"));
        assert!(props.contains_key("thread"));
        assert!(!props.contains_key("message"));
        let required: Vec<&str> = schema["inputSchema"]["required"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(required, vec!["channel", "text"]);
    }
    assert_eq!(post_to_channel_text(&json!({ "channel": "team", "text": "hello" })).unwrap(), "hello");
    assert_eq!(post_to_channel_text(&json!({ "channel": "team", "text": "hello", "thread": "msg:ch7" })).unwrap(), "hello");
    assert_eq!(post_to_channel_text(&json!({ "channel": "team", "message": "fallback" })).unwrap(), "fallback");
    assert!(post_to_channel_text(&json!({ "channel": "team" })).is_err());
}

#[test]
fn approving_a_plan_is_a_setup_change_outside_content_cannot_make() {
    assert!(SETUP_TOOLS.contains(&"approve_plan"));
}

#[test]
fn offer_tools_are_setup_changes_outside_content_cannot_make() {
    assert!(SETUP_TOOLS.contains(&"offer_rule"));
    assert!(SETUP_TOOLS.contains(&"offer_outcome"));
}

#[test]
fn start_task_tool_hands_back_the_action() {
    assert!(tool_allowed(false, "start_task"));
    assert!(!tool_allowed(true, "start_task"));
    assert!(hidden_in_session(true, false, "start_task"));
    let guide = start_task_guide(&json!({ "task_id": "abc", "brief": "do x", "review": true, "type": "other" }));
    let (_, actions) = super::super::prompts::split_actions(&guide);
    assert_eq!(actions.len(), 1, "{guide}");
    let super::super::prompts::Action::StartTask { task_id, brief, review, .. } = &actions[0] else { panic!("{guide}") };
    assert_eq!((task_id.as_str(), brief.as_deref(), *review), ("abc", Some("do x"), Some(true)));
    assert!(guide.starts_with("start_task is an action, not a tool"));
    assert!(start_task_guide(&json!({})).contains("\"task_id\":\"<task id>\""));
}

#[test]
fn start_task_without_a_brief_leaves_brief_out() {
    let guide = start_task_guide(&json!({ "task_id": "abc" }));
    assert!(!guide.contains("brief"), "{guide}");
    assert!(!guide.contains("<approach"), "{guide}");
    let (_, actions) = super::super::prompts::split_actions(&guide);
    assert_eq!(actions.len(), 1, "{guide}");
    let super::super::prompts::Action::StartTask { task_id, brief, .. } = &actions[0] else { panic!("{guide}") };
    assert_eq!((task_id.as_str(), brief.as_deref()), ("abc", None));
}

#[test]
fn quest_diff_uses_the_selected_attempt_and_refuses_ambiguity() -> Result<()> {
    let task = Uuid::new_v4();
    let agent = Uuid::new_v4();
    let session = |attempt: Option<i16>, state: Option<&str>, dir: Option<&str>| -> Result<SessionBrief> {
        Ok(serde_json::from_value(json!({
            "id": Uuid::new_v4(), "agent_id": agent, "role": "task", "backend": "codex", "model": "test", "status": "active",
            "task_id": task, "task_title": "Diff", "title": "Diff", "summary": null, "cost_usd": 0.0, "tokens": 0, "runs": 1,
            "running": false, "created_at": Utc::now(), "updated_at": Utc::now(), "working_dir": dir, "base_branch": "main",
            "plan_state": null, "attempt": attempt, "attempt_state": state
        }))?)
    };
    let lost = session(Some(1), Some("lost"), Some("tasks/lost"))?;
    let winner = session(Some(2), Some("won"), Some("tasks/won"))?;
    assert_eq!(quest_diff_session(&[lost, winner.clone()])?, winner.id);
    assert!(quest_diff_session(&[session(Some(1), Some("running"), Some("tasks/a"))?, session(Some(2), Some("finished"), Some("tasks/b"))?])
        .unwrap_err()
        .to_string()
        .contains("several active attempts"));
    let older = session(None, None, Some("tasks/old"))?;
    let mut newer = session(None, None, Some("tasks/new"))?;
    newer.updated_at = older.updated_at + chrono::Duration::seconds(1);
    assert_eq!(quest_diff_session(&[older, newer.clone()])?, newer.id);
    assert!(quest_diff_session(&[session(None, None, None)?]).unwrap_err().to_string().contains("no coding session"));
    Ok(())
}

#[tokio::test]
async fn the_start_task_tool_says_whether_a_run_would_be_queued() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let pool = db.pool().clone();
    let tag = Uuid::new_v4().simple().to_string();
    let user: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Ana', 'write') RETURNING id")
        .bind(format!("ana-{tag}@test.dev"))
        .fetch_one(&pool)
        .await?;
    let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Pre', 'claude', 'opus', $2) RETURNING id")
        .bind(format!("pre-{tag}"))
        .bind(user)
        .fetch_one(&pool)
        .await?;
    let caller = store.get_agent(agent).await?.expect("agent");
    let server = Server::new(store.clone(), db.clone(), caller);
    let quest = |status: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id) VALUES ($1, 'Pre', $2, $3) RETURNING id")
                .bind(user)
                .bind(status)
                .bind(agent)
                .fetch_one(&pool)
                .await
        }
    };
    let preflight = |id: Uuid| server.start_task_preflight(json!({ "task_id": id.to_string() }));

    let failed = quest("failed").await?;
    let archived: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, status, task_id) VALUES ($1, 'task', 'claude', 'opus', 'c1', 'archived', $2) RETURNING id",
    )
    .bind(agent)
    .bind(failed)
    .fetch_one(&pool)
    .await?;
    let fresh = preflight(failed).await;
    assert!(fresh.contains("<!-- actions") && fresh.contains("a run is queued") && fresh.contains("fresh session"), "{fresh}");

    sqlx::query("UPDATE agent_sessions SET status = 'failed' WHERE id = $1").bind(archived).execute(&pool).await?;
    let resumed = preflight(failed).await;
    assert!(resumed.contains("a run is queued") && resumed.contains("existing session"), "{resumed}");

    sqlx::query("INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, started_at) VALUES ($1, $2, $3, 'followup', 'running', 'go', NOW())")
        .bind(archived)
        .bind(agent)
        .bind(failed)
        .execute(&pool)
        .await?;
    let busy = preflight(failed).await;
    assert!(busy.contains("would be refused and no run would be queued") && busy.contains("already has a followup run running") && !busy.contains("<!-- actions"), "{busy}");

    let cancelled = quest("cancelled").await?;
    let refused = preflight(cancelled).await;
    assert!(refused.contains("no run would be queued") && refused.contains("cancelled"), "{refused}");
    let parent = quest("failed").await?;
    let part = quest("failed").await?;
    sqlx::query("UPDATE agent_tasks SET parent_task_id = $1 WHERE id = $2").bind(parent).bind(part).execute(&pool).await?;
    let split = preflight(parent).await;
    assert!(split.contains("no run would be queued") && split.contains("split into parts") && !split.contains("<!-- actions"), "{split}");
    let done = quest("done").await?;
    let reopened = preflight(done).await;
    assert!(reopened.contains("a run is queued") && reopened.contains("<!-- actions"), "{reopened}");
    let unknown = server.start_task_preflight(json!({ "task_id": "00000000" })).await;
    assert!(unknown.contains("no run would be queued"), "{unknown}");
    Ok(())
}

#[test]
fn a_session_key_may_carry_its_ref_tag() {
    assert_eq!(session_key(" quest:abcd1234 "), "abcd1234");
    assert_eq!(session_key("session:abcd1234"), "abcd1234");
    assert_eq!(session_key("abcd1234"), "abcd1234");
}

#[tokio::test]
async fn an_agent_messages_its_own_quest_by_the_quest_id() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let pool = db.pool().clone();
    let tag = Uuid::new_v4().simple().to_string();
    let mut people = Vec::new();
    for name in ["ana", "bo"] {
        people.push(
            sqlx::query_scalar::<_, Uuid>("INSERT INTO users (email, name, world_role) VALUES ($1, $2, 'write') RETURNING id")
                .bind(format!("{name}-{tag}@test.dev"))
                .bind(name)
                .fetch_one(&pool)
                .await?,
        );
    }
    let (ana, bo) = (people[0], people[1]);
    let mut agents = Vec::new();
    for (name, owner) in [("Own", ana), ("Sibling", ana), ("Stranger", bo)] {
        agents.push(
            sqlx::query_scalar::<_, Uuid>("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, $2, 'claude', 'opus', $3) RETURNING id")
                .bind(format!("{}-{tag}", name.to_lowercase()))
                .bind(name)
                .bind(owner)
                .fetch_one(&pool)
                .await?,
        );
    }
    let (own, sibling, stranger) = (agents[0], agents[1], agents[2]);
    let mut quests = Vec::new();
    for (assignee, owner, session_status) in [(own, ana, "active"), (sibling, ana, "active"), (stranger, bo, "active"), (own, ana, "archived")] {
        let quest: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id) VALUES ($1, 'Fix it', 'in_progress', $2) RETURNING id")
            .bind(owner)
            .bind(assignee)
            .fetch_one(&pool)
            .await?;
        sqlx::query("INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, status, task_id) VALUES ($1, 'task', 'claude', 'opus', 'c1', $2, $3)")
            .bind(assignee)
            .bind(session_status)
            .bind(quest)
            .execute(&pool)
            .await?;
        quests.push(quest);
    }
    let (mine, siblings, strangers, ended) = (quests[0], quests[1], quests[2], quests[3]);
    sqlx::query("UPDATE agent_profiles SET revoked_powers = ARRAY['oversee'] WHERE id = $1").bind(own).execute(&pool).await?;
    let server = Server::new(store.clone(), db.clone(), store.get_agent(own).await?.expect("agent"));
    async fn send(server: &Server, key: String) -> Result<String> {
        let args = json!({ "session": key, "text": "Also cover the empty state." });
        Box::pin(server.call("message_session", &args)).await
    }

    let sent = send(&server, format!("quest:{mine}")).await?;
    assert!(sent.starts_with("Sent."), "{sent}");
    let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_runs WHERE task_id = $1 AND kind = 'followup' AND status = 'queued'")
        .bind(mine)
        .fetch_one(&pool)
        .await?;
    assert_eq!(queued, 1, "the follow-up reaches the quest's own session");
    for other in [siblings, strangers] {
        let refused = send(&server, other.to_string()[..8].to_string()).await.expect_err("another agent's quest needs oversee").to_string();
        assert!(refused.contains("no such session or quest of yours"), "{refused}");
    }
    let resume = send(&server, ended.to_string()).await.expect_err("an ended session is not messaged").to_string();
    assert!(resume.contains("start_task") && resume.contains(&ended.to_string()), "{resume}");

    sqlx::query("UPDATE agent_profiles SET revoked_powers = '{}' WHERE id = $1").bind(own).execute(&pool).await?;
    let overseer = Server::new(store.clone(), db.clone(), store.get_agent(own).await?.expect("agent"));
    let sent = send(&overseer, siblings.to_string()).await?;
    assert!(sent.starts_with("Sent."), "oversee reaches quests of the same person's agents: {sent}");
    let refused = send(&overseer, strangers.to_string()).await.expect_err("never another person's quest").to_string();
    assert!(refused.contains("no such session or quest of yours"), "{refused}");
    Ok(())
}

async fn one_recent_event(server: &Server, event_type: &str) -> Result<String> {
    let arguments = json!({ "types": [event_type], "limit": 1 });
    Box::pin(server.call("recent_events", &arguments)).await
}

#[tokio::test]
async fn recent_events_applies_access_before_its_limit() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let tag = Uuid::new_v4().simple().to_string();
    let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name) VALUES ($1, 'Event scope') RETURNING id")
        .bind(format!("event-{}", &tag[..20]))
        .fetch_one(db.pool())
        .await?;
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Owner', 'write') RETURNING id")
        .bind(format!("owner-{tag}@test.dev"))
        .fetch_one(db.pool())
        .await?;
    let peer_owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Peer', 'write') RETURNING id")
        .bind(format!("peer-{tag}@test.dev"))
        .fetch_one(db.pool())
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'member'), ($1, $3, 'member')")
        .bind(org)
        .bind(owner)
        .bind(peer_owner)
        .execute(db.pool())
        .await?;
    let caller: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, 'Caller', 'claude', 'opus', $2, $3) RETURNING id",
    )
    .bind(format!("caller-{tag}"))
    .bind(owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let peer: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, 'Peer', 'claude', 'opus', $2, $3) RETURNING id",
    )
    .bind(format!("peer-{tag}"))
    .bind(peer_owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let owner_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Owner event', 'in_progress', $2) RETURNING id",
    )
    .bind(owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let assigned_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id, org_id) VALUES ($1, 'Assigned event', 'in_progress', $2, $3) RETURNING id",
    )
    .bind(peer_owner)
    .bind(caller)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let assignee_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, assignee_user_id, title, status, org_id) VALUES ($1, $2, 'Assignee event', 'in_progress', $3) RETURNING id",
    )
    .bind(peer_owner)
    .bind(owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let peer_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Peer event', 'in_progress', $2) RETURNING id",
    )
    .bind(peer_owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload) VALUES
         ('milestones.updated', $1, $4, jsonb_build_object('task_id', $1, 'quiet', true, 'marker', $5::text)),
         ('milestones.updated', $2, $4, jsonb_build_object('task_id', $2, 'quiet', true, 'marker', $6::text)),
         ('milestones.updated', $3, $4, jsonb_build_object('task_id', $3, 'quiet', true, 'marker', $7::text))",
    )
    .bind(owner_task)
    .bind(assigned_task)
    .bind(assignee_task)
    .bind(org)
    .bind(format!("owner-task-{tag}"))
    .bind(format!("assigned-task-{tag}"))
    .bind(format!("assignee-task-{tag}"))
    .execute(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload)
         SELECT 'milestones.updated', $1, $2, jsonb_build_object('task_id', $1, 'quiet', true, 'marker', $3::text, 'n', n)
         FROM generate_series(1, 1001) n",
    )
    .bind(peer_task)
    .bind(org)
    .bind(format!("peer-task-{tag}"))
    .execute(db.pool())
    .await?;
    let other_org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name) VALUES ($1, 'Other event scope') RETURNING id")
        .bind(format!("event-other-{}", &tag[..20]))
        .fetch_one(db.pool())
        .await?;
    let other_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Other organization event', 'in_progress', $2) RETURNING id",
    )
    .bind(owner)
    .bind(other_org)
    .fetch_one(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload)
         VALUES ('milestones.updated', $1, $2, jsonb_build_object('task_id', $1, 'quiet', true, 'marker', $3::text))",
    )
    .bind(other_task)
    .bind(other_org)
    .bind(format!("other-org-{tag}"))
    .execute(db.pool())
    .await?;
    let deleted_peer_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Deleted peer event', 'in_progress', $2) RETURNING id",
    )
    .bind(peer_owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload)
         VALUES ('milestones.updated', $1, $2, jsonb_build_object('task_id', $1, 'quiet', true, 'marker', $3::text))",
    )
    .bind(deleted_peer_task)
    .bind(org)
    .bind(format!("deleted-peer-task-{tag}"))
    .execute(db.pool())
    .await?;
    sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(deleted_peer_task).execute(db.pool()).await?;
    let visible_cancel_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Visible cancellation', 'in_progress', $2) RETURNING id",
    )
    .bind(owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    store.cancel_task(visible_cancel_task, "Owner", Some(&format!("visible-cancel-{tag}"))).await?;
    let hidden_cancel_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Private cancellation', 'in_progress', $2) RETURNING id",
    )
    .bind(peer_owner)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    store.cancel_task(hidden_cancel_task, "Peer", Some(&format!("hidden-cancel-{tag}"))).await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload)
         SELECT 'task.cancelled', $1, $2, jsonb_build_object('title', 'Private cancellation', 'reason', $3::text, 'n', n)
         FROM generate_series(1, 1000) n",
    )
    .bind(hidden_cancel_task)
    .bind(org)
    .bind(format!("hidden-cancel-{tag}"))
    .execute(db.pool())
    .await?;
    sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(hidden_cancel_task).execute(db.pool()).await?;
    let hidden_cancel_links: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE task_id IS NULL), COUNT(*) FILTER (WHERE related_task_id = $1)
         FROM world_events WHERE type = 'task.cancelled' AND payload->>'reason' = $2",
    )
    .bind(hidden_cancel_task)
    .bind(format!("hidden-cancel-{tag}"))
    .fetch_one(db.pool())
    .await?;
    assert_eq!(hidden_cancel_links, (1001, 1001));
    let indirect_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id, org_id) VALUES ($1, 'Indirect private event', 'in_progress', $2, $3) RETURNING id",
    )
    .bind(peer_owner)
    .bind(peer)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let indirect_session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, status, task_id)
         VALUES ($1, 'task', 'claude', 'opus', $2, 'active', $3) RETURNING id",
    )
    .bind(peer)
    .bind(format!("indirect-{tag}"))
    .bind(indirect_task)
    .fetch_one(db.pool())
    .await?;
    let indirect_run: Uuid = sqlx::query_scalar(
        "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, started_at)
         VALUES ($1, $2, $3, 'task', 'running', 'test', NOW()) RETURNING id",
    )
    .bind(indirect_session)
    .bind(peer)
    .bind(indirect_task)
    .fetch_one(db.pool())
    .await?;
    store.emit_progress(peer, indirect_run, "task", &format!("indirect-hidden-{tag}")).await?;
    sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(indirect_task).execute(db.pool()).await?;
    let indirect_link: Option<Uuid> = sqlx::query_scalar(
        "SELECT related_task_id FROM world_events WHERE type = 'agent.progress' AND payload->>'text' = $1",
    )
    .bind(format!("indirect-hidden-{tag}"))
    .fetch_one(db.pool())
    .await?;
    assert_eq!(indirect_link, Some(indirect_task));
    let session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, status, task_id)
         VALUES ($1, 'task', 'claude', 'opus', $2, 'active', $3) RETURNING id",
    )
    .bind(caller)
    .bind(format!("event-{tag}"))
    .bind(owner_task)
    .fetch_one(db.pool())
    .await?;
    let run: Uuid = sqlx::query_scalar(
        "INSERT INTO session_runs (session_id, agent_id, task_id, kind, status, prompt, started_at)
         VALUES ($1, $2, $3, 'task', 'running', 'test', NOW()) RETURNING id",
    )
    .bind(session)
    .bind(caller)
    .bind(owner_task)
    .fetch_one(db.pool())
    .await?;
    store.emit_progress(caller, run, "task", &format!("run-linked-{tag}")).await?;
    store
        .emit(NewEvent::new("run.failed").agent(caller).payload(json!({ "quiet": true, "marker": format!("allowed-{tag}") })), None)
        .await?;
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload)
         SELECT 'run.failed', $1, $2, jsonb_build_object('quiet', true, 'marker', $3::text, 'n', n) FROM generate_series(1, 1001) n",
    )
    .bind(peer)
    .bind(org)
    .bind(format!("hidden-{tag}"))
    .execute(db.pool())
    .await?;
    let agent = store.get_agent(caller).await?.expect("caller");
    let server = Server::new(store, db.clone(), agent);
    let quest_events = server.call("recent_events", &json!({ "types": ["milestones.updated"], "limit": 100 })).await?;
    assert!(quest_events.contains(&format!("owner-task-{tag}")), "{quest_events}");
    assert!(quest_events.contains(&format!("assigned-task-{tag}")), "{quest_events}");
    assert!(quest_events.contains(&format!("assignee-task-{tag}")), "{quest_events}");
    assert!(!quest_events.contains(&format!("peer-task-{tag}")), "{quest_events}");
    assert!(!quest_events.contains(&format!("other-org-{tag}")), "{quest_events}");
    assert!(!quest_events.contains(&format!("deleted-peer-task-{tag}")), "{quest_events}");
    let limited_quest_event = one_recent_event(&server, "milestones.updated").await?;
    assert!(limited_quest_event.contains(&format!("assignee-task-{tag}")), "{limited_quest_event}");
    let default_feed = server.call("recent_events", &json!({ "limit": 100 })).await?;
    assert!(!default_feed.contains(&format!("owner-task-{tag}")), "{default_feed}");
    let run_linked = one_recent_event(&server, "agent.progress").await?;
    assert!(run_linked.contains(&format!("run-linked-{tag}")), "{run_linked}");
    let visible_cancel = one_recent_event(&server, "task.cancelled").await?;
    assert!(visible_cancel.contains(&format!("visible-cancel-{tag}")), "{visible_cancel}");
    assert!(!visible_cancel.contains(&format!("hidden-cancel-{tag}")), "{visible_cancel}");
    let output = one_recent_event(&server, "run.failed").await?;
    assert!(output.contains(&format!("allowed-{tag}")), "{output}");
    assert!(!output.contains(&format!("hidden-{tag}")), "{output}");
    let hidden_channel: Uuid = sqlx::query_scalar(
        "INSERT INTO channels (name, kind, org_id) VALUES ($1, 'dm', $2) RETURNING id",
    )
    .bind(format!("hidden-{tag}"))
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload)
         SELECT 'run.failed', $1, $2, jsonb_build_object('quiet', true, 'channel_id', $3::text, 'n', n) FROM generate_series(1, 1001) n",
    )
    .bind(caller)
    .bind(org)
    .bind(hidden_channel)
    .execute(db.pool())
    .await?;
    let behind_hidden_channels = one_recent_event(&server, "run.failed").await?;
    assert!(behind_hidden_channels.contains(&format!("allowed-{tag}")), "{behind_hidden_channels}");
    sqlx::query(
        "INSERT INTO world_events (type, org_id, payload, quest_scope)
         VALUES ('task.deleted', $1, jsonb_build_object('task_id', gen_random_uuid(), 'marker', $3::text),
                 jsonb_build_object('delivery', jsonb_build_object('audience', jsonb_build_array($2))))",
    )
    .bind(org)
    .bind(owner)
    .bind(format!("private-{tag}"))
    .execute(db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, org_id, payload, quest_scope)
         SELECT 'task.deleted', $1, jsonb_build_object('task_id', gen_random_uuid(), 'marker', $3::text, 'n', n),
                jsonb_build_object('delivery', jsonb_build_object('audience', jsonb_build_array($2)))
         FROM generate_series(1, 1001) n",
    )
    .bind(org)
    .bind(peer_owner)
    .bind(format!("audience-hidden-{tag}"))
    .execute(db.pool())
    .await?;
    let private = one_recent_event(&server, "task.deleted").await?;
    assert!(private.contains(&format!("private-{tag}")), "{private}");
    assert!(!private.contains(&format!("audience-hidden-{tag}")), "{private}");
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload, quest_scope)
         VALUES ('task.changed', $1, $2, jsonb_build_object('task_id', gen_random_uuid(), 'quiet', true, 'marker', $4::text),
                 jsonb_build_object('delivery', jsonb_build_object('audience', jsonb_build_array($3))))",
    )
    .bind(peer)
    .bind(org)
    .bind(owner)
    .bind(format!("routed-change-{tag}"))
    .execute(db.pool())
    .await?;
    let routed_change = one_recent_event(&server, "task.changed").await?;
    assert!(routed_change.contains(&format!("routed-change-{tag}")), "{routed_change}");
    assert!(!routed_change.contains(&peer.to_string()), "{routed_change}");
    sqlx::query(
        "INSERT INTO world_events (type, org_id, payload, quest_scope)
         VALUES ('task.deleted', $1, jsonb_build_object('task_id', gen_random_uuid(), 'marker', $4::text),
                 jsonb_build_object(
                   'delivery', jsonb_build_object('audience', jsonb_build_array($2, $3)),
                   'detail', jsonb_build_object('audience', jsonb_build_array($3))))",
    )
    .bind(org)
    .bind(owner)
    .bind(peer_owner)
    .bind(format!("final-detail-{tag}"))
    .execute(db.pool())
    .await?;
    let routed_only = one_recent_event(&server, "task.deleted").await?;
    assert!(routed_only.contains(&format!("private-{tag}")), "{routed_only}");
    assert!(!routed_only.contains(&format!("final-detail-{tag}")), "{routed_only}");
    let peer_agent = WorldStore::new(db.pool().clone()).get_agent(peer).await?.expect("peer caller");
    let peer_server = Server::new(WorldStore::new(db.pool().clone()), db.clone(), peer_agent);
    let peer_quest_event = one_recent_event(&peer_server, "milestones.updated").await?;
    assert!(peer_quest_event.contains(&format!("peer-task-{tag}")), "{peer_quest_event}");
    assert!(!peer_quest_event.contains(&format!("assignee-task-{tag}")), "{peer_quest_event}");
    let indirect_hidden = one_recent_event(&peer_server, "agent.progress").await?;
    assert!(!indirect_hidden.contains(&format!("indirect-hidden-{tag}")), "{indirect_hidden}");
    let deleted_cancel = one_recent_event(&peer_server, "task.cancelled").await?;
    assert!(!deleted_cancel.contains(&format!("hidden-cancel-{tag}")), "{deleted_cancel}");
    let final_detail = one_recent_event(&peer_server, "task.deleted").await?;
    assert!(final_detail.contains(&format!("final-detail-{tag}")), "{final_detail}");
    sqlx::query(
        "INSERT INTO world_events (type, org_id, payload)
         VALUES ('task.deleted', $1, jsonb_build_object('task_id', gen_random_uuid(), 'title', 'Historical private quest', 'marker', $2::text))",
    )
    .bind(org)
    .bind(format!("historical-subjectless-{tag}"))
    .execute(db.pool())
    .await?;
    let past_subjectless = one_recent_event(&server, "task.deleted").await?;
    assert!(past_subjectless.contains(&format!("private-{tag}")), "{past_subjectless}");
    assert!(!past_subjectless.contains(&format!("historical-subjectless-{tag}")), "{past_subjectless}");
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload, quest_scope)
         VALUES ('task.deleted', $1, $2, jsonb_build_object('task_id', gen_random_uuid(), 'marker', $3::text),
                 jsonb_build_object('subject_agent_id', $1, 'delivery', jsonb_build_object('audience_org', true)))",
    )
    .bind(peer)
    .bind(org)
    .bind(format!("public-assigned-{tag}"))
    .execute(db.pool())
    .await?;
    let assigned = one_recent_event(&server, "task.deleted").await?;
    assert!(assigned.contains(&format!("private-{tag}")), "{assigned}");
    assert!(!assigned.contains(&format!("public-assigned-{tag}")), "{assigned}");
    let peer_private = one_recent_event(&peer_server, "task.deleted").await?;
    assert!(peer_private.contains(&format!("public-assigned-{tag}")), "{peer_private}");
    assert!(!peer_private.contains(&format!("private-{tag}")), "{peer_private}");
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload) VALUES
         ('item.updated', $1, $2, jsonb_build_object('private', 'true', 'marker', $3::text)),
         ('item.updated', $1, $2, jsonb_build_object('private', true, 'marker', $4::text)),
         ('timer.done', $1, $2, jsonb_build_object('owner_user_id', NULL, 'marker', $5::text))",
    )
    .bind(caller)
    .bind(org)
    .bind(format!("ordinary-item-{tag}"))
    .bind(format!("hidden-private-item-{tag}"))
    .bind(format!("ownerless-timer-{tag}"))
    .execute(db.pool())
    .await?;
    let item = one_recent_event(&server, "item.updated").await?;
    assert!(item.contains(&format!("ordinary-item-{tag}")), "{item}");
    assert!(!item.contains(&format!("hidden-private-item-{tag}")), "{item}");
    let timer = one_recent_event(&server, "timer.done").await?;
    assert!(timer.contains(&format!("ownerless-timer-{tag}")), "{timer}");
    let ownerless: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, org_id) VALUES ($1, 'Ownerless', 'claude', 'opus', $2) RETURNING id",
    )
    .bind(format!("ownerless-{tag}"))
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let ownerless_agent = WorldStore::new(db.pool().clone()).get_agent(ownerless).await?.expect("ownerless caller");
    let ownerless_server = Server::new(WorldStore::new(db.pool().clone()), db, ownerless_agent);
    let ownerless_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id, org_id) VALUES ($1, 'Ownerless agent event', 'in_progress', $2, $3) RETURNING id",
    )
    .bind(owner)
    .bind(ownerless)
    .bind(org)
    .fetch_one(ownerless_server.db.pool())
    .await?;
    let unrelated_unassigned_task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, org_id) VALUES ($1, 'Unrelated unassigned event', 'in_progress', $2) RETURNING id",
    )
    .bind(owner)
    .bind(org)
    .fetch_one(ownerless_server.db.pool())
    .await?;
    sqlx::query(
        "INSERT INTO world_events (type, task_id, org_id, payload) VALUES
         ('milestones.updated', $1, $3, jsonb_build_object('task_id', $1, 'quiet', true, 'marker', $4::text)),
         ('milestones.updated', $2, $3, jsonb_build_object('task_id', $2, 'quiet', true, 'marker', $5::text))",
    )
    .bind(ownerless_task)
    .bind(unrelated_unassigned_task)
    .bind(org)
    .bind(format!("ownerless-assigned-{tag}"))
    .bind(format!("ownerless-unassigned-{tag}"))
    .execute(ownerless_server.db.pool())
    .await?;
    let ownerless_quests = ownerless_server
        .call("recent_events", &json!({ "types": ["milestones.updated"], "limit": 100 }))
        .await?;
    assert!(ownerless_quests.contains(&format!("ownerless-assigned-{tag}")), "{ownerless_quests}");
    assert!(!ownerless_quests.contains(&format!("ownerless-unassigned-{tag}")), "{ownerless_quests}");
    let ownerless_cancel = one_recent_event(&ownerless_server, "task.cancelled").await?;
    assert!(!ownerless_cancel.contains(&format!("hidden-cancel-{tag}")), "{ownerless_cancel}");
    let hidden = one_recent_event(&ownerless_server, "task.deleted").await?;
    assert!(hidden.is_empty(), "{hidden}");
    sqlx::query(
        "INSERT INTO world_events (type, agent_id, org_id, payload, quest_scope)
         VALUES ('task.deleted', $1, $2, jsonb_build_object('task_id', gen_random_uuid(), 'marker', $3::text),
                 jsonb_build_object('subject_agent_id', $1, 'delivery', jsonb_build_object('audience', jsonb_build_array())))",
    )
    .bind(ownerless)
    .bind(org)
    .bind(format!("ownerless-own-{tag}"))
    .execute(ownerless_server.db.pool())
    .await?;
    let own = one_recent_event(&ownerless_server, "task.deleted").await?;
    assert!(own.contains(&format!("ownerless-own-{tag}")), "{own}");
    Ok(())
}

#[tokio::test]
async fn an_aside_server_lists_no_start_task() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let caller: WorldAgent = serde_json::from_value(json!({
        "id": Uuid::new_v4(), "slug": "ana", "name": "Ana", "avatar_emoji": "a", "cli": "claude", "model": "sonnet",
        "role": "worker", "look": null, "gear": null, "status": "idle", "visibility": "private", "tags": [],
        "created_at": chrono::Utc::now(), "revoked_powers": [], "is_main": true, "jobs": []
    }))?;
    let names = |server: &Server| server.listed_tools().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let main = Server::new(store.clone(), db.clone(), caller.clone());
    let aside = Server::new(store, db, caller).in_aside(true, None);
    assert!(!names(&main).iter().any(|n| n == "get_upload"));
    assert!(!names(&aside).iter().any(|n| n == "get_upload"));
    assert!(names(&main).iter().any(|n| n == "start_task"));
    assert!(!names(&aside).iter().any(|n| n == "start_task"));
    assert!(names(&aside).iter().any(|n| n == "create_task"));
    Ok(())
}

#[tokio::test]
async fn manage_tabs_catalog_stays_owner_private_and_off_shared_devices() {
    let names = |server: &Server| server.listed_tools().iter().filter_map(|tool| tool["name"].as_str().map(String::from)).collect::<Vec<_>>();
    let main = offline_server(|server| server);
    assert!(names(&main).iter().any(|name| name == "manage_tabs"));
    let quick = offline_server(|server| server.in_quick(Some(Uuid::new_v4())));
    assert!(names(&quick).iter().any(|name| name == "manage_tabs"));
    let quest = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    assert!(!names(&quest).iter().any(|name| name == "manage_tabs"));
    let shared = offline_server(|server| server.on_shared_device());
    assert!(!names(&shared).iter().any(|name| name == "manage_tabs"));
    let ownerless = offline_server(|server| {
        let caller = WorldAgent { owner_user_id: None, ..server.caller };
        Server::new(server.store, server.db, caller)
    });
    assert!(!names(&ownerless).iter().any(|name| name == "manage_tabs"));
}

#[tokio::test]
async fn wait_for_condition_catalog_stays_quest_scoped_and_off_shared_devices() {
    let names = |server: &Server| server.listed_tools().iter().filter_map(|tool| tool["name"].as_str().map(String::from)).collect::<Vec<_>>();
    let quest = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    assert!(names(&quest).iter().any(|name| name == "wait_for_condition"));
    let shared = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only().on_shared_device());
    assert!(!names(&shared).iter().any(|name| name == "wait_for_condition"));
    let main = offline_server(|server| server);
    assert!(!names(&main).iter().any(|name| name == "wait_for_condition"));
    let ownerless = offline_server(|server| {
        let caller = WorldAgent { owner_user_id: None, ..server.caller };
        Server::new(server.store, server.db, caller).in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only()
    });
    assert!(!names(&ownerless).iter().any(|name| name == "wait_for_condition"));
    let bad = quest.wait_for_condition(&json!({ "reason": "drain", "match": { "type": "non_empty" } })).await;
    assert!(bad.is_err());
    let both = quest
        .wait_for_condition(&json!({
            "reason": "drain",
            "check_command": "echo ok",
            "check_http": { "url": "https://example.com" },
            "match": { "type": "non_empty" }
        }))
        .await;
    assert!(both.is_err());
}

#[tokio::test]
async fn a_coder_without_powers_still_gets_approve_plan() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let revoked: Vec<&str> = powers::ALL.iter().map(|(name, _)| *name).collect();
    let caller: WorldAgent = serde_json::from_value(json!({
        "id": Uuid::new_v4(), "slug": "coder", "name": "Coder", "avatar_emoji": "a", "cli": "claude", "model": "sonnet",
        "role": "worker", "look": null, "gear": null, "status": "idle", "visibility": "private", "tags": [],
        "created_at": chrono::Utc::now(), "revoked_powers": revoked, "is_main": false, "jobs": [], "owner_user_id": Uuid::new_v4()
    }))?;
    let names = |server: &Server| server.listed_tools().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let server = Server::new(store.clone(), db.clone(), caller.clone());
    assert!(!server.can(powers::MANAGE_QUESTS));
    assert!(names(&server).iter().any(|n| n == "approve_plan"));
    assert!(!names(&server).iter().any(|n| n == "cancel_task"));
    let quick = Server::new(store.clone(), db.clone(), caller.clone()).in_quick(Some(Uuid::new_v4()));
    assert!(names(&quick).iter().any(|n| n == "approve_plan"));
    let ownerless = Server::new(store, db, WorldAgent { owner_user_id: None, ..caller });
    assert!(!names(&ownerless).iter().any(|n| n == "approve_plan"));
    Ok(())
}

#[tokio::test]
async fn share_link_points_at_one_canvas_item() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Linker') RETURNING id")
        .bind(format!("{tag}@links.test"))
        .fetch_one(db.pool())
        .await?;
    let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Lin', 'claude', 'opus', $2) RETURNING id")
        .bind(format!("lin-{}", &tag[..8]))
        .bind(owner)
        .fetch_one(db.pool())
        .await?;
    let caller = store.get_agent(agent).await?.expect("agent");
    let org = caller.org_id.expect("org");
    let task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id, org_id) VALUES ($1, 'Link changes', 'in_progress', $2, $3) RETURNING id",
    )
    .bind(owner)
    .bind(agent)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let server = Server::new(store.clone(), db.clone(), caller);
    let missing_workspace = server.share_link("workspace", &format!("quest:{task}")).await.unwrap_err();
    assert!(missing_workspace.to_string().contains("does not have a workspace yet"), "{missing_workspace}");
    let canvas = loka_shared::canvas::Canvas::from_raw(&json!({ "items": [{ "id": "n", "kind": "note", "text": "Gate" }] }), "agent")?;
    let new = loka_shared::reports::NewReport {
        owner_user_id: owner,
        by: loka_shared::reports::ReportActor::Agent(agent),
        title: "Gate plan".into(),
        body: String::new(),
        folder: None,
        tags: vec![],
        visibility: None,
        pinned: false,
        task_id: Some(task),
    };
    let (report, _) = store.create_workspace(new, canvas, org).await?;
    let url = server.share_link("report", &format!("report:{}#n", report.id)).await?;
    assert!(url.contains(&format!("/app?report={}&item=n", report.id)), "{url}");
    let whole = server.share_link("report", &format!("report:{}", report.id)).await?;
    assert!(whole.contains(&format!("/app?report={}", report.id)) && !whole.contains("item="), "{whole}");
    let missing = server.share_link("report", &format!("report:{}#zz", report.id)).await.unwrap_err();
    assert!(missing.to_string().contains("has no item zz"), "{missing}");
    let workspace = server.share_link("workspace", &format!("quest:{task}")).await?;
    assert!(workspace.contains(&format!("/app?report={}&workspace=1", report.id)), "{workspace}");

    let loser: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, status, task_id, working_dir, attempt, attempt_state)
         VALUES ($1, 'task', 'codex', 'test', 'archived', $2, 'tasks/lost', 1, 'lost') RETURNING id",
    )
    .bind(agent)
    .bind(task)
    .fetch_one(db.pool())
    .await?;
    let winner: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, status, task_id, working_dir, attempt, attempt_state)
         VALUES ($1, 'task', 'codex', 'test', 'active', $2, 'tasks/won', 2, 'won') RETURNING id",
    )
    .bind(agent)
    .bind(task)
    .fetch_one(db.pool())
    .await?;
    let diff = server.share_link("quest-diff", &format!("quest:{task}")).await?;
    assert!(diff.contains(&format!("/app?workbench={winner}&diff={winner}")), "{diff}");

    sqlx::query("DELETE FROM world_events WHERE agent_id = $1 OR payload->>'owner_user_id' = $2").bind(agent).bind(owner.to_string()).execute(db.pool()).await?;
    sqlx::query("DELETE FROM world_reports WHERE owner_user_id = $1").bind(owner).execute(db.pool()).await?;
    sqlx::query("DELETE FROM agent_sessions WHERE id = ANY($1)").bind(vec![loser, winner]).execute(db.pool()).await?;
    sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(task).execute(db.pool()).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(db.pool()).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(db.pool()).await?;
    Ok(())
}

#[test]
fn asides_do_not_get_start_task() {
    assert!(hidden_in_session(false, true, "start_task"));
    assert!(!hidden_in_session(false, false, "start_task"));
    assert!(!hidden_in_session(false, true, "create_task"));
    assert!(!hidden_in_session(false, true, "update_my_notes"));
}

#[test]
fn quest_posts_skip_the_open_mention_thread() {
    assert!(!follows_open_thread(true));
    assert!(follows_open_thread(false));
}

#[test]
fn scopes_agent_reads_and_mutations_to_owner() {
    let owner = Some(Uuid::new_v4());
    let other = Some(Uuid::new_v4());

    assert!(agent_visible_to(owner, owner, "private"));
    assert!(!agent_visible_to(owner, other, "private"));
    assert!(agent_visible_to(owner, other, "public"));
    assert!(agent_manageable_by(owner, owner));
    assert!(!agent_manageable_by(owner, other));
}

#[test]
fn budget_lines_show_spend_against_the_limit() {
    assert_eq!(budget_line("Ada", 0.5, None, 1200, None), "- Ada: $0.50 and 1k tokens today, no daily budget");
    assert_eq!(budget_line("Ada", 0.5, Some(2.0), 0, None), "- Ada: $0.50 of $2.00 and 0 tokens today");
    assert!(budget_line("Ada", 2.0, Some(2.0), 0, None).contains("budget reached"));
    assert!(budget_line("Ada", 0.1, Some(2.0), 3_000_000, Some(2_000_000)).contains("budget reached"));
    assert_eq!(budget_line("Ada", 0.0, None, 500_000, Some(2_000_000)), "- Ada: $0.00 and 500k of 2.0M tokens today");
}

#[test]
fn control_tools_are_never_read_only() {
    for name in ["run_history", "run_log", "stop_run", "retry_run", "start_folder_session", "uninstall", "owner_prefs", "notifications", "check_provider"] {
        assert!(!tool_allowed(true, name), "{name}");
    }
}

#[tokio::test]
async fn my_quest_on_resumed_quest_only_ticks_requested_milestone() -> Result<()> {
    let Some(url) = loka_shared::test_db::url().await? else {
        return Ok(());
    };
    let db = Database::connect(&url).await?;
    let store = WorldStore::new(db.pool().clone());
    let milestones = loka_shared::milestones::MilestoneStore::new(db.pool().clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Owner') RETURNING id")
        .bind(format!("myq-{tag}@example.test"))
        .fetch_one(db.pool())
        .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Astra', 'claude', 'sonnet', $2) RETURNING id",
    )
    .bind(format!("astra-{}", &tag[..8]))
    .bind(owner)
    .fetch_one(db.pool())
    .await?;
    let caller = store.get_agent(agent).await?.expect("agent");
    let org = caller.org_id.expect("org");
    let task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id, org_id)
         VALUES ($1, 'Resumed checklist', 'in_progress', $2, $3) RETURNING id",
    )
    .bind(owner)
    .bind(agent)
    .bind(org)
    .fetch_one(db.pool())
    .await?;
    let session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, task_id, status)
         VALUES ($1, 'task', 'claude', 'sonnet', $2, 'active') RETURNING id",
    )
    .bind(agent)
    .bind(task)
    .fetch_one(db.pool())
    .await?;
    let items: Vec<loka_shared::milestones::NewMilestone> = (1..=5)
        .map(|n| loka_shared::milestones::NewMilestone { title: format!("Phase {n}"), kind: "work".into() })
        .collect();
    milestones.add(task, &items).await?;

    let server = Server::new(store.clone(), db.clone(), caller).in_quest(Some(task), Some(session));
    let first = server.my_quest(&json!({ "done": ["1"] })).await?;
    assert!(first.contains("1. Phase 1 [done]") && first.contains("2. Phase 2 [pending]") && first.contains("5. Phase 5 [pending]"), "{first}");

    let settled = store.reconcile_task_completion(task, Some("Phase 1 done"), &[1], &[], None, None, false).await?;
    assert_eq!(settled, Some(("done", false)));

    sqlx::query("UPDATE agent_sessions SET status = 'completed' WHERE id = $1").bind(session).execute(db.pool()).await?;
    store.resume_task_session(agent, task, "Owner", Some("Do phase 2")).await?;

    let second = server.my_quest(&json!({ "done": ["2"] })).await?;
    assert!(
        second.contains("1. Phase 1 [done]")
            && second.contains("2. Phase 2 [done]")
            && second.contains("3. Phase 3 [pending]")
            && second.contains("4. Phase 4 [pending]")
            && second.contains("5. Phase 5 [pending]"),
        "{second}"
    );
    Ok(())
}
