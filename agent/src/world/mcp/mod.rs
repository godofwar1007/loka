use std::future::Future;
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use loka_shared::access::Role;
use loka_shared::db::Database;
use loka_shared::milestones::{self, MilestoneStore, NewMilestone};
use loka_shared::powers;
use loka_shared::pr_actions;
use loka_shared::runners::{AgentMove, AssignRunnerError, RunnerStore};
use loka_shared::world::{AgentSession, AgentUpdate, HandleRename, NewAgent, NewEvent, NewMessage, RenameHandleError, ReviewerChoice, SessionBrief, WorldAgent, WorldStore};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

#[allow(unused_imports)]
use super::{
    browser_tools, canvas_tools, connections_tools, feeds_tools, hooks, items_tools, loka_tools,
    music_tools, practice_tools, prompts, quests, reports_tools,
    tabs_tools, teams_tools,
    tool_catalog::{self, Catalog, Delivery, Role as ToolRole},
};

#[path = "../mcp_control.rs"]
mod control;
#[allow(unused_imports)]
pub use control::{TranscriptFetchError, TranscriptFetchRequest, TranscriptFetcher};
#[path = "../mcp_govern.rs"]
mod govern;
#[path = "../mcp_keys.rs"]
mod keys;
#[path = "../mcp_quest.rs"]
mod quest;
#[path = "../mcp_rooms.rs"]
mod rooms;
#[path = "../tool_results.rs"]
pub(crate) mod tool_results;

mod helpers;
mod schema;
mod dispatch;
mod agents;
mod tasks;
mod channels;
mod schedules;
mod kit;
mod rules;
mod ui;

#[cfg(test)]
#[path = "tests/core.rs"]
mod core_tests;
#[cfg(test)]
#[path = "tests/catalog_and_roles.rs"]
mod catalog_and_roles_tests;
#[cfg(test)]
use catalog_and_roles_tests::offline_server;

pub use helpers::{config_json_for, review_config_json_for, serve, task_config_json_for};
#[allow(unused_imports)]
use helpers::*;
#[allow(unused_imports)]
use schema::*;
#[allow(unused_imports)]
use tasks::*;
#[allow(unused_imports)]
use channels::*;
#[allow(unused_imports)]
use schedules::*;
#[allow(unused_imports)]
use kit::*;
#[allow(unused_imports)]
use rules::*;
#[allow(unused_imports)]
use ui::*;

const NOTE_COLOR_HELP: &str = "Sticky note colour on the person's board: lemon, mint, rose, aqua, honey, seafoam, coral or sand";

const NOTE_SIZE_HELP: &str = "Sticky note size: small (short, scrolls), medium (default) or large (two columns wide)";

const NOTE_POSITION_HELP: &str = "Place on the board, 1 is first; notes without one come after, oldest first";

pub struct Server {
    store: WorldStore,
    db: Database,
    caller: WorldAgent,
    read_only: bool,
    review: bool,
    on_shared_device: bool,
    quest: Option<Uuid>,
    session: Option<Uuid>,
    run: Option<Uuid>,
    quick: Option<Uuid>,
    aside: bool,
    aside_session: Option<Uuid>,
    delivery: Delivery,
    asking: bool,
    scheduled_check: bool,
    transcripts: Option<Arc<dyn TranscriptFetcher>>,
    result_scope: Uuid,
}

pub(crate) const OWNER_DEVICE_POWERS: &[&str] = &["install", "manage_powers", "manage_agents", "govern", "people"];

const SHOW_MEDIA_GUIDE: &str = "Show pictures or short videos in your owner's chat: screenshots, screen recordings, generated images, charts. Showing beats describing whenever the look matters: a page you checked, a UI you changed, a bug you saw, an image you made. Pass files, urls or upload_ids (up to 8 in all; PNG, JPEG, GIF and WebP up to 10 MB, MP4, MOV and WebM up to 25 MB). Set collapsed true for in-between shots from getting there and false for the result you want them to look at. Do not repeat the caption in your reply. To use one in a report, write ![caption](/api/world/uploads/<id>).";

