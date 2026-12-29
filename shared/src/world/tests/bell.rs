use super::*;

#[tokio::test]
async fn bell_holds_what_needs_you_and_clears_itself() -> Result<()> {
    let Some(db) = crate::test_db::connect_isolated_db_with_max(super::tests::test_connections()).await? else {
        return Ok(());
    };
    let pool = db.pool().clone();
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let user: Uuid = sqlx::query_scalar("INSERT INTO users (email, world_role) VALUES ($1, 'write') RETURNING id")
        .bind(format!("bell-{tag}@test.dev"))
        .fetch_one(&pool)
        .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Bell', 'claude', 'haiku', $2) RETURNING id",
    )
    .bind(format!("bell-{tag}"))
    .bind(user)
    .fetch_one(&pool)
    .await?;
    let org: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM agent_profiles WHERE id = $1").bind(agent).fetch_one(&pool).await?;
    let ask = Uuid::new_v4();
    store
        .emit(NewEvent::new("attention.requested").agent(agent).payload(serde_json::json!({ "text": "pick", "message_id": ask })), None)
        .await?;
    store
        .emit(
            NewEvent::new("message.created").agent(agent).payload(serde_json::json!({ "author_kind": "agent", "body": "done" })),
            None,
        )
        .await?;
    store
        .emit(
            NewEvent::new("message.created").agent(agent).payload(serde_json::json!({ "author_kind": "agent", "body": "quiet", "quiet": true })),
            None,
        )
        .await?;
    store
        .emit(NewEvent::new("task.finished").agent(agent).payload(serde_json::json!({ "status": "done" })), None)
        .await?;
    store
        .emit(NewEvent::new("task.finished").agent(agent).payload(serde_json::json!({ "status": "failed", "error": "boom" })), None)
        .await?;
    let bell = store.notifications(user, org, 60, false).await?;
    let mut kinds: Vec<&str> = bell.items.iter().map(|i| i.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, vec!["ask", "message", "quest"]);
    assert_eq!(bell.unread, 3);
    assert_eq!(bell.by_agent.get(&agent), Some(&2));
    assert_eq!(bell.events.len(), 3);

    store.mark_agent_thread_seen(user, agent).await?;
    let bell = store.notifications(user, org, 60, false).await?;
    assert_eq!(bell.items.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(), vec!["ask"]);
    sqlx::query("INSERT INTO agent_messages (agent_id, author_kind, author_user_id, body, meta) VALUES ($1, 'user', $2, 'A', $3)")
        .bind(agent)
        .bind(user)
        .bind(serde_json::json!({ "answers": ask }))
        .execute(&pool)
        .await?;
    assert_eq!(store.notifications(user, org, 60, false).await?.unread, 0);
    assert_eq!(store.notifications(user, org, 60, true).await?.items.len(), 3);

    let channel = store.create_channel(org, &format!("bell-{tag}"), None, user).await?;
    store
        .emit(
            NewEvent::new("channel.message").payload(serde_json::json!({
                "channel_id": channel.id, "message_id": 7, "mentions_users": [user], "author": "Sam", "body": "hey"
            })),
            None,
        )
        .await?;
    assert_eq!(store.notifications(user, org, 60, false).await?.items[0].kind, "mention");
    store.mark_channel_read(user, channel.id, 6).await?;
    assert_eq!(store.notifications(user, org, 60, false).await?.unread, 1);
    store.mark_channel_read(user, channel.id, 7).await?;
    assert_eq!(store.notifications(user, org, 60, false).await?.unread, 0);
    sqlx::query("DELETE FROM channels WHERE id = $1").bind(channel.id).execute(&pool).await?;

    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(user).execute(&pool).await?;
    Ok(())
}

async fn expect_notify(listener: &mut sqlx::postgres::PgListener, channel: &str, payload: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        anyhow::ensure!(!left.is_zero(), "timed out waiting for {channel}:{payload}");
        let msg = tokio::time::timeout(left, listener.recv())
            .await
            .map_err(|_| anyhow::anyhow!("timed out waiting for {channel}:{payload}"))??;
        if msg.channel() == channel && msg.payload() == payload {
            return Ok(());
        }
    }
}

async fn expect_no_notify(listener: &mut sqlx::postgres::PgListener, channel: &str, payload: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        match tokio::time::timeout(left, listener.recv()).await {
            Err(_) => return Ok(()),
            Ok(Ok(msg)) if msg.channel() == channel && msg.payload() == payload => {
                anyhow::bail!("unexpected notification on {channel}:{payload}");
            }
            Ok(Ok(_)) => continue,
            Ok(Err(e)) => return Err(e.into()),
        }
    }
}

