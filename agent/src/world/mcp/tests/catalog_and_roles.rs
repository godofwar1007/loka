#[allow(unused_imports)]
use super::*;

pub(super) fn offline_server(configure: impl FnOnce(Server) -> Server) -> Server {
    let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://loka@127.0.0.1:1/none").expect("lazy pool");
    let store = WorldStore::new(pool.clone());
    let caller: WorldAgent = serde_json::from_value(json!({
        "id": Uuid::new_v4(), "slug": "main", "name": "Main", "avatar_emoji": "a", "cli": "claude", "model": "sonnet",
        "role": "worker", "look": null, "gear": null, "status": "idle", "visibility": "private", "tags": [],
        "created_at": chrono::Utc::now(), "revoked_powers": [], "is_main": true, "jobs": [], "owner_user_id": Uuid::new_v4()
    }))
    .expect("agent");
    configure(Server::new(store, Database::from_pool(pool), caller))
}

#[tokio::test]
async fn scheduled_check_enforces_agent_permissions_and_fails_closed() {
    let normal = offline_server(|s| s.in_scheduled_check());
    for allowed in [
        "list_tasks",
        "list_reports",
        "list_items",
        "list_schedules",
        "list_feeds",
        "read_channel",
        "recent_events",
        "kit",
        "search_catalog",
        "devices",
        "list_devices",
        "read_canvas",
        "list_connections",
        "calendar_list_events",
        "calendar_get_event",
        "gmail_search",
        "gmail_read_message",
    ] {
        assert!(normal.allows(allowed), "{allowed} should be allowed for read-only scheduled checks");
    }
    for blocked in [
        "create_task",
        "cancel_task",
        "delete_task",
        "remove_agent",
        "message_agent",
        "post_to_channel",
        "slack_post",
        "write_report",
        "update_report",
        "delete_report",
        "create_schedule",
        "update_schedule",
        "delete_schedule",
        "test_schedule",
        "start_task",
        "offer_memory",
        "offer_rule",
        "offer_outcome",
        "require_user_input",
        "resolve_user_input",
        "install_mcp_server",
        "install_catalog_item",
        "set_approval_mode",
        "set_rule",
        "nonexistent_unequipped_tool",
        "calendar_create_event",
        "gmail_create_draft",
        "grant_connection_to_agent",
    ] {
        assert!(!normal.allows(blocked), "{blocked} must be refused in scheduled checks");
    }

    let read_only = offline_server(|s| s.in_scheduled_check().read_only());
    assert!(read_only.allows("list_tasks"));
    assert!(!read_only.allows("create_task"), "read_only agent cannot run write tools in scheduled check");

    let shared = offline_server(|s| s.in_scheduled_check().on_shared_device());
    assert!(!shared.allows("list_tasks"), "shared device must refuse scheduled tool checks");

    let revoked = offline_server(|mut s| {
        s.caller.revoked_powers = vec![powers::SCHEDULES.to_string(), powers::FEEDS.to_string()];
        s.in_scheduled_check()
    });
    assert!(!revoked.allows("list_schedules"), "revoked power tool must be refused");
    assert!(!revoked.allows("list_feeds"), "revoked feeds power must be refused");

    let refused = normal
        .jsonrpc(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "create_task", "arguments": {} }
        }))
        .await
        .expect("jsonrpc response");

    assert_eq!(refused["result"]["isError"], json!(true));
    assert!(
        refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("not permitted"),
        "unexpected jsonrpc refusal: {refused}"
    );
}

#[test]
fn connection_gate_requires_private_turn_unless_scheduled_check() {
    assert!(connection_gate_check(false, true, false, true).is_ok());
    assert!(connection_gate_check(false, false, false, true).is_err());
    assert!(connection_gate_check(false, true, true, true).is_err());
    assert!(connection_gate_check(false, true, false, false).is_err());
    assert!(connection_gate_check(true, true, true, false).is_ok());
    assert!(connection_gate_check(true, false, false, false).is_err());
}

fn role_servers() -> Vec<(ToolRole, Server)> {
    vec![
        (ToolRole::Main, offline_server(|server| server)),
        (ToolRole::Quest, offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only().asking(true))),
        (ToolRole::Quick, offline_server(|server| server.in_quick(Some(Uuid::new_v4())))),
        (ToolRole::Aside, offline_server(|server| server.in_aside(true, None))),
    ]
}