pub(crate) const READ_ONLY_TOOLS: &[&str] = &[
    "world_agents",
    "share_link",
    "read_docs",
    "read_tool_result",
    "read_my_notes",
    "read_skill",
    "agent_activity",
    "list_tasks",
    "read_reasoning_state",
    "subscriptions",
    "list_channels",
    "find_expert",
    "my_sessions",
    "rules",
    "read_rules",
    "devices",
    "list_devices",
    "search_catalog",
    "setup_status",
    "list_items",
    "list_regions",
    "list_challenges",
    "progress_of",
];

const GET_UPLOAD_GUIDE: &str = "Save a file someone attached in chat to your work folder and get its path: audio, video, PDFs, any file the chat showed as an attachment (the upload id is in the message). Use it before you try to open, transcribe or grade a recording. Only task and followup sessions on your owner's own device have it; cloud runners and shared devices have no media folder to save into, and main turns and quick chats cannot open files, so they hand the work to a quest. Read the saved path with your normal file tools.";

const QUEST_CHANNEL_TOOLS: &[(&str, &str)] = &[
    ("read_channel", "Read the latest messages in your team channel or a channel you are in."),
    ("post_to_channel", "Post a short update in your team channel or a channel you are in. Put long detail in a thread (thread: msg:chN)."),
];

const QUEST_MESSAGE_TOOLS: &[(&str, &str)] = &[("message_agent", "Send a message to another agent, such as the main agent that started this quest (by name or handle), to hand over a report id or flag something. It reaches any agent in Loka and wakes an idle one. The built-in SendMessage tool cannot reach Loka agents (it fails with not reachable), so use this one. Do not wait for the reply.")];

const QUEST_CHANNEL_REFUSAL: &str = "task sessions can only use your team channels and channels you are in";

const QUICK_HIDDEN: &[&str] = &["update_my_notes", "reset_context", "start_task", "offer_rule", "offer_outcome", "require_user_input", "resolve_user_input"];

const ASIDE_HIDDEN: &[&str] = &["start_task", "offer_rule", "offer_outcome", "require_user_input", "resolve_user_input"];

fn hidden_in_session(quick: bool, aside: bool, name: &str) -> bool {
    quick && QUICK_HIDDEN.contains(&name) || aside && ASIDE_HIDDEN.contains(&name)
}

const RULE_MODEL_ON_ALLOW: &str = "approved actions cannot pin a model; put the pin on a work or all rule";

const QUESTION_LED_REFUSAL: &str = "a quest question started this side conversation, and a helper's question is never a reason to change your person's setup. Answer the question; your person can ask you directly.";

const RULE_TIMING: &str = "Command and host permissions update live on running quests. Allow rules update automatically on follow-ups and resumes without needing a brand-new quest.";

const SETUP_TOOLS: &[&str] = &["pr_action", "set_rule", "grant_environment_key", "install_mcp_server", "install_skill", "install_catalog_item", "equip", "set_omp_models", "set_powers", "update_agent", "add_feed", "update_feed", "approve_plan", "create_challenge", "create_course", "create_adventure", "offer_rule", "offer_outcome", "publish_kit", "revoke_kit", "install_kit", "grant_connection_to_agent", "calendar_create_event", "gmail_create_draft"];

fn connection_gate_check(
    scheduled_check: bool,
    trusted_device: bool,
    others_spoke: bool,
    private_reply: bool,
) -> Result<()> {
    if !trusted_device {
        bail!("connected account tools are only available on your owner's own devices or cloud worker");
    }
    if scheduled_check {
        return Ok(());
    }
    if others_spoke {
        bail!("someone else spoke in this turn, so you cannot read or change your owner's connected accounts here");
    }
    if !private_reply {
        bail!("your reply to this turn lands where other people or agents can read it, so you cannot read or change your owner's connected accounts from here. Do it from your own chat with your person.");
    }
    Ok(())
}