#[tokio::test]
async fn pg_notify_wakes_on_inbox_insert_requeue_resume_and_report_subscriptions() -> Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let _db = super::tests::steer_db().read().await;
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(4).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Notify') RETURNING id")
        .bind(format!("notify-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
    let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Notify Org', $2) RETURNING id")
        .bind(format!("n-{}", &tag[..12]))
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await?;
    let runner: Uuid = sqlx::query_scalar(
        "INSERT INTO world_runners (owner_user_id, name, token_hash, status) VALUES ($1, $2, $3, 'online') RETURNING id",
    )
    .bind(owner)
    .bind(format!("runner-{tag}"))
    .bind(tag.as_bytes())
    .fetch_one(&pool)
    .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, runner_id)
         VALUES ($1, 'Notify', 'claude', 'sonnet', $2, $3, $4) RETURNING id",
    )
    .bind(format!("notify-{tag}"))
    .bind(owner)
    .bind(org)
    .bind(runner)
    .fetch_one(&pool)
    .await?;
    let subscriber: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id)
         VALUES ($1, 'Reader', 'claude', 'sonnet', $2, $3) RETURNING id",
    )
    .bind(format!("reader-{tag}"))
    .bind(owner)
    .bind(org)
    .fetch_one(&pool)
    .await?;
    store.subscribe(subscriber, &["report.created"]).await?;

    let mut listener = sqlx::postgres::PgListener::connect(&url).await?;
    listener.listen_all([CHANNEL_INBOX, CHANNEL_RUNS, crate::runners::CHANNEL_RUNNER_JOBS]).await?;

    let inbox_id: i64 = sqlx::query_scalar(
        "INSERT INTO agent_inbox (agent_id, kind, payload) VALUES ($1, 'message', '{}'::jsonb) RETURNING id",
    )
    .bind(agent)
    .fetch_one(&pool)
    .await?;
    expect_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    sqlx::query("UPDATE agent_inbox SET status = 'processing', attempts = 1 WHERE id = $1")
        .bind(inbox_id)
        .execute(&pool)
        .await?;
    expect_no_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    store.repend_inbox(&[inbox_id]).await?;
    expect_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    sqlx::query("UPDATE agent_inbox SET status = 'processing', attempts = 1, retry_at = NULL WHERE id = $1")
        .bind(inbox_id)
        .execute(&pool)
        .await?;
    store.requeue_inbox(&[inbox_id], "transient failure").await?;
    expect_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    sqlx::query("UPDATE agent_inbox SET status = 'pending', retry_at = 'infinity' WHERE id = $1")
        .bind(inbox_id)
        .execute(&pool)
        .await?;
    expect_no_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    sqlx::query("UPDATE agent_inbox SET retry_at = NULL WHERE id = $1")
        .bind(inbox_id)
        .execute(&pool)
        .await?;
    expect_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;

    assert!(store.set_paused(agent, Some("break")).await?);
    assert!(store.set_paused(agent, None).await?);
    expect_notify(&mut listener, CHANNEL_INBOX, &agent.to_string()).await?;
    expect_notify(&mut listener, CHANNEL_RUNS, &agent.to_string()).await?;
    expect_notify(&mut listener, crate::runners::CHANNEL_RUNNER_JOBS, &runner.to_string()).await?;

    let report = store
        .create_report(crate::reports::NewReport {
            owner_user_id: owner,
            by: crate::reports::ReportActor::Agent(agent),
            title: format!("Wake Report {tag}"),
            body: "Testing report subscription wake delivery.".into(),
            folder: None,
            tags: Vec::new(),
            visibility: None,
            pinned: false,
            task_id: None,
        })
        .await?;
    expect_notify(&mut listener, CHANNEL_INBOX, &subscriber.to_string()).await?;
    let delivered: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM agent_inbox WHERE agent_id = $1 AND kind = 'report.created' AND payload->>'report_id' = $2",
    )
    .bind(subscriber)
    .bind(report.id.to_string())
    .fetch_one(&pool)
    .await?;
    assert_eq!(delivered, 1);

    sqlx::query("DELETE FROM world_reports WHERE id = $1").bind(report.id).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = ANY($1)").bind(vec![agent, subscriber]).execute(&pool).await?;
    sqlx::query("DELETE FROM world_runners WHERE id = $1").bind(runner).execute(&pool).await?;
    sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn sweep_stale_fails_crashed_local_turns_and_preserves_heartbeated_ones() -> Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let _db = super::tests::steer_db().write().await;
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(4).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Sweep') RETURNING id")
        .bind(format!("sweep-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Sweep', 'claude', 'sonnet', $2) RETURNING id",
    )
    .bind(format!("sweep-{tag}"))
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    let session = store
        .create_session(NewSession {
            agent_id: agent,
            role: "main",
            parent_session_id: None,
            task_id: None,
            backend: "claude",
            model: "sonnet",
            working_dir: None,
            usage_baseline: serde_json::json!({}),
        })
        .await?;

    let fresh = store
        .create_run(NewRun {
            session_id: session.id,
            agent_id: agent,
            task_id: None,
            kind: "turn",
            status: "running",
            fork_from: None,
            prompt: "fresh turn",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    let fresh_hb: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT heartbeat_at FROM session_runs WHERE id = $1")
        .bind(fresh.id)
        .fetch_one(&pool)
        .await?;
    assert!(fresh_hb.is_some(), "running local turn must initialize heartbeat_at");

    let stale = store
        .create_run(NewRun {
            session_id: session.id,
            agent_id: agent,
            task_id: None,
            kind: "turn",
            status: "running",
            fork_from: None,
            prompt: "crashed turn",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    sqlx::query("UPDATE session_runs SET heartbeat_at = NOW() - INTERVAL '10 minutes' WHERE id = $1")
        .bind(stale.id)
        .execute(&pool)
        .await?;

    let legacy_null_hb = store
        .create_run(NewRun {
            session_id: session.id,
            agent_id: agent,
            task_id: None,
            kind: "turn",
            status: "running",
            fork_from: None,
            prompt: "legacy null heartbeat turn",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    sqlx::query("UPDATE session_runs SET heartbeat_at = NULL, started_at = NOW() - INTERVAL '10 minutes' WHERE id = $1")
        .bind(legacy_null_hb.id)
        .execute(&pool)
        .await?;

    let lost = store.sweep_stale(600, 300).await?;
    let lost_ids: Vec<Uuid> = lost.iter().map(|r| r.id).collect();
    assert!(lost_ids.contains(&stale.id));
    assert!(lost_ids.contains(&legacy_null_hb.id));
    assert!(!lost_ids.contains(&fresh.id));

    let fresh_status: String = sqlx::query_scalar("SELECT status FROM session_runs WHERE id = $1")
        .bind(fresh.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(fresh_status, "running");

    let stale_before: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT heartbeat_at FROM session_runs WHERE id = $1")
        .bind(stale.id)
        .fetch_one(&pool)
        .await?;
    store.heartbeat_run(stale.id).await?;
    let stale_after: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT heartbeat_at FROM session_runs WHERE id = $1")
        .bind(stale.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(stale_before, stale_after, "failed run must never renew heartbeat_at");

    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn unified_run_queue_steering_step_stop_wakeup_and_hygiene() -> Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let _db = super::tests::steer_db().write().await;
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(4).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'QueueOwner') RETURNING id")
        .bind(format!("queue-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id)
         VALUES ($1, 'QueueAgent', 'claude', 'sonnet', $2) RETURNING id",
    )
    .bind(format!("queue-{tag}"))
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    let task: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, title, description, status, assigned_agent_id)
         VALUES ($1, 'Initial title', 'Initial desc', 'in_progress', $2) RETURNING id",
    )
    .bind(owner)
    .bind(agent)
    .fetch_one(&pool)
    .await?;
    let session = store
        .create_session(NewSession {
            agent_id: agent,
            role: "task",
            backend: "claude",
            model: "sonnet",
            parent_session_id: None,
            task_id: Some(task),
            working_dir: Some(&format!("tasks/{task}/repo")),
            usage_baseline: json!({}),
        })
        .await?;
    let queued_task = store
        .create_run(NewRun {
            session_id: session.id,
            agent_id: agent,
            task_id: Some(task),
            kind: "task",
            status: "queued",
            fork_from: None,
            prompt: "[task session]\n\nTask: Initial title\nInitial desc\n\nQuest folder: tasks/x/repo",
            timeout_secs: 600,
            request: Some(crate::run_request::RunRequest::task(Some("Initial desc"), None)),
        })
        .await?;

    let steered_queued = store.start_followup(&session, "Please also add logs.", "Ana", false).await?;
    assert_eq!(steered_queued.id, queued_task.id, "steering a queued task run updates it in place");
    assert!(steered_queued.prompt.contains("Please also add logs."));
    let queued_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_runs WHERE session_id = $1 AND status = 'queued'")
        .bind(session.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(queued_count, 1, "no duplicate queued followup is inserted");

    let refreshed = store.sync_queued_task_prompts(task, "Updated title", Some("Updated desc")).await?;
    assert_eq!(refreshed, 1);
    let refreshed_prompt: String = sqlx::query_scalar("SELECT prompt FROM session_runs WHERE id = $1")
        .bind(queued_task.id)
        .fetch_one(&pool)
        .await?;
    assert!(refreshed_prompt.contains("Task: Updated title\nUpdated desc\n\nQuest folder:"));
    assert!(refreshed_prompt.contains("Please also add logs."));

    sqlx::query("UPDATE agent_sessions SET cli_session_id = 'cli-live' WHERE id = $1").bind(session.id).execute(&pool).await?;
    sqlx::query("UPDATE session_runs SET status = 'running', started_at = NOW(), heartbeat_at = NOW() WHERE id = $1")
        .bind(queued_task.id)
        .execute(&pool)
        .await?;

    let s1 = store.start_followup(&session, "First steer.", "Ana", false).await?;
    let s2 = store.start_followup(&session, "Second steer.", "Ana", true).await?;
    assert_eq!(s1.id, s2.id, "unfetched live steers coalesce into one queued followup");
    assert!(s2.prompt.contains("First steer.") && s2.prompt.contains("Second steer."));
    let interrupt: bool = sqlx::query_scalar("SELECT interrupt FROM session_runs WHERE id = $1").bind(s1.id).fetch_one(&pool).await?;
    assert!(interrupt, "coalesced steer keeps interrupt = true");

    let step_stop = store
        .request_step_stop(queued_task.id, "Ana", "Ana stopped the step you were running. Do not run it again the same way; carry on.")
        .await?;
    assert_eq!(step_stop.id, s1.id, "step stop upgrades existing pending steer without queueing a duplicate");

    let fetched = store.pending_steers(session.id).await?;
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].id, s1.id);
    assert!(fetched[0].interrupt);
    let s3 = store.start_followup(&session, "After fetch.", "Ana", false).await?;
    assert_ne!(s3.id, s1.id, "a steer already handed out via pending_steers is not mutated in place");

    assert!(store.has_claimable_followup(session.id, queued_task.id).await?);
    assert!(store.withdraw_queued(s1.id, "Ana").await?);
    assert!(store.withdraw_queued(s3.id, "Ana").await?);

    let bare_stop = store
        .request_step_stop(queued_task.id, "Ana", "Ana stopped the step you were running. Do not run it again the same way; carry on.")
        .await?;
    let bare_stop_2 = store
        .request_step_stop(queued_task.id, "Ana", "Ana stopped the step you were running. Do not run it again the same way; carry on.")
        .await?;
    assert_eq!(bare_stop.id, bare_stop_2.id, "repeated step stop is idempotent");
    assert!(is_step_stop_prompt(&bare_stop.prompt));
    assert_eq!(store.cancel_stale_step_stops(session.id).await?, 1);

    sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1")
        .bind(queued_task.id)
        .execute(&pool)
        .await?;
    let manual_review_session = store
        .create_session(NewSession {
            agent_id: agent,
            role: "review",
            backend: "claude",
            model: "sonnet",
            parent_session_id: Some(session.id),
            task_id: Some(task),
            working_dir: Some(&format!("tasks/{task}/repo")),
            usage_baseline: json!({}),
        })
        .await?;
    sqlx::query("UPDATE agent_sessions SET asked_by = '{\"manual\": true}'::jsonb WHERE id = $1")
        .bind(manual_review_session.id)
        .execute(&pool)
        .await?;
    let review_run = store
        .create_run(NewRun {
            session_id: manual_review_session.id,
            agent_id: agent,
            task_id: Some(task),
            kind: "review",
            status: "queued",
            fork_from: None,
            prompt: "Review the work.",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    let steered_review = store
        .start_followup(&manual_review_session, "Check edge cases.", "Ana", false)
        .await?;
    assert_eq!(steered_review.id, review_run.id, "steering a queued manual review updates it in place");

    store
        .edit_quest(task, &QuestEdit { status: Some("todo".into()), assignee: None }, owner, "Ana")
        .await?;
    let review_status: String = sqlx::query_scalar("SELECT status FROM session_runs WHERE id = $1")
        .bind(review_run.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(review_status, "cancelled", "moving quest to todo cancels queued review");

    let auto_review_session = store
        .create_session(NewSession {
            agent_id: agent,
            role: "review",
            backend: "claude",
            model: "sonnet",
            parent_session_id: Some(session.id),
            task_id: Some(task),
            working_dir: Some(&format!("tasks/{task}/repo")),
            usage_baseline: json!({}),
        })
        .await?;
    let held_review = store
        .create_run(NewRun {
            session_id: auto_review_session.id,
            agent_id: agent,
            task_id: Some(task),
            kind: "review",
            status: "queued",
            fork_from: None,
            prompt: "Late automatic review on held quest.",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    sqlx::query("UPDATE session_runs SET created_at = '2000-01-01T00:00:00Z' WHERE id = $1")
        .bind(held_review.id)
        .execute(&pool)
        .await?;
    let claimed_held = store.claim_queued_run("test-worker").await?;
    assert!(
        claimed_held.as_ref().is_none_or(|r| r.id != held_review.id),
        "automatic queued reviews never start on a todo quest"
    );

    let manual_review = store
        .create_run(NewRun {
            session_id: manual_review_session.id,
            agent_id: agent,
            task_id: Some(task),
            kind: "review",
            status: "queued",
            fork_from: None,
            prompt: "Manual review on todo quest.",
            timeout_secs: 600,
            request: None,
        })
        .await?;
    sqlx::query("UPDATE session_runs SET created_at = '2000-01-01T00:00:01Z' WHERE id = $1")
        .bind(manual_review.id)
        .execute(&pool)
        .await?;
    let claimed_manual = store.claim_queued_run("test-worker").await?;
    assert_eq!(
        claimed_manual.as_ref().map(|r| r.id),
        Some(manual_review.id),
        "manual request_review on a todo quest remains claimable"
    );
    sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1")
        .bind(manual_review.id)
        .execute(&pool)
        .await?;

    assert!(store.set_session_status(auto_review_session.id, "archived", None).await?);
    let archived_review_status: String = sqlx::query_scalar("SELECT status FROM session_runs WHERE id = $1")
        .bind(held_review.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(archived_review_status, "cancelled", "archiving a session cancels its queued runs");

    sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(task).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}
#[tokio::test]
async fn person_task_handoff_bell_and_search() -> Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect_with(options).await?;
    let store = WorldStore::new(pool.clone());
    let db = crate::db::Database::from_pool(pool.clone());

    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let charlie = Uuid::new_v4();
    let outsider = Uuid::new_v4();
    for (uid, name, email) in [
        (alice, "Alice Tester", format!("alice-{}@example.com", alice)),
        (bob, "Bob Tester", format!("bob-{}@example.com", bob)),
        (charlie, "Charlie Tester", format!("charlie-{}@example.com", charlie)),
        (outsider, "Outsider Tester", format!("outsider-{}@example.com", outsider)),
    ] {
        sqlx::query("INSERT INTO users (id, name, email, world_role) VALUES ($1, $2, $3, 'write')")
            .bind(uid)
            .bind(name)
            .bind(email)
            .execute(&pool)
            .await?;
    }
    let org = Uuid::new_v4();
    sqlx::query("INSERT INTO orgs (id, name, slug) VALUES ($1, 'Wave2 Org', $2)")
        .bind(org)
        .bind(format!("wave2-{}", &org.to_string()[..8]))
        .execute(&pool)
        .await?;
    for (uid, role) in [(alice, "admin"), (bob, "member"), (charlie, "member")] {
        sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(org)
            .bind(uid)
            .bind(role)
            .execute(&pool)
            .await?;
    }
    assert!(store.is_org_member(org, bob).await?);
    assert!(!store.is_org_member(org, outsider).await?);

    let agent = Uuid::new_v4();
    sqlx::query("INSERT INTO agent_profiles (id, name, slug, cli, model, owner_user_id, org_id, visibility) VALUES ($1, 'Helper', $2, 'claude', 'sonnet', $3, $4, 'private')")
        .bind(agent)
        .bind(format!("helper-{}", &agent.to_string()[..8]))
        .bind(alice)
        .bind(org)
        .execute(&pool)
        .await?;

    let t1 = db
        .create_task_full(
            alice,
            "Review deployment checklist",
            Some("Verify staging health"),
            None,
            "medium",
            None,
            None,
            Some(bob),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("doc"),
            None,
            None,
            None,
        )
        .await?;
    sqlx::query("UPDATE agent_tasks SET org_id = $2 WHERE id = $1").bind(t1.id).bind(org).execute(&pool).await?;
    store.set_task_handoff_note(t1.id, Some("Staging zebra-token-42 is green")).await?;
    store
        .notify_person_task_assigned(t1.id, &t1.title, bob, Some(alice), None, "Alice Tester", "user", Some("Staging zebra-token-42 is green"))
        .await?;

    let bob_bells: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM world_notifications n JOIN world_events e ON e.seq = n.event_seq WHERE n.user_id = $1 AND n.kind = 'quest' AND e.task_id = $2 AND e.type = 'task.assigned'",
    )
    .bind(bob)
    .bind(t1.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(bob_bells, 1, "assigning a task to Bob rings Bob's bell");

    store
        .notify_person_task_assigned(t1.id, &t1.title, alice, Some(alice), Some(agent), "Helper", "agent", Some("Needs your approval"))
        .await?;
    let alice_agent_bells: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM world_notifications n JOIN world_events e ON e.seq = n.event_seq WHERE n.user_id = $1 AND n.kind = 'quest' AND e.task_id = $2 AND e.type = 'task.assigned'",
    )
    .bind(alice)
    .bind(t1.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(alice_agent_bells, 1, "agent assigning a task to its own owner rings the owner's bell");

    let t_self = db
        .create_task_full(alice, "Self reminder", None, None, "medium", None, None, Some(alice), None, None, None, None, None, None, None, Some("doc"), None, None, None)
        .await?;
    sqlx::query("UPDATE agent_tasks SET org_id = $2 WHERE id = $1").bind(t_self.id).bind(org).execute(&pool).await?;
    store.notify_person_task_assigned(t_self.id, &t_self.title, alice, Some(alice), None, "Alice Tester", "user", None).await?;
    let self_bells: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM world_notifications n JOIN world_events e ON e.seq = n.event_seq WHERE n.user_id = $1 AND e.task_id = $2",
    )
    .bind(alice)
    .bind(t_self.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(self_bells, 0, "assigning a task to yourself as a user does not ring your own bell");

    let t2 = db
        .create_task_full(alice, "Agent quest handed off", Some("Ship release"), None, "medium", None, None, None, Some(agent), None, None, None, None, None, None, Some("doc"), None, None, None)
        .await?;
    let edit = QuestEdit { status: None, assignee: Some(QuestAssignee::Person(bob)) };
    store.edit_quest_with(t2.id, &edit, Some(Some("Please sign off on release")), true, alice, "Helper").await?;
    let t2_row = db.get_task(t2.id).await?.expect("t2 exists");
    assert_eq!(t2_row.assigned_agent_id, None);
    assert_eq!(t2_row.assignee_user_id, Some(bob));
    assert_eq!(t2_row.handoff_note.as_deref(), Some("Please sign off on release"));
    let handoff_bells: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM world_notifications n JOIN world_events e ON e.seq = n.event_seq WHERE n.user_id = $1 AND n.kind = 'quest' AND e.task_id = $2 AND e.type = 'task.updated'",
    )
    .bind(bob)
    .bind(t2.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(handoff_bells, 1, "handing an agent quest over to Bob rings Bob's bell");

    let bob_tasks = store.person_tasks(Some(org), bob, true, 20).await?;
    assert!(bob_tasks.iter().any(|t| t.id == t1.id && t.handoff_note.as_deref() == Some("Staging zebra-token-42 is green")));
    assert!(bob_tasks.iter().any(|t| t.id == t2.id && t.handoff_note.as_deref() == Some("Please sign off on release")));

    let bob_search = store.search(bob, crate::access::Role::Write, org, "zebra-token-42", 20).await?;
    assert!(bob_search.quests.iter().any(|q| q.id == t1.id && q.assignee_user_id == Some(bob)));

    let charlie_search = store.search(charlie, crate::access::Role::Write, org, "zebra-token-42", 20).await?;
    assert!(!charlie_search.quests.iter().any(|q| q.id == t1.id), "unrelated non-admin member does not see Bob's task in search");

    let ref_key = format!("quest:{}", t1.id);
    let bob_refs = store.describe_refs(bob, org, std::slice::from_ref(&ref_key)).await?;
    assert!(bob_refs.contains_key(&ref_key), "assignee can resolve quest ref card");

    sqlx::query("DELETE FROM agent_tasks WHERE id = ANY($1)").bind(&[t1.id, t_self.id, t2.id][..]).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(&[alice, bob, charlie, outsider][..]).execute(&pool).await?;
    Ok(())
}

#[test]
fn rule_domain_normalization_matching_and_splitting() {
    assert_eq!(clean_rule_domain(None).unwrap(), None);
    assert_eq!(clean_rule_domain(Some("   ")).unwrap(), None);
    assert_eq!(clean_rule_domain(Some("  Ops-Fleet  ")).unwrap().as_deref(), Some("ops-fleet"));
    assert!(clean_rule_domain(Some("has spaces")).is_err());
    assert!(clean_rule_domain(Some("-leading-hyphen")).is_err());
    assert!(clean_rule_domain(Some(&"a".repeat(65))).is_err());

    let domains = active_rule_domains(&["Loka".into(), "ops-fleet".into()], "Abhi", &["Fleet Ops"], Some("acme/castle"));
    assert!(domains.contains(&"loka".to_string()));
    assert!(domains.contains(&"ops-fleet".to_string()));
    assert!(domains.contains(&"abhi".to_string()));
    assert!(domains.contains(&"fleet-ops".to_string()));
    assert!(domains.contains(&"acme".to_string()));
    assert!(domains.contains(&"castle".to_string()));

    let make = |body: &str, domain: Option<&str>| WorldRule {
        id: Uuid::new_v4(),
        user_id: None,
        scope: "all".into(),
        body: body.into(),
        enabled: true,
        position: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        github_repos: Vec::new(),
        agent_ids: Vec::new(),
        team_ids: Vec::new(),
        task_kinds: Vec::new(),
        default_key: None,
        stock: false,
        model: None,
        domain: domain.map(str::to_string),
    };
    let unscoped = make("Always write plainly", None);
    let loka = make("Use w-* theme tokens in Loka UI", Some("loka"));
    let fleet = make("Never run daemon-reload on fleet nodes", Some("ops-fleet"));
    let (active, other) = split_domain_rules(vec![unscoped.clone(), loka.clone(), fleet.clone()], &["loka".to_string()]);
    assert_eq!(active.len(), 2);
    assert!(active.iter().any(|r| r.id == unscoped.id));
    assert!(active.iter().any(|r| r.id == loka.id));
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].id, fleet.id);
}

#[tokio::test]
async fn rule_domain_round_trips_and_clears_in_db() -> Result<()> {
    let Some(pool) = crate::test_db::connect_with_max(4).await? else {
        return Ok(());
    };
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Rule Owner', 'admin') RETURNING id")
        .bind(format!("rule-owner-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
    let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Rule Org', $2) RETURNING id")
        .bind(format!("rule-org-{}", &tag[..8]))
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await?;

    let created = store.create_rule(Some(owner), Some(org), "work", "Drain Nomad nodes before reboot").await?;
    assert_eq!(created.domain, None);

    let scoped = store
        .set_rule_domain(created.id, owner, org, false, Some("Ops-Fleet"))
        .await?
        .expect("rule updated");
    assert_eq!(scoped.domain.as_deref(), Some("ops-fleet"));

    let listed = store.list_rules(owner, Some(org)).await?;
    assert!(listed.iter().any(|r| r.id == created.id && r.domain.as_deref() == Some("ops-fleet")));

    let search = store.search(owner, crate::access::Role::Admin, org, "ops-fleet", 20).await?;
    assert!(search.rules.iter().any(|r| r.id == created.id));

    let cleared = store
        .set_rule_domain(created.id, owner, org, false, None)
        .await?
        .expect("rule cleared");
    assert_eq!(cleared.domain, None);

    sqlx::query("DELETE FROM world_rules WHERE id = $1").bind(created.id).execute(&pool).await?;
    sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}

#[test]
fn chat_input_label_cleaning_and_derivation() {
    assert_eq!(clean_input_label("  Approve \u{2014} staging   deploy "), Some("Approve - staging deploy".into()));
    assert_eq!(clean_input_label("   "), None);
    assert_eq!(derive_input_label("Ignored", &json!({ "kind": "ask", "drafts": [{"to": "Sam", "body": "Hi"}] })), "Approve draft");
    assert_eq!(derive_input_label("Ignored", &json!({ "kind": "ask", "drafts": [{"to": "A"}, {"to": "B"}] })), "Approve 2 drafts");
    assert_eq!(derive_input_label("Should we ship to staging first?\nMore details here", &json!({ "kind": "ask" })), "Should we ship to staging first?");
}

#[tokio::test]
async fn chat_needs_input_anchors_auto_mark_resolve_dismiss_reopen_and_search() -> Result<()> {
    let Some(pool) = crate::test_db::connect_with_max(4).await? else {
        return Ok(());
    };
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'Anchor Owner', 'admin') RETURNING id")
        .bind(format!("anchor-owner-{tag}@example.test"))
        .fetch_one(&pool)
        .await?;
    let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Anchor Org', $2) RETURNING id")
        .bind(format!("anchor-org-{}", &tag[..8]))
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, 'AnchorAgent', 'claude', 'sonnet', $2, $3) RETURNING id",
    )
    .bind(format!("anchor-agent-{}", &tag[..8]))
    .bind(owner)
    .bind(org)
    .fetch_one(&pool)
    .await?;

    let ask_msg = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Should we deploy to staging first?",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Yes, staging", "Go prod"] }),
        })
        .await?;
    assert!(ask_msg.needs_input);
    assert_eq!(ask_msg.input_label.as_deref(), Some("Should we deploy to staging first?"));
    assert!(ask_msg.input_resolved_at.is_none());

    let drafts_msg = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Drafted two emails for your review.",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "drafts": [{"to": "a@example.com", "body": "1"}, {"to": "b@example.com", "body": "2"}] }),
        })
        .await?;
    assert!(drafts_msg.needs_input);
    assert_eq!(drafts_msg.input_label.as_deref(), Some("Approve 2 drafts"));
    assert_eq!(drafts_msg.input_tag.as_deref(), Some("draft"));
    assert_eq!(ask_msg.input_tag.as_deref(), Some("decision"));

    let starter_tags = store.list_input_tags(owner, Some(org)).await?;
    assert_eq!(starter_tags.len(), 5);
    assert_eq!(starter_tags[0].slug, "decision");
    assert_eq!(starter_tags[1].slug, "draft");
    let created_tag = store.create_input_tag(owner, Some(org), "Slack reply", None, Some("green")).await?;
    assert_eq!(created_tag.slug, "slack-reply");
    assert_eq!(created_tag.tone, "green");
    let renamed = store.update_input_tag(owner, created_tag.id, Some("Slack DM"), Some("blue"), None).await?.expect("updated tag");
    assert_eq!(renamed.label, "Slack DM");
    assert_eq!(renamed.tone, "blue");
    let reordered = store.reorder_input_tags(owner, &[created_tag.id, starter_tags[0].id]).await?;
    assert_eq!(reordered[0].id, created_tag.id);
    assert_eq!(store.resolve_owner_input_tag(owner, Some(org), Some("slack-reply")).await?, Ok(Some("slack-reply".into())));
    assert!(store.resolve_owner_input_tag(owner, Some(org), Some("invented-spam")).await?.is_err());

    let plain_msg = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Please pick the OAuth callback domain before I wire login.",
            session_id: None,
            run_id: None,
            meta: Value::Null,
        })
        .await?;
    assert!(!plain_msg.needs_input);

    let marked = store
        .mark_message_needs_input(agent, Some(plain_msg.id), "Pick OAuth callback domain", Some("slack-reply"))
        .await?
        .expect("marked message");
    assert!(marked.needs_input);
    assert_eq!(marked.input_label.as_deref(), Some("Pick OAuth callback domain"));
    assert_eq!(marked.input_tag.as_deref(), Some("slack-reply"));
    assert!(marked.input_resolved_at.is_none());

    let open = store.list_open_input_anchors(agent, owner, 50).await?;
    assert_eq!(open.len(), 3);
    assert_eq!(open.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ask_msg.id, drafts_msg.id, plain_msg.id]);
    assert_eq!(open[2].input_tag.as_deref(), Some("slack-reply"));

    let viewer = crate::access::Viewer {
        user: owner,
        org: Some(org),
        role: crate::access::Role::Admin,
        org_role: Some(crate::orgs::OrgRole::Owner),
        instance_admin: true,
    };
    let viewer_open = store.list_viewer_open_input_anchors(&viewer, 50).await?;
    assert!(viewer_open.iter().any(|a| a.id == plain_msg.id && a.input_label == "Pick OAuth callback domain" && a.input_tag.as_deref() == Some("slack-reply")));

    let found_needs_you = store.find_messages_of(agent, "OAuth", Some("needs_you"), 20).await?;
    assert!(found_needs_you.iter().any(|m| m.reference == crate::links::short_ref(plain_msg.id)));

    let search = store.search(owner, crate::access::Role::Admin, org, "slack-reply", 20).await?;
    assert!(search.messages.iter().any(|m| m.reference == plain_msg.id.to_string() && m.needs_input && m.input_tag.as_deref() == Some("slack-reply") && m.input_resolved_at.is_none()));

    assert!(store.delete_input_tag(owner, created_tag.id).await?);
    assert!(store.list_input_tags(owner, Some(org)).await?.iter().all(|t| t.id != created_tag.id));
    store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "user",
            author_user_id: Some(owner),
            author_agent_id: None,
            body: "Yes, staging",
            session_id: None,
            run_id: None,
            meta: json!({ "answers": ask_msg.id }),
        })
        .await?;
    let ask_after: (Option<DateTime<Utc>>, Option<String>) =
        sqlx::query_as("SELECT input_resolved_at, input_resolution FROM agent_messages WHERE id = $1")
            .bind(ask_msg.id)
            .fetch_one(&pool)
            .await?;
    assert!(ask_after.0.is_some());
    assert_eq!(ask_after.1.as_deref(), Some(INPUT_RESOLUTION_ANSWERED));

    let resolved_quote = store
        .auto_resolve_referenced_inputs(agent, owner, &[plain_msg.id], INPUT_RESOLUTION_QUOTED_REPLY)
        .await?;
    assert_eq!(resolved_quote.iter().map(|m| m.id).collect::<Vec<_>>(), vec![plain_msg.id]);

    let dismissed = store
        .resolve_message_input(drafts_msg.id, Some(agent), INPUT_RESOLUTION_DISMISSED, Some(owner))
        .await?
        .expect("dismissed");
    assert_eq!(dismissed.input_resolution.as_deref(), Some(INPUT_RESOLUTION_DISMISSED));
    assert!(store.list_open_input_anchors(agent, owner, 50).await?.is_empty());

    let reopened = store.reopen_message_input(drafts_msg.id, Some(owner)).await?.expect("reopened");
    assert!(reopened.needs_input);
    assert!(reopened.input_resolved_at.is_none());
    assert_eq!(store.list_open_input_anchors(agent, owner, 50).await?.len(), 1);

    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn centered_message_window_and_bulk_dismiss_sync_bell_agent_and_home() -> Result<()> {
    let Some(pool) = crate::test_db::connect_with_max(4).await? else { return Ok(()); };
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, world_role) VALUES ($1, 'admin') RETURNING id")
        .bind(format!("sync-{tag}@test.dev"))
        .fetch_one(&pool)
        .await?;
    let other_user: Uuid = sqlx::query_scalar("INSERT INTO users (email, world_role) VALUES ($1, 'write') RETURNING id")
        .bind(format!("sync-other-{tag}@test.dev"))
        .fetch_one(&pool)
        .await?;
    let short = &tag[..8];
    let org: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, $2, $3) RETURNING id")
        .bind(format!("sync-org-{short}"))
        .bind("Sync Org")
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await?;
    let agent_a: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, status) VALUES ($1, 'Agent A', 'claude', 'haiku', $2, $3, 'waiting') RETURNING id",
    )
    .bind(format!("sync-a-{short}"))
    .bind(owner)
    .bind(org)
    .fetch_one(&pool)
    .await?;
    let agent_b: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, status) VALUES ($1, 'Agent B', 'claude', 'haiku', $2, $3, 'waiting') RETURNING id",
    )
    .bind(format!("sync-b-{short}"))
    .bind(owner)
    .bind(org)
    .fetch_one(&pool)
    .await?;
    let viewer = crate::access::Viewer {
        user: owner,
        org: Some(org),
        role: crate::access::Role::Admin,
        org_role: Some(crate::orgs::OrgRole::Owner),
        instance_admin: true,
    };

    let mut inserted_ids = Vec::new();
    for idx in 0..10 {
        let msg = store
            .insert_message(NewMessage {
                agent_id: agent_a,
                author_kind: "agent",
                author_user_id: None,
                author_agent_id: Some(agent_a),
                body: &format!("History message {idx}"),
                session_id: None,
                run_id: None,
                meta: json!({}),
            })
            .await?;
        inserted_ids.push(msg.id);
    }

    let (mid, mid_owner) = store
        .messages_around_with_owner(agent_a, owner, inserted_ids[5], 5)
        .await?
        .expect("middle window");
    assert_eq!(mid_owner, Some(owner));
    assert_eq!(mid.anchor_id, inserted_ids[5]);
    assert_eq!(mid.messages.len(), 5);
    assert!(mid.has_older);
    assert!(mid.has_newer);
    assert_eq!(
        mid.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
        inserted_ids[3..8].to_vec()
    );

    let (start, _) = store
        .messages_around_with_owner(agent_a, owner, inserted_ids[0], 4)
        .await?
        .expect("start window");
    assert!(!start.has_older);
    assert!(start.has_newer);
    assert_eq!(
        start.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
        inserted_ids[0..4].to_vec()
    );

    let (end, _) = store
        .messages_around_with_owner(agent_a, owner, inserted_ids[9], 4)
        .await?
        .expect("end window");
    assert!(end.has_older);
    assert!(!end.has_newer);
    assert_eq!(
        end.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
        inserted_ids[6..10].to_vec()
    );
    assert!(store.messages_around_with_owner(agent_b, owner, inserted_ids[5], 5).await?.is_none());
    assert!(store.messages_around_with_owner(agent_a, other_user, inserted_ids[5], 5).await?.is_none());

    let a_dec = store
        .insert_message(NewMessage {
            agent_id: agent_a,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent_a),
            body: "Ship release now?",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Yes", "No"] }),
        })
        .await?;
    let a_draft = store
        .insert_message(NewMessage {
            agent_id: agent_a,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent_a),
            body: "Review blog draft",
            session_id: None,
            run_id: None,
            meta: json!({ "drafts": [{ "to": "Team", "body": "Ready" }] }),
        })
        .await?;
    let b_ask = store
        .insert_message(NewMessage {
            agent_id: agent_b,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent_b),
            body: "Approve deploy window?",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Approve", "Hold"] }),
        })
        .await?;

    for (agent_id, msg_id) in [(agent_a, a_dec.id), (agent_a, a_draft.id), (agent_b, b_ask.id)] {
        store
            .emit(
                NewEvent::new("attention.requested")
                    .agent(agent_id)
                    .payload(json!({ "message_id": msg_id, "question": "Needs your input" })),
                None,
            )
            .await?;
    }

    let notes_before = store.notifications(owner, Some(org), 50, false).await?;
    assert_eq!(notes_before.items.len(), 3);
    assert_eq!(store.list_viewer_open_input_anchors(&viewer, 50).await?.len(), 3);

    let dismissed_draft = store
        .dismiss_all_agent_inputs(agent_a, owner, Some("draft"))
        .await?;
    assert_eq!(dismissed_draft.dismissed, 1);
    assert_eq!(dismissed_draft.message_ids, vec![a_draft.id]);
    assert_eq!(dismissed_draft.tag.as_deref(), Some("draft"));
    assert_eq!(store.list_open_input_anchors(agent_a, owner, 50).await?.len(), 1);
    assert_eq!(store.notifications(owner, Some(org), 50, false).await?.items.len(), 2);

    let a_extra = store
        .insert_message(NewMessage {
            agent_id: agent_a,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent_a),
            body: "Confirm billing cap?",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Confirm", "Cancel"] }),
        })
        .await?;
    store
        .emit(
            NewEvent::new("attention.requested")
                .agent(agent_a)
                .payload(json!({ "message_id": a_extra.id, "question": "Confirm billing cap?" })),
            None,
        )
        .await?;
    let notes_mid = store.notifications(owner, Some(org), 50, false).await?;
    let extra_bell_id = notes_mid
        .items
        .iter()
        .find(|item| {
            notes_mid
                .events
                .iter()
                .any(|e| e.seq == item.seq && e.payload.get("message_id").and_then(|v| v.as_str()) == Some(&a_extra.id.to_string()))
        })
        .expect("extra bell item")
        .id;
    assert_eq!(store.clear_notifications(owner, Some(org), BellClear::Items(vec![extra_bell_id])).await?, 1);
    let extra_after: (Option<DateTime<Utc>>, Option<String>) =
        sqlx::query_as("SELECT input_resolved_at, input_resolution FROM agent_messages WHERE id = $1")
            .bind(a_extra.id)
            .fetch_one(&pool)
            .await?;
    assert!(extra_after.0.is_some());
    assert_eq!(extra_after.1.as_deref(), Some(INPUT_RESOLUTION_DISMISSED));
    assert_eq!(store.list_open_input_anchors(agent_a, owner, 50).await?.len(), 1);

    let cleared_all = store.clear_notifications(owner, Some(org), BellClear::All).await?;
    assert!(cleared_all >= 2);
    assert!(store.notifications(owner, Some(org), 50, false).await?.items.is_empty());
    assert!(store.list_open_input_anchors(agent_a, owner, 50).await?.is_empty());
    assert!(store.list_open_input_anchors(agent_b, owner, 50).await?.is_empty());
    assert!(store.list_viewer_open_input_anchors(&viewer, 50).await?.is_empty());

    let statuses: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, status FROM agent_profiles WHERE id = ANY($1) ORDER BY slug")
            .bind(vec![agent_a, agent_b])
            .fetch_all(&pool)
            .await?;
    assert!(statuses.iter().all(|(_, status)| status == "idle"));

    let cleared_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM world_events WHERE type = 'messages.input_cleared' AND agent_id = ANY($1)",
    )
    .bind(vec![agent_a, agent_b])
    .fetch_one(&pool)
    .await?;
    assert!(cleared_events >= 2);

    let b_second = store
        .insert_message(NewMessage {
            agent_id: agent_b,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent_b),
            body: "Second approval?",
            session_id: None,
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Yes", "No"] }),
        })
        .await?;
    store
        .emit(
            NewEvent::new("attention.requested")
                .agent(agent_b)
                .payload(json!({ "message_id": b_second.id, "question": "Second approval?" })),
            None,
        )
        .await?;
    assert!(store
        .resolve_message_input(b_second.id, Some(agent_b), INPUT_RESOLUTION_DISMISSED, Some(owner))
        .await?
        .is_some());
    assert!(store.notifications(owner, Some(org), 50, false).await?.items.is_empty());
    assert!(store.list_viewer_open_input_anchors(&viewer, 50).await?.is_empty());

    sqlx::query("DELETE FROM agent_profiles WHERE id = ANY($1)")
        .bind(vec![agent_a, agent_b])
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM orgs WHERE id = $1").bind(org).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(vec![owner, other_user])
        .execute(&pool)
        .await?;
    Ok(())
}

