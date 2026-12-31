#[allow(unused_imports)]
use super::*;

#[tokio::test]
async fn handle_renames_take_over_and_keep_aliases() -> anyhow::Result<()> {
    use super::{HandleRename, RenameHandleError};
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let pool = PgPoolOptions::new().max_connections(test_connections()).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let mk = |prefix: &str| format!("{prefix}-{tag}");
    let agent_a: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Ha', 'claude', 'haiku') RETURNING id")
        .bind(mk("ha"))
        .fetch_one(&pool)
        .await?;
    let agent_b: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Bee', 'claude', 'haiku') RETURNING id")
        .bind(mk("hb"))
        .fetch_one(&pool)
        .await?;
    for raw in ["--bad--", "-x", "x-", "", &"a".repeat(65)] {
        let raw: &str = raw;
        assert!(matches!(store.rename_handle(agent_a, raw).await, Err(RenameHandleError::Invalid)), "expected Invalid for {raw:?}");
    }
    assert!(matches!(store.rename_handle(agent_a, &mk("ha")).await, Ok(HandleRename::Unchanged)));
    assert!(matches!(store.rename_handle(agent_a, &mk("hb")).await, Err(RenameHandleError::Taken(_))));
    let renamed = store.rename_handle(agent_a, &mk("HR")).await?;
    assert!(matches!(&renamed, HandleRename::Renamed { from, to } if from == &mk("ha") && to == &mk("hr")));
    let org = Some(crate::orgs::DEFAULT_ORG);
    let by_alias = store.find_agent_in(org, &mk("ha")).await?.expect("old handle resolves through the alias");
    assert_eq!(by_alias.id, agent_a);
    assert_eq!(by_alias.slug, mk("hr"));
    let by_new = store.find_agent_in(org, &mk("hr")).await?.expect("new handle resolves");
    assert_eq!(by_new.id, agent_a);
    assert!(matches!(store.rename_handle(agent_b, &mk("hr")).await, Err(RenameHandleError::Taken(_))));
    assert!(matches!(store.rename_handle(agent_b, &mk("ha")).await, Err(RenameHandleError::Taken(_))), "another agent's alias must block the takeover");
    let back = store.rename_handle(agent_a, &mk("ha")).await?;
    assert!(matches!(&back, HandleRename::Renamed { from, to } if from == &mk("hr") && to == &mk("ha")));
    let reclaimed: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM agent_slug_aliases WHERE lower(slug) = lower($1) AND agent_id = $2)")
        .bind(mk("ha"))
        .bind(agent_a)
        .fetch_one(&pool)
        .await?;
    assert!(!reclaimed, "reclaiming the old handle drops its own alias row");
    assert_eq!(store.find_agent_in(org, &mk("hr")).await?.expect("previous handle now resolves through its alias").id, agent_a);
    let conflict = store.find_agent_in(org, &mk("hb")).await?.expect("agent b");
    sqlx::query("INSERT INTO agent_slug_aliases (slug, agent_id) VALUES ($1, $2)")
        .bind(mk("hb"))
        .bind(agent_a)
        .execute(&pool)
        .await?;
    assert_eq!(store.find_agent_in(org, &mk("hb")).await?.expect("lookup works").id, conflict.id, "a live slug always beats an alias");
    let dashless = format!("hb{tag}");
    match store.rename_handle(agent_a, &dashless).await {
        Err(RenameHandleError::Taken(h)) => assert_eq!(RenameHandleError::Taken(h).to_string(), format!("@{dashless} is taken")),
        other => panic!("dash variants share the mention key, got {other:?}"),
    }
    assert!(matches!(store.rename_handle(agent_a, "here").await, Err(RenameHandleError::Taken(_))));
    let person: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id")
        .bind(format!("person-{tag}@test.dev"))
        .bind(format!("Pat {tag}"))
        .fetch_one(&pool)
        .await?;
    crate::orgs::join_default_for_tests(&pool, person, None).await?;
    assert!(matches!(store.rename_handle(agent_a, &format!("pat-{tag}")).await, Err(RenameHandleError::Taken(_))), "a person's name is in the mention namespace");
    assert!(matches!(store.rename_handle(agent_a, &format!("person-{tag}")).await, Err(RenameHandleError::Taken(_))), "so is the email local part");
    let raw = sqlx::query("UPDATE agent_profiles SET slug = $2 WHERE id = $1").bind(agent_b).bind(mk("HR")).execute(&pool).await;
    assert!(raw.is_err_and(|e| e.to_string().contains("is taken")), "SQL rejects an alias takeover even without the Rust check");
    let race = mk("race");
    let (first, second) = tokio::join!(store.rename_handle(agent_a, &race), store.rename_handle(agent_b, &race));
    assert_eq!(
        [first.is_ok(), second.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "only one concurrent rename wins: {first:?} {second:?}"
    );
    assert!(matches!(first, Ok(_) | Err(RenameHandleError::Taken(_))) && matches!(second, Ok(_) | Err(RenameHandleError::Taken(_))));
    sqlx::query("DELETE FROM users WHERE id = $1").bind(person).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id IN ($1, $2)").bind(agent_a).bind(agent_b).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn handles_aliases_and_notes_are_isolated_per_org() -> anyhow::Result<()> {
    use super::{HandleRename, NewAgent, RenameHandleError};
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let pool = PgPoolOptions::new().max_connections(test_connections()).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let shared_slug = format!("abhi-{tag}");
    let renamed_slug = format!("scout-{tag}");

    let alice: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id")
        .bind(format!("alice-{tag}@test.dev"))
        .bind(format!("Alice {tag}"))
        .fetch_one(&pool)
        .await?;
    let bob: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id")
        .bind(format!("bob-{tag}@test.dev"))
        .bind(format!("Bob {tag}"))
        .fetch_one(&pool)
        .await?;
    let org_a: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Org A', $2) RETURNING id")
        .bind(format!("org-a-{tag}"))
        .bind(alice)
        .fetch_one(&pool)
        .await?;
    let org_b: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'Org B', $2) RETURNING id")
        .bind(format!("org-b-{tag}"))
        .bind(bob)
        .fetch_one(&pool)
        .await?;
    sqlx::query("INSERT INTO org_members (org_id, user_id, role) VALUES ($1, $2, 'owner'), ($3, $4, 'owner')")
        .bind(org_a)
        .bind(alice)
        .bind(org_b)
        .bind(bob)
        .execute(&pool)
        .await?;

    let a1 = store
        .create_agent(NewAgent {
            slug: &shared_slug,
            name: "Abhi A",
            avatar_emoji: "🦊",
            cli: "claude",
            model: "haiku",
            persona: None,
            role: "worker",
            look: json!({}),
            gear: json!({}),
            visibility: "public",
            owner_user_id: Some(alice),
            org_id: Some(org_a),
            revoked_powers: None,
        })
        .await?;
    assert!(store.slug_taken(Some(org_a), &shared_slug).await?);
    assert!(!store.slug_taken(Some(org_b), &shared_slug).await?, "another org can use the same handle");

    let dup_same_org = sqlx::query(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id) VALUES ($1, 'Dup', 'claude', 'haiku', $2, $3)",
    )
    .bind(&shared_slug)
    .bind(alice)
    .bind(org_a)
    .execute(&pool)
    .await;
    assert!(
        dup_same_org.as_ref().is_err_and(super::handle_collision),
        "same org duplicate must fail with agent_handle_taken: {dup_same_org:?}"
    );

    let b1 = store
        .create_agent(NewAgent {
            slug: &shared_slug,
            name: "Abhi B",
            avatar_emoji: "🦊",
            cli: "claude",
            model: "haiku",
            persona: None,
            role: "worker",
            look: json!({}),
            gear: json!({}),
            visibility: "public",
            owner_user_id: Some(bob),
            org_id: Some(org_b),
            revoked_powers: None,
        })
        .await?;
    assert_eq!(a1.slug, shared_slug);
    assert_eq!(b1.slug, shared_slug);
    assert_eq!(store.find_agent_in(Some(org_a), &shared_slug).await?.map(|a| a.id), Some(a1.id));
    assert_eq!(store.find_agent_in(Some(org_b), &shared_slug).await?.map(|a| a.id), Some(b1.id));

    let legacy_path = format!("/workspaces/agents/{shared_slug}");
    assert!(!store.can_adopt_legacy_home(a1.id, &shared_slug, &legacy_path).await?, "ambiguous slug blocks legacy adoption");
    assert!(!store.can_adopt_legacy_home(b1.id, &shared_slug, &legacy_path).await?);
    let live_session: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, status, working_dir)
         VALUES ($1, 'main', 'claude', 'haiku', 'claude-live-1', 'active', $2) RETURNING id",
    )
    .bind(a1.id)
    .bind(&legacy_path)
    .fetch_one(&pool)
    .await?;
    assert!(store.can_adopt_legacy_home(a1.id, &shared_slug, &legacy_path).await?, "recorded owner session can adopt");
    assert!(!store.can_adopt_legacy_home(b1.id, &shared_slug, &legacy_path).await?, "other org still cannot adopt");
    assert!(store.has_live_legacy_cli_session(a1.id, &legacy_path).await?, "live cli session keeps legacy cwd");
    sqlx::query("UPDATE agent_sessions SET status = 'archived' WHERE id = $1").bind(live_session).execute(&pool).await?;
    assert!(!store.has_live_legacy_cli_session(a1.id, &legacy_path).await?, "archived session frees legacy dir for migration");
    let notes_name = format!("{shared_slug}-notes");
    let notes_a = store
        .save_own_notes(a1.id, Some(alice), None, &notes_name, "Org A notes", "org-a-secret")
        .await?;
    let notes_b = store
        .save_own_notes(b1.id, Some(bob), None, &notes_name, "Org B notes", "org-b-secret")
        .await?;
    assert_ne!(notes_a.id, notes_b.id);
    assert_eq!(store.own_notes_skill(a1.id, Some(alice)).await?.map(|s| s.body), Some("org-a-secret".into()));
    assert_eq!(store.own_notes_skill(b1.id, Some(bob)).await?.map(|s| s.body), Some("org-b-secret".into()));

    assert!(
        matches!(store.rename_handle(a1.id, &format!("bob-{tag}")).await, Ok(HandleRename::Renamed { .. })),
        "person in org B must not block a rename in org A"
    );
    assert!(
        matches!(store.rename_handle(a1.id, &format!("alice-{tag}")).await, Err(RenameHandleError::Taken(_))),
        "person in org A still blocks a rename in org A"
    );
    assert!(matches!(store.rename_handle(a1.id, &renamed_slug).await, Ok(HandleRename::Renamed { .. })));
    assert!(matches!(store.rename_handle(b1.id, &renamed_slug).await, Ok(HandleRename::Renamed { .. })));
    assert_eq!(store.find_agent_in(Some(org_a), &shared_slug).await?.map(|a| a.id), Some(a1.id));
    assert_eq!(store.find_agent_in(Some(org_b), &shared_slug).await?.map(|a| a.id), Some(b1.id));

    let chan_a = store.create_channel(Some(org_a), &format!("ops-{tag}"), None, alice).await?;
    let posted = store
        .post_channel_message(
            &chan_a,
            crate::channels::Author::User(alice),
            &format!("hey @{shared_slug} check this"),
            json!({}),
        )
        .await?;
    let mentioned = posted.mentions["agents"].as_array().cloned().unwrap_or_default();
    assert_eq!(mentioned, vec![json!(a1.id.to_string())], "channel alias mention only resolves within the channel's org");

    sqlx::query("DELETE FROM orgs WHERE id IN ($1, $2)").bind(org_a).bind(org_b).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id IN ($1, $2)").bind(alice).bind(bob).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn a_person_name_resolves_to_their_main_agent() -> anyhow::Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let pool = PgPoolOptions::new().max_connections(test_connections()).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let slug = format!("prya-{tag}");
    let main: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Mainly', 'claude', 'haiku') RETURNING id")
        .bind(&slug)
        .fetch_one(&pool)
        .await?;
    let other: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Side', 'claude', 'haiku') RETURNING id")
        .bind(format!("side-{tag}"))
        .fetch_one(&pool)
        .await?;
    let person: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id")
        .bind(format!("abhi-{tag}@test.dev"))
        .bind(format!("Abhi {tag}"))
        .fetch_one(&pool)
        .await?;
    crate::orgs::join_default_for_tests(&pool, person, Some(main)).await?;
    let org = Some(crate::orgs::DEFAULT_ORG);
    let by_person = store.find_agent_in(org, &format!("abhi {tag}")).await?.expect("person name resolves to the main agent");
    assert_eq!(by_person.id, main);
    assert_eq!(store.find_agent_in(org, &format!("@Abhi {tag}")).await?.expect("with an at sign").id, main);
    assert_eq!(store.find_agent_in(org, &slug).await?.expect("handle still resolves").id, main);
    assert_eq!(store.find_agent_in(org, &format!("@{slug}")).await?.expect("handle with an at sign").id, main);
    assert_eq!(store.find_agent_in(org, &format!("@{}", slug.to_uppercase())).await?.expect("at sign and case").id, main);
    let twin: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id")
        .bind(format!("abhi-twin-{tag}@test.dev"))
        .bind(format!("ABHI {tag}"))
        .fetch_one(&pool)
        .await?;
    let twin_main: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Twin', 'claude', 'haiku') RETURNING id")
        .bind(format!("twin-{tag}"))
        .fetch_one(&pool)
        .await?;
    crate::orgs::join_default_for_tests(&pool, twin, Some(twin_main)).await?;
    assert!(store.find_agent_in(org, &format!("abhi {tag}")).await?.is_none(), "two people with the same name resolve to nobody");
    sqlx::query("DELETE FROM users WHERE id = $1").bind(twin).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(twin_main).execute(&pool).await?;
    assert_eq!(store.find_agent_in(org, &format!("abhi {tag}")).await?.expect("unique again").id, main);
    assert_eq!(store.find_agent_in(org, "Side").await?.map(|a| a.id), Some(other));
    assert!(store.find_agent_in(org, &format!("nobody-{tag}")).await?.is_none());
    sqlx::query("DELETE FROM users WHERE id = $1").bind(person).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id IN ($1, $2)").bind(main).bind(other).execute(&pool).await?;
    Ok(())
}