fn scheduled_check_tool_allowed(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
        || super::reports_tools::READ_TOOLS.contains(&name)
        || super::practice_tools::READ_TOOLS.contains(&name)
        || super::teams_tools::READ_TOOLS.contains(&name)
        || super::connections_tools::READ_TOOLS.contains(&name)
        || matches!(
            name,
            "read_canvas"
                | "search_canvases"
                | "find_messages"
                | "read_thread"
                | "read_channel"
                | "recent_events"
                | "list_todos"
                | "list_feeds"
                | "list_schedules"
                | "list_waits"
                | "kit"
                | "list_kits"
                | "environment_keys"
                | "features"
        )
}

fn follows_open_thread(read_only: bool) -> bool {
    !read_only
}

fn get_upload_reaches(read_only: bool, on_shared_device: bool) -> bool {
    read_only && !on_shared_device
}

fn tool_allowed(read_only: bool, name: &str) -> bool {
    !read_only || matches!(name, "show_media" | "get_upload" | "ask_to_use_apps" | "ask_for_browser_help" | "ask_to_run") || QUEST_CHANNEL_TOOLS.iter().chain(QUEST_MESSAGE_TOOLS).any(|(tool, _)| *tool == name) || quest::QUEST_TOOLS.contains(&name) || rooms::QUEST_TOOLS.contains(&name) || READ_ONLY_TOOLS.contains(&name) || super::reports_tools::READ_TOOLS.contains(&name) || super::reports_tools::QUEST_WRITE_TOOLS.contains(&name) || super::canvas_tools::CANVAS_TOOLS.contains(&name) || super::practice_tools::READ_TOOLS.contains(&name) || super::teams_tools::READ_TOOLS.contains(&name)
}

fn session_key(key: &str) -> &str {
    let key = key.trim();
    ["session:", "quest:"].iter().find_map(|tag| key.strip_prefix(tag)).unwrap_or(key).trim()
}

fn question_tool_allowed(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
        || super::reports_tools::READ_TOOLS.contains(&name)
        || super::practice_tools::READ_TOOLS.contains(&name)
        || super::teams_tools::READ_TOOLS.contains(&name)
        || matches!(name, "read_canvas" | "search_canvases" | "find_messages" | "list_todos" | "features")
}

pub(crate) const LOOK_SPECIES: &[&str] = &[
    "human", "businessman", "kid", "octopus", "bunny", "crab", "dino", "dragon", "frog", "penguin", "duck", "shark", "robot", "ghost",
    "axolotl", "bee", "fox", "cat", "dog", "panda", "bear", "raccoon", "sloth", "owl", "peacock", "parrot", "mouse",
    "unicorn", "cactus", "mushroom",
];

pub(crate) const LOOK_ACCESSORIES: &[&str] = &[
    "glasses", "headphones", "crown", "wizard", "beanie", "cap", "hardhat", "mortarboard", "headband", "bun",
    "beard", "scarf", "cape", "cloak", "apron", "briefcase",
];

pub(crate) fn look_guide(lead: &str) -> String {
    format!(
        "{lead} species is one of {} (aliases like squid, rabbit, dinosaur, android, kitten, toadstool or succulent work too); person and any other species draw a human. accessories is a list from {} (one hat at a time: wizard, beanie, cap, hardhat, mortarboard, crown). archetype, outfit and palette are free text.",
        LOOK_SPECIES.join(", "),
        LOOK_ACCESSORIES.join(", "),
    )
}

impl Server {
    pub fn new(store: WorldStore, db: Database, caller: WorldAgent) -> Self {
        Self { store, db, caller, read_only: false, review: false, on_shared_device: false, quest: None, session: None, run: None, quick: None, aside: false, aside_session: None, delivery: Delivery::Full, asking: false, scheduled_check: false, transcripts: None, result_scope: Uuid::new_v4() }
    }

    #[allow(dead_code)]
    pub(crate) fn with_transcripts(self, transcripts: Option<Arc<dyn TranscriptFetcher>>) -> Self {
        Self { transcripts, ..self }
    }

    pub(super) fn transcript_fetcher(&self) -> Option<&Arc<dyn TranscriptFetcher>> {
        self.transcripts.as_ref()
    }

    pub(super) fn is_aside(&self) -> bool {
        self.aside
    }

    pub(super) fn aside_session_id(&self) -> Option<Uuid> {
        self.aside_session
    }