fn tokens(tools: &[Value]) -> usize {
    tools.iter().map(tool_catalog::approx_tokens).sum()
}

fn native_tokens(catalog: &Catalog) -> usize {
    let listed = catalog.listed();
    let core: Vec<Value> = listed.iter().filter(|tool| tool.get("_meta").is_some()).cloned().collect();
    let deferred_names: String = listed.iter().filter(|tool| tool.get("_meta").is_none()).filter_map(|tool| tool["name"].as_str()).collect::<Vec<_>>().join("\n");
    tokens(&core) + deferred_names.len().div_ceil(4)
}

#[tokio::test]
async fn schema_tokens_per_role_before_and_after() {
    println!("| role | tools | full | native (core + names) | index |");
    for (role, server) in role_servers() {
        let full = server.catalog(Some(Delivery::Full));
        let native = server.catalog(Some(Delivery::Native));
        let index = server.catalog(Some(Delivery::Index));
        let (full_t, native_t, index_t) = (tokens(&full.listed()), native_tokens(&native), tokens(&index.listed()));
        println!("| {role:?} | {} | {full_t} | {native_t} | {index_t} |", full.listed().len());
        assert!(index_t * 5 < full_t * 2, "{role:?}: index {index_t} vs full {full_t}");
        assert!(native_t * 5 < full_t * 2, "{role:?}: native {native_t} vs full {full_t}");
        let names: Vec<String> = index.listed().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for core in tool_catalog::core(role) {
            assert!(full.contains(core) == names.iter().any(|n| n == core), "{role:?} core {core} must be listed exactly when allowed");
        }
    }
}

#[tokio::test]
async fn every_tool_stays_reachable_through_the_index_for_every_role() {
    for (role, server) in role_servers() {
        let index = server.catalog(Some(Delivery::Index));
        let listed: Vec<String> = index.listed().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        let everything = server.catalog(Some(Delivery::Full)).listed();
        let found = index.find("");
        for tool in &everything {
            let name = tool["name"].as_str().unwrap();
            assert!(listed.iter().any(|n| n == name) || found.contains(&format!("- {name}: ")), "{role:?}: {name} is neither loaded nor indexed");
            assert!(index.find(&format!("select:{name}")).contains(&format!("## {name}\n")), "{role:?}: select:{name} found nothing");
        }
    }
}