#[tokio::test]
async fn one_writer_holds_a_quest_folder_on_the_local_worker() -> anyhow::Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let _db = steer_db().write().await;
    let connections = std::env::var("DATABASE_MAX_CONNECTIONS").ok().and_then(|n| n.parse().ok()).unwrap_or(4);
    let pool = PgPoolOptions::new().max_connections(connections).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model) VALUES ($1, 'Wren', 'claude', 'haiku') RETURNING id")
        .bind(format!("wren-{tag}"))
        .fetch_one(&pool)
        .await?;
    let folder = format!("/workspaces/tasks/{tag}/world");
    let dependent = format!("/workspaces/tasks/{tag}-part/world");
    let session = |role: &'static str, dir: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, working_dir, status)
                 VALUES ($1, $2, 'claude', 'haiku', 'cli', $3, 'active') RETURNING id",
            )
            .bind(agent)
            .bind(role)
            .bind(dir)
            .fetch_one(&pool)
            .await
        }
    };
    let queue = |session: Uuid, kind: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO session_runs (session_id, agent_id, kind, status, prompt, created_at)
                 VALUES ($1, $2, $3, 'queued', 'work', clock_timestamp()) RETURNING id",
            )
            .bind(session)
            .bind(agent)
            .bind(kind)
            .fetch_one(&pool)
            .await
        }
    };
    let finish = |run: Uuid| {
        let pool = pool.clone();
        async move { sqlx::query("UPDATE session_runs SET status = 'completed', finished_at = NOW() WHERE id = $1").bind(run).execute(&pool).await }
    };
    let claimed = || async {
        let mut ids = Vec::new();
        while let Some(run) = store.claim_queued_run("folder-test").await? {
            ids.push(run.id);
        }
        anyhow::Ok(ids)
    };

    let writer = session("task", folder.clone()).await?;
    let resumed = session("task", folder.clone()).await?;
    let review = session("review", folder.clone()).await?;
    let part = session("task", dependent.clone()).await?;

    let first = queue(writer, "task").await?;
    assert!(claimed().await?.contains(&first), "a single quest starts its writer");
    let second = queue(resumed, "followup").await?;
    let reviewing = queue(review, "review").await?;
    let stacked = queue(part, "task").await?;
    let started = claimed().await?;
    assert!(!started.contains(&second), "a second writer waits while another session writes in the same folder");
    assert!(started.contains(&reviewing), "a review only reads, so it runs beside the writer");
    assert!(started.contains(&stacked), "a quest on a dependent branch has its own folder and starts");
    assert_eq!(store.other_folder_writer(&store.get_session(resumed).await?.expect("session")).await?.as_deref().map(|w| w.contains(&first.to_string()[..8])), Some(true));

    let mut listener = sqlx::postgres::PgListener::connect(&url).await?;
    listener.listen("session_runs").await?;
    finish(first).await?;
    let woken = tokio::time::timeout(std::time::Duration::from_secs(5), listener.recv())
        .await
        .map_err(|_| anyhow::anyhow!("writer completion did not wake the local worker"))??;
    assert_eq!(woken.payload(), first.to_string(), "the end of a writer wakes the worker for the one waiting on its folder");
    assert!(claimed().await?.contains(&second), "the waiting writer starts once the folder is free");

    let writer_session = store.get_session(writer).await?.expect("session");
    let other = store.other_folder_writer(&writer_session).await?.expect("the newer writer is another session");
    assert!(other.contains(&second.to_string()[..8]) && other.contains("follow-up"), "{other}");
    assert!(store.other_folder_writer(&store.get_session(resumed).await?.expect("session")).await?.is_none());
    finish(second).await?;
    finish(reviewing).await?;

    let followup = queue(writer, "followup").await?;
    let review_again = queue(review, "review").await?;
    let both = claimed().await?;
    assert!(both.contains(&review_again) && both.contains(&followup), "a follow-up starts while a review runs");
    finish(followup).await?;
    finish(review_again).await?;

    let stale = queue(resumed, "followup").await?;
    let running = queue(writer, "followup").await?;
    sqlx::query("UPDATE session_runs SET status = 'running', started_at = NOW() WHERE id = $1").bind(running).execute(&pool).await?;
    assert!(store.withdraw_queued(stale, "Ana").await?, "a queued run can be withdrawn");
    assert!(!store.withdraw_queued(running, "Ana").await?, "withdrawing never touches a running run");
    assert!(!store.withdraw_queued(stale, "Ana").await?, "a withdrawn run stays withdrawn");
    let (status, error): (String, Option<String>) = sqlx::query_as("SELECT status, error FROM session_runs WHERE id = $1").bind(stale).fetch_one(&pool).await?;
    assert_eq!(status, "cancelled");
    assert!(error.is_some_and(|e| e.contains("Withdrawn by Ana")));
    finish(running).await?;
    assert!(!claimed().await?.contains(&stale), "a withdrawn run never starts");

    let behind = queue(resumed, "followup").await?;
    let publishing = queue(writer, "publish").await?;
    sqlx::query("UPDATE session_runs SET not_before = NOW() + INTERVAL '1 hour' WHERE id = $1").bind(publishing).execute(&pool).await?;
    assert!(!claimed().await?.contains(&behind), "finished work waiting to publish keeps the folder");
    sqlx::query("UPDATE session_runs SET status = 'cancelled' WHERE id = $1").bind(publishing).execute(&pool).await?;
    let checking: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_sessions (agent_id, role, backend, model, working_dir, status, parent_session_id)
         VALUES ($1, 'review', 'claude', 'haiku', $2, 'active', $3) RETURNING id",
    )
    .bind(agent)
    .bind(&folder)
    .bind(writer)
    .fetch_one(&pool)
    .await?;
    let checks = queue(checking, "review").await?;
    sqlx::query("UPDATE session_runs SET not_before = NOW() + INTERVAL '1 hour' WHERE id = $1").bind(checks).execute(&pool).await?;
    let own = queue(writer, "followup").await?;
    let during_review = claimed().await?;
    assert!(!during_review.contains(&behind), "finished work under its automatic review keeps the folder");
    assert!(during_review.contains(&own), "the reviewed session's own follow-up still starts during its review");
    finish(own).await?;
    sqlx::query("UPDATE agent_sessions SET asked_by = '{\"manual\": true}'::jsonb WHERE id = $1").bind(checking).execute(&pool).await?;
    assert!(claimed().await?.contains(&behind), "a review someone asked for by hand never holds back other work");
    finish(behind).await?;
    sqlx::query("UPDATE session_runs SET status = 'cancelled' WHERE id = $1").bind(checks).execute(&pool).await?;

    let main = session("main", folder.clone()).await?;
    assert!(store.hold_folder(&store.get_session(main).await?.expect("session")).await?.is_none(), "only quest folders are held");
    let hold = store.hold_folder(&writer_session).await?.expect("a task folder can be held");
    let handed = queue(resumed, "followup").await?;
    assert!(!claimed().await?.contains(&handed), "a writer waits while the folder is held for a handoff");
    hold.release().await?;
    assert!(claimed().await?.contains(&handed), "it starts once the handoff ends");
    finish(handed).await?;

    let answered = queue(writer, "followup").await?;
    let superseded = queue(writer, "followup").await?;
    let kept = queue(writer, "followup").await?;
    sqlx::query("UPDATE session_runs SET status = 'completed', started_at = NOW(), finished_at = clock_timestamp() WHERE id = $1").bind(answered).execute(&pool).await?;
    let carries_on = |run: Uuid| {
        let pool = pool.clone();
        async move { sqlx::query_scalar::<_, Option<Uuid>>("SELECT carries_on FROM session_runs WHERE id = $1").bind(run).fetch_one(&pool).await }
    };
    assert!(store.withdraw_queued(superseded, "Ana").await?);
    assert_eq!(carries_on(superseded).await?, None, "another queued follow-up still carries the work on");
    assert!(store.withdraw_queued(kept, "Ana").await?);
    assert_eq!(carries_on(kept).await?, Some(answered), "withdrawing the last follow-up hands the finished one back to be carried on");
    assert!(store.carry_on_candidates(Some(kept), true).await?.is_empty(), "a device only takes work from sessions on a device");
    let carry = store.claim_carry_on(kept, false).await?.expect("the local worker claims the handoff");
    assert_eq!(carry.prior(), answered);
    carry.release().await?;
    assert_eq!(carries_on(kept).await?, Some(answered), "an unfinished handoff stays available for retry");
    let carry = store.claim_carry_on(kept, false).await?.expect("the local worker retries the handoff");
    carry.complete().await?;
    assert!(store.carry_on_candidates(Some(kept), false).await?.is_empty(), "successful work clears the handoff");

    let concurrent_answer = queue(writer, "followup").await?;
    let concurrent_first = queue(writer, "followup").await?;
    let concurrent_second = queue(writer, "followup").await?;
    sqlx::query("UPDATE session_runs SET status = 'completed', started_at = NOW(), finished_at = clock_timestamp() WHERE id = $1")
        .bind(concurrent_answer)
        .execute(&pool)
        .await?;
    let (first, second) = tokio::join!(
        store.withdraw_queued(concurrent_first, "Ana"),
        store.withdraw_queued(concurrent_second, "Ana"),
    );
    assert!(first? && second?);
    let marked = [carries_on(concurrent_first).await?, carries_on(concurrent_second).await?];
    assert_eq!(marked.iter().filter(|prior| **prior == Some(concurrent_answer)).count(), 1, "the final concurrent withdrawal carries the completed work on");
    let waiting_for_carry = queue(resumed, "followup").await?;
    assert!(!claimed().await?.contains(&waiting_for_carry), "another session waits while the completed follow-up is carried on");
    let marked_run = if marked[0].is_some() { concurrent_first } else { concurrent_second };
    let mut carry_listener = sqlx::postgres::PgListener::connect(&url).await?;
    carry_listener.listen("session_runs").await?;
    store.claim_carry_on(marked_run, false).await?.expect("the handoff is claimable").complete().await?;
    let wake = tokio::time::timeout(std::time::Duration::from_secs(5), carry_listener.recv())
        .await
        .map_err(|_| anyhow::anyhow!("clearing the carry marker did not wake the local worker"))??;
    assert_eq!(wake.payload(), marked_run.to_string(), "clearing the handoff wakes the next writer");
    assert!(claimed().await?.contains(&waiting_for_carry), "the next session starts after the handoff succeeds");
    finish(waiting_for_carry).await?;
    Ok(())
}

