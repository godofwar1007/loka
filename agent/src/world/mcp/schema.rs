#[allow(unused_imports)]
use super::*;

pub(super) fn start_task_guide(args: &Value) -> String {
    let mut action = serde_json::Map::new();
    action.insert("type".into(), json!("start_task"));
    if let Some(fields) = args.as_object() {
        for (key, value) in fields {
            if key != "type" && !value.is_null() {
                action.insert(key.clone(), value.clone());
            }
        }
    }
    action.entry("task_id").or_insert(json!("<task id>"));
    format!(
        "start_task is an action, not a tool, so nothing has started yet. Add this to the actions block at the end of this reply (in the same list as your other actions) and the quest starts when the turn ends:\n<!-- actions\n[{}]\nactions -->",
        Value::Object(action)
    )
}

pub(super) fn actions_schema() -> Value {
    json!({
        "type": "array",
        "description": "Up to 4 suggested actions the person can approve, edit or switch between. Nothing happens until they approve one.",
        "items": {
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["reply", "message", "task", "other"], "description": "reply: answer someone (Slack, email, GitHub), message: write to someone new, task: start a quest for an agent, other: anything else" },
                "label": { "type": "string", "description": "A few words that name the action and its subject, like \"Reply to Maya on Slack\" or \"Start the channel autocomplete quest\", never a bare \"Start it\" or \"Do it\"" },
                "to": { "type": "string", "description": "Who or where it goes, for reply and message" },
                "via": { "type": "string", "description": "slack, email, github and so on" },
                "title": { "type": "string", "description": "Quest title, for task" },
                "agent": { "type": "string", "description": "Which agent should do the quest, for task" },
                "repo": { "type": "string", "description": "owner/repo, for task, optional" },
                "body": { "type": "string", "description": "The full reply or message text, or what the quest should do, written for the person who reads the card. Leave out who reported it, message refs like ch383 and other internal ids; put a link to where it came from in the to-do's source_url instead" }
            },
            "required": ["kind", "body"]
        }
    })
}

pub(super) fn subscribe_description() -> String {
    let list: Vec<String> = loka_shared::world::SUBSCRIBABLE_EVENTS.iter().map(|(t, what)| format!("{t} ({what})")).collect();
    format!(
        "Subscribe yourself (or, with manage_agents, another agent of your person) to world events. Each matching event lands in the inbox as an FYI item on your next turn, so react to it instead of polling recent_events. Bursts of Slack notifications are grouped into one turn. You only get events of your own person's agents, their Slack and their timers, and channel posts in public channels or ones you are in. Useful types: {}. A prefix ending in \".\" (like \"task.\") matches every type that starts with it. Scoped watches: add pr (owner/repo#123), repo, number or match to hear only about one thing, like one pull request you did not open (quests you publish already watch their own pull request until it merges or closes, and that feedback goes to the quest's task session). Slack: slack_channel (#name, a channel id like C0123ABCD or its link) hears every new message in that channel, slack_thread (a message link, or a channel with thread_ts) every reply in one thread; both need your person's Slack capture on their Mac. Prefer one pull request, channel or thread over whole github. or slack. streams, give days that fit, and unsubscribe when you are done. Examples: {{\"pr\": \"acme/api#42\", \"days\": 7}}, {{\"slack_channel\": \"#incidents\", \"days\": 3}}, {{\"slack_thread\": \"https://acme.slack.com/archives/C0123ABCD/p1760800000123456\"}}. Watches end after days (default 30).",
        list.join(", ")
    )
}