async fn call_through(server: &Server, delivery: Delivery, name: &str, arguments: Value) -> (String, bool) {
    let mut request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } });
    delivery.stamp(&mut request);
    let response = server.jsonrpc(&request).await.expect("response");
    (response["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string(), response["result"]["isError"].as_bool().unwrap_or(false))
}

#[tokio::test]
async fn use_tool_runs_a_deferred_tool_through_the_normal_path() {
    let direct = call_through(&offline_server(|server| server), Delivery::Full, "show_ui", json!({})).await;
    let wrapped = call_through(&offline_server(|server| server), Delivery::Index, "use_tool", json!({ "name": "show_ui", "arguments": {} })).await;
    assert_eq!(direct, wrapped);
    assert!(wrapped.1 && wrapped.0.contains("summary is required"), "{wrapped:?}");
    let as_text = call_through(&offline_server(|server| server), Delivery::Index, "use_tool", json!({ "name": "show_ui", "arguments": "{}" })).await;
    assert_eq!(as_text, wrapped);
}

#[tokio::test]
async fn jsonrpc_runs_pre_and_post_tool_hooks_end_to_end() {
    let run_id = Uuid::new_v4();
    let server = offline_server(|server| server.in_run(Some(run_id)));

    let bad_shape = call_through(&server, Delivery::Full, "show_ui", json!(["not", "an", "object"])).await;
    assert!(bad_shape.1 && bad_shape.0.contains("JSON object"), "{bad_shape:?}");

    let nul_arg = call_through(&server, Delivery::Full, "show_ui", json!({ "summary": "hi\0there" })).await;
    assert!(nul_arg.1 && nul_arg.0.contains("NUL byte"), "{nul_arg:?}");

    let fail_1 = call_through(&server, Delivery::Full, "show_ui", json!({})).await;
    let fail_2 = call_through(&server, Delivery::Full, "show_ui", json!({})).await;
    let fail_3 = call_through(&server, Delivery::Full, "show_ui", json!({})).await;
    assert!(fail_1.1 && !fail_1.0.contains("[hint:"), "{fail_1:?}");
    assert!(fail_2.1 && !fail_2.0.contains("[hint:"), "{fail_2:?}");
    assert!(fail_3.1 && fail_3.0.contains("failed 3 times in a row"), "{fail_3:?}");

    super::super::hooks::clear_run_state(run_id);
    let after_clear = call_through(&server, Delivery::Full, "show_ui", json!({})).await;
    assert!(after_clear.1 && !after_clear.0.contains("[hint:"), "{after_clear:?}");
    super::super::hooks::clear_run_state(run_id);
}

#[tokio::test]
async fn deferral_never_widens_what_a_role_may_call() {
    let quest = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    let direct = call_through(&quest, Delivery::Full, "create_task", json!({ "title": "x", "description": "y" })).await;
    let wrapped = call_through(&quest, Delivery::Index, "use_tool", json!({ "name": "create_task", "arguments": { "title": "x", "description": "y" } })).await;
    assert_eq!(direct, wrapped);
    assert!(wrapped.1 && wrapped.0.contains("not available in task sessions"), "{wrapped:?}");
    let found = call_through(&quest, Delivery::Index, "find_tools", json!({ "query": "create task" })).await;
    assert!(!found.0.contains("## create_task"), "{found:?}");
    let aside = offline_server(|server| server.in_aside(true, None));
    let hidden = call_through(&aside, Delivery::Index, "use_tool", json!({ "name": "start_task", "arguments": {} })).await;
    assert!(hidden.1 && hidden.0.contains("not available in an aside"), "{hidden:?}");
    let quick = offline_server(|server| server.in_quick(Some(Uuid::new_v4())));
    let notes = call_through(&quick, Delivery::Index, "use_tool", json!({ "name": "update_my_notes", "arguments": { "body": "x" } })).await;
    assert!(notes.1 && notes.0.contains("not available in a quick chat"), "{notes:?}");
}

#[tokio::test]
async fn a_wrong_tool_name_gets_close_names_not_a_dead_end() {
    let server = offline_server(|server| server);
    let (text, is_error) = call_through(&server, Delivery::Index, "use_tool", json!({ "name": "make_canvas", "arguments": {} })).await;
    assert!(is_error && text.contains("create_canvas") && text.contains("find_tools"), "{text}");
    let (nested, nested_error) = call_through(&server, Delivery::Index, "use_tool", json!({ "name": "use_tool" })).await;
    assert!(nested_error && nested.contains("no Loka tool named"), "{nested}");
    let (miss, miss_error) = call_through(&server, Delivery::Index, "find_tools", json!({ "query": "zzzzzz" })).await;
    assert!(!miss_error && miss.contains("- create_canvas: "), "{miss}");
}

#[tokio::test]
async fn a_plain_call_of_an_unknown_name_under_the_index_gets_close_names() {
    let server = offline_server(|server| server);
    let (text, is_error) = call_through(&server, Delivery::Index, "make_canvas", json!({})).await;
    assert!(is_error && text.contains("create_canvas") && text.contains("find_tools"), "{text}");
    let (listed, listed_error) = call_through(&server, Delivery::Index, "features", json!({ "feature": "tools" })).await;
    assert!(!listed_error && listed.contains("find_tools"), "{listed}");
}

#[tokio::test]
async fn main_tools_list_is_canonically_sorted_and_includes_notes_and_skill_readers() {
    let server = offline_server(|server| server);
    let mut req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    Delivery::Index.stamp(&mut req);
    let first = server.jsonrpc(&req).await.expect("first list");
    let second = server.jsonrpc(&req).await.expect("second list");
    assert_eq!(first, second);
    let names: Vec<&str> = first["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"create_task"), "{names:?}");
    assert!(names.contains(&"read_my_notes"), "{names:?}");
    assert!(names.contains(&"read_skill"), "{names:?}");
    let core_names: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| *name != tool_catalog::FIND_TOOLS && *name != tool_catalog::USE_TOOL)
        .collect();
    let mut sorted = core_names.clone();
    sorted.sort();
    assert_eq!(core_names, sorted, "core tool order must be canonical across turns");
}

#[tokio::test]
async fn jsonrpc_protocol_and_role_visibility_matrix_covers_all_tool_roles() {
    let main = offline_server(|s| s);
    let init = main
        .jsonrpc(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
        .await
        .expect("init response");
    assert_eq!(init["result"]["serverInfo"]["name"], "world");
    let ping = main.jsonrpc(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" })).await.expect("ping");
    assert_eq!(ping["result"], json!({}));
    assert!(main.jsonrpc(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await.is_none());
    let unknown = main.jsonrpc(&json!({ "jsonrpc": "2.0", "id": 3, "method": "bogus/method" })).await.expect("err");
    assert_eq!(unknown["error"]["code"], -32601);

    let roles: Vec<(ToolRole, Server, &[&str], &[&str])> = vec![
        (ToolRole::Main, offline_server(|s| s), &["create_task", "update_my_notes", "features"], &[]),
        (
            ToolRole::Quest,
            offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only()),
            &["my_quest", "submit_report", "message_agent"],
            &["create_task", "update_my_notes", "start_task"],
        ),
        (
            ToolRole::Review,
            offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).in_review()),
            &["submit_verdict", "report_harness_issue"],
            &["create_task", "submit_report", "read_my_notes", "my_quest"],
        ),
        (
            ToolRole::Quick,
            offline_server(|s| s.in_quick(Some(Uuid::new_v4()))),
            &["list_tasks", "features"],
            &["update_my_notes", "start_task", "offer_rule", "offer_outcome", "require_user_input", "resolve_user_input"],
        ),
        (
            ToolRole::Aside,
            offline_server(|s| s.in_aside(true, None)),
            &["list_tasks", "features"],
            &["start_task", "offer_rule", "offer_outcome", "require_user_input", "resolve_user_input"],
        ),
    ];

    for (expected_role, server, required, forbidden) in roles {
        assert_eq!(server.tool_role(), expected_role);
        let mut req = json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" });
        Delivery::Full.stamp(&mut req);
        let resp = server.jsonrpc(&req).await.expect("tools/list");
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for tool_name in required {
            assert!(names.contains(tool_name), "{expected_role:?}: missing required tool {tool_name} in {names:?}");
        }
        for tool_name in forbidden {
            assert!(!names.contains(tool_name), "{expected_role:?}: leaked forbidden tool {tool_name}");
        }
    }
}

#[tokio::test]
async fn jsonrpc_role_scoping_rejects_forbidden_tools_across_all_roles_and_deliveries() {
    let cases: Vec<(ToolRole, Server, &str)> = vec![
        (
            ToolRole::Quest,
            offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only()),
            "create_task",
        ),
        (
            ToolRole::Review,
            offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).in_review()),
            "submit_report",
        ),
        (
            ToolRole::Quick,
            offline_server(|s| s.in_quick(Some(Uuid::new_v4()))),
            "update_my_notes",
        ),
        (
            ToolRole::Aside,
            offline_server(|s| s.in_aside(true, None)),
            "start_task",
        ),
    ];
    for (role, server, forbidden_tool) in cases {
        assert_eq!(server.tool_role(), role);
        let full = call_through(&server, Delivery::Full, forbidden_tool, json!({})).await;
        assert!(full.1, "{role:?} Full must reject {forbidden_tool}: {full:?}");
        let indexed = call_through(&server, Delivery::Index, "use_tool", json!({ "name": forbidden_tool, "arguments": {} })).await;
        assert!(indexed.1, "{role:?} Index use_tool must reject {forbidden_tool}: {indexed:?}");
    }
}