#[tokio::test]
async fn switching_cli_and_model_clamps_stored_effort_and_reasoning_effort() -> anyhow::Result<()> {
    let Some(url) = crate::test_db::url().await? else {
        return Ok(());
    };
    let pool = PgPoolOptions::new().max_connections(test_connections()).connect(&url).await?;
    let store = WorldStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string();
    let user: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Tester') RETURNING id")
        .bind(format!("clamp-{tag}@example.com"))
        .fetch_one(&pool)
        .await?;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Forge', 'codex', 'gpt-5.4', $2) RETURNING id",
    )
    .bind(format!("forge-clamp-{tag}"))
    .bind(user)
    .fetch_one(&pool)
    .await?;
    let inbox_id: i64 = sqlx::query_scalar(
        "INSERT INTO agent_inbox (agent_id, kind, status, payload)
         VALUES ($1, 'message', 'pending', $2) RETURNING id",
    )
    .bind(agent_id)
    .bind(json!({ "body": "hello", "options": { "effort": "minimal" } }))
    .fetch_one(&pool)
    .await?;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, assigned_agent_id, title, status, persistent_config)
         VALUES ($1, $2, 'Bench', 'todo', $3) RETURNING id",
    )
    .bind(user)
    .bind(agent_id)
    .bind(json!({ "reasoning_effort": "minimal" }))
    .fetch_one(&pool)
    .await?;
    let pinned_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_tasks (user_id, assigned_agent_id, title, status, persistent_config, attempts, attempt_variants)
         VALUES ($1, $2, 'Codex Bench', 'todo', $3, 1, $4) RETURNING id",
    )
    .bind(user)
    .bind(agent_id)
    .bind(json!({ "reasoning_effort": "minimal" }))
    .bind(json!([{ "cli": "codex", "model": "gpt-5.4" }]))
    .fetch_one(&pool)
    .await?;

    let initial = store
        .update_agent(
            agent_id,
            &AgentUpdate { reasoning_effort: Some(json!("minimal")), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(initial.reasoning_effort.as_deref(), Some("minimal"));

    let switched = store
        .update_agent(
            agent_id,
            &AgentUpdate {
                cli: Some("omp".into()),
                model: Some("google-vertex/gemini-4-neon".into()),
                ..Default::default()
            },
        )
        .await?
        .expect("agent");
    assert_eq!(switched.reasoning_effort.as_deref(), Some("low"));

    let clamped_high = store
        .update_agent(
            agent_id,
            &AgentUpdate { reasoning_effort: Some(json!("xhigh")), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(clamped_high.reasoning_effort.as_deref(), Some("high"));

    let cleared = store
        .update_agent(
            agent_id,
            &AgentUpdate { reasoning_effort: Some(Value::Null), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(cleared.reasoning_effort, None);

    let set_again = store
        .update_agent(
            agent_id,
            &AgentUpdate { reasoning_effort: Some(json!("medium")), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(set_again.reasoning_effort.as_deref(), Some("medium"));
    let cleared_default = store
        .update_agent(
            agent_id,
            &AgentUpdate { reasoning_effort: Some(json!("default")), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(cleared_default.reasoning_effort, None);

    let inbox_payload: Value = sqlx::query_scalar("SELECT payload FROM agent_inbox WHERE id = $1")
        .bind(inbox_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(inbox_payload["options"]["effort"], "low");

    let task_cfg: Value = sqlx::query_scalar("SELECT persistent_config FROM agent_tasks WHERE id = $1")
        .bind(task_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(task_cfg["reasoning_effort"], "low");

    let pinned_cfg: Value = sqlx::query_scalar("SELECT persistent_config FROM agent_tasks WHERE id = $1")
        .bind(pinned_task_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(pinned_cfg["reasoning_effort"], "minimal", "tasks pinned to codex keep minimal");

    let runner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO world_runners (owner_user_id, name, platform, token_hash, status, capabilities, last_seen_at)
         VALUES ($1, 'effort-mac', 'macos', $2, 'online', $3, NOW()) RETURNING id",
    )
    .bind(user)
    .bind([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat())
    .bind(json!({
        "efforts": {
            "claude": { "opus": ["low", "medium", "high"], "haiku": [] }
        }
    }))
    .fetch_one(&pool)
    .await?;
    sqlx::query("UPDATE agent_profiles SET runner_id = $2 WHERE id = $1")
        .bind(agent_id)
        .bind(runner_id)
        .execute(&pool)
        .await?;
    let runner_clamped = store
        .update_agent(
            agent_id,
            &AgentUpdate {
                cli: Some("claude".into()),
                model: Some("opus".into()),
                reasoning_effort: Some(json!("max")),
                ..Default::default()
            },
        )
        .await?
        .expect("agent");
    assert_eq!(runner_clamped.reasoning_effort.as_deref(), Some("high"));

    let haiku_cleared = store
        .update_agent(
            agent_id,
            &AgentUpdate {
                model: Some("haiku".into()),
                ..Default::default()
            },
        )
        .await?
        .expect("agent");
    assert_eq!(haiku_cleared.reasoning_effort, None);

    store
        .set_omp_config(
            agent_id,
            Some(
                "providers:\n  custom:\n    models:\n      - id: deep\n        reasoning: true\n        thinking:\n          efforts: [low, high, max]\n      - id: plain\n        reasoning: false\n",
            ),
        )
        .await?;
    let omp_max = store
        .update_agent(
            agent_id,
            &AgentUpdate {
                cli: Some("omp".into()),
                model: Some("custom/deep".into()),
                reasoning_effort: Some(json!("max")),
                ..Default::default()
            },
        )
        .await?
        .expect("agent");
    assert_eq!(omp_max.reasoning_effort.as_deref(), Some("max"));

    let omp_plain = store
        .update_agent(
            agent_id,
            &AgentUpdate { model: Some("custom/plain".into()), ..Default::default() },
        )
        .await?
        .expect("agent");
    assert_eq!(omp_plain.reasoning_effort, None);

    sqlx::query("DELETE FROM agent_omp_configs WHERE agent_id = $1").bind(agent_id).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_tasks WHERE id IN ($1, $2)").bind(task_id).bind(pinned_task_id).execute(&pool).await?;
    sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent_id).execute(&pool).await?;
    sqlx::query("DELETE FROM world_runners WHERE id = $1").bind(runner_id).execute(&pool).await?;
    sqlx::query("DELETE FROM users WHERE id = $1").bind(user).execute(&pool).await?;
    Ok(())
}