    pub(crate) fn in_quick(self, quick: Option<Uuid>) -> Self {
        Self { quick, ..self }
    }

    pub(crate) fn in_aside(self, aside: bool, aside_session: Option<Uuid>) -> Self {
        Self { aside, aside_session: aside_session.filter(|_| aside), ..self }
    }

    pub(crate) fn delivering(self, delivery: Delivery) -> Self {
        Self { delivery, ..self }
    }

    #[allow(dead_code)]
    pub(crate) fn asking(self, asking: bool) -> Self {
        Self { asking, ..self }
    }

    pub(super) fn quick_session(&self) -> Option<Uuid> {
        self.quick
    }

    #[allow(dead_code)]
    pub(crate) fn in_quest(self, quest: Option<Uuid>, session: Option<Uuid>) -> Self {
        Self { quest, session, ..self }
    }

    #[allow(dead_code)]
    pub(crate) fn in_run(self, run: Option<Uuid>) -> Self {
        Self { run, ..self }
    }

    async fn quest_meter(&self, tool_name: &str) -> Option<String> {
        if !self.read_only || self.review || self.quest.is_none() || self.run.is_none() || meter_silent_for(tool_name) {
            return None;
        }
        let run_id = self.run?;
        let prev = {
            let guard = meter_emits().lock().unwrap();
            guard.get(&run_id).copied()
        };
        if let Some(stamp) = prev {
            if stamp.emitted_at.elapsed().as_secs() < 30 {
                return None;
            }
        }
        let meter = self
            .store
            .run_meter(self.run, self.session, self.quest)
            .await
            .ok()
            .flatten()?;
        let prev_tools = prev.map(|s| s.tool_calls);
        let elapsed_since = prev.map(|s| s.emitted_at.elapsed().as_secs());
        if !loka_shared::ledgers::should_emit_meter(&meter, prev_tools, elapsed_since) {
            return None;
        }
        let formatted = loka_shared::ledgers::format_meter(&meter)?;
        let mut guard = meter_emits().lock().unwrap();
        if guard.len() >= 512 && !guard.contains_key(&run_id) {
            guard.clear();
        }
        guard.insert(
            run_id,
            MeterStamp {
                emitted_at: std::time::Instant::now(),
                tool_calls: meter.tool_calls.unwrap_or(0),
            },
        );
        Some(formatted)
    }

    #[allow(dead_code)]
    pub(crate) fn read_only(self) -> Self {
        Self { read_only: true, ..self }
    }

    #[allow(dead_code)]
    pub(crate) fn in_review(self) -> Self {
        Self { read_only: true, review: true, ..self }
    }

    #[allow(dead_code)]
    pub fn in_scheduled_check(self) -> Self {
        Self { scheduled_check: true, ..self }
    }

    #[allow(dead_code)]
    pub(crate) fn on_shared_device(self) -> Self {
        Self { on_shared_device: true, ..self }
    }

    pub(crate) fn result_scope(self, result_scope: Uuid) -> Self {
        Self { result_scope, ..self }
    }

    fn tool_result_scope(&self) -> tool_results::Scope {
        tool_results::Scope::new(self.caller.id, self.caller.owner_user_id, self.result_scope, self.trusted_device())
    }

    pub(super) fn trusted_device(&self) -> bool {
        !self.on_shared_device
    }

    async fn tabs_gate(&self) -> Result<()> {
        super::tabs_tools::gate(self.trusted_device(), false, true)?;
        self.require_owner_asked().await
    }

    async fn private_turn(&self) -> Result<bool> {
        if self.quick.is_some() {
            return Ok(true);
        }
        if self.aside {
            let Some(id) = self.aside_session else { return Ok(false) };
            let asked_by = self.store.get_session(id).await?.filter(|s| s.agent_id == self.caller.id).and_then(|s| s.asked_by);
            return Ok(loka_shared::private_turn::owner_asked_aside(asked_by.as_ref(), self.caller.owner_user_id));
        }
        self.store.reply_is_private(self.caller.id).await
    }