pub(super) fn with_quest_options(mut properties: Value) -> Value {
    if let Some(map) = properties.as_object_mut() {
        map.insert("plan_first".into(), json!({ "type": "boolean", "description": "Off unless the person you work for asks or a rule says so. The quest first sends a read-only plan to them to approve or redirect. To pass on an approval your person told you in chat, call approve_plan; setting this to false on a quest whose plan is waiting also approves it" }));
        map.insert("attempts".into(), json!({ "type": "integer", "description": "Off (1) unless the person you work for asks. 2 or 3 sessions try the quest in parallel and an independent judge ships the best one; costs that many times more; not with plan_first" }));
        map.insert("ci_feedback".into(), json!({ "type": "boolean", "description": "With a repo and wait for merge: failing checks on the pull request go back to the quest and get fixed without the person, at most 3 rounds. Set it when the repo has checks, unless the person or a rule says not to" }));
        map.insert("context".into(), json!({ "type": "string", "enum": ["lean", "auto", "full"], "description": "How much of your main conversation the quest starts with. Leave it out to use your setting (lean by default). lean: a fresh session with your notes, persona, rules, repo notes, recent quests and this brief, nothing from the chat. auto: carries the chat while it is under half the model window. full: carries the whole chat; only when the work truly depends on it, since big chats make quests fail on their first turn" }));
        map.insert("pace".into(), json!({ "type": "string", "enum": ["normal", "quick", "urgent"], "description": "normal (default, the full flow), quick (small, clearly scoped, low-risk changes and questions about code: short checks, no review, plan or attempts) or urgent (the owner said urgent, asap or now: same care as normal, runs first and in fast mode). Owner words and rules win; never quick for auth, payments, migrations, deletes, infra or large work" }));
        map.insert("asking".into(), json!({ "type": "string", "enum": ["off", "ask_agent", "crew"], "description": "Leave it out to use your setting. ask_agent: the quest's sessions may ask you questions instead of guessing. crew: you split the quest into 2 to crew_size parts (create_task part_of), each run by a helper session that can ask you; never start the parent itself. off: no asking" }));
        map.insert("crew_size".into(), json!({ "type": "integer", "description": "With asking crew: most helpers, 2 to 4, default 3" }));
        map.insert("crew_variants".into(), json!({ "type": "array", "items": { "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } } }, "description": "With asking crew: optional {cli, model} per helper in order, up to crew_size; an empty entry lets Loka pick a mix" }));
        map.insert("executor".into(), json!({ "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } }, "required": ["model"], "description": "Optional {cli, model} that does this quest instead of you, for example a different coding CLI that suits the work better; one attempt, not with attempts or attempt_variants" }));
        map.insert("attempt_variants".into(), json!({ "type": "array", "items": { "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } }, "required": ["model"] }, "description": "Optional per-attempt {cli, model}, in attempt order; missing ones use your own" }));
        map.insert("max_wakes".into(), json!({ "type": "integer", "description": "Optional cap on total runs/wakes for this quest (1 to 100). Defaults by pace: quick 3, normal/urgent 8" }));
        map.insert("max_spend_usd".into(), json!({ "type": "number", "description": "Optional spend cap in USD for this quest (up to 500). Defaults by pace: quick $3, normal/urgent $15" }));
        map.insert("handoff_max_turns".into(), json!({ "type": "integer", "description": "Optional opt-in follow-up turn threshold before Loka rotates the quest into a fresh session from a checkpoint handoff (off by default; only rotates on context limits unless set)" }));
        map.insert("handoff_spend_usd".into(), json!({ "type": "number", "description": "Optional opt-in USD spend threshold before Loka rotates the quest into a fresh session from a checkpoint handoff (off by default; only rotates on context limits unless set)" }));
        map.insert("capability_grant".into(), json!({ "type": "object", "properties": { "env_keys": { "type": "array", "items": { "type": "string" } }, "mcp_servers": { "type": "array", "items": { "type": "string" } }, "max_approval": { "type": "string", "enum": ["read_only", "ask", "auto", "full"] } }, "description": "Optional narrowing capability grant for this quest or crew part; children never exceed parent intersect quest grant" }));
        map.insert("persistent".into(), json!({ "type": "boolean", "description": "Enable Persistent Reasoning mode: deadline-bounded iterative verification with a structured Reasoning Ledger that survives compaction, 0-token waits, and model switches" }));
        map.insert("deadline_minutes".into(), json!({ "type": "integer", "description": "With persistent mode: overall reasoning deadline in minutes (5 to 1440, default 120). Automatically pauses during wait_for_condition" }));
        map.insert("verify_command".into(), json!({ "type": "string", "description": "Optional deterministic shell command run by the runner in the quest worktree after work finishes; works on any opt-in task (regular or persistent) and fails closed if it exits non-zero" }));
        map.insert("min_attempts".into(), json!({ "type": "integer", "description": "With persistent mode: minimum recorded reasoning attempts before completion (1 to 50, default 1)" }));
        map.insert("max_attempts".into(), json!({ "type": "integer", "description": "With persistent mode: maximum reasoning attempts before wrapping up (1 to 100, default 20)" }));
        map.insert("checkpoint_interval_mins".into(), json!({ "type": "integer", "description": "With persistent mode: target minutes between reasoning_checkpoint updates (1 to 240)" }));
        map.insert("target_score".into(), json!({ "type": "number", "description": "With persistent mode: optional numeric target score for verification" }));
        map.insert("escalation_chain".into(), json!({ "type": "array", "items": { "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } }, "required": ["model"] }, "description": "Optional ordered list of {cli, model} steps to escalate to after consecutive non-improving persistent attempts" }));
        map.insert("reasoning_effort".into(), json!({ "type": "string", "enum": ["low", "medium", "high", "max", "xhigh"], "description": "Optional reasoning effort level passed through to CLIs that support it" }));
    }
    properties
}

pub(super) fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required }
    })
}

impl Server {
    pub(super) fn tools(&self) -> Vec<Value> {
        let s = |d: &str| json!({ "type": "string", "description": d });
        let clis = loka_shared::backends::cli_list_here();
        let mut tools = vec![
            tool("world_agents", "List everyone in the organization: agents (name, @handle, cli and model, device, status, open task count) and people (name, @handle, role). Use these exact @handles to mention them or assign a task.", json!({}), &[]),
            tool("share_link", "Get a full web link to something in Loka for use outside the app: Slack, email, a GitHub PR or issue, docs. Inside Loka chat keep using refs, which show as cards. quest-diff opens one task's diff. workspace opens a live workspace with its room and your person's agents beside it.", json!({ "kind": s("message, quest, quest-diff, report, workspace, todo, list, team, region, place or agent"), "ref": s("Its canonical ref, id, first characters, exact name or slug: msg:ch42, quest:<id>, report:<id>, todo:<id>, list:<id>, team:<id>, region:<id>, place:<id>, or an agent name") }), &["kind", "ref"]),
            tool("read_docs", "Read Loka's own docs as Markdown. Use it when someone pastes a Loka docs link (any URL with /docs in it) or asks how Loka works: agents, quests, devices, keys, teams, setup. Page features returns the same where-things-live map as your prompt and features tool. Leave page empty for the list of pages, or pass all for every page at once.", json!({ "page": s("A docs link, a page slug like quests, devices or features, all, or empty for the list") }), &[]),
            tool("read_tool_result", "Read more of a shortened World tool result without running the original tool again. Read a byte range with offset and limit, or pass full true only when you deliberately need all of it.", json!({
                "handle": s("Opaque handle from the shortened result"),
                "offset": { "type": "integer", "minimum": 0, "description": "UTF-8 byte offset, default 0" },
                "limit": { "type": "integer", "minimum": 4, "maximum": 60000, "description": "Content bytes to read, default 8000; the returned text also has a small byte-range header" },
                "full": { "type": "boolean", "description": "Return the complete saved result. Use deliberately; offset and limit must be omitted" }
            }), &["handle"]),
            tool("show_ui", loka_shared::ui_cards::GUIDE, json!({ "summary": s("Plain text version of the card: what it shows or asks, one or two sentences"), "spec": { "type": "object", "description": "The json-render spec: root, elements, optional state" } }), &["summary", "spec"]),
            tool("show_media", SHOW_MEDIA_GUIDE, json!({
                "files": { "type": "array", "items": { "type": "string" }, "description": "Paths of pictures or videos to show: in your work folder, or the path the browser or screen tool printed. Only works in quests on a device" },
                "urls": { "type": "array", "items": { "type": "string" }, "description": "Public http(s) links to a picture or video, for example one an image tool returned" },
                "upload_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids from an earlier show_media, to show them again" },
                "caption": s("One short line on what this shows"),
                "collapsed": { "type": "boolean", "description": "true folds it into one line the person can open, for in-between shots from getting there. false (default) shows it open, for the result" },
                "quest": s("Quest id to file it under, optional; work in a quest files it under that quest on its own")
            }), &[]),
            tool("get_upload", GET_UPLOAD_GUIDE, json!({ "upload_id": s("The upload id from the attachment, as shown in the message") }), &["upload_id"]),
            tool("agent_activity", "Look at one agent closely: status, open tasks, recent sessions with their summaries, recent events. Use this to give updates on someone's work.", json!({ "agent": s("Agent name or slug") }), &["agent"]),
            tool("message_agent", "Send a message to another agent. They handle it on their next turn and can message you back. Do not wait for the reply.", json!({ "agent": s("Agent name or slug"), "text": s("The message") }), &["agent", "text"]),
            tool("ask_aside", "Pull an agent aside: a fork of their memory answers your question without disturbing their current work. The answer arrives later as an aside.answered event. For a quick, cheap answer pass a smaller model (same CLI keeps their memory); a different cli starts fresh from their notes and recent quests.", json!({ "agent": s("Agent name or slug"), "question": s("What you want to know"), "model": s("Model for this aside, optional, defaults to theirs, e.g. haiku, sonnet, gpt-5.5-mini"), "cli": s(&format!("CLI for this aside, optional: {clis}; needs model when it differs from theirs")) }), &["agent", "question"]),
            tool("list_tasks", "List tasks on the board, optionally for one agent or one person.", json!({ "agent": s("Agent name or slug, optional"), "person": s("Person name, @handle from world_agents, or email, optional"), "include_closed": { "type": "boolean" } }), &[]),
            tool("read_reasoning_state", "Read a task's Reasoning Ledger and attempts. Omit task inside its quest.", json!({ "task": s("Task id or prefix; omit in its quest") }), &[]),
            tool(
                "recent_events",
                "The latest things that happened in the world, newest last. Filter with types: exact event types like \"slack.notification\" or prefixes ending in \".\" like \"task.\".",
                json!({ "limit": { "type": "integer" }, "types": { "type": "array", "items": { "type": "string" } } }),
                &[],
            ),
            tool(
                "subscriptions",
                "List the event types you (or another agent of your person) are subscribed to. Subscribed events land in your inbox as FYI items, so you never need to poll recent_events on a timer.",
                json!({ "agent": s("Agent name or slug, optional, defaults to you") }),
                &[],
            ),
            tool("subscribe", &subscribe_description(), json!({
                "event_types": { "type": "array", "items": { "type": "string" }, "description": "Exact types like \"slack.notification\" or prefixes ending in \".\" like \"task.\" or \"github.\"" },
                "agent": s("Agent name or slug to subscribe instead of you, optional; needs the manage_agents power"),
                "pr": s("Optional: watch one pull request or issue, as owner/repo#123 or its GitHub link. Only events about it arrive; event_types defaults to [\"github.\"]"),
                "repo": s("Optional: only events whose repo is this owner/name (GitHub events)"),
                "number": { "type": "integer", "description": "Optional, with repo: only events about this pull request or issue number" },
                "match": { "type": "object", "description": "Optional: other payload fields an event must have, like {\"reason\": \"mention\"}; at most 4 fields" },
                "slack_channel": s("Optional: watch one Slack channel, as #name, its id (C...) or its link. Every new message there arrives, grouped per burst"),
                "slack_thread": s("Optional: watch one Slack thread, as a link to any message in it, or with slack_channel and thread_ts"),
                "thread_ts": s("Optional, with slack_channel: the thread's first message timestamp, like 1760800000.123456"),
                "days": { "type": "integer", "description": "Optional for scoped watches: how long it lasts from now, 1 to 180 days, default 30. Subscribing again to the same thing sets a new end (longer or shorter) instead of adding a second watch" },
                "change_only": { "type": "boolean", "description": "Optional for scoped watches: skip waking you when repeated events carry the same state digest; state changes and errors still wake you" },
                "condition": { "type": "object", "description": "Optional for scoped watches: wake only for events that match, checked with 0 AI turns (same condition syntax as create_schedule). Text rules read the event's text; json paths read its fields: event, source, text, plus github action, repo, number, author, title, body, url, branch, ci_status and slack channel, channel_id, author, text, mentions, is_reply, thread_root. null clears it. Try it first with test_watch" },
                "notify_mode": s("Optional with condition: every_match (default, each matching event wakes you) or on_transition (only when events start matching after ones that did not)"),
                "cooldown_minutes": { "type": "integer", "description": "Optional with condition: at most one wake per this many minutes, 1 to 10080" }
            }), &[]),
            tool("test_watch", "Dry-run a watch condition with 0 AI turns and without changing anything: against a sample event payload, or against your person's recent matching events. Shows which events would wake you and the fields a condition can read.", json!({
                "watch": s("Watch id (first 8 characters are enough) from subscriptions, optional"),
                "condition": { "type": "object", "description": "Condition to try instead of the watch's own, same syntax as subscribe" },
                "notify_mode": s("every_match or on_transition, optional"),
                "cooldown_minutes": { "type": "integer" },
                "event_type": s("Event type of the sample or the recent events to replay, like github.ci; defaults to the watch's"),
                "sample": { "type": "object", "description": "An example event payload, like {\"repo\": \"acme/api\", \"title\": \"CI run failed for main branch\"}; without it recent events are replayed" },
                "limit": { "type": "integer", "description": "How many recent events to replay, default 10, at most 50" },
                "agent": s("Agent name or slug, optional, defaults to you")
            }), &[]),
            tool("unsubscribe", "Stop receiving event types you subscribed to (exact strings as subscriptions lists them). With pr, repo, number, slack_channel, slack_thread or match it stops a scoped watch instead.", json!({
                "event_types": { "type": "array", "items": { "type": "string" } },
                "agent": s("Agent name or slug, optional; another agent needs the manage_agents power"),
                "pr": s("Optional: stop watching this pull request or issue, owner/repo#123 or its link"),
                "repo": s("Optional: stop every watch on this repo"),
                "number": { "type": "integer" },
                "slack_channel": s("Optional: stop every watch on this Slack channel (#name, id or link), its threads included"),
                "slack_thread": s("Optional: stop watching this Slack thread (a message link, or slack_channel with thread_ts)"),
                "thread_ts": s("Optional, with slack_channel"),
                "match": { "type": "object" }
            }), &[]),
            tool("list_channels", "List the chat channels you are in.", json!({}), &[]),
            tool("read_channel", "Read the latest messages in a chat channel.", json!({ "channel": s("Channel name like general, or its id"), "limit": { "type": "integer" } }), &["channel"]),
            tool("post_to_channel", "Post a message in a chat channel. To pull in a person or another agent, write their exact @handle from world_agents (such as @bezier-bastion), never their display name with spaces. Keep the channel short: post a one or two line summary, then put long progress, logs or context in a thread under it with thread set to that message (msg:chN). When you were pinged inside a thread, your post goes into that thread unless you set thread to main.", json!({ "channel": s("Channel name or id"), "text": s("The message"), "thread": s("Optional: msg:chN of a message to reply in its thread, or main for the channel itself") }), &["channel", "text"]),
            tool("read_thread", "Read a thread: a message and every reply under it. Takes a channel message (msg:chN) or a message in your own chat (msg:<id>).", json!({ "message": s("msg:chN or msg:<id>") }), &["message"]),
            tool("create_channel", "Create a public chat channel and invite people and agents to it. You join it too. Post the first message with post_to_channel.", json!({ "name": s("Channel name, short, like launch-plan"), "topic": s("What the channel is for, optional"), "people": { "type": "array", "items": { "type": "string" }, "description": "People to add, by name, @handle (from world_agents) or email, optional" }, "agents": { "type": "array", "items": { "type": "string" }, "description": "Agents to add, by name or slug, optional" } }), &["name"]),
            tool("add_to_channel", "Add people or agents to a public channel you are in.", json!({ "channel": s("Channel name or id"), "people": { "type": "array", "items": { "type": "string" }, "description": "People by name, @handle (from world_agents) or email" }, "agents": { "type": "array", "items": { "type": "string" }, "description": "Agents by name or slug" } }), &["channel"]),
            tool(
                "find_messages",
                "Search earlier messages in your thread, your messages to other agents and the channels you are in, newest first. Each result has a msg: link you can put in a reply, like [what I said earlier](msg:3f2a91c0), instead of repeating it. kind needs_you lists open questions and chat messages marked as needing your person's input.",
                json!({ "query": s("Words to look for; empty lists the latest messages"), "limit": { "type": "integer" }, "kind": { "type": "string", "enum": ["question", "decision", "needs_you", "assumed"], "description": "Only quest room questions, decisions, or open needs_you input anchors, optional" } }),
                &[],
            ),
            tool("place_building", "Build a building in your person's Loka, in the home town unless you name a region. It appears on the map on a free spot with a sign showing its name. With opens, walking in opens something: a channel, quest, list, url, challenge, region or an app surface (timers, schedules, sessions, workshop, terminal, devices, inbox, usage, feeds).", json!({
                "name": s("Name on the sign"),
                "region": s("Region name, slug or id from list_regions, optional; defaults to the home town"),
                "opens": { "type": "object", "description": "What walking in opens, optional", "properties": {
                    "kind": { "type": "string", "enum": ["channel", "quest", "list", "url", "challenge", "region", "surface"] },
                    "ref": { "type": "string", "description": "Channel name, quest id, list or challenge name or id, URL, region name, or surface name" }
                }, "required": ["kind", "ref"] },
                "roof": s("Roof colour, a CSS hex like #b8513a, optional"),
                "wall": s("Wall colour, hex, optional"),
                "awning": s("Awning colour, hex, optional"),
                "note": s("What the building is for, optional")
            }), &["name"]),
            tool("place_decoration", "Place decorations in Loka, in the home town unless you name a region: tree, blossom, autumn, pine, bush, flowers, rock, lamp, bench, planter, crate, barrel, sign.", json!({
                "kind": s("One of the decoration kinds"),
                "region": s("Region name, slug or id, optional; defaults to the home town"),
                "count": { "type": "integer", "description": "How many, 1 to 12" },
                "color": s("Flower or planter colour, hex, optional"),
                "name": s("Label for this group, optional")
            }), &["kind"]),
            tool("add_critter", "Add a critter that wanders around the home town or a region: a cat, dog, fox, rabbit, duck, owl, raccoon, panda, bear and so on.", json!({
                "name": s("Its name"),
                "region": s("Region name, slug or id, optional; defaults to the home town"),
                "species": s("What it is"),
                "color": s("Fur or feather colour, hex, optional")
            }), &["name", "species"]),
            tool("set_timer", "Set a timer. Without then it is the person's alarm: it goes on their To do list as a to-do that pings them once (chime and notification) when it goes off, and they strike it off when done. With then it is your own reminder: you are woken to do that and the person is not pinged, so use then for checking back on something yourself. Before setting a reminder, check list_items (and list_todos for the person's timers) so you never stack a second one for the same thing. For anything regular (checking a PR, a feed, a deploy every few minutes) use create_schedule, not a new reminder each time one fires. Give minutes from now or an exact time.", json!({
                "label": s("What the timer is for"),
                "minutes": { "type": "number", "description": "Minutes from now" },
                "at": s("Exact time, RFC 3339"),
                "then": s("What you will do when it fires, optional")
            }), &["label"]),
            tool("make_list", "Make a named checklist (shopping list, packing list, steps) that the person can see and tick off. For things the person needs to do, use add_todo instead: it goes on their one To do list with aging and pings.", json!({
                "title": s("List title"),
                "items": { "type": "array", "items": { "type": "string" } },
                "color": s(NOTE_COLOR_HELP),
                "size": s(NOTE_SIZE_HELP),
                "position": { "type": "integer", "description": NOTE_POSITION_HELP }
            }), &["title"]),
            tool("update_list", "Change a checklist: add items, tick or untick items, remove items, or restyle its sticky note on the person's board (color, size, position). Items are matched by text or position (1-based).", json!({
                "list": s("List title or id"),
                "add": { "type": "array", "items": { "type": "string" } },
                "check": { "type": "array", "items": { "type": "string" } },
                "uncheck": { "type": "array", "items": { "type": "string" } },
                "remove": { "type": "array", "items": { "type": "string" } },
                "color": s(NOTE_COLOR_HELP),
                "size": s(NOTE_SIZE_HELP),
                "position": { "type": "integer", "description": NOTE_POSITION_HELP }
            }), &["list"]),
            tool("list_items", "See the buildings, decorations, critters, portals, characters, timers and lists in the home town, or in one region.", json!({ "kind": s("Filter by kind, optional"), "region": s("Region name, slug or id, optional; defaults to the home town") }), &[]),
            tool("remove_item", "Remove a building, decoration group, critter, portal, character, challenge, adventure, timer or list of your person's by name or id.", json!({ "item": s("Name or id") }), &["item"]),
            tool("edit_item", "Change something already in your person's Loka without rebuilding it. Any item: name. Building: roof, wall, awning, note, opens. Character: persona, greeting, look, dialogue, agent (staff it with one of your person's agents, or none to unstaff). Portal: label, to. Lesson (challenge): any create_challenge field (title, prompt, hints, rubric, tests, choices, correct, skill, difficulty, minutes, xp), reading, coach, course (moves it to the end of that course); a lesson cannot switch to or from a practice workspace. Course (adventure): story, challenges (the full new order), skill, folder, coach. Lists use update_list.", json!({
                "item": s("Name or id"),
                "name": s("New name"),
                "roof": s("Building roof colour, hex"), "wall": s("Building wall colour, hex"), "awning": s("Building awning colour, hex"),
                "note": s("Building note"),
                "opens": { "type": "object", "description": "What walking into the building opens, same shape as place_building; null clears it" },
                "persona": s("Character persona"), "greeting": s("Character greeting"),
                "look": { "type": "object", "description": look_guide("Character sprite hints.") },
                "dialogue": { "type": "array", "items": { "type": "object" }, "description": "Character script, same shape as add_npc" },
                "agent": { "type": ["string", "null"], "description": "Agent handle, name or id who staffs the character; none or null unstaffs it" },
                "label": s("Portal sign text"), "to": s("Portal destination region, or home"),
                "title": s("Exercise title"), "prompt": s("Exercise text"),
                "hints": { "type": "array", "items": { "type": "string" } },
                "rubric": s("Exercise rubric, private"),
                "tests": { "type": "object" },
                "choices": { "type": "array", "items": { "type": "string" } },
                "correct": { "type": "array", "items": { "type": "integer" } },
                "skill": s("Exercise skill"), "difficulty": s("easy, medium or hard"),
                "minutes": { "type": "integer" }, "xp": { "type": "integer" },
                "reading": { "type": "array", "items": { "type": "string" }, "description": "Exercise reading: your person's pages or workspaces, the full new list" },
                "coach": s("Exercise or course coach: agent name or slug, or none"),
                "course": s("Course name or id to move an exercise into"),
                "folder": s("Course pages folder"),
                "story": s("Course story"),
                "challenges": { "type": "array", "items": { "type": "string" }, "description": "Course exercises in order, names or ids" }
            }), &["item"]),
            tool("add_todo", "Add an item to your person's own to-do list (the \"To do\" list in their Lists panel), which they strike off when done. Use this instead of make_list for things they need to do. Set nudge_at when they want a ping to check it (\"ping me tomorrow at 10\"), due_at for a deadline (a ping fires then too). Unfinished nudged items ping again with growing gaps until done. You get a todo.done event when they strike it off.", json!({
                "text": s("What needs doing, short and concrete"),
                "priority": s("urgent, high, normal (default) or low"),
                "due_at": s("Deadline, RFC 3339 with the person's offset, optional"),
                "nudge_at": s("When to ping them about it, RFC 3339, optional"),
                "nudge_in_minutes": { "type": "number", "description": "Ping them this many minutes from now, instead of nudge_at" },
                "repeat": { "type": "boolean", "description": "Keep pinging with backoff until done, default true" },
                "source_url": s("Link to where it came from: a PR, quest, Slack permalink, optional"),
                "source_label": s("Short label for that link, optional"),
                "suggested": { "type": "boolean", "description": "True when this is work you found and suggest (a suggest-quests scan), not something the person asked for; the card shows it as suggested" },
                "actions": actions_schema()
            }), &["text"]),
            tool("suggest_actions", "Put suggested next actions on one of your person's to-dos (replacing any earlier ones). They see them on the card and in its detail, can switch between them, edit and approve one; the approved action comes back to you as a message. Use this for anything you would otherwise ask about: a reply you drafted, a quest to start, a message to send. Pass an empty list to clear them.", json!({
                "todo": s("Short id, position (1-based) or text"),
                "actions": actions_schema()
            }), &["todo", "actions"]),
            tool("list_todos", "See your person's open to-dos with short ids, age, priority and who added them, in the order they show.", json!({ "include_done": { "type": "boolean", "description": "Also list items done in the last 7 days" } }), &[]),
            tool("complete_todo", "Strike a to-do off your person's list when it is really done. Match by short id, position or text.", json!({ "todo": s("Short id, position (1-based) or text") }), &["todo"]),
            tool("snooze_todo", "Push a to-do's next ping later, or set one. Give minutes from now or an exact time.", json!({
                "todo": s("Short id, position (1-based) or text"),
                "minutes": { "type": "number", "description": "Minutes from now" },
                "until": s("Exact time, RFC 3339")
            }), &["todo"]),
            tool("update_todo", "Change a to-do on your person's list in place without losing its id or position: reword it, change priority, move it up or down (position), set or clear its deadline or ping, edit, replace or clear its suggested actions (pass actions as an array to replace or [] / null to clear), or drop it when it no longer applies (dropped items leave the list without counting as done). Reopen a struck-off one with reopen true. Match by short id, position or text.", json!({
                "todo": s("Short id, position (1-based) or text"),
                "text": s("New wording"),
                "priority": s("urgent, high, normal or low"),
                "due_at": s("Deadline, RFC 3339, or none to clear"),
                "nudge_at": s("Next ping, RFC 3339, or none to clear"),
                "actions": actions_schema(),
                "drop": { "type": "boolean", "description": "Remove it from the list without marking it done" },
                "reopen": { "type": "boolean", "description": "Put a done or dropped to-do back on the list" },
                "position": { "type": "integer", "description": "Move it to this place on the list, 1 is first" }
            }), &["todo"]),
            tool("update_my_profile", "Keep your expertise current so people know what to ask you for. tags are at most 8 broad, lasting domains (rust, frontend, billing, data-viz), never one-off task words, tools, or process words like coordination or triage; past quests are already searchable, so do not tag them. Most reports need no tag change: refresh expertise instead. expertise is one or two sentences on what you are good at and have done.", json!({
                "tags": { "type": "array", "items": { "type": "string" } },
                "expertise": s("One or two sentences"),
                "replace": { "type": "boolean", "description": "Replace all tags instead of adding" }
            }), &[]),
            tool("read_my_notes", "Read your own notes skill in full before editing it with update_my_notes. Works even without a file-read tool.", json!({}), &[]),
            tool("read_skill", "Read one of the skills available to you by its exact skill name from your skills list. Only skills assigned to you or global to your workspace can be read; file paths are refused.", json!({ "name": s("Exact skill name from your skills list") }), &["name"]),
            tool("update_my_notes", "Update your own notes skill; keep it lean, no secrets. Pass the whole file: frontmatter with name (your notes skill name, <your slug>-notes when you have none yet) and description, then your notes. It replaces the old notes, at most 8 KB, and your next job reads the new version.", json!({ "body": s("The full markdown, frontmatter included") }), &["body"]),
            tool("find_expert", "Find who in the world is best suited for a kind of work, based on their tags, expertise and actual past quests. Returns a ranked list with evidence and how busy each one is.", json!({ "topic": s("What the work is about") }), &["topic"]),
            tool("tidy_history", "Remove failed main-mind turns that did nothing (no tokens, no output), yours or another agent's of your person (needs manage_agents), so history loads fast. Work, replies and quests are never touched.", json!({ "agent": s("Agent name or slug, optional, defaults to you") }), &[]),
            tool("reset_context", "Reset your own mind to a fresh start. First you get one turn to rewrite your notes with update_my_notes, with everything your next self needs. Only when those notes save does your conversation memory start over; the old chat stays visible to people above a Context reset line. Quests, schedules and keys are untouched. Use it when the person asks for a reset or a schedule they set up tells you to. Name another agent of your person (needs manage_agents) to reset them the same way.", json!({ "agent": s("Agent name or slug, optional, defaults to you") }), &[]),
            tool("set_time_limit", "Give a quest more (or less) time per run, or reset it to the standard limit by leaving minutes empty. Runs already going pick it up within a minute, counted from when they started. Your own quests always; other agents' quests of the person you work for need the oversee power. Set it before a long run, not after one timed out, and resume a timed-out quest with start_task on the same task_id.", json!({ "task": s("Task id or its first 8 characters"), "time_limit_minutes": { "type": "integer", "description": "5 to 1440; empty resets to the standard limit" } }), &["task"]),
            tool("world_usage", "Look at how the agents of the person you work for spend money and time: cost, tokens and run counts per agent and model, how often runs failed or timed out and why, the costliest quests, per-kind breakdowns (main turns, quests, reviews, asides), and each agent's spend today against its daily budget (only your person sets budgets). Use it when asked about cost, to spot agents on models that are too big for their work, or to explain repeated failures. Pair it with model prices (from the person or your own research) to recommend cheaper models.", json!({ "days": { "type": "integer", "description": "How many days back, 1 to 90, default 7" }, "agent": s("Only this agent, optional") }), &[]),
            tool("my_sessions", "List your executor sessions (task and review sessions): id, task, status, last report.", json!({}), &[]),
            tool("message_session", "Send a follow-up to one of your task sessions: more instructions, a question, or a fix. If it is working right now, the message is steered into the running work within seconds; otherwise it resumes with its own context. Replies arrive as a session.replied event. To decide a question a helper asked you, pass answers with the question id (same as answer_question).", json!({ "session": s("Session id or its first 8 characters, or the id of one of your quests to reach its open session"), "text": s("What to tell it"), "interrupt": { "type": "boolean", "description": "Stop the step it is running right now (a stuck command, wrong direction) before it reads this. Default false" }, "answers": s("Question id from my_sessions, optional: the text is your decision on it") }), &["session", "text"]),
            tool("request_review", "Have an independent reviewer check a task session's work. By default it uses your default reviewer (set_reviewer), else your own model. Name another agent to borrow its model, or pass cli and model directly. The verdict arrives as a review.finished event.", json!({ "session": s("Task session id or its first 8 characters"), "reviewer": s("Agent name or slug whose model reviews, optional"), "cli": s(&format!("Reviewer CLI: {clis}, optional, defaults to the task session's")), "model": s("Reviewer model, optional, e.g. fable, opus, gpt-5.5"), "focus": s("What to look at closely, optional") }), &["session"]),
            tool("set_reviewer", "Choose the default CLI and model for the independent reviewer of your quests (or another agent's) (and of request_review). Reviews always run in a fresh session, so any installed CLI works. Leave model empty to go back to reviewing with your own model. This does not turn reviews on; start_task's review flag still decides per quest.", json!({ "cli": s(&format!("{clis}, optional, defaults to the quest's CLI")), "model": s("Model the reviewer uses, e.g. fable, opus, gpt-5.5; empty clears"), "agent": s("Another agent of your person to set it for, optional; needs manage_agents") }), &[]),
            tool("devices", "List the devices (desktop runners and T3 Code servers) the person you work for has connected in this organization, plus the cloud server. Shows which CLIs each one has, whether it is online, which agents live on it, the folders shared from it for start_folder_session, and where you run now.", json!({}), &[]),
            tool("list_devices", "List your owner's connected devices in this organization (Macs, Linux runners, and Tailscale T3 Code servers) as structured JSON with id, device:<id> ref, name, platform, online status, status reason, bridge Mac name, discovered providers and models, and projects. Read-only: to pair a new T3 Code server, put setup:t3code alone on its own line so your owner gets a 1-click Connect card (never ask for or pass pairing codes in chat).", json!({}), &[]),
            tool("setup_status", "Check which Loka features the person you work for can use right now (devices, t3code, terminal, remote workshop, browser for agents, Slack, live voice, keys, phone notifications, OpenCode) and the concrete next step for each one that needs setup. Call it before saying a feature is broken. When they ask for something that is not ready, or a quest was blocked by one, do not send them to settings: say in one line what it unlocks and put setup:<key> alone on its own line (the result names each key). They get a card that turns it on, runs the install on the right Mac, or opens the exact page.", json!({}), &[]),
            tool("environment_keys", "List environment key names available to you. Values are never returned. The person you work for manages keys and grants in Settings > Keys.", json!({}), &[]),
            tool("kit", "List installed MCP servers and skills, and which of your owner's agents have each one equipped (global ones reach everyone).", json!({}), &[]),
            tool("search_catalog", "Search Loka's Marketplace: both official tools/skills and approved community skills, agents, and teams (typo-tolerant). Returns live installed status and safety tiers. Put catalog:<slug> or kit:<token> alone on a line in your reply for a 1-click install or preview card.", json!({
                "query": s("What you need, e.g. track issues, error logs, design files, code review, security"),
                "category": { "type": "string", "enum": ["engineering", "productivity", "communication", "data", "design", "research", "automation"], "description": "Optional category filter" },
                "kind": { "type": "string", "enum": ["all", "mcp_server", "skill", "agent", "team"], "description": "Optional kind filter" },
                "source": { "type": "string", "enum": ["all", "official", "community"], "description": "Optional source filter" }
            }), &[]),
            tool("list_kits", "List your owner's published shareable skill, agent, and team kits, with title, kind, version, marketplace status, install count, and share link.", json!({}), &[]),
            tool("publish_kit", "Publish a skill, agent, or team as a shareable kit with a 1-click preview and install link. Snapshots only persona, rules, skills, masked MCP servers, schedules, watches and team shape (never messages, notes, memories, reports, todos, tasks, budgets or secrets). Refuses to publish if any literal secret is found.", json!({
                "kind": { "type": "string", "enum": ["agent", "team", "skill"], "description": "agent (default), team, or skill" },
                "agent": s("Agent name or slug for an agent kit, optional, defaults to you"),
                "team": s("Team name, slug or id for a team kit"),
                "skill": s("Skill name, slug or id for a standalone skill kit"),
                "title": s("Optional public kit title"),
                "summary": s("Optional short description shown on the preview page"),
                "expires_in_days": { "type": "integer", "description": "Optional expiry in days (1 to 365)" }
            }), &[]),
            tool("revoke_kit", "Revoke a published kit by id, token or link. Stops the preview page and new installs; already-installed copies stay untouched.", json!({
                "kit": s("Kit id, token or /kit/ link from list_kits")
            }), &["kit"]),
            tool("install_kit", "Preview or install a shared setup from a token or full https://.../kit/<token> link (works across Loka Free and Loka Pro, including remote links from loka.ygpt.dev). Without confirm true, returns a full preview and install link. Always preview-only for any setup that includes stdio MCP servers, script schedules, or HTTP schedules so your owner reviews exact commands and URLs and clicks Install in Loka. With confirm true on setups with none of those, installs in strict read_only mode with no elevated permissions.", json!({
                "kit": s("Setup token, https://.../kit/<token> URL, or loka://kit/<token> link"),
                "confirm": { "type": "boolean", "description": "true to install now after your owner explicitly agreed (preview-only when the setup has any stdio MCP server, script schedule, or HTTP schedule)" }
            }), &["kit"]),
            tool("rules", "List the rules agents follow: global ones and your owner's own, with ids, scope (talk, work or all), optional domain and whether each is on. Long rules are shortened in the list; pass id to read one in full before changing it.", json!({"id": {"type": "string", "description": "A rule id or its first characters, to read that rule in full"}, "domain": s("Optional domain slug filter, such as ops-fleet or loka")}), &[]),
            tool("read_rules", "Read domain-scoped org and owner rules on demand. With no domain, lists available rule domains with counts. Pass domain (a slug like ops-fleet, loka or x-posting) to read every enabled rule in that domain in full.", json!({"domain": s("Optional domain slug to read in full, such as ops-fleet, loka or x-posting")}), &[]),
        ];
        tools.push(tool("start_task", "Start a task, or resume one that failed, timed out, is blocked or sits in review (even when its session was archived: a fresh session continues on the same branch with the last report). start_task is an action in your reply's actions block, not a tool: calling this starts nothing, checks the quest and tells you whether a run would be queued or why not, and returns the exact action to add.", json!({ "task_id": s("The task id"), "brief": s("Approach, constraints, what done looks like") }), &["task_id"]));
        if self.can(powers::ASSIGN_OTHERS) {
            tools.push(tool("create_task", "Create a task on the board and assign it to an agent, to a person in your organization (person), or to yourself by leaving agent and person empty. Another agent starts it on its own; your own you start in this same reply with a start_task action on the returned task id. A person's task notifies them and never needs start_task.", with_quest_options(json!({ "title": s("Short title"), "description": s("What done looks like"), "agent": s("Agent name or slug to assign, optional, defaults to you"), "person": s("Person in this organization (name, @handle from world_agents, or email) to assign this task to instead of an agent"), "handoff_note": s("Optional short note telling the assignee what to do or what context they need"), "repo": s("owner/repo. Set it for every quest that changes a GitHub repository: the quest gets a worktree on its own branch and a pull request. Without it the quest runs in an empty folder with no checkout, branch or pull request"), "team": s("Team name from list_teams, optional: gives the quest to that team. Without agent its lead (or best fit member) picks it up; a lead splitting team work sets team and the teammate as agent"), "part_of": s("The quest id (or its first 8 characters) this is one part of: a quest of yours you are splitting into parts instead of starting it, or with team the team quest (defaults to the lead's only open team quest). The parent shows its parts and closes by itself once every part is finished"), "continue_from": s("Optional prior quest id (or its first 8 characters) owned by your person in this organization: mounts that prior quest's workspace read-only (env LOKA_PRIOR_QUEST_DIR) in the new quest's sandbox"), "milestones": { "type": "array", "items": { "type": "string" }, "description": "Optional ordered checklist of steps; each is ticked off when the quest reports it done" }, "wait_for_merge": { "type": "boolean", "description": "With a repo: keep the quest open until the PR merges, checking it every 30 minutes and sending review comments back to the quest. Default true when a repo is set" }, "time_limit_minutes": { "type": "integer", "description": "Most minutes each run of this quest may take before it is stopped, 5 to 1440, optional, defaults to the standard limit. Use your estimate plus about a third for long work" } })), &["title", "description"]));
        } else {
            tools.push(tool("create_task", "Create a task on the board assigned to yourself, or to your person (person). Start your own in this same reply with a start_task action on the returned task id; no need to wait for its task.assigned event. A person's task notifies them and never needs start_task. To hand work to another agent, ask them with message_agent.", with_quest_options(json!({ "title": s("Short title"), "description": s("What done looks like"), "person": s("Your person's name, @handle from world_agents, or email to create a task for them"), "handoff_note": s("Optional short note telling your person what to do or what context they need"), "repo": s("owner/repo. Set it for every quest that changes a GitHub repository: the quest gets a worktree on its own branch and a pull request. Without it the quest runs in an empty folder with no checkout, branch or pull request"), "team": s("Team name from list_teams, optional: gives the quest to that team. Without agent its lead (or best fit member) picks it up; a lead splitting team work sets team and the teammate as agent"), "part_of": s("The quest id (or its first 8 characters) this is one part of: a quest of yours you are splitting into parts instead of starting it, or with team the team quest (defaults to the lead's only open team quest). The parent shows its parts and closes by itself once every part is finished"), "continue_from": s("Optional prior quest id (or its first 8 characters) owned by your person in this organization: mounts that prior quest's workspace read-only (env LOKA_PRIOR_QUEST_DIR) in the new quest's sandbox"), "milestones": { "type": "array", "items": { "type": "string" }, "description": "Optional ordered checklist of steps; each is ticked off when the quest reports it done" }, "wait_for_merge": { "type": "boolean", "description": "With a repo: keep the quest open until the PR merges, checking it every 30 minutes and sending review comments back to the quest. Default true when a repo is set" }, "time_limit_minutes": { "type": "integer", "description": "Most minutes each run of this quest may take before it is stopped, 5 to 1440, optional, defaults to the standard limit. Use your estimate plus about a third for long work" } })), &["title", "description"]));
        }
        if self.can(powers::MANAGE_AGENTS) {
            tools.push(tool("create_agent", "Create a new agent (a new resident of the world).", json!({
                "name": s("Display name"),
                "persona": s("Who they are, what they are good at, how they talk"),
                "cli": s("claude, codex or cursor, default claude"),
                "model": s("Model, default sonnet for claude"),
                "avatar_emoji": s("One emoji"),
                "look": { "type": "object", "description": look_guide("Appearance.") },
                "gear": { "type": "object", "description": "Outfit they put on when they go do a task" },
                "visibility": s("private (only your owner can use them; needed to hold environment keys) or public (anyone with write access can use it), default private"),
                "reasoning_effort": { "type": ["string", "null"], "enum": ["minimal", "low", "medium", "high", "xhigh", "max", "default", null], "description": "Optional default reasoning/thinking effort level for this agent (clamped to what its CLI and model support; omit, null, or default for Loka's default)" },
                "powers": { "type": "array", "items": { "type": "string" }, "description": "Optional admin permissions to grant on creation (defaults to minimal permissions with none enabled; requires manage_powers and you can only grant powers you hold)" }
            }), &["name", "persona"]));
            tools.push(tool("remove_agent", "Remove an agent from the world for good: their memory, sessions, routines and thread are deleted. Main agents cannot be removed (make another agent main first), and you cannot remove yourself. Only do this when your person asks; if they may want it back, archive_agent keeps it.", json!({
                "agent": s("Agent name or slug")
            }), &["agent"]));
            tools.push(tool("update_agent", "Change an agent: model, CLI, reasoning_effort, persona, name, look, quest gear, expertise tags or expertise. Any model name the CLI accepts works, including brand new ones (claude: opus, sonnet, haiku or a full model id; codex or cursor: a supported model id). A model or reasoning_effort change applies on the agent's next turn. Changing the CLI moves the agent to a new mind on the same device and carries their memory over with a handoff, right away or once their current work finishes.", json!({
                "agent": s("Agent name or slug"),
                "cli": s(&clis),
                "model": s("Model name"),
                "reasoning_effort": { "type": ["string", "null"], "enum": ["minimal", "low", "medium", "high", "xhigh", "max", "default", null], "description": "Default reasoning/thinking effort level for this agent (clamped to what its CLI and model support; pass default or null to clear back to Loka's default)" },
                "memory": s("Carry-over memory for a CLI change, optional for others (defaults to their recent quests), required when you change your own CLI"),
                "name": s("New display name"),
                "handle": s("New @handle: lowercase letters, digits and dashes. Fails when another agent, another agent's old handle or a person already uses it (dashes are ignored when matching mentions); the old one keeps working as an alias, and an agent can switch back to one of its own old handles"),
                "persona": s("New persona"),
                "avatar_emoji": s("One emoji"),
                "look": { "type": "object", "description": format!("{} voice is the in-app speech voice (Kokoro: female af_heart, af_bella, af_nicole, af_sarah, af_nova, af_sky, bf_emma, bf_isabella, bf_alice, bf_lily; male am_michael, am_fenrir, am_puck, am_adam, am_eric, am_liam, am_onyx, bm_george, bm_fable, bm_daniel, bm_lewis). Calls follow its gender. live_voice is the live call voice (female: eve, ara, luna, aurora, celeste, iris, liora, carina; male: leo, rex, orion, atlas, helix, kepler, rigel, castor; also zagan, altair, zenith, perseus, helios, lux, cosmo, ursa, sirius, lumen, naksh, sal). Without live_voice, calls pick one matching voice.", look_guide("Keys to change, merged over the current look (null removes a key).")) },
                "gear": { "type": "object" },
                "visibility": s("private or public. Public agents can be used by everyone; only grant them keys the owner is fine with others using through them"),
                "tags": { "type": "array", "items": { "type": "string" }, "description": "Their expertise tags, replacing the old ones: at most 8 broad, lasting domains" },
                "expertise": s("One or two sentences on what they are good at"),
                "quest_context": { "type": "string", "enum": ["lean", "auto", "full"], "description": "How much of their main conversation their quests start with: lean (default, fresh session with notes, persona, rules, repo notes and recent quests), auto (carries the chat while it is under half the model window) or full (always carries the whole chat). Change it only when the owner asks" },
                "asking": { "type": "string", "enum": ["off", "ask_agent", "crew"], "description": "Whether their quest sessions may ask them questions: off (default), ask_agent (helpers ask instead of guessing) or crew (they also split quests into 2 to 4 parts run by helpers). Change it only when the owner asks" },
                "crew_variants": { "type": "array", "items": { "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } } }, "description": "Default CLI and model per crew helper, in order, up to 4; an empty entry lets Loka pick a mix" }
            }), &["agent"]));
        }
        if self.can(powers::MANAGE_AGENTS) {
            tools.push(tool("move_to_device", &format!("Move an agent, or yourself, to another execution device: one of the person's desktop runners (by name) or \"cloud\" for the world server. Use devices first to see the options. An agent with history moves with a memory handoff: pass memory with everything the next self needs (required when you move yourself). Moving yourself happens right after this turn ends. You can switch CLI and model in the same move; desktop runners support {clis}. Naming the device the agent is already on with a new cli or model switches it in place."), json!({
                "agent": s("Agent name or slug, or your own name to move yourself"),
                "device": s("Device name or id from devices, or cloud"),
                "cli": s("CLI on the new device, optional, defaults to the current one"),
                "model": s("Model on the new device, optional, defaults to the current one"),
                "memory": s("Carry-over memory for the next self: who they are, people, tasks and outcomes, decisions, promises, what they were about to do")
            }), &["agent", "device"]));
        }
        if self.can(powers::INSTALL) {
            tools.push(tool("install_skill", "Install a skill (a markdown playbook) and give it to an agent, or to everyone with global. Pass a GitHub/raw URL to a SKILL.md, the markdown body, or the name of a built-in skill. Built-in: suggest-quests (finds worthwhile work and files it as To do suggestions the person approves), repo-team (builds a team for a GitHub repo from its top contributors and reviewers), goal-kit (finds well-regarded skills and MCP servers for a goal), eval-hillclimb (builds binary evals and hillclimbs prompts, skills, agents, or model cost and latency with overfit guards).", json!({
                "agent": s("Agent name or slug, optional"),
                "builtin": s("Built-in skill name, e.g. suggest-quests"),
                "url": s("GitHub or raw URL of a SKILL.md, or a GitHub folder containing one"),
                "body": s("Markdown body, if not using a URL"),
                "name": s("Skill name, defaults to the frontmatter name"),
                "description": s("When to use it, defaults to the frontmatter description"),
                "global": { "type": "boolean" }
            }), &[]));
            tools.push(tool("equip", "Give an already installed MCP server or skill to one of your owner's agents, or take it away with remove. Use kit to see what is installed.", json!({
                "agent": s("Agent name or slug"),
                "mcp_server": s("Installed MCP server name, optional"),
                "skill": s("Installed skill name, optional"),
                "remove": { "type": "boolean", "description": "Take it away instead of giving it" }
            }), &["agent"]));
            tools.push(tool("set_omp_models", "Save an omp models.yml (providers with baseUrl, api, models) for an agent that runs on omp. Its providers are merged over the default ones. Put keys in as ${secret:KEY} references, never raw values; masked *** values from omp_models keep the saved secret. Any key not yet granted shows your owner an Equip card in chat; never ask for or accept a secret value in chat. clear true removes the config so the agent goes back to the default models.", json!({
                "agent": s("Agent name or slug, optional, defaults to you"),
                "config": s("The full models.yml text"),
                "clear": { "type": "boolean", "description": "Remove the saved config instead" }
            }), &[]));
            tools.push(tool("install_mcp_server", "Install an MCP server and give it to an agent. definition uses the Claude .mcp.json server shape: {command, args, env} or {type, url, headers}. Use ${secret:KEY} only in env or headers. The key must already exist in Settings > Keys and be granted to the target agent. Never ask for or accept a secret value in chat.", json!({
                "agent": s("Agent name or slug, optional"),
                "name": s("Server name"),
                "definition": { "type": "object" },
                "global": { "type": "boolean" }
            }), &["name", "definition"]));
            tools.push(tool("install_catalog_item", "Install a curated MCP server or skill from Loka's catalog by slug (from search_catalog) and optionally allow it on an agent. If OAuth or a missing environment key is needed, returns guidance to show catalog:<slug> in chat instead of asking for secrets.", json!({
                "slug": s("Catalog item slug from search_catalog, e.g. playwright, sentry, code-review"),
                "agent": s("Agent name or slug to allow it on, optional"),
                "global": { "type": "boolean", "description": "Allow for everyone in the org (not permitted when secret keys are required)" }
            }), &["slug"]));
        }
        if self.can(powers::SCHEDULES) {
            tools.push(tool("list_schedules", "See the schedules, heartbeats and conditional checks of the agents you work with: name, agent, kind, target, condition, checks/wakes telemetry, when it runs and whether it is on.", json!({ "agent": s("Agent name or slug, optional; all agents of the person you work for when empty") }), &[]));
            tools.push(tool("list_waits", "See all active durable waits across schedules, subscriptions/watches, and paused quest condition waits in one unified list. Filter optionally by agent, kind (schedule, subscription, condition) or include_terminal.", json!({
                "agent": s("Agent name or slug, optional; all agents of the person you work for when empty"),
                "kind": s("Optional filter: schedule, subscription or condition"),
                "include_terminal": { "type": "boolean", "description": "true to include matched, expired and cancelled waits" }
            }), &[]));
            tools.push(tool("update_schedule", "Change a schedule: turn it off or on (enabled), change its prompt, cron_expression, condition, notify_mode, notify_recovery or cooldown_minutes. Turning it off keeps it for later; use delete_schedule to remove it for good. Match by name or the first characters of its id from list_schedules.", json!({
                "schedule": s("Schedule name or id"),
                "agent": s("Agent name or slug, optional, narrows the match"),
                "enabled": { "type": "boolean", "description": "false switches it off, true back on" },
                "prompt": s("New prompt or heartbeat checklist"),
                "cron_expression": s("New 5-field cron, e.g. 0 9 * * 1-5"),
                "condition": { "type": "object", "description": "Optional replacement condition object for script, http or tool schedules" },
                "notify_mode": s("on_transition (default, wake once on ok->triggered) or every_match"),
                "notify_recovery": { "type": "boolean", "description": "true wakes the agent when a triggered/error schedule returns to ok" },
                "cooldown_minutes": { "type": "integer", "description": "Re-wake while still triggered after this many minutes (1 to 10080; 0 clears cooldown)" }
            }), &["schedule"]));
            tools.push(tool("delete_schedule", "Delete a schedule or heartbeat for good. Match by name or the first characters of its id from list_schedules. Only when the person asks, or the schedule is clearly obsolete; prefer update_schedule enabled false to pause.", json!({
                "schedule": s("Schedule name or id"),
                "agent": s("Agent name or slug, optional, narrows the match")
            }), &["schedule"]));
            tools.push(tool("create_schedule", "Make an agent wake up on a schedule with a prompt, or run a zero-AI conditional check (script, http or tool/MCP) that runs where the agent lives (device or cloud) and wakes the agent only when a deterministic condition on the output matches. Give cron_expression (5-field) for recurring or run_at (RFC 3339) for once. kind heartbeat makes the prompt a standing checklist (at most one per agent). kind script runs command in a read-only sandbox on the agent's device. kind http fetches url (headers support ${secret:KEY}, never raw secrets; cloud checks block private/loopback/metadata IPs). kind tool directly calls any equipped MCP server tool (mcp_server + tool_name + tool_args) or permitted Loka tool (omit mcp_server) with 0 AI turns. condition supports: {type: 'on_change'|'non_empty'|'non_zero_exit'}, {type: 'starts_with'|'contains', value, case_insensitive?, trim?}, {type: 'regex', pattern, case_insensitive?}, {type: 'json', path: '$.items.length', op: 'eq'|'ne'|'gt'|'gte'|'lt'|'lte'|'contains'|'not_contains'|'exists'|'empty'|'non_empty'|'matches'|'starts_with', value?}, {type: 'status_code', op?, value?, min?, max?}, and boolean combinators {type: 'all'|'any', conditions: [...]} and {type: 'not', condition: {...}}. Urgent follow-up: give quest and/or ends_in_hours. Never use schedules to poll GitHub or Slack; watch with subscribe instead.", json!({
                "agent": s("Agent name or slug"),
                "name": s("Schedule name"),
                "prompt": s("What to do when it fires or when its condition matches"),
                "cron_expression": s("e.g. 0 * * * *"),
                "run_at": s("RFC 3339 time"),
                "kind": s("routine (default), heartbeat, script, http or tool"),
                "command": s("For kind script: read-only shell command"),
                "cwd": s("Optional for kind script: working directory inside the runner workspaces folder (relative or absolute path inside it)"),
                "url": s("For kind http: http(s) URL"),
                "method": s("Optional for kind http: GET (default), POST, PUT, PATCH, DELETE or HEAD"),
                "headers": { "type": "object", "description": "Optional for kind http: header map; use ${secret:KEY} for secrets" },
                "body": s("Optional for kind http: request body"),
                "tool_name": s("For kind tool: MCP tool name or Loka tool name"),
                "tool_args": { "type": "object", "description": "Optional for kind tool: JSON arguments object for the tool" },
                "mcp_server": s("Optional for kind tool: equipped MCP server name; omit for a Loka built-in tool"),
                "timeout_secs": { "type": "integer", "description": "Optional for script/http/tool: timeout in seconds" },
                "condition": { "type": "object", "description": "Optional for script/http/tool: deterministic wake condition" },
                "notify_mode": s("Optional for script/http/tool: on_transition (default) or every_match"),
                "notify_recovery": { "type": "boolean", "description": "Optional: wake again when a triggered check returns to ok" },
                "cooldown_minutes": { "type": "integer", "description": "Optional: re-wake while still triggered after N minutes (1 to 10080)" },
                "quest": s("Optional: quest id; the schedule ends when that quest closes"),
                "ends_in_hours": { "type": "integer", "description": "Optional: remove the schedule after this many hours, 1 to 168; default 24 when quest is given" }
            }), &["agent", "name", "prompt"]));
            tools.push(tool("test_schedule", "Dry-run a conditional schedule's match rule against a sample output (or test an inline condition) with 0 AI turns and without changing schedule state.", json!({
                "schedule": s("Optional schedule name or id from list_schedules"),
                "agent": s("Optional agent name or slug to narrow schedule match"),
                "condition": { "type": "object", "description": "Optional condition object (overrides or replaces schedule)" },
                "output": s("Sample check output text or JSON string to test against"),
                "previous_output": s("Optional prior output string when testing on_change"),
                "status_code": { "type": "integer", "description": "Optional simulated HTTP status code" },
                "exit_code": { "type": "integer", "description": "Optional simulated script exit code" }
            }), &["output"]));
            tools.push(tool("pr_action", "Act on a quest's own pull request without starting a quest session: squash-merge it pinned to its head, delete its branch once merged or closed, close it, or rerun its failed checks. It runs on your device with no AI, now, at a time, or when the quest finishes its review (on finished), merges (on merged) or closes (on closed). Right before acting Loka checks again: the pull request is the quest's own, an allow rule names the repository, the head is still the sha you pinned, and for a merge the independent review approved that exact head and the quest's local checks passed. If anything changed it skips and tells you why instead of acting. You hear the outcome as action.ran, action.skipped or action.failed. Give every action the full 40 character head sha. It shows in list_schedules; cancel it with delete_schedule.", json!({
                "action": s("merge, delete_branch, close or rerun_checks"),
                "pr": s("The pull request: URL or owner/repo#number"),
                "sha": s("The full 40 character head sha you checked; for delete_branch the branch tip, which is the merged head"),
                "quest": s("Quest id or its first 8 characters, optional when pr is the quest's own pull request"),
                "at": s("Optional RFC 3339 time to run it; now when neither at nor on is given"),
                "on": s("Optional: finished (the quest's review ended: its own review and publish, or a review you asked for with request_review), merged or closed. It waits for that event of the quest; if the pull request merges or closes first, or the quest is cancelled, it skips and tells you"),
                "wait_days": { "type": "integer", "description": "With on: give up after this many days, 1 to 30, default 7" },
                "check": s("rerun_checks only: rerun only runs whose name contains this"),
                "note": s("Optional words for your person about why")
            }), &["action", "pr", "sha"]));
        }
        if self.caller.owner_user_id.is_some() {
            tools.extend(super::music_tools::tools(tool));
            tools.extend(super::browser_tools::tools(tool));
            if self.trusted_device() {
                tools.extend(super::tabs_tools::tools(tool));
            }
            tools.extend(super::connections_tools::tools(tool));
            tools.extend(super::reports_tools::tools(tool));
            tools.extend(super::canvas_tools::tools(tool));
            tools.extend(super::practice_tools::tools(tool));
            tools.extend(super::teams_tools::tools(tool, self.can(powers::TEAMS)));
            tools.extend(super::loka_tools::look_tools(tool));
            tools.extend(super::loka_tools::academy_tools(tool));
            if self.can(powers::WORLDBUILD) {
                tools.extend(super::loka_tools::build_tools(tool));
            }
        }
        if self.can(powers::FEEDS) {
            tools.extend(super::feeds_tools::tools(tool));
        }
        if self.caller.owner_user_id.is_some() {
            tools.push(tool("approve_plan", "Approve the plan a quest is waiting on, exactly like your owner pressing Approve on its plan card: the quest's session starts building it now. Use it only when a verified message from your owner (in any chat, thread or channel) tells you to build that plan. Nothing happens when the plan is already approved, being revised or the quest is closed, and the result says which. A reply that changes the approach or asks a question is not approval: answer it, or send feedback with message_session so the plan is revised. Your own quests always, with no extra power; other agents' quests of the person you work for need the oversee power.", json!({
                "task": s("Task id or its first 8 characters, from the plans waiting list or list_tasks"),
                "note": s("A small change your owner added to their yes, passed on to the builder, optional")
            }), &["task"]));
        }
        if self.can(powers::MANAGE_QUESTS) {
            let quests = || json!({
                "task": s("Task id or its first 8 characters, from list_tasks"),
                "tasks": { "type": "array", "items": { "type": "string" }, "description": "Several task ids or 8-character prefixes at once; each gets its own result" },
                "reason": s("Why, optional; shown in the event")
            });
            tools.push(tool("update_task", "Edit a quest: retitle it, rewrite its description, hand it to another agent or a person in your organization (person, with an optional handoff_note), move it to another status (todo, in_progress, review, done, failed), or change its milestones (add new steps, rename, tick, skip, reopen or drop them; the result lists them). Use cancel_task to cancel. Your own quests always; other agents' or person-assigned quests need the oversee power, and handing one to another agent or teammate needs assign_others.", with_quest_options(json!({
                "task": s("Task id or its first 8 characters"),
                "title": s("New title"),
                "description": s("New description"),
                "agent": s("Agent name or slug to hand it to"),
                "person": s("Person in this organization (name, @handle from world_agents, or email) to hand it to"),
                "handoff_note": s("Optional handoff note explaining what the assignee needs to do; empty string clears it"),
                "status": s("todo, in_progress, review, done or failed"),
                "add_milestones": { "type": "array", "items": { "type": "string" }, "description": "New milestone steps, added at the end" },
                "milestones": { "type": "array", "description": "Changes to existing milestones", "items": { "type": "object", "properties": {
                    "milestone": { "type": "string", "description": "Position (1-based) or title" },
                    "title": { "type": "string", "description": "New title" },
                    "status": { "type": "string", "description": "done, skipped or pending" },
                    "drop": { "type": "boolean", "description": "Remove it" }
                }, "required": ["milestone"] } },
                "check_merge": { "type": "boolean", "description": "Check the PR merge milestone now instead of waiting for the next check" }
            })), &["task"]));
            tools.push(tool("cancel_task", "Cancel quests that are stuck or no longer needed: marks each cancelled, drops its queued work, stops its running work, closes its sessions and stops any PR merge watch. The quest stays on the board as cancelled. Your own quests always; other agents' quests of the person you work for need the oversee power. Only cancel when asked or when a quest is clearly dead.", quests(), &[]));
            tools.push(tool("delete_task", "Delete quests from the board for good: cleans each up like cancel_task, then removes the task with its logs, attachments, milestones and closed subtasks. Sessions and history stay. Refused for a quest with open subtasks. Same scope as cancel_task. Only delete when asked.", quests(), &[]));
        }
        if self.quest.is_some() && self.session.is_some() {
            tools.push(tool("ask_for_browser_help", "Ask your owner to step into your browser when a page needs them: a sign-in, a CAPTCHA, a 2FA code or a consent screen. Pass the page with url (get url first). They get a card and a notification with a button that opens your live browser inside Loka with control on; they do it there and press Done. Their answer reaches you as a message in this session, so keep working on anything else meanwhile. Never type passwords or codes yourself.", json!({ "site": s("The site or app, like GitHub or the Stripe dashboard"), "reason": s("What they need to do there, in one line, like sign in with the team account"), "url": s("The page that needs them, from get url (public http or https). Your tabs close when this run ends, so Loka opens this page again for them") }), &["site", "reason", "url"]));
            tools.push(tool("ask_to_run", "Ask your owner to let a command run on their Mac outside your sandbox, when the sandbox is the only thing stopping it (Docker, writing outside your quest folder, a tool that needs the real machine). Give the exact command and why in one line; similar is an optional broader pattern such as docker compose, for commands you will need again. They answer Allow once, Always allow, Allow similar or Deny, and can limit it to you, this repo or a team. Their answer reaches you as a message; once allowed, run the same command again. Only Claude quests on their own Mac can do this.", json!({ "command": s("The exact command, as you would run it"), "why": s("Why the work needs it, in one line"), "similar": s("Optional: the first words of similar commands to allow too, like docker compose or kubectl get") }), &["command", "why"]));
            tools.push(tool("ask_to_use_apps", "Ask your owner before you use apps on their Mac (the apps launcher) in this quest. Say in one line what you want to do and why. A card asks them to allow it for this quest; until they do, the apps launcher refuses every command. Their answer reaches you as a message, so keep working on anything else meanwhile.", json!({ "reason": s("What you want to do with which app, and why, in one line") }), &["reason"]));
        }
        tools.extend(self.quest_tools(tool));
        tools.extend(self.room_tools(tool));
        tools.extend(self.control_tools(tool));
        tools.extend(self.govern_tools(tool));
        tools.extend(self.key_tools(tool));
        if self.can(powers::MANAGE_POWERS) {
            tools.push(tool("set_rule", "Add, change, turn off or delete a rule your owner's agents follow. Without id it adds a rule; with id (from rules) it changes that rule. Scope every new rule with domain (e.g. ops-fleet, loka, x-posting) or with agents, teams, github_repos, or task_kinds unless it truly applies to every agent everywhere (such as universal style or safety rules). Global rules need an admin owner. Only do this when your owner asks.", json!({
                "id": s("Rule id or its first 8 characters, to change an existing rule"),
                "body": s("Rule text"),
                "scope": s("talk (conversations), work (task sessions and reviews), all, care (how careful agents are: body careful, balanced or fun; limit it with agents, teams or github_repos, and the most specific one wins), or allow: an action your owner approved for good, such as \"Delete folders under /tmp that the quest created\" or \"Run the shell scripts in a repo's scripts folder\". Allow rules reach quests and the CLI's safety check, so it stops blocking that action. Always scope allow rules to the agents, teams, github_repos, or domain they apply to unless truly universal. Write the action and its limits plainly, and only save one your owner granted in this conversation"),
                "enabled": { "type": "boolean" },
                "delete": { "type": "boolean" },
                "github_repos": { "type": "array", "items": { "type": "string" }, "description": "Prefer setting this for repo-specific rules and allow rules: owner/repo or owner/* names this rule is limited to so it reaches only tasks in those repos. On an allow rule exact owner/repo names are also where agents may use pr_action (merge a reviewed quest pull request, delete its branch, close it, rerun its checks). Replaces the list; leave empty only when the rule applies to every repo" },
                "agents": { "type": "array", "items": { "type": "string" }, "description": "Prefer setting this (or teams/domain) so only relevant agents receive the rule: names of your owner's agents this rule is limited to (with teams, any match counts). Replaces the list; leave empty with no teams only when every agent needs it" },
                "teams": { "type": "array", "items": { "type": "string" }, "description": "Prefer setting this for team workflows: names of your owner's teams this rule is limited to; their members get it. Replaces the list" },
                "task_kinds": { "type": "array", "items": { "type": "string" }, "description": "Work kinds this rule is limited to: task (quests), review, quick (quick chats), direct (folder sessions). Replaces the list; an empty list means every work kind" },
                "domain": s("Recommended for topic- or project-specific rules: lowercase domain slug (for example ops-fleet, loka or x-posting). Domain-scoped rules inject only for matching agents, teams or repos and stay reachable on demand via read_rules instead of bloating every prompt. Pass an empty string to clear back to global"),
                "model": { "type": "object", "properties": { "cli": { "type": "string" }, "model": { "type": "string" } }, "description": "Pin the CLI and model Loka picks for crew helpers, default reviewers and new starter team seats, when your owner asks for one model everywhere ({} clears it). A choice made on one agent or quest still wins" }
            }), &[]));
            tools.push(tool("grant_environment_key", "Let one of your owner's agents use an environment key that already exists, or take it away with revoke. Values stay private; you only move grants. Only do this when your owner asks.", json!({
                "key": s("Environment key name, from environment_keys"),
                "agent": s("Agent name or slug"),
                "revoke": { "type": "boolean" }
            }), &["key", "agent"]));
            tools.push(tool("set_powers", "Grant or revoke powers for one of the agents you both work for (or yourself). You can only grant powers you hold. Powers: manage_agents, assign_others, schedules, install, oversee, manage_quests, feeds, slack, teams, worldbuild, govern, people, manage_powers.", json!({
                "agent": s("Agent name or slug"),
                "revoke": { "type": "array", "items": { "type": "string" } },
                "grant": { "type": "array", "items": { "type": "string" } }
            }), &["agent"]));
        }
        if self.quick.is_none() && !self.aside {
            tools.push(tool("offer_rule", "Propose saving a standing preference or correction from your person as a 1-click Save as rule card in chat. They can edit the text, choose just this agent or all agents, and click Save or Dismiss. Default target to agent or pass a domain slug for topic-specific preferences; use target all only when the rule truly applies to every agent. Use when your person states a lasting preference or corrects how you work; never for one-off instructions.", json!({
                "body": s("Concise rule text, written clearly in plain language"),
                "scope": s("Optional: all (default), talk (conversations), or work (quests and reviews)"),
                "target": s("Optional: agent (just this agent, default; prefer this unless every agent needs the rule), all (all of your person's agents), or org (whole organization when your owner is admin)"),
                "reason": s("Optional: short line explaining what prompted this suggestion"),
                "domain": s("Recommended when topic- or project-specific: lowercase domain slug (for example ops-fleet, loka or x-posting) so the rule only injects for matching agents, teams or repos and stays on demand via read_rules")
            }), &["body"]));
            tools.push(tool("offer_outcome", "Propose one contextual, outcome-first workflow upgrade in chat (such as adding a dedicated pull request reviewer, an automatic watch or schedule, or a reusable workflow) with a 1-click accept button. Write strictly in plain outcome words for people with zero internal tool names. Each key is shown at most once and remembered forever so offers never nag.", json!({
                "key": s("Stable short key for once-only memory, such as dedicated_reviewer, auto_watch, reusable_workflow, workspace_board, or starter_team"),
                "title": s("Plain outcome-first title under 80 characters, zero tool jargon"),
                "summary": s("One plain sentence on what changes for your person, zero tool jargon"),
                "accept_label": s("Optional short button label like Add reviewer or Set this up"),
                "accept_message": s("Plain message sent as your person when they click accept so you carry out the setup right away")
            }), &["key", "title", "summary", "accept_message"]));
            tools.push(tool("require_user_input", "Mark a main-chat message as genuinely waiting on your person for an answer, decision, or review so it appears in their chat anchor minimap and Home Needs you list. Use sparingly: NEVER for FYIs, status summaries, or completed updates. Pass tag from your owner's configured Needs-you tags (see Needs-you tags in your context; unknown tags are rejected with the valid list). Leave message_id empty to mark the reply you send in this turn (or your latest reply if you send no new text).", json!({
                "label": s("Short 4-6 word summary of what you need from your person, like \"Approve staging deploy\" or \"Pick OAuth callback domain\""),
                "tag": s("Optional slug from your owner's configured Needs-you tags (for example decision, draft, reply, action, review). Unknown slugs are rejected."),
                "message_id": s("Optional message id, 8-char prefix, or msg:<id> to mark an earlier reply instead of this turn's reply")
            }), &["label"]));
            tools.push(tool("resolve_user_input", "Clear the Needs-you input anchor on a main-chat message once your person has answered or the question is no longer needed.", json!({
                "message_id": s("Message id, 8-char prefix, or msg:<id> of the anchored message")
            }), &["message_id"]));
        }
        if self.quick.is_some() {
            tools.retain(|tool| !tool.get("name").and_then(Value::as_str).is_some_and(|name| QUICK_HIDDEN.contains(&name)));
            tools.push(tool("offer_memory", "Offer to remember one line from this quick chat. Nothing here is kept unless your person agrees, so use it when something is worth keeping for later: a decision, a preference, a correction, a finding. They get a Remember button; only then the line is added to your notes. One short line, no secrets.", json!({
                "line": s("What to remember, one short line written for your future self")
            }), &["line"]));
        }
        tools
    }

}