#[tokio::test]
async fn unified_notifications_dedupe_read_sync_and_smart_reply_settlement() -> Result<()> {
    let Some(db) = crate::test_db::connect_isolated_db_with_max(4).await? else {
        return Ok(());
    };
    let pool = db.pool().clone();
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let owner: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, world_role) VALUES ($1, 'admin') RETURNING id",
    )
    .bind(format!("unified-{tag}@test.dev"))
    .fetch_one(&pool)
    .await?;
    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, status)
         VALUES ($1, 'Uni', 'claude', 'haiku', $2, 'waiting') RETURNING id",
    )
    .bind(format!("uni-{tag}"))
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    let org_opt: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM agent_profiles WHERE id = $1")
        .bind(agent)
        .fetch_one(&pool)
        .await?;

    let main_session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, status) VALUES ($1, 'main', 'claude', 'haiku', 'active') RETURNING id",
    )
    .bind(agent)
    .fetch_one(&pool)
    .await?;
    let quick_session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, status) VALUES ($1, 'quick', 'claude', 'haiku', 'active') RETURNING id",
    )
    .bind(agent)
    .fetch_one(&pool)
    .await?;
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO session_runs (session_id, agent_id, kind, status, prompt)
         VALUES ($1, $2, 'turn', 'running', 'hi') RETURNING id",
    )
    .bind(main_session)
    .bind(agent)
    .fetch_one(&pool)
    .await?;

    let quick_msg = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Quick ask should not auto-flag",
            session_id: Some(quick_session),
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["A", "B"] }),
        })
        .await?;
    assert!(!quick_msg.needs_input, "quick-session ask must never auto-flag needs_input");

    let first_run_ask = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "First ask in run",
            session_id: Some(main_session),
            run_id: Some(run_id),
            meta: json!({ "kind": "ask", "choices": ["Yes", "No"] }),
        })
        .await?;
    let second_run_ask = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Second ask in same run",
            session_id: Some(main_session),
            run_id: Some(run_id),
            meta: json!({ "kind": "ask", "choices": ["Yes", "No"] }),
        })
        .await?;
    assert!(first_run_ask.needs_input, "first ask in run auto-flags");
    assert!(!second_run_ask.needs_input, "trigger must avoid auto-flagging a second anchor in same run");

    store
        .emit(
            NewEvent::new("message.created")
                .agent(agent)
                .payload(json!({
                    "message_id": first_run_ask.id,
                    "author": "Uni",
                    "author_kind": "agent",
                    "body": "First ask in run"
                })),
            None,
        )
        .await?;
    store
        .emit(
            NewEvent::new("attention.requested")
                .agent(agent)
                .payload(json!({
                    "message_id": first_run_ask.id,
                    "question": "First ask in run"
                })),
            None,
        )
        .await?;
    let bell_rows: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT kind, message_id FROM world_notifications
          WHERE user_id = $1 AND message_id = $2 AND cleared_at IS NULL",
    )
    .bind(owner)
    .bind(first_run_ask.id)
    .fetch_all(&pool)
    .await?;
    assert_eq!(bell_rows.len(), 1, "message.created + attention.requested must upgrade in place to 1 row");
    assert_eq!(bell_rows[0].0, "ask");

    let fyi_msg = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "FYI update",
            session_id: Some(main_session),
            run_id: None,
            meta: json!({}),
        })
        .await?;
    store
        .emit(
            NewEvent::new("message.created")
                .agent(agent)
                .payload(json!({
                    "message_id": fyi_msg.id,
                    "author": "Uni",
                    "author_kind": "agent",
                    "body": "FYI update"
                })),
            None,
        )
        .await?;

    let cleared_fyi = store
        .mark_conversation_read(owner, None, ConversationScope::Agent, agent, None)
        .await?;
    assert!(!cleared_fyi.is_empty());
    let remaining_kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM world_notifications WHERE user_id = $1 AND agent_id = $2 AND cleared_at IS NULL",
    )
    .bind(owner)
    .bind(agent)
    .fetch_all(&pool)
    .await?;
    assert_eq!(remaining_kinds, vec!["ask"], "mark_conversation_read clears FYI while keeping open ask");

    let read_seq: i64 = sqlx::query_scalar(
        "SELECT last_read_seq FROM conversation_reads WHERE user_id = $1 AND scope_kind = 'agent' AND scope_id = $2",
    )
    .bind(owner)
    .bind(agent)
    .fetch_one(&pool)
    .await?;
    assert!(read_seq > 0);

    store
        .mark_message_needs_input(agent, Some(second_run_ask.id), "Sibling ask", Some("ask"))
        .await?;
    let settled_b = store
        .settle_reply_attention(ReplyAttention {
            agent_id: agent,
            viewer: owner,
            answers: None,
            reply_to: Some(first_run_ask.id),
            quoted_msg_refs: Vec::new(),
            quoted_source: None,
            text: "Yes go for it",
            up_to_seq: None,
        })
        .await?;
    assert!(settled_b.resolved_ids.contains(&first_run_ask.id));
    assert!(settled_b.resolved_ids.contains(&second_run_ask.id), "same-run sibling must clear atomically");
    assert_eq!(settled_b.remaining_open_anchors, 0);

    let report_id = Uuid::new_v4();
    let report_anchor = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: &format!("Plan ready in report:{}. Approve?", crate::links::short_ref(report_id)),
            session_id: Some(main_session),
            run_id: None,
            meta: json!({ "report_id": report_id }),
        })
        .await?;
    store
        .mark_message_needs_input(agent, Some(report_anchor.id), "Approve plan", Some("decision"))
        .await?;
    let conv_anchor = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Want me to also clean old branches?",
            session_id: Some(main_session),
            run_id: None,
            meta: json!({}),
        })
        .await?;
    store
        .mark_message_needs_input(agent, Some(conv_anchor.id), "Clean branches", Some("ask"))
        .await?;

    let rule_c = store
        .settle_reply_attention(ReplyAttention {
            agent_id: agent,
            viewer: owner,
            answers: None,
            reply_to: None,
            quoted_msg_refs: Vec::new(),
            quoted_source: None,
            text: "Sure, clean them up",
            up_to_seq: None,
        })
        .await?;
    assert_eq!(rule_c.resolved_ids, vec![conv_anchor.id], "Rule C resolves untagged/ask prompt while keeping decision open");
    assert_eq!(rule_c.remaining_open_anchors, 1);

    let rule_a_ref = store
        .settle_reply_attention(ReplyAttention {
            agent_id: agent,
            viewer: owner,
            answers: None,
            reply_to: None,
            quoted_msg_refs: Vec::new(),
            quoted_source: None,
            text: &format!("Approved report:{}, go ahead", crate::links::short_ref(report_id)),
            up_to_seq: None,
        })
        .await?;
    assert_eq!(rule_a_ref.resolved_ids, vec![report_anchor.id], "Rule A matches explicit report:<id> approval");
    assert_eq!(rule_a_ref.remaining_open_anchors, 0);

    let single_ask = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Deploy to prod?",
            session_id: Some(main_session),
            run_id: None,
            meta: json!({}),
        })
        .await?;
    store
        .mark_message_needs_input(agent, Some(single_ask.id), "Deploy prod", Some("decision"))
        .await?;
    let rule_b = store
        .settle_reply_attention(ReplyAttention {
            agent_id: agent,
            viewer: owner,
            answers: None,
            reply_to: None,
            quoted_msg_refs: Vec::new(),
            quoted_source: None,
            text: "Go ahead",
            up_to_seq: None,
        })
        .await?;
    assert_eq!(rule_b.resolved_ids, vec![single_ask.id], "Rule B resolves single open ask on plain reply");
    assert_eq!(rule_b.remaining_open_anchors, 0);

    let bell_agent_ask = store
        .insert_message(NewMessage {
            agent_id: agent,
            author_kind: "agent",
            author_user_id: None,
            author_agent_id: Some(agent),
            body: "Another prompt",
            session_id: Some(main_session),
            run_id: None,
            meta: json!({ "kind": "ask", "choices": ["Ok"] }),
        })
        .await?;
    store
        .emit(
            NewEvent::new("attention.requested")
                .agent(agent)
                .payload(json!({ "message_id": bell_agent_ask.id, "question": "Another prompt" })),
            None,
        )
        .await?;
    let cleared_agent = store.clear_notifications(owner, org_opt, BellClear::Agent(agent)).await?;
    assert!(cleared_agent >= 1);
    assert!(store.list_open_input_anchors(agent, owner, 20).await?.is_empty());

    let sync_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM world_events WHERE type = 'notifications.sync' AND actor_user_id = $1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert!(sync_count >= 5, "every read/reply/clear emits notifications.sync");

    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
    Ok(())
}