#[tokio::test]
async fn jsonrpc_argument_validation_and_hook_invocation_apply_across_all_tool_roles() {
    struct RoleHookCase {
        role: ToolRole,
        make_server: fn(Uuid) -> Server,
        tool_name: &'static str,
        invalid_args: Value,
    }

    let role_cases = [
        RoleHookCase {
            role: ToolRole::Main,
            make_server: |run_id| offline_server(|s| s.in_run(Some(run_id))),
            tool_name: "show_ui",
            invalid_args: json!({}),
        },
        RoleHookCase {
            role: ToolRole::Quest,
            make_server: |run_id| offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only().in_run(Some(run_id))),
            tool_name: "submit_report",
            invalid_args: json!({}),
        },
        RoleHookCase {
            role: ToolRole::Review,
            make_server: |run_id| offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).in_review().in_run(Some(run_id))),
            tool_name: "submit_verdict",
            invalid_args: json!({}),
        },
        RoleHookCase {
            role: ToolRole::Quick,
            make_server: |run_id| offline_server(|s| s.in_quick(Some(Uuid::new_v4())).in_run(Some(run_id))),
            tool_name: "show_ui",
            invalid_args: json!({}),
        },
        RoleHookCase {
            role: ToolRole::Aside,
            make_server: |run_id| offline_server(|s| s.in_aside(true, None).in_run(Some(run_id))),
            tool_name: "show_ui",
            invalid_args: json!({}),
        },
    ];

    for case in role_cases {
        let run_id = Uuid::new_v4();
        let server = (case.make_server)(run_id);
        assert_eq!(server.tool_role(), case.role);

        let non_obj = call_through(&server, Delivery::Full, case.tool_name, json!(["bad"])).await;
        assert!(non_obj.1 && non_obj.0.contains("JSON object"), "{:?}/{}: {non_obj:?}", case.role, case.tool_name);

        let nul = call_through(&server, Delivery::Full, case.tool_name, json!({ "summary": "bad\0byte" })).await;
        assert!(nul.1 && nul.0.contains("NUL byte"), "{:?}/{}: {nul:?}", case.role, case.tool_name);

        let _ = call_through(&server, Delivery::Full, case.tool_name, case.invalid_args.clone()).await;
        let _ = call_through(&server, Delivery::Full, case.tool_name, case.invalid_args.clone()).await;
        let third = call_through(&server, Delivery::Full, case.tool_name, case.invalid_args).await;
        assert!(
            third.1 && third.0.contains("failed 3 times in a row"),
            "{:?}/{}: post-tool repeat-failure hook did not fire: {third:?}",
            case.role,
            case.tool_name
        );
        super::super::hooks::clear_run_state(run_id);
    }
}