    async fn connection_gate(&self) -> Result<()> {
        if self.scheduled_check {
            return connection_gate_check(true, self.trusted_device(), false, false);
        }
        let trusted = self.trusted_device();
        let others_spoke = trusted && self.store.others_spoke_now(self.caller.id).await?;
        let private_reply = trusted && !others_spoke && self.private_turn().await?;
        connection_gate_check(false, trusted, others_spoke, private_reply)
    }

    async fn check_channel_reach(&self, channel: Uuid) -> Result<()> {
        if self.store.agent_reaches_channel(channel, self.caller.id, !self.read_only).await? {
            return Ok(());
        }
        bail!(if self.read_only { QUEST_CHANNEL_REFUSAL } else { "that is a private conversation" })
    }

    fn allows(&self, name: &str) -> bool {
        if self.review {
            return quest::REVIEW_TOOLS.contains(&name);
        }
        if name == "submit_verdict" {
            return false;
        }
        if self.scheduled_check {
            if self.on_shared_device || !scheduled_check_tool_allowed(name) {
                return false;
            }
            return self
                .tools()
                .iter()
                .any(|t| t.get("name").and_then(Value::as_str) == Some(name));
        }
        tool_allowed(self.read_only, name) && !hidden_in_session(self.quick.is_some(), self.aside, name) && (name != "offer_memory" || self.quick.is_some()) && (name != "get_upload" || get_upload_reaches(self.read_only, self.on_shared_device))
    }

    fn tool_role(&self) -> ToolRole {
        if self.review {
            ToolRole::Review
        } else if self.quick.is_some() {
            ToolRole::Quick
        } else if self.aside {
            ToolRole::Aside
        } else if self.read_only {
            ToolRole::Quest
        } else {
            ToolRole::Main
        }
    }

    fn catalog(&self, delivery: Option<Delivery>) -> Catalog {
        Catalog::new(self.tool_role(), delivery.unwrap_or(self.delivery), self.listed_tools())
    }

    fn hook_scope(&self) -> Uuid {
        self.run.unwrap_or(self.result_scope)
    }