#[test]
fn read_skill_validates_names_and_confines_notes_to_caller() {
    for bad in ["", "  ", "/etc/passwd", "../secret", "a/b", "a\\b", ".hidden", "foo..bar", "bad\0name", "path/to/priya-notes.md"] {
        assert!(super::validate_skill_name(bad).is_err(), "must reject {bad:?}");
    }
    assert_eq!(super::validate_skill_name("priya-3-notes").unwrap(), "priya-3-notes");
    assert_eq!(super::validate_skill_name(" priya-3-notes.md ").unwrap(), "priya-3-notes");
    assert_eq!(super::validate_skill_name("browser").unwrap(), "browser");

    let own_id = Uuid::new_v4();
    let other_notes_id = Uuid::new_v4();
    let global_id = Uuid::new_v4();
    let mk = |id: Uuid, name: &str, body: &str| loka_shared::world::SkillEntry {
        id,
        name: name.to_string(),
        description: format!("Desc for {name}"),
        body: body.to_string(),
        source_url: None,
        scope: "agent".to_string(),
        enabled: true,
        created_at: chrono::Utc::now(),
    };
    let skills = vec![
        mk(own_id, "abhi-notes", "---\nname: abhi-notes\ndescription: notes\n---\nmy state"),
        mk(other_notes_id, "other-notes", "---\nname: other-notes\ndescription: secret\n---\nprivate"),
        mk(global_id, "repo-team", "How to split repo work."),
    ];
    let own = super::select_readable_skill(&skills, "abhi-notes", Some(own_id)).unwrap();
    assert_eq!(own.id, own_id);
    assert_eq!(super::format_skill_markdown(own), own.body);

    let global = super::select_readable_skill(&skills, "REPO-TEAM", Some(own_id)).unwrap();
    assert_eq!(global.id, global_id);
    let formatted = super::format_skill_markdown(global);
    assert!(formatted.starts_with("---\nname: \"repo-team\"\n") && formatted.contains("How to split repo work."), "{formatted}");

    let err = super::select_readable_skill(&skills, "other-notes", Some(own_id)).unwrap_err().to_string();
    assert!(err.contains("only your own notes"), "{err}");

    let missing = super::select_readable_skill(&skills, "unassigned-skill", Some(own_id)).unwrap_err().to_string();
    assert!(missing.contains("abhi-notes") && missing.contains("repo-team") && !missing.contains("other-notes"), "{missing}");
}

#[tokio::test]
async fn hidden_aliases_are_dispatched_under_the_index_exactly_as_they_are_directly() {
    let server = offline_server(|server| server);
    assert!(!server.catalog(Some(Delivery::Index)).contains("practice_check"));
    let direct = call_through(&server, Delivery::Full, "practice_check", json!({})).await;
    let wrapped = call_through(&offline_server(|server| server), Delivery::Index, "use_tool", json!({ "name": "practice_check", "arguments": {} })).await;
    let plain = call_through(&offline_server(|server| server), Delivery::Index, "practice_check", json!({})).await;
    assert_eq!(direct, wrapped);
    assert_eq!(direct, plain);
    assert!(direct.1 && !direct.0.contains("no Loka tool"), "{direct:?}");
}

#[tokio::test]
async fn every_core_tool_is_a_real_tool_of_its_role() {
    for (role, server) in role_servers() {
        let names: Vec<String> = server.listed_tools().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for core in tool_catalog::core(role) {
            assert!(names.iter().any(|n| n == core), "{role:?} core names {core}, which the role does not have");
        }
    }
}

#[tokio::test]
async fn native_and_full_ignore_the_meta_tools() {
    let server = offline_server(|server| server);
    for delivery in [Delivery::Full, Delivery::Native] {
        let mut list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        delivery.stamp(&mut list);
        let listed = server.jsonrpc(&list).await.unwrap();
        let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(!names.contains(&"find_tools") && !names.contains(&"use_tool") && names.contains(&"create_canvas"), "{delivery:?}");
    }
}

#[tokio::test]
async fn the_delivery_on_the_request_wins_over_the_default() {
    let server = offline_server(|server| server.delivering(Delivery::Full));
    let mut list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    Delivery::Index.stamp(&mut list);
    let listed = server.jsonrpc(&list).await.unwrap();
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"find_tools") && names.len() < 20, "{names:?}");
    let plain = server.jsonrpc(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await.unwrap();
    assert!(plain["result"]["tools"].as_array().unwrap().len() > 100);
}

#[test]
fn tool_result_content_preserves_json_and_appends_meter_to_text() {
    let meter = "[meter: 4 tools · ctx 28% · $0.42 · 6m12s · budget $4.58 / 6 wakes left]";
    let plain = tool_result_content("Updated milestone 1.".into(), Some(meter));
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0]["text"], format!("Updated milestone 1.\n\n{meter}"));

    let obj_text = r#"{"id":"abc","ok":true}"#.to_string();
    let obj = tool_result_content(obj_text.clone(), Some(meter));
    assert_eq!(obj.len(), 2);
    assert_eq!(obj[0]["text"], obj_text);
    assert!(serde_json::from_str::<Value>(obj[0]["text"].as_str().unwrap()).is_ok());
    assert_eq!(obj[1]["text"], meter);

    let arr_text = r#"[1, 2, 3]"#.to_string();
    let arr = tool_result_content(arr_text.clone(), Some(meter));
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["text"], arr_text);
    assert_eq!(arr[1]["text"], meter);

    let none = tool_result_content("Plain text".into(), None);
    assert_eq!(none.len(), 1);
    assert_eq!(none[0]["text"], "Plain text");
}