    fn unwrapped_call(&self, params: &Value, delivery: Delivery) -> std::result::Result<(String, Value), (String, bool)> {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let args = match params.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(value) => value.clone(),
        };
        if delivery != Delivery::Index {
            return Ok((name, args));
        }
        let catalog = self.catalog(Some(delivery));
        let (name, args) = match name.as_str() {
            tool_catalog::FIND_TOOLS => return Err((catalog.find(args.get("query").and_then(Value::as_str).unwrap_or("")), false)),
            tool_catalog::USE_TOOL => tool_catalog::use_tool_target(&args),
            _ => (name, args),
        };
        if name == tool_catalog::FIND_TOOLS || name == tool_catalog::USE_TOOL {
            return Err((catalog.unknown_note(&name), true));
        }
        Ok((name, args))
    }

    fn listed_tools(&self) -> Vec<Value> {
        let mut tools = self.tools();
        tools.retain(|tool| tool.get("name").and_then(Value::as_str).is_some_and(|name| self.allows(name)));
        if self.read_only {
            for tool in &mut tools {
                let short = tool.get("name").and_then(Value::as_str).and_then(|name| QUEST_CHANNEL_TOOLS.iter().chain(QUEST_MESSAGE_TOOLS).find(|(t, _)| *t == name)).map(|(_, d)| *d);
                if let Some(short) = short {
                    tool["description"] = json!(short);
                }
            }
        }
        tools
    }

    pub async fn jsonrpc(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id")?.clone();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        Some(match method {
            "initialize" => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {
                    "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "world", "version": env!("CARGO_PKG_VERSION") }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": self.catalog(Delivery::of_message(msg)).listed() } }),
            "tools/call" => {
                let delivery = Delivery::of_message(msg).unwrap_or(self.delivery);
                let (name, args) = match self.unwrapped_call(&params, delivery) {
                    Ok(call) => call,
                    Err((text, is_error)) => {
                        let meter = None;
                        let content = tool_result_content(text, meter);
                        return Some(json!({ "jsonrpc": "2.0", "id": id, "result": { "content": content, "isError": is_error } }));
                    }
                };
                let name = name.as_str();
                let scope_id = self.hook_scope();
                let role = self.tool_role();
                let denied = match super::hooks::default_pipeline().run_pre(&super::hooks::PreToolCtx {
                    tool_name: name,
                    args: &args,
                    role,
                    scope_id,
                }) {
                    super::hooks::PreToolDecision::Allow => None,
                    super::hooks::PreToolDecision::Deny(reason) => Some(reason),
                };
                let outcome = match denied {
                    None => {
                        if self.allows(name) {
                            Box::pin(self.call(name, &args)).await
                        } else if self.quick.is_some() {
                            Err(anyhow!("{name} is not available in a quick chat. Nothing here changes your memory unless your person agrees; use offer_memory for one line worth keeping."))
                        } else if self.scheduled_check {
                            Err(anyhow!("{name} is not permitted for this agent's scheduled tool check"))
                        } else if self.aside {
                            Err(anyhow!("{name} is not available in an aside. Asides only answer a question; say what should happen in your answer instead."))
                        } else {
                            Err(anyhow!("{name} is not available in task sessions, which only get read-only Loka tools. Put this step in your report so your main session can do it."))
                        }
                    }
                    Some(reason) => Err(anyhow!(reason)),
                };
                let (text, is_error) = match outcome {
                    Ok(text) if name == "read_tool_result" => (text, false),
                    Ok(text) => (tool_results::bounded(&self.store, self.tool_result_scope(), text).await, false),
                    Err(error) => {
                        let text = error.to_string();
                        let missing = delivery == Delivery::Index && text.starts_with("unknown tool ");
                        (if missing { self.catalog(Some(delivery)).unknown_note(name) } else { text }, true)
                    }
                };
                let post = super::hooks::default_pipeline().run_post(
                    &super::hooks::PostToolCtx {
                        tool_name: name,
                        args: &args,
                        role,
                        scope_id,
                        is_error,
                    },
                    text,
                );
                let meter = if !post.is_error { self.quest_meter(name).await } else { None };
                let content = tool_result_content(post.text, meter.as_deref());
                json!({ "jsonrpc": "2.0", "id": id, "result": {
                    "content": content, "isError": post.is_error
                }})
            }
            _ => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "method not found" } }),
        })
    }

    fn session_scope(&self) -> (Option<Uuid>, Option<Uuid>) {
        match self.caller.owner_user_id {
            Some(owner) if self.can(powers::OVERSEE) => (None, Some(owner)),
            _ => (Some(self.caller.id), None),
        }
    }

    async fn session_or_quest_session(&self, key: &str) -> Result<AgentSession> {
        let key = session_key(key);
        let (scope, owner) = self.session_scope();
        if let Some(session) = self.store.find_session_for(scope, owner, key).await? {
            return Ok(session);
        }
        match self.store.find_quest_session_for(self.caller.id, owner, key).await? {
            Some((_, Some(session))) => Ok(session),
            Some((quest, None)) => bail!("that quest has no open session to message. Resume it with start_task on task_id {quest}, which continues it in a fresh session on the same branch"),
            None => bail!("no such session or quest of yours; use my_sessions"),
        }
    }

    fn can(&self, power: &str) -> bool {
        (self.trusted_device() || !OWNER_DEVICE_POWERS.contains(&power)) && self.caller.has_power(power)
    }

    fn require(&self, power: &str) -> Result<()> {
        if self.can(power) {
            return Ok(());
        }
        bail!("you do not have the {power} power; the person you work for, or an agent with manage_powers, can grant it")
    }

    async fn admin_reach(&self) -> bool {
        self.caller.is_main && self.owner_role().await.is_ok_and(|role| role == Role::Admin)
    }

    async fn owner_role(&self) -> Result<Role> {
        let Some(owner) = self.caller.owner_user_id else { return Ok(Role::View) };
        Ok(self.store.role_in_org(owner, self.caller.org_id).await?.map(|r| r.ladder()).unwrap_or(Role::View))
    }

    async fn agent(&self, name: &str) -> Result<WorldAgent> {
        let found = self.store.find_agent_in(self.caller.org_id, name).await?;
        let reach = self.admin_reach().await;
        let agent = found
            .filter(|agent| reach || agent_visible_to(self.caller.owner_user_id, agent.owner_user_id, &agent.visibility))
            .ok_or_else(|| anyhow!("no agent called {name}; use world_agents for exact agent and people handles"))?;
        Ok(agent)
    }

    async fn resolve_org_person(&self, wanted: &str) -> Result<loka_shared::access::Person> {
        let org = self.caller.org_id.ok_or_else(|| anyhow!("you are not in an organization"))?;
        self.store.resolve_org_person(org, wanted).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn hand_off(
        &self,
        a: &WorldAgent,
        owner: Uuid,
        target_id: Option<Uuid>,
        place: &str,
        cli: String,
        model: String,
        memory: Option<&str>,
        reasoning_effort: Option<Value>,
    ) -> Result<String> {
        let runners = RunnerStore::new(self.store.pool().clone());
        let moving_self = a.id == self.caller.id;
        let summary = match memory {
            Some(memory) => memory.to_string(),
            None if moving_self => bail!("memory is required when you switch yourself: write everything your next self needs to stay you"),
            None => self.store.handoff_memory(a.id, &format!("{} moved you to {place} with {cli} {model}.", self.caller.name)).await?,
        };
        let target_move = AgentMove {
            runner_id: target_id,
            cli: cli.clone(),
            model: model.clone(),
            summary,
            by: Some(self.caller.name.clone()),
            reasoning_effort,
        };
        runners.queue_move(a.id, &target_move).await?;
        if !moving_self {
            runners.apply_pending_move(a.id).await?;
        }
        if !runners.has_pending_move(a.id).await? {
            let now = self.store.get_agent(a.id).await?.ok_or_else(|| anyhow!("agent vanished"))?;
            if now.cli != cli || now.model != model || runners.agent_runner(owner, a.id).await?.map(|r| r.id) != target_id {
                bail!("the switch to {place} with {cli} {model} failed; check recent_events for agent.move_failed")
            }
            Ok(format!("{} now runs on {place} with {cli} {model}, carrying the memory over.", a.name))
        } else if moving_self {
            Ok(format!("You switch to {cli} {model} on {place} right after this turn ends. Your next turn starts there with the memory you wrote."))
        } else {
            Ok(format!("{} is busy; they switch to {cli} {model} on {place} as soon as their current work finishes.", a.name))
        }
    }

    async fn ensure_cli_allowed(&self, cli: Option<&str>, agent: &WorldAgent) -> Result<()> {
        if cli != Some(loka_shared::backends::OPENCODE) {
            return Ok(());
        }
        let runner = match agent.owner_user_id {
            Some(owner) => RunnerStore::new(self.store.pool().clone()).agent_runner(owner, agent.id).await?,
            None => None,
        };
        if !loka_shared::backends::allowed_on(loka_shared::backends::OPENCODE, runner.as_ref().map(|r| &r.capabilities)) {
            bail!(loka_shared::backends::OPENCODE_DISABLED);
        }
        Ok(())
    }

    async fn managed_agent(&self, name: &str) -> Result<WorldAgent> {
        let agent = self.agent(name).await?;
        if !agent_manageable_by(self.caller.owner_user_id, agent.owner_user_id) {
            bail!("you can only manage your own agents");
        }
        Ok(agent)
    }

    async fn require_global_install_access(&self, global: bool) -> Result<()> {
        if global {
            bail!("agents cannot install something for everyone; an admin adds shared servers and skills in the app");
        }
        Ok(())
    }

    async fn other_managed(&self, name: Option<&str>) -> Result<Option<WorldAgent>> {
        let Some(name) = name else { return Ok(None) };
        let agent = self.managed_agent(name).await?;
        if agent.id == self.caller.id {
            return Ok(None);
        }
        self.require(powers::MANAGE_AGENTS)?;
        Ok(Some(agent))
    }

    fn owner(&self) -> Result<Uuid> {
        self.caller.owner_user_id.ok_or_else(|| anyhow!("this agent has no owner, so it cannot do that"))
    }

}