#[tokio::test]
async fn submit_report_verdict_and_harness_issue_are_scoped_to_their_roles() {
    let names = |server: &Server| server.listed_tools().iter().filter_map(|tool| tool["name"].as_str().map(String::from)).collect::<Vec<_>>();
    let quest = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    let quest_names = names(&quest);
    assert!(quest_names.iter().any(|n| n == "submit_report"));
    assert!(quest_names.iter().any(|n| n == "report_harness_issue"));
    assert!(!quest_names.iter().any(|n| n == "submit_verdict"));

    let review = offline_server(|server| server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).in_review());
    let mut review_names = names(&review);
    review_names.sort();
    assert_eq!(review_names, vec!["report_harness_issue".to_string(), "submit_verdict".to_string()]);
    assert!(!review.allows("write_report"));
    assert!(!review.allows("submit_report"));
    assert!(!review.allows("ask_to_run"));

    let main = offline_server(|server| server);
    let main_names = names(&main);
    assert!(!main_names.iter().any(|n| n == "submit_report"));
    assert!(!main_names.iter().any(|n| n == "submit_verdict"));
    assert!(!main_names.iter().any(|n| n == "report_harness_issue"));

    assert!(meter_silent_for("submit_report"));
    assert!(meter_silent_for("submit_verdict"));
    assert!(meter_silent_for("report_harness_issue"));
    assert!(meter_silent_for("find_tools"));
    assert!(!meter_silent_for("my_quest"));
}

#[tokio::test]
async fn kit_catalog_tools_respect_roles_and_install_power() {
    let main = offline_server(|s| s);
    assert!(main.allows("search_catalog"));
    assert!(main.allows("install_catalog_item"));
    assert!(main.tools().iter().any(|t| t["name"] == "search_catalog"));
    assert!(main.tools().iter().any(|t| t["name"] == "install_catalog_item"));

    let quest = offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    assert!(quest.allows("search_catalog"));
    assert!(!quest.allows("install_catalog_item"));

    let no_install = offline_server(|mut s| {
        s.caller.revoked_powers = vec![powers::INSTALL.to_string()];
        s
    });
    assert!(no_install.tools().iter().any(|t| t["name"] == "search_catalog"));
    assert!(!no_install.tools().iter().any(|t| t["name"] == "install_catalog_item"));
    assert!(no_install.require(powers::INSTALL).is_err());
    let idx = no_install.catalog(Some(Delivery::Index));
    assert!(idx.find("select:search_catalog").contains("## search_catalog\n"));
    assert!(!idx.find("select:install_catalog_item").contains("## install_catalog_item\n"));
}
#[tokio::test]
async fn list_devices_is_read_only_and_discoverable_in_catalog() {
    let main = offline_server(|s| s);
    assert!(main.tools().iter().any(|t| t["name"] == "list_devices"));
    let idx = main.catalog(Some(Delivery::Index));
    assert!(idx.find("select:list_devices").contains("## list_devices\n"));
    assert!(idx.find("t3code tailscale devices").contains("list_devices"));

    let quest = offline_server(|s| s.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only());
    assert!(quest.allows("list_devices"));
}

#[tokio::test]
async fn list_devices_enforces_org_isolation() {
    let Some(pool) = loka_shared::test_db::connect().await.unwrap() else { return };
    let store = WorldStore::new(pool.clone());
    let runners = loka_shared::runners::RunnerStore::new(pool.clone());
    let tag = Uuid::new_v4().simple().to_string()[..12].to_string();
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, world_role) VALUES ($1, 'ListDevOwner', 'admin') RETURNING id")
        .bind(format!("list-dev-{tag}@example.test"))
        .fetch_one(&pool)
        .await
        .unwrap();
    let org_a: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'ListDev A', $2) RETURNING id")
        .bind(format!("list-dev-a-{tag}"))
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
    let org_b: Uuid = sqlx::query_scalar("INSERT INTO orgs (slug, name, created_by) VALUES ($1, 'ListDev B', $2) RETURNING id")
        .bind(format!("list-dev-b-{tag}"))
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
    let bridge = runners
        .register(owner, &loka_shared::runners::CreateRunner { name: format!("Mac {tag}"), platform: "macos".into() })
        .await
        .unwrap()
        .runner;
    runners.heartbeat(bridge.id, &json!({})).await.unwrap();
    let t3_a = runners
        .register_t3_device(
            owner,
            org_a,
            &loka_shared::runners::CreateT3Device {
                name: format!("Devbox A {tag}"),
                bridge_runner_id: Some(bridge.id),
                remote_url: format!("https://a-{tag}.tailnet.ts.net"),
                remote_environment_id: Some(format!("env-a-{tag}")),
            },
        )
        .await
        .unwrap()
        .runner;
    runners
        .heartbeat(
            t3_a.id,
            &json!({
                "backends": { "claude": true, "codex": true },
                "models": { "claude": ["sonnet-4"] },
                "projects": [{ "id": "p1", "name": "world", "path": "/repo/world" }],
            }),
        )
        .await
        .unwrap();

    let caller_for = |org_id: Uuid| -> Server {
        let mut caller: WorldAgent = serde_json::from_value(json!({
            "id": Uuid::new_v4(), "slug": "main", "name": "Main", "avatar_emoji": "a", "cli": "claude", "model": "sonnet",
            "role": "worker", "look": null, "gear": null, "status": "idle", "visibility": "private", "tags": [],
            "created_at": chrono::Utc::now(), "revoked_powers": [], "is_main": true, "jobs": [], "owner_user_id": owner
        }))
        .unwrap();
        caller.org_id = Some(org_id);
        Server::new(store.clone(), Database::from_pool(pool.clone()), caller)
    };

    let res_a: Value = serde_json::from_str(&caller_for(org_a).call("list_devices", &json!({})).await.unwrap()).unwrap();
    let devices_a = res_a["devices"].as_array().unwrap();
    let found_a = devices_a.iter().find(|d| d["id"] == t3_a.id.to_string()).expect("Org A should see its T3 device");
    assert_eq!(found_a["platform"], "t3code");
    assert_eq!(found_a["online"], true);
    assert_eq!(found_a["bridge_name"], format!("Mac {tag}"));
    assert_eq!(found_a["providers"], json!(["claude", "codex"]));
    assert_eq!(found_a["projects"][0]["name"], "world");
    assert_eq!(found_a["ref"], format!("device:{}", t3_a.id));

    let res_b: Value = serde_json::from_str(&caller_for(org_b).call("list_devices", &json!({})).await.unwrap()).unwrap();
    let devices_b = res_b["devices"].as_array().unwrap();
    assert!(!devices_b.iter().any(|d| d["id"] == t3_a.id.to_string()), "Org B must not see Org A's T3 device");
    assert!(devices_b.iter().any(|d| d["id"] == bridge.id.to_string()), "Org B still sees owner's personal Mac");

    sqlx::query("DELETE FROM world_runners WHERE id = ANY($1)").bind(vec![t3_a.id, bridge.id]).execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM orgs WHERE id = ANY($1)").bind(vec![org_a, org_b]).execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await.unwrap();
}

#[tokio::test]
#[ignore = "serves the real tool catalog over HTTP so a live CLI can search and call it; LIVE_TOOLS_SECS=120 LIVE_TOOLS_DELIVERY=index|native|full LIVE_TOOLS_ROLE=main|quest LIVE_TOOLS_LOG=<file>"]
async fn live_catalog_server() {
    use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
    use std::sync::Arc;
    let delivery = std::env::var("LIVE_TOOLS_DELIVERY").ok().and_then(|value| Delivery::parse(&value)).unwrap_or(Delivery::Index);
    let quest = std::env::var("LIVE_TOOLS_ROLE").is_ok_and(|role| role == "quest");
    let log = std::env::var("LIVE_TOOLS_LOG").unwrap_or_else(|_| "/dev/null".to_string());
    let server = offline_server(|server| if quest { server.in_quest(Some(Uuid::new_v4()), Some(Uuid::new_v4())).read_only() } else { server }.delivering(delivery));
    async fn handle(State(state): State<Arc<(Server, String)>>, Json(message): Json<Value>) -> (StatusCode, Json<Value>) {
        let (server, log) = &*state;
        let line = match message.get("method").and_then(Value::as_str) {
            Some("tools/call") => format!("call {}\n", message["params"]),
            Some(method) => format!("{method}\n"),
            None => String::new(),
        };
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
            use std::io::Write;
            let _ = file.write_all(line.as_bytes());
        }
        match server.jsonrpc(&message).await {
            Some(response) => (StatusCode::OK, Json(response)),
            None => (StatusCode::ACCEPTED, Json(json!({}))),
        }
    }
    let app = Router::new().route("/mcp", post(handle)).with_state(Arc::new((server, log)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("LIVE_TOOLS_URL=http://{}/mcp", listener.local_addr().unwrap());
    let seconds = std::env::var("LIVE_TOOLS_SECS").ok().and_then(|value| value.parse().ok()).unwrap_or(120);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(seconds), axum::serve(listener, app)).await;
}
