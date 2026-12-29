use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, bail, Result};
use loka_shared::channels::Author;
use loka_shared::milestones::{Milestone, MilestoneStore, NewMilestone};
use loka_shared::powers;
use loka_shared::runners::{RunnerStore, RunnerView, UpdateRunner};
use loka_shared::transcripts::{
    SubmessagePhase, TranscriptBlock, TranscriptResponse, TranscriptState, DEFAULT_TRANSCRIPT_LIMIT,
    MAX_TRANSCRIPT_LIMIT,
};
use loka_shared::world::{KitKind, NewEvent, RetryRunError, SessionRun, WorldAgent, WorldStore};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{short, Server};

pub const RUN_LOG_MAX_BYTES: usize = 12 * 1024;
const RUN_LOG_BLOCK_TEXT_CHARS: usize = 2_400;
const RUN_LOG_TOOL_INPUT_CHARS: usize = 600;
const RUN_LOG_TOOL_OUTPUT_CHARS: usize = 1_200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptFetchRequest {
    pub run_id: Uuid,
    pub viewer_user_id: Uuid,
    pub cursor: Option<String>,
    pub limit: usize,
    pub include_thinking: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptFetchError {
    NotFound,
    Forbidden,
    Unavailable(String),
}

pub trait TranscriptFetcher: Send + Sync {
    fn fetch(
        &self,
        request: TranscriptFetchRequest,
    ) -> Pin<
        Box<
            dyn Future<Output = std::result::Result<TranscriptResponse, TranscriptFetchError>>
                + Send
                + '_,
        >,
    >;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunLogDetail {
    Summary,
    Submessages,
    Thinking,
}

impl RunLogDetail {
    fn parse(raw: Option<&str>) -> Result<Self> {
        match raw.map(str::trim).filter(|v| !v.is_empty()) {
            None | Some("summary") => Ok(Self::Summary),
            Some("submessages") => Ok(Self::Submessages),
            Some("thinking") => Ok(Self::Thinking),
            Some(_) => bail!("detail must be summary, submessages or thinking"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Submessages => "submessages",
            Self::Thinking => "thinking",
        }
    }
}

pub(super) const CONTROL_TOOLS: &[&str] = &[
    "start_folder_session",
    "stop_run",
    "retry_run",
    "run_history",
    "run_log",
    "set_academy",
    "uninstall",
    "omp_models",
    "remove_from_channel",
    "edit_channel_message",
    "check_provider",
    "owner_prefs",
    "rename_device",
    "dismiss_wanted_key",
    "notifications",
    "set_up_starter_team",
    "suggest_setup",
    "storage",
    "clean_up",
];

const OWNER_ONLY: &str = "only when your verified owner asks for it in this turn";

impl Server {
    pub(super) fn control_tools(&self, tool: fn(&str, &str, Value, &[&str]) -> Value) -> Vec<Value> {
        let s = |d: &str| json!({ "type": "string", "description": d });
        let mut tools = vec![
            tool("run_history", "List recent runs (main turns, quests, reviews, asides, folder sessions) of you or another agent of your person, newest first: run id, kind, status, when, how long, cost, and for failures the cause in plain words. Use run_log on a run id for the details.", json!({
                "agent": s("Agent name or slug, optional, defaults to you"),
                "status": s("Only runs with this status: queued, running, completed, failed, timed_out or cancelled, optional"),
                "kind": s("Only this kind: turn, task, followup, review, aside, direct, optional"),
                "limit": { "type": "integer", "description": "1 to 30, default 10" }
            }), &[]),
            tool("run_log", "Look inside one run of an agent of your person: its status, cost, tokens and duration, the failure cause and error, the start of its prompt, the end of its output and its last executor steps. Pass detail submessages or thinking (with optional cursor, or tail for the end) to read the run's local transcript from your person's device, capped at 12 KB and falling back to saved steps when offline.", json!({
                "run": s("Run id or its first 8 characters, from run_history"),
                "steps": { "type": "integer", "description": "How many steps or blocks to show: 1 to 40 for summary (default 15), or up to 200 for local detail (default 50)" },
                "detail": { "type": "string", "enum": ["summary", "submessages", "thinking"], "description": "summary (default, saved steps), submessages (local progress notes, tools and errors without reasoning), or thinking (includes reasoning blocks)" },
                "cursor": s("Pagination cursor from an earlier run_log call, or tail to read the end of the run first; used with detail submessages or thinking")
            }), &["run"]),
            tool("stop_run", "Stop a running quest, follow-up, review, aside or folder session run, or withdraw one that is still queued so it never starts. With step true only the step it is running right now is stopped and the work carries on. Your own runs always; other agents' runs of your person need the oversee power. Main turns cannot be stopped.", json!({
                "run": s("Run id or its first 8 characters"),
                "step": { "type": "boolean", "description": "Stop just the current step instead of the whole run, default false" }
            }), &["run"]),
            tool("retry_run", "Retry a failed or timed out run from where it stopped. Refused when newer work exists for it or it already has an active run. Same scope as stop_run.", json!({
                "run": s("Run id or its first 8 characters")
            }), &["run"]),
            tool("check_provider", "Check a model provider key your person saved (anthropic, openai, openrouter, xai, gemini, fal and so on): whether it is saved, whether its format looks right and, with live, whether the provider accepts it. The value is never shown.", json!({
                "provider": s("Provider id or name"),
                "live": { "type": "boolean", "description": "Also make one cheap call to the provider, default false" }
            }), &["provider"]),
            tool("remove_from_channel", "Take agents of your person out of a public channel you are in, or leave it yourself with leave.", json!({
                "channel": s("Channel name or id"),
                "agents": { "type": "array", "items": { "type": "string" }, "description": "Agents to remove, by name or slug" },
                "leave": { "type": "boolean", "description": "Leave the channel yourself" }
            }), &["channel"]),
            tool("edit_channel_message", "Fix one of your own messages in a channel. People see it marked edited.", json!({
                "channel": s("Channel name or id"),
                "message": s("Message id, like msg:ch123 or 123"),
                "text": s("The new text")
            }), &["channel", "message", "text"]),
        ];
        if self.caller.owner_user_id.is_some() {
            tools.push(tool("start_folder_session", &format!("Work with an agent directly in a folder your person shared under Workshop on one of their Macs: a fresh session with full tools in that folder on the Mac that holds it, no quest, worktree, review or PR. devices lists the shared folders per Mac. The agent does not move. Use it {OWNER_ONLY}. Follow up with message_session on the session id."), json!({
                "folder": s("Shared folder name or id, from devices"),
                "prompt": s("What to do in the folder"),
                "agent": s("Agent name or slug, optional, defaults to you; another agent needs assign_others"),
                "cli": s("CLI for this session, optional"),
                "model": s("Model for this session, optional; needed when cli differs from the agent's")
            }), &["folder", "prompt"]));
        }
        if self.caller.is_main && self.caller.owner_user_id.is_some() {
            tools.push(tool("owner_prefs", &format!("Read your person's Loka settings, or change them {OWNER_ONLY}: how to begin big work (before_big_work: ask_when_unclear, just_build or always_show_plan), whether an @mention of them in a channel wakes you (mention_wakes_main), their status (emoji and text, or clear_status), and which Slack source feeds passive mentions (desktop, app or both). With no changes it only reads them."), json!({
                "before_big_work": { "type": "string", "enum": ["ask_when_unclear", "just_build", "always_show_plan"] },
                "mention_wakes_main": { "type": "boolean" },
                "status_emoji": s("One emoji, optional"),
                "status_text": s("Short status, up to 100 characters, optional"),
                "clear_status": { "type": "boolean" },
                "slack_source": s("desktop, app or both")
            }), &[]));
            tools.push(tool("set_academy", &format!("Turn Academy offers (short challenges while quests run) on or off for your person, {OWNER_ONLY}."), json!({
                "on": { "type": "boolean" }
            }), &["on"]));
        }
        if self.caller.is_main && self.caller.owner_user_id.is_some() && self.can(powers::MANAGE_AGENTS) {
            tools.push(tool("set_up_starter_team", &format!("Build your person's starter team in one step, with you as coordinator: 2 coders on their strongest model and a reviewer (no watcher agents: each agent watches what its work needs with subscribe); a roster rule naming everyone's one job, a notes skill for each agent and a nightly notes and reset. Models come from the CLIs they actually have. Safe to repeat: it only adds what is missing and never duplicates. Use preview true first to show who would be created; build it {OWNER_ONLY}. Undo with remove_agent, delete_schedule, delete_team and their rules page."), json!({
                "preview": { "type": "boolean", "description": "Only show what would be created, default false" },
                "team": { "type": "boolean", "description": "Also group the two coders in a team with a lead and its own channel, default false" }
            }), &[]));
        }
        if self.caller.is_main && self.caller.owner_user_id.is_some() {
            tools.push(tool("suggest_setup", &format!("Offer to read how your person already works with Claude Code, Codex, Cursor and omp on their own Mac (recent sessions, CLAUDE.md and AGENTS.md, MCP settings) and suggest a team, skills, rules, MCP servers, repos and starting notes. Without sources it posts a card where they tick which CLIs to read and a time range; with sources it starts reading right away, {OWNER_ONLY}. Reading happens on their Mac and only suggestions come back as a card they pick from; nothing is created until they pick it."), json!({
                "sources": { "type": "array", "items": { "type": "string", "enum": loka_shared::setup_scan::SOURCES }, "description": "CLIs to read, optional" },
                "days": { "type": "integer", "description": "How many days back to read, 1 to 365, default 30" }
            }), &[]));
        }
        if self.can(powers::MANAGE_AGENTS) {
            tools.push(tool("rename_device", &format!("Rename one of your person's devices (desktop runners), {OWNER_ONLY}."), json!({
                "device": s("Device name or id, from devices"),
                "name": s("New name, up to 80 characters")
            }), &["device", "name"]));
        }
        if self.can(powers::INSTALL) {
            tools.push(tool("uninstall", "Remove an MCP server or a skill from the world for good: every agent loses it. Only ones your person installed; ones installed for everyone are removed by an admin in the app. To take one away from a single agent use equip with remove. Notes skills are kept; use update_my_notes. Only when your person asks.", json!({
                "mcp_server": s("Installed MCP server name, optional"),
                "skill": s("Installed skill name, optional")
            }), &[]));
            tools.push(tool("omp_models", "Read the omp models.yml saved for an agent, with secret values masked, which keys it references and whether each is granted, and the models it offers. Clear it with set_omp_models clear true.", json!({
                "agent": s("Agent name or slug, optional, defaults to you")
            }), &[]));
        }
        if self.can(powers::MANAGE_POWERS) {
            tools.push(tool("dismiss_wanted_key", "Drop a key from the list of keys an agent wanted after a transfer (environment_keys shows them) once your person decided not to give it.", json!({
                "agent": s("Agent name or slug"),
                "key": s("Key name")
            }), &["agent", "key"]));
        }
        if self.caller.is_main && self.caller.owner_user_id.is_some() {
            tools.push(tool("storage", "See how much space your person's agents take in Loka (chats, run history, run step logs, activity), per agent, with when each was last active and past cleanups, plus the disk their devices spend on quest folders and quest temp folders (total, how much of it is temp build output, free space, and how much belongs to closed quests) and, separately, on rebuildable build caches (cargo targets, node_modules, .next and the shared dependency caches). Read only. Use it when they ask what is using space or want to tidy up, then suggest a clean_up.", json!({}), &[]));
            tools.push(tool("clean_up", &format!("Permanently delete old data of your person's agents to free space. Kinds: run_logs (step logs, prompts and raw output of finished runs; cost and run list stay), chats (chat messages older than the cutoff), quests (closed quests with their sessions, runs and logs; lifetime cost stays), activity (old activity feed events and cleared bell items), quest_folders (the quest folders, meaning checkouts, private temp folders and scratch files of closed quests on your person's devices, oldest first; branches, commits and pull requests stay, older_than_days and agent do not apply), caches (rebuildable build caches on the devices: cargo target, node_modules and .next folders of every quest that is not building right now plus the shared dependency caches; source and unsaved work are never touched, the next build is only slower, older_than_days and agent do not apply). Loka already clears build output and closed quests by itself when a device runs low, so use this only when your person asks to tidy up, never to make room for a waiting run. Without confirm it only previews what would go and how much space it frees: always preview first, tell your person exactly what will be deleted, and that it cannot be undone. Pass confirm true {OWNER_ONLY}, after they agreed to that exact cleanup."), json!({
                "kind": s("run_logs, chats, quests, activity, quest_folders or caches"),
                "older_than_days": { "type": "integer", "description": "Only data older than this many days, 7 to 3650 (not used for quest_folders and caches)" },
                "agent": s("Agent name or slug, optional, defaults to all of your person's agents"),
                "confirm": { "type": "boolean", "description": "Really delete, default false (preview)" }
            }), &["kind"]));
        }
        if self.can(powers::OVERSEE) && self.caller.owner_user_id.is_some() {
            tools.push(tool("notifications", &format!("Read your person's notification bell, newest last: open asks, agent messages, mentions, reminders, failed quests and stuck agents. Items clear themselves when answered or opened; nothing is cleared unless you pass mark_seen, {OWNER_ONLY}."), json!({
                "unread_only": { "type": "boolean", "description": "Only unread ones, default false" },
                "mark_seen": { "type": "boolean", "description": "Clear everything in the bell after reading, default false" },
                "limit": { "type": "integer", "description": "1 to 60, default 20" }
            }), &[]));
        }
        tools
    }

    pub(super) async fn require_owner_asked(&self) -> Result<()> {
        if self.question_led().await? {
            bail!("{}", super::QUESTION_LED_REFUSAL);
        }
        if !self.trusted_device() {
            bail!("this changes your person's own setup, so it cannot be done from a device someone else shared; ask them to do it in the app");
        }
        if self.store.owner_asked_now(self.caller.id).await? {
            return Ok(());
        }
        if let Some(quick) = self.quick_session() {
            if self.store.quick_owner_live(quick, self.caller.id).await? {
                return Ok(());
            }
        }
        bail!("this changes your person's own setup, so it only works while you answer a verified message from them; ask them to tell you directly")
    }

    async fn owner_run(&self, key: &str) -> Result<(SessionRun, WorldAgent)> {
        let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you do not work for anyone, so there are no runs to look at"))?;
        let key = key.trim().trim_start_matches("run:");
        if key.len() < 4 {
            bail!("give at least the first 8 characters of the run id");
        }
        let found = self.store.find_owner_runs(owner, key).await?;
        let run = match found.as_slice() {
            [] => bail!("no run of your person's agents starts with {key}; run_history lists them"),
            [one] => one.clone(),
            many => bail!("{key} matches {} runs; use more characters", many.len()),
        };
        let agent = self.store.get_agent(run.agent_id).await?.ok_or_else(|| anyhow!("that run's agent is gone"))?;
        Ok((run, agent))
    }

    fn require_run_control(&self, agent: &WorldAgent) -> Result<()> {
        if agent.id != self.caller.id {
            self.require(powers::OVERSEE)?;
        }
        Ok(())
    }

    async fn require_local_transcript_access(&self, owner: Uuid) -> Result<()> {
        if !self.trusted_device() {
            bail!("local transcripts are only available on your person's own device");
        }
        if self.is_aside() {
            let Some(sid) = self.aside_session_id() else {
                bail!("local transcripts are only available to your person");
            };
            let Some(session) = self.store.get_session(sid).await?.filter(|s| s.agent_id == self.caller.id) else {
                bail!("local transcripts are only available to your person");
            };
            if !aside_allows_local_transcript(&self.store, session.asked_by.as_ref(), owner).await? {
                bail!("local transcripts are only available to your person");
            }
            return Ok(());
        }
        if let Some(qid) = self.quick_session() {
            let allowed = self
                .store
                .get_session(qid)
                .await?
                .filter(|s| s.agent_id == self.caller.id)
                .is_some_and(|s| loka_shared::quick::asker(&s) == Some(owner));
            if !allowed {
                bail!("local transcripts are only available to your person");
            }
            return Ok(());
        }
        if self.store.others_spoke_now(self.caller.id).await? {
            bail!("local transcripts are only available in your person's own turns");
        }
        Ok(())
    }

    async fn format_saved_run_log(&self, run: &SessionRun, mut out: Vec<String>, steps: i64, note: Option<&str>) -> Result<String> {
        out.push(format!("Prompt starts: {}", short(&run.prompt, 600)));
        if let Some(output) = run.output.as_deref().filter(|o| !o.trim().is_empty()) {
            out.push(format!("Output ends: {}", tail(output, 1500)));
        }
        if let Some(note) = note {
            out.push(note.to_string());
        }
        let events = self.store.run_events_tail(run.id, steps).await?;
        if !events.is_empty() {
            out.push("Last steps:".into());
            for e in events {
                out.push(format!(
                    "- {} {}{}: {}",
                    e.created_at.format("%H:%M:%S"),
                    e.kind,
                    e.tool.map(|t| format!(" {t}")).unwrap_or_default(),
                    short(&e.body, 300)
                ));
            }
        }
        let text = out.join("\n");
        if note.is_some() {
            Ok(truncate_utf8_bytes(&text, RUN_LOG_MAX_BYTES))
        } else {
            Ok(text)
        }
    }

    async fn runner_by_name(&self, owner: Uuid, device: &str) -> Result<RunnerView> {
        let wanted = device.trim().to_lowercase();
        let list = RunnerStore::new(self.store.pool().clone()).list(owner).await?;
        if let Some(r) = list.iter().find(|r| r.name.to_lowercase() == wanted || (wanted.len() >= 4 && r.id.to_string().starts_with(&wanted))) {
            return Ok(r.clone());
        }
        let partial: Vec<_> = list.iter().filter(|r| r.name.to_lowercase().contains(&wanted)).collect();
        match partial.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!("no device called {device}; use devices to see them"),
            _ => bail!("{device} matches more than one device; use its id from devices"),
        }
    }

    pub(super) async fn edit_milestones(&self, task_id: Uuid, args: &Value) -> Result<String> {
        let store = MilestoneStore::new(self.store.pool().clone());
        let mut notes = Vec::new();
        let current = store.for_task(task_id).await?;
        let mut drops = Vec::new();
        for change in args.get("milestones").and_then(Value::as_array).into_iter().flatten() {
            let key = change.get("milestone").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
            let Some(found) = pick_milestone(&current, &key) else {
                notes.push(format!("no milestone matches {key}"));
                continue;
            };
            if change.get("drop").and_then(Value::as_bool) == Some(true) {
                drops.push(found.id);
                continue;
            }
            let title = change.get("title").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
            let status = change.get("status").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
            if title.is_none() && status.is_none() {
                notes.push(format!("nothing to change on {}", found.title));
                continue;
            }
            match store.update(found.id, title, status).await {
                Ok(Some(updated)) if status == Some("pending") && updated.kind == "merge" => self.rearm_merge(&store, task_id).await?,
                Ok(_) => {}
                Err(e) => notes.push(format!("{}: {e}", found.title)),
            }
        }
        for id in drops {
            store.delete(id).await?;
        }
        let added: Vec<NewMilestone> = args
            .get("add_milestones")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|title| NewMilestone { title: title.to_string(), kind: "work".to_string() })
            .collect();
        if !added.is_empty() {
            store.add(task_id, &added).await?;
        }
        if args.get("check_merge").and_then(Value::as_bool) == Some(true) && !store.retry_check_now(task_id).await? {
            notes.push("no merge milestone is waiting to be checked".into());
        }
        let agent = self.db.get_task(task_id).await?.and_then(|t| t.assigned_agent_id);
        let mut event = NewEvent::new("milestones.updated").task(Some(task_id)).payload(json!({ "task_id": task_id, "by": self.caller.name }));
        if let Some(agent) = agent {
            event = event.agent(agent);
        }
        self.store.emit(event, None).await?;
        let list = store.for_task(task_id).await?;
        let mut out = if list.is_empty() {
            "No milestones.".to_string()
        } else {
            format!(
                "Milestones: {}.",
                list.iter().enumerate().map(|(i, m)| format!("{}. {} [{}]", i + 1, m.title, m.status)).collect::<Vec<_>>().join("; ")
            )
        };
        if !notes.is_empty() {
            out.push_str(&format!(" Not changed: {}.", notes.join("; ")));
        }
        Ok(out)
    }

    async fn rearm_merge(&self, store: &MilestoneStore, task_id: Uuid) -> Result<()> {
        if let Some(task) = self.db.get_task(task_id).await? {
            if task.pr_url.is_some() {
                store.arm_merge(task.id).await?;
                store.check_now(task.id).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn control_call(&self, name: &str, args: &Value) -> Result<String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let need = |k: &str| arg(k).ok_or_else(|| anyhow!("{k} is required"));
        let flag = |k: &str| args.get(k).and_then(Value::as_bool) == Some(true);
        match name {
            "run_history" => {
                let agent = match arg("agent") {
                    Some(n) => self.managed_agent(n).await?,
                    None => self.caller.clone(),
                };
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(10).clamp(1, 30) as usize;
                let (status, kind) = (arg("status"), arg("kind"));
                let fetch = if status.is_some() || kind.is_some() { 200 } else { limit as i64 };
                let runs: Vec<SessionRun> = self
                    .store
                    .list_runs(agent.id, fetch)
                    .await?
                    .into_iter()
                    .filter(|r| status.is_none_or(|s| r.status == s) && kind.is_none_or(|k| r.kind == k))
                    .take(limit)
                    .collect();
                if runs.is_empty() {
                    return Ok(format!("No matching runs for {}.", agent.name));
                }
                let ids: Vec<Uuid> = runs.iter().map(|run| run.id).collect();
                let waiting = self.store.disk_waiting(loka_shared::world::DiskWaitKey::Run, &ids).await?;
                Ok(format!("Runs of {}:\n{}", agent.name, runs.iter().map(|run| run_line(run, waiting.contains(&run.id))).collect::<Vec<_>>().join("\n")))
            }
            "run_log" => {
                let detail = RunLogDetail::parse(arg("detail"))?;
                let (run, agent) = self.owner_run(need("run")?).await?;
                self.require_run_control(&agent)?;
                let steps = args.get("steps").and_then(Value::as_i64).unwrap_or(15).clamp(1, 40);
                let waiting = self.store.disk_waiting(loka_shared::world::DiskWaitKey::Run, &[run.id]).await?.contains(&run.id);
                let mut header = vec![format!("{} of {}", run_line(&run, waiting), agent.name)];
                header.push(format!(
                    "Tokens: {} in ({} cached), {} out. Time limit {} min.{}",
                    run.input_tokens,
                    run.cached_input_tokens,
                    run.output_tokens,
                    run.timeout_secs / 60,
                    run.task_id.map(|t| format!(" Quest {}.", &t.to_string()[..8])).unwrap_or_default()
                ));
                if let Some(error) = run.error.as_deref().filter(|e| !e.trim().is_empty()) {
                    header.push(format!("Error: {}", tail(&loka_shared::cli_errors::describe(error), 2000)));
                }
                if let Some(diagnosis) = self.store.run_diagnosis(run.id).await? {
                    header.push(format!(
                        "Cause: {} at the {} stage after {} steps: {}{}",
                        diagnosis.cause.as_str(),
                        diagnosis.stage,
                        diagnosis.turns,
                        diagnosis.reason,
                        if diagnosis.auto_retried { " Loka had already retried it once." } else { "" }
                    ));
                }
                if let Some(line) = self.store.run_context(run.id).await? {
                    header.push(line);
                }
                if detail == RunLogDetail::Summary {
                    return self.format_saved_run_log(&run, header, steps, None).await;
                }
                let owner = self.owner()?;
                self.require_local_transcript_access(owner).await?;
                let cursor = arg("cursor").map(String::from);
                let Some(fetcher) = self.transcript_fetcher() else {
                    let target = self
                        .store
                        .run_transcript_target(run.id)
                        .await?
                        .ok_or_else(|| anyhow!("that run is gone"))?;
                    if !target.owned_by(owner) {
                        bail!("local transcripts are only available for runs on your person's own device");
                    }
                    let note = format!(
                        "Note: local {} transcript access is unavailable in this session. Showing saved steps.",
                        detail.as_str()
                    );
                    return self.format_saved_run_log(&run, header, steps, Some(&note)).await;
                };
                let request = build_transcript_fetch_request(
                    run.id,
                    owner,
                    detail,
                    cursor,
                    args.get("steps").and_then(Value::as_i64),
                );
                let fetched = fetcher.fetch(request).await;
                match resolve_local_transcript(&header, detail, fetched, RUN_LOG_MAX_BYTES)? {
                    LocalTranscriptOutcome::Formatted(text) => Ok(text),
                    LocalTranscriptOutcome::Fallback(note) => {
                        self.format_saved_run_log(&run, header, steps, Some(&note)).await
                    }
                }
            }
            "stop_run" => {
                let (run, agent) = self.owner_run(need("run")?).await?;
                self.require_run_control(&agent)?;
                let stepping = flag("step");
                if run.kind == "turn" {
                    bail!("main turns cannot be stopped");
                }
                if !matches!(run.status.as_str(), "queued" | "running") {
                    bail!("that run is {}, not running or queued", run.status);
                }
                if stepping {
                    if run.status == "queued" {
                        bail!("a queued run has no current step to stop");
                    }
                    let text = format!("{} stopped the step you were running. Do not run it again the same way; carry on with the rest of the task, and say if you are blocked.", self.caller.name);
                    self.store.request_step_stop(run.id, &self.caller.name, &text).await?;
                    return Ok(format!("Stopping the current step of {} ({}); the work carries on.", &run.id.to_string()[..8], agent.name));
                }
                let was_queued = run.status == "queued";
                let coordinator = loka_agent::runner_server::RunnerCoordinator::new(self.db.clone(), self.store.clone());
                if !coordinator.stop_run(run.id, &self.caller.name).await? {
                    bail!("that run could not be stopped; it may have just finished");
                }
                if was_queued {
                    Ok(format!("Withdrew queued {} run {} of {}. It will not start.", run.kind, &run.id.to_string()[..8], agent.name))
                } else {
                    Ok(format!("Stopping {} run {} of {}.", run.kind, &run.id.to_string()[..8], agent.name))
                }
            }
            "retry_run" => {
                let (run, agent) = self.owner_run(need("run")?).await?;
                self.require_run_control(&agent)?;
                let owner = self.owner()?;
                match self.store.retry_run(run.id, owner).await {
                    Ok(retried) => {
                        Ok(format!(
                            "Retrying {} run {} of {} ({}).{}",
                            run.kind,
                            &run.id.to_string()[..8],
                            agent.name,
                            retried.retry_mode,
                            retried.run.map(|r| format!(" New run {}.", &r.id.to_string()[..8])).unwrap_or_default()
                        ))
                    }
                    Err(RetryRunError::NotFound) => bail!("that run is gone"),
                    Err(RetryRunError::Conflict(reason)) => bail!("cannot retry: {reason}"),
                    Err(RetryRunError::Database(e)) => Err(e.into()),
                    Err(RetryRunError::Internal(e)) => Err(e),
                }
            }
            "start_folder_session" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you do not work for anyone"))?;
                self.require_owner_asked().await?;
                let agent = match arg("agent") {
                    Some(n) => self.managed_agent(n).await?,
                    None => self.caller.clone(),
                };
                if agent.id != self.caller.id {
                    self.require(powers::ASSIGN_OTHERS)?;
                }
                let choice = loka_shared::world::AsideChoice::parse(arg("cli"), arg("model"))?;
                self.ensure_cli_allowed(Some(choice.cli.as_deref().unwrap_or(&agent.cli)), &agent).await?;
                let wanted = need("folder")?;
                let mut macs = RunnerStore::new(self.store.pool().clone()).owner_macs(owner).await?;
                if macs.is_empty() {
                    bail!("your person has no Mac paired with Loka; folder sessions run on their Macs");
                }
                macs.sort_by_key(|r| Some(r.id) != agent.runner_id);
                let (runner, (folder_id, folder_name)) = macs
                    .into_iter()
                    .find_map(|r| pick_folder(&r.capabilities, wanted).map(|f| (r, f)))
                    .ok_or_else(|| anyhow!("no Mac of your person shares a folder called {wanted}; devices lists them, and your person shares more from Workshop"))?;
                let session = self
                    .store
                    .start_direct(
                        agent.id,
                        folder_id,
                        runner.id,
                        &folder_name,
                        json!({ "kind": "agent", "agent_id": self.caller.id, "name": self.caller.name }),
                        &choice,
                    )
                    .await?;
                let run = self.store.start_followup(&session, need("prompt")?, &self.caller.name, false).await?;
                Ok(format!(
                    "Started a folder session for {} in {} on {} (session {}, run {}). Follow up with message_session.",
                    agent.name,
                    folder_name,
                    runner.name,
                    &session.id.to_string()[..8],
                    &run.id.to_string()[..8]
                ))
            }
            "set_up_starter_team" => {
                self.require(powers::MANAGE_AGENTS)?;
                if !self.caller.is_main {
                    bail!("only your person's main agent sets up the starter team");
                }
                let owner = self.owner()?;
                if flag("preview") {
                    let plan = self.store.starter_plan(owner, self.caller.org_id).await?;
                    return Ok(starter_preview(&plan));
                }
                self.require_owner_asked().await?;
                let options = loka_shared::starter_team::StarterOptions { team: flag("team"), ..Default::default() };
                Ok(self.store.build_starter_team(owner, self.caller.org_id, &options).await?.summary())
            }
            "suggest_setup" => {
                if !self.caller.is_main {
                    bail!("only your person's main agent reads their setup");
                }
                let owner = self.owner()?;
                let sources: Vec<String> = args
                    .get("sources")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect();
                if sources.is_empty() {
                    return Ok(match self.store.post_setup_request(owner, &self.caller, false).await? {
                        Ok(_) => "Posted a card in your chat where your person ticks which CLIs to read and a time range. Their suggestions will arrive as another card.".into(),
                        Err(why) => format!("Not possible yet: {why}"),
                    });
                }
                self.require_owner_asked().await?;
                let days = args.get("days").and_then(Value::as_u64).unwrap_or(u64::from(loka_shared::setup_scan::DEFAULT_DAYS)).min(365) as u32;
                let request = loka_shared::setup_scan::ScanRequest::new(&sources, days)
                    .ok_or_else(|| anyhow!("sources must name claude, codex, cursor or omp"))?;
                Ok(match self.store.start_setup_scan(owner, &self.caller, &request).await? {
                    Ok(_) => format!("Reading {} on their Mac now; the suggestions card will show up in your chat in a few minutes.", request.names()),
                    Err(why) => format!("Not possible yet: {why}"),
                })
            }
            "set_academy" => {
                self.require_owner_asked().await?;
                let on = args.get("on").and_then(Value::as_bool).ok_or_else(|| anyhow!("on is required"))?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                self.store.set_academy_on(self.owner()?, org, on).await?;
                Ok(if on { "Academy offers are on.".into() } else { "Academy offers are off; open offers were withdrawn.".into() })
            }
            "owner_prefs" => {
                if !self.caller.is_main {
                    bail!("only the main agent can read or change owner preferences");
                }
                let owner = self.owner()?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                let wakes = args.get("mention_wakes_main").and_then(Value::as_bool);
                let clear = flag("clear_status");
                let (emoji, text, source) = (arg("status_emoji"), arg("status_text"), arg("slack_source"));
                let before = match args.get("before_big_work") {
                    None => None,
                    Some(Value::String(value)) => Some(
                        loka_shared::world::BeforeBigWork::parse(value.trim())
                            .ok_or_else(|| anyhow!("before_big_work must be ask_when_unclear, just_build or always_show_plan"))?,
                    ),
                    Some(_) => bail!("before_big_work must be ask_when_unclear, just_build or always_show_plan"),
                };
                let changing = wakes.is_some() || clear || emoji.is_some() || text.is_some() || source.is_some() || before.is_some();
                if changing {
                    self.require_owner_asked().await?;
                    if emoji.is_some_and(|e| e.chars().count() > 16) || text.is_some_and(|t| t.chars().count() > 100) {
                        bail!("status emoji is at most 16 characters and text at most 100");
                    }
                    if let Some(source) = source {
                        if !loka_shared::slack::SOURCES.contains(&source) {
                            bail!("slack_source must be {}", loka_shared::slack::SOURCES.join(", "));
                        }
                        self.store.set_slack_source(owner, org, source).await?;
                    }
                    if let Some(on) = wakes {
                        self.store.set_mention_wakes_main(owner, on).await?;
                    }
                    if let Some(value) = before {
                        self.store.set_before_big_work(owner, value).await?;
                    }
                    if clear {
                        self.store.set_user_status(owner, None, None).await?;
                    } else if emoji.is_some() || text.is_some() {
                        self.store.set_user_status(owner, emoji, text).await?;
                    }
                }
                let (_, _, _, _, status_emoji, status_text, _) = self.store.me(owner).await?.ok_or_else(|| anyhow!("your person is gone"))?;
                let status = match (status_emoji, status_text) {
                    (None, None) => "none".to_string(),
                    (e, t) => format!("{} {}", e.unwrap_or_default(), t.unwrap_or_default()).trim().to_string(),
                };
                Ok(format!(
                    "{}before_big_work: {}. mention_wakes_main: {}. Status: {status}. Slack source: {}.",
                    if changing { "Saved. " } else { "" },
                    self.store.before_big_work(owner).await?,
                    self.store.mention_wakes_main(owner).await?,
                    self.store.slack_source(owner, org).await?
                ))
            }
            "rename_device" => {
                self.require(powers::MANAGE_AGENTS)?;
                self.require_owner_asked().await?;
                let owner = self.owner()?;
                let runner = self.runner_by_name(owner, need("device")?).await?;
                let name = need("name")?;
                if name.chars().count() > 80 {
                    bail!("device names are at most 80 characters");
                }
                let (updated, _) = RunnerStore::new(self.store.pool().clone())
                    .update(owner, runner.id, &UpdateRunner { name: Some(name.to_string()), paused: None, screen_access: None, app_control: None })
                    .await?;
                let updated = updated.ok_or_else(|| anyhow!("that device is gone"))?;
                Ok(format!("Renamed {} to {}.", runner.name, updated.name))
            }
            "uninstall" => {
                self.require(powers::INSTALL)?;
                let owner = self.owner()?;
                let (kind, id, label) = match (arg("mcp_server"), arg("skill")) {
                    (Some(n), None) => {
                        let server = self
                            .store
                            .list_mcp_servers(self.caller.org_id)
                            .await?
                            .into_iter()
                            .find(|s| s.name.eq_ignore_ascii_case(n))
                            .ok_or_else(|| anyhow!("no MCP server named {n}; check kit"))?;
                        (KitKind::McpServer, server.id, format!("MCP server {}", server.name))
                    }
                    (None, Some(n)) => {
                        let skill = self
                            .store
                            .visible_skills(self.caller.owner_user_id, self.admin_reach().await, self.caller.org_id)
                            .await?
                            .into_iter()
                            .find(|s| s.name.eq_ignore_ascii_case(n))
                            .ok_or_else(|| anyhow!("no skill named {n}; check kit"))?;
                        if skill.name.ends_with("-notes") {
                            bail!("{} is an agent's notes; they keep them with update_my_notes", skill.name);
                        }
                        (KitKind::Skill, skill.id, format!("skill {}", skill.name))
                    }
                    _ => bail!("name exactly one mcp_server or skill"),
                };
                let (scope, created_by) = self.store.kit_creator(kind, id).await?.ok_or_else(|| anyhow!("{label} is already gone"))?;
                if !uninstall_allowed(&scope, created_by, owner, false) {
                    if scope == "global" {
                        bail!("{label} is installed for everyone; only an admin can remove it in the app");
                    }
                    bail!("{label} was installed by someone else");
                }
                let removed = match kind {
                    KitKind::McpServer => self.store.delete_mcp_server(id, self.caller.org_id).await?,
                    KitKind::Skill => self.store.delete_skill(id, self.caller.org_id).await?,
                };
                if removed == 0 {
                    bail!("{label} is already gone");
                }
                Ok(format!("Removed {label}; no agent has it any more."))
            }
            "omp_models" => {
                self.require(powers::INSTALL)?;
                let target = match arg("agent") {
                    Some(n) => self.managed_agent(n).await?,
                    None => self.caller.clone(),
                };
                let Some(stored) = self.store.omp_config(target.id).await? else {
                    return Ok(format!("{} has no omp model config; it uses the default models.", target.name));
                };
                let (text, _) = loka_shared::omp_config::masked(&stored)?;
                let names = loka_shared::omp_config::secret_names(&stored).unwrap_or_default();
                let granted = self.store.environment_names_for_agent(target.id).await?;
                let keys = names
                    .iter()
                    .map(|n| format!("{n} ({})", if granted.contains(n) { "granted" } else { "not granted" }))
                    .collect::<Vec<_>>();
                let models = loka_shared::omp_config::models(&stored).into_iter().map(|m| m.id).collect::<Vec<_>>();
                Ok(format!(
                    "{}'s omp models.yml:\n{text}\nKeys: {}\nModels: {}",
                    target.name,
                    if keys.is_empty() { "none".into() } else { keys.join(", ") },
                    if models.is_empty() { "none".into() } else { models.join(", ") }
                ))
            }
            "remove_from_channel" => {
                let channel = self.store.find_channel(self.caller.org_id, need("channel")?).await?.ok_or_else(|| anyhow!("no such channel"))?;
                if channel.kind != "channel" || !self.store.is_member(channel.id, "agent", self.caller.id).await? {
                    bail!("you can only change members of public channels you are in");
                }
                let mut removed = Vec::new();
                let mut refused = Vec::new();
                for wanted in args.get("agents").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    match self.managed_agent(wanted).await {
                        Ok(a) if a.id != self.caller.id => {
                            self.store.remove_member(channel.id, "agent", a.id).await?;
                            removed.push(a.name);
                        }
                        Ok(_) => refused.push(format!("{wanted} (that is you; use leave)")),
                        Err(e) => refused.push(format!("{wanted} ({e})")),
                    }
                }
                let leave = flag("leave");
                if leave {
                    self.store.remove_member(channel.id, "agent", self.caller.id).await?;
                }
                if removed.is_empty() && !leave && refused.is_empty() {
                    bail!("give agents or leave");
                }
                let mut out = format!("#{}:", channel.name);
                if !removed.is_empty() {
                    out.push_str(&format!(" removed {}.", removed.join(", ")));
                }
                if leave {
                    out.push_str(" You left.");
                }
                if !refused.is_empty() {
                    out.push_str(&format!(" Not removed: {}.", refused.join(", ")));
                }
                Ok(out)
            }
            "edit_channel_message" => {
                let channel = self.store.find_channel(self.caller.org_id, need("channel")?).await?.ok_or_else(|| anyhow!("no such channel"))?;
                if !self.store.is_member(channel.id, "agent", self.caller.id).await? {
                    bail!("you are not in that channel");
                }
                let id = channel_message_id(need("message")?).ok_or_else(|| anyhow!("message must look like msg:ch123 or 123"))?;
                let text = self.store.expand_message_links(&super::super::prompts::plain_dashes(need("text")?), self.caller.id).await;
                self.store
                    .edit_channel_message(channel.id, id, Author::Agent(self.caller.id), &text)
                    .await?
                    .ok_or_else(|| anyhow!("no message of yours with that id in #{}", channel.name))?;
                Ok(format!("Edited msg:ch{id} in #{}.", channel.name))
            }
            "check_provider" => {
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you do not work for anyone, so there are no keys to check"))?;
                let wanted = need("provider")?.to_lowercase();
                let provider = loka_shared::providers::PROVIDERS
                    .iter()
                    .find(|p| p.id == wanted || p.label.to_lowercase() == wanted || p.env.to_lowercase() == wanted)
                    .ok_or_else(|| {
                        anyhow!(
                            "unknown provider {wanted}; known: {}",
                            loka_shared::providers::PROVIDERS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
                        )
                    })?;
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                let Some(value) = self.store.environment_value(owner, org, provider.env).await? else {
                    return Ok(format!("{} ({}) is not saved for your person. They add it in Settings > Keys.", provider.label, provider.env));
                };
                let format = match loka_shared::providers::format_problem(provider, &value) {
                    Some(problem) => format!("Format problem: {problem}."),
                    None => "Format looks right.".to_string(),
                };
                let live = if !flag("live") {
                    String::new()
                } else if !provider.testable {
                    " No live check exists for this provider.".to_string()
                } else {
                    match loka_shared::providers::live_check(provider, &value).await {
                        Ok(()) => " The provider accepted it.".to_string(),
                        Err(detail) => format!(" Live check failed: {detail}."),
                    }
                };
                Ok(format!("{} ({}) is saved. {format}{live}", provider.label, provider.env))
            }
            "dismiss_wanted_key" => {
                self.require(powers::MANAGE_POWERS)?;
                let agent = self.managed_agent(need("agent")?).await?;
                let key = need("key")?;
                if !loka_shared::environment::valid_name(key) {
                    bail!("{key} is not a key name");
                }
                let org = self.caller.org_id.ok_or_else(|| anyhow!("agent has no organization"))?;
                if !self.store.dismiss_wanted_key(self.owner()?, org, agent.id, key).await? {
                    bail!("{} does not want {key}", agent.name);
                }
                Ok(format!("Dropped {key} from what {} wants.", agent.name))
            }
            "storage" | "clean_up" => {
                if !self.caller.is_main {
                    bail!("only your person's main agent can do this");
                }
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you do not work for anyone"))?;
                let size = loka_shared::cleanup::human_bytes;
                if name == "storage" {
                    let report = self.store.storage_report(owner, self.caller.org_id).await?;
                    let mut lines = vec![format!("Total: {} across {} agents.", size(report.total_bytes), report.agents.len())];
                    for a in report.agents.iter().take(25) {
                        lines.push(format!(
                            "- {} (@{}): {} | chats {} ({} messages), runs {} ({}), step logs {}, activity {} | last active {}",
                            a.name,
                            a.slug,
                            size(a.total_bytes),
                            size(a.message_bytes),
                            a.messages,
                            size(a.run_bytes),
                            a.runs,
                            size(a.step_bytes),
                            size(a.event_bytes),
                            a.last_active.map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "never".into())
                        ));
                    }
                    for w in &report.workspaces {
                        lines.push(format!(
                            "- Quest folders and temp folders on {}{}: {} in {} folders ({} of it quest temp: build output and test databases), {} of it from closed quests that a quest_folders cleanup would remove | rebuildable build caches: {} of build output (cargo targets, node_modules, .next) and {} of shared dependency caches, all of it cleared by a caches cleanup{}",
                            w.name,
                            if w.online { "" } else { " (offline)" },
                            size(w.bytes),
                            w.tasks,
                            size(w.temp_bytes),
                            size(w.reclaimable_bytes),
                            size(w.build_bytes),
                            size(w.seed_bytes),
                            match (w.free_gb, w.low) {
                                (Some(free), true) => format!(" | only {free} GB of disk free, closed quest folders are cleared automatically below 5 GB and quest runs wait and start by themselves once there is room"),
                                (Some(free), false) => format!(" | {free} GB of disk free"),
                                _ => String::new(),
                            }
                        ));
                    }
                    for c in report.cleanups.iter().take(5) {
                        let age = if c.older_than > 0 { format!(" older than {} days", c.older_than) } else { String::new() };
                        lines.push(format!("Past cleanup {}: {}{age}, freed {}", c.created_at.format("%Y-%m-%d"), c.kind, size(c.bytes_freed)));
                    }
                    return Ok(lines.join("\n"));
                }
                let kind = arg("kind")
                    .and_then(loka_shared::cleanup::CleanupKind::parse)
                    .ok_or_else(|| anyhow!("kind must be run_logs, chats, quests, activity, quest_folders or caches"))?;
                let days = match args.get("older_than_days").and_then(Value::as_i64) {
                    Some(days) => days as i32,
                    None if matches!(kind, loka_shared::cleanup::CleanupKind::QuestFolders | loka_shared::cleanup::CleanupKind::Caches) => 0,
                    None => bail!("older_than_days is required"),
                };
                let agent = match arg("agent") {
                    Some(n) => Some(self.managed_agent(n).await?.id),
                    None => None,
                };
                let apply = flag("confirm");
                if apply {
                    self.require_owner_asked().await?;
                }
                let result = self
                    .store
                    .clean_up(
                        loka_shared::cleanup::CleanupRequest {
                            owner,
                            org: self.caller.org_id,
                            agent,
                            kind,
                            older_than_days: days,
                            by_agent: Some(self.caller.id),
                        },
                        apply,
                    )
                    .await?;
                if result.kind == loka_shared::cleanup::CleanupKind::QuestFolders {
                    return Ok(if result.rows == 0 && result.bytes == 0 {
                        "Nothing to clean: no closed quest folders or temp folders on your person's devices (open quests keep their checkouts, and a quest's folders stay an hour after its last run).".to_string()
                    } else if result.applied {
                        format!("Asked the devices to remove the folders and temp folders of {} closed quests, about {}. They do it within a minute; branches, commits and pull requests stay. This cannot be undone.", result.rows, size(result.bytes))
                    } else {
                        format!(
                            "Preview: folders and temp folders of {} closed quests, about {}, on your person's devices. Nothing removed yet. Tell your person that open quests keep their checkouts and that this is permanent for those folders; call again with confirm true only after they agree.",
                            result.rows,
                            size(result.bytes)
                        )
                    });
                }
                if result.kind == loka_shared::cleanup::CleanupKind::Caches {
                    return Ok(if result.rows == 0 && result.bytes == 0 {
                        "Nothing to clean: no rebuildable build caches on your person's devices.".to_string()
                    } else if result.applied {
                        format!("Asked {} device{} to clear rebuildable build caches, about {} at most (builds that are running right now keep theirs). They do it within a minute; source, branches and unsaved work are never touched, and the next build is only slower.", result.rows, if result.rows == 1 { "" } else { "s" }, size(result.bytes))
                    } else {
                        format!(
                            "Preview: rebuildable build caches (cargo targets, node_modules, .next and shared dependency caches) on {} device{}, about {} at most. Nothing removed yet. This never touches source, branches or unsaved work and the next build is only slower; call again with confirm true after your person agrees.",
                            result.rows,
                            if result.rows == 1 { "" } else { "s" },
                            size(result.bytes)
                        )
                    });
                }
                Ok(if result.rows == 0 {
                    format!("Nothing to clean: no {} older than {days} days.", result.what)
                } else if result.applied {
                    format!("Deleted {} rows of {} older than {days} days, freeing about {}. This cannot be undone.", result.rows, result.what, size(result.bytes))
                } else {
                    format!(
                        "Preview: {} rows of {} older than {days} days, about {}. Nothing deleted yet. Tell your person what this removes and that it is permanent; call again with confirm true only after they agree.",
                        result.rows,
                        result.what,
                        size(result.bytes)
                    )
                })
            }
            "notifications" => {
                self.require(powers::OVERSEE)?;
                let owner = self.caller.owner_user_id.ok_or_else(|| anyhow!("you do not work for anyone"))?;
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 60) as usize;
                let bell = self.store.notifications(owner, self.caller.org_id, 60, false).await?;
                let names = self.store.list_agents_in(self.caller.org_id).await?;
                let unread_only = flag("unread_only");
                let picked: Vec<_> = bell.events.iter().filter(|e| !unread_only || bell.unread_seqs.contains(&e.seq)).collect();
                let lines: Vec<String> = picked[picked.len().saturating_sub(limit)..]
                    .iter()
                    .map(|e| {
                        let who = e.agent_id.and_then(|id| names.iter().find(|a| a.id == id)).map(|a| a.name.as_str()).unwrap_or("");
                        format!(
                            "- {}{} {} {who} {}",
                            if bell.unread_seqs.contains(&e.seq) { "[unread] " } else { "" },
                            e.created_at.format("%b %d %H:%M"),
                            e.event_type,
                            short(&e.payload.to_string(), 200)
                        )
                    })
                    .collect();
                let marked = match bell.events.iter().map(|e| e.seq).max() {
                    Some(seq) if flag("mark_seen") => {
                        self.require_owner_asked().await?;
                        self.store.clear_notifications(owner, self.caller.org_id, loka_shared::world::BellClear::UpTo(seq)).await?;
                        " Cleared everything."
                    }
                    _ => "",
                };
                Ok(if lines.is_empty() {
                    format!("Nothing in the bell.{marked}")
                } else {
                    format!("{} unread.{marked}\n{}", bell.unread, lines.join("\n"))
                })
            }
            other => bail!("unknown tool {other}"),
        }
    }
}

pub(super) fn folder_lines(capabilities: &Value) -> Vec<String> {
    capabilities
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let name = f.get("name").and_then(Value::as_str)?;
            let id = f.get("id").and_then(Value::as_str)?;
            let path = f.get("path").and_then(Value::as_str).map(|p| format!(" at {p}")).unwrap_or_default();
            Some(format!("{name} ({}){path}", id.get(..8).unwrap_or(id)))
        })
        .collect()
}

fn pick_folder(capabilities: &Value, wanted: &str) -> Option<(Uuid, String)> {
    let wanted = wanted.trim().to_lowercase();
    let folders = loka_shared::runners::shared_folders(capabilities);
    let by_id = folders.iter().find(|(id, _)| wanted.len() >= 4 && id.to_string().starts_with(&wanted));
    let by_name = folders.iter().find(|(_, name)| name.to_lowercase() == wanted);
    by_id.or(by_name).cloned().or_else(|| {
        let partial: Vec<_> = folders.iter().filter(|(_, name)| name.to_lowercase().contains(&wanted)).collect();
        match partial.as_slice() {
            [one] => Some((*one).clone()),
            _ => None,
        }
    })
}

fn pick_milestone<'a>(list: &'a [Milestone], key: &str) -> Option<&'a Milestone> {
    let key = key.trim().trim_matches('"');
    if let Ok(position) = key.parse::<usize>() {
        return position.checked_sub(1).and_then(|i| list.get(i));
    }
    let lower = key.to_lowercase();
    list.iter()
        .find(|m| m.title.to_lowercase() == lower)
        .or_else(|| {
            let partial: Vec<_> = list.iter().filter(|m| m.title.to_lowercase().contains(&lower)).collect();
            match partial.as_slice() {
                [one] => Some(*one),
                _ => None,
            }
        })
        .filter(|_| !lower.is_empty())
}

fn uninstall_allowed(scope: &str, created_by: Option<Uuid>, owner: Uuid, admin: bool) -> bool {
    admin || (scope != "global" && created_by == Some(owner))
}

fn channel_message_id(text: &str) -> Option<i64> {
    let t = text.trim();
    let t = t.strip_prefix("msg:").unwrap_or(t);
    t.strip_prefix("ch").unwrap_or(t).parse().ok().filter(|id| *id > 0)
}

fn duration_label(run: &SessionRun) -> String {
    let (Some(start), end) = (run.started_at, run.finished_at) else {
        return "not started".into();
    };
    let secs = (end.unwrap_or_else(chrono::Utc::now) - start).num_seconds().max(0);
    let text = if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    };
    if end.is_some() { text } else { format!("{text} so far") }
}

fn run_line(run: &SessionRun, waiting_for_disk: bool) -> String {
    let cause = match (run.status.as_str(), run.error.as_deref()) {
        ("failed" | "timed_out" | "cancelled", Some(e)) if !e.trim().is_empty() => {
            let described = loka_shared::cli_errors::describe(e);
            let summary = described.split(loka_shared::cli_errors::FRIENDLY_MARK).next().unwrap_or(&described).to_string();
            format!(" :: {}", short(&summary, 200))
        }
        _ => String::new(),
    };
    let status = if waiting_for_disk { format!("{}, {}", run.status, loka_shared::world::WAITING_FOR_DISK_NOTE) } else { run.status.clone() };
    format!(
        "- {} {} [{}] {} {} ${:.2}{}{}",
        &run.id.to_string()[..8],
        run.kind,
        status,
        run.created_at.format("%b %d %H:%M"),
        duration_label(run),
        run.cost_usd,
        run.task_id.map(|t| format!(" quest {}", &t.to_string()[..8])).unwrap_or_default(),
        cause
    )
}

fn tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(count - max).collect::<String>())
}

async fn aside_allows_local_transcript(store: &WorldStore, asked_by: Option<&Value>, owner: Uuid) -> Result<bool> {
    if loka_shared::world::toolless_aside(asked_by) {
        return Ok(false);
    }
    let Some(asked_by) = asked_by else {
        return Ok(false);
    };
    match asked_by.get("kind").and_then(Value::as_str) {
        Some("user") => Ok(loka_shared::guests::asked_by_user(asked_by) == Some(owner)),
        Some("agent") => {
            let Some(agent_id) = asked_by
                .get("agent_id")
                .and_then(Value::as_str)
                .and_then(|raw| raw.parse::<Uuid>().ok())
            else {
                return Ok(false);
            };
            Ok(store
                .get_agent(agent_id)
                .await?
                .is_some_and(|agent| agent.owner_user_id == Some(owner)))
        }
        _ => Ok(false),
    }
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let ellipsis = "…";
    if max_bytes <= ellipsis.len() {
        let mut end = 0;
        for (idx, ch) in text.char_indices() {
            if idx + ch.len_utf8() > max_bytes {
                break;
            }
            end = idx + ch.len_utf8();
        }
        return text[..end].to_string();
    }
    let limit = max_bytes - ellipsis.len();
    let mut end = 0;
    for (idx, ch) in text.char_indices() {
        if idx + ch.len_utf8() > limit {
            break;
        }
        end = idx + ch.len_utf8();
    }
    format!("{}{ellipsis}", &text[..end])
}

fn short_ts(ts: Option<&str>) -> String {
    ts.and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| format!(" {}", dt.format("%H:%M:%S")))
        .unwrap_or_default()
}

fn format_duration_ms(ms: Option<u64>) -> String {
    match ms {
        Some(ms) if ms >= 1000 && ms % 1000 == 0 => format!(" ({}s)", ms / 1000),
        Some(ms) if ms >= 1000 => format!(" ({:.1}s)", ms as f64 / 1000.0),
        Some(ms) if ms > 0 => format!(" ({ms}ms)"),
        _ => String::new(),
    }
}

fn compact_tool_input(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::String(s) => short(s.trim(), RUN_LOG_TOOL_INPUT_CHARS),
        Value::Object(map) if map.is_empty() => String::new(),
        Value::Array(arr) if arr.is_empty() => String::new(),
        other => short(&other.to_string(), RUN_LOG_TOOL_INPUT_CHARS),
    }
}

fn format_transcript_block(block: &TranscriptBlock) -> String {
    match block {
        TranscriptBlock::Thinking { ts, text, duration_ms, truncated, .. } => {
            let mut line = format!(
                "- [thinking{}{}] {}",
                short_ts(ts.as_deref()),
                format_duration_ms(*duration_ms),
                short(text.trim(), RUN_LOG_BLOCK_TEXT_CHARS)
            );
            if *truncated == Some(true) {
                line.push_str(" [truncated]");
            }
            line
        }
        TranscriptBlock::Submessage { ts, text, phase, .. } => {
            let phase_tag = match phase {
                Some(SubmessagePhase::Commentary) => " commentary",
                Some(SubmessagePhase::Final) => " final",
                None => "",
            };
            format!(
                "- [submessage{}{}] {}",
                phase_tag,
                short_ts(ts.as_deref()),
                short(text.trim(), RUN_LOG_BLOCK_TEXT_CHARS)
            )
        }
        TranscriptBlock::Tool { ts, tool, intent, input, output, duration_ms, is_error, truncated, .. } => {
            let err_tag = if *is_error == Some(true) { " error" } else { "" };
            let mut line = format!(
                "- [tool{} {}{}{}]",
                short_ts(ts.as_deref()),
                tool,
                err_tag,
                format_duration_ms(*duration_ms)
            );
            if let Some(intent) = intent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                line.push(' ');
                line.push_str(&short(intent, 200));
            }
            let input_text = compact_tool_input(input);
            if !input_text.is_empty() {
                line.push_str(" input=");
                line.push_str(&input_text);
            }
            if let Some(output) = output.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                line.push_str(" output=");
                line.push_str(&short(output, RUN_LOG_TOOL_OUTPUT_CHARS));
            }
            if *truncated == Some(true) {
                line.push_str(" [truncated]");
            }
            line
        }
        TranscriptBlock::Error { ts, text, .. } => {
            format!("- [error{}] {}", short_ts(ts.as_deref()), short(text.trim(), RUN_LOG_BLOCK_TEXT_CHARS))
        }
    }
}

fn format_pagination_line(response: &TranscriptResponse) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(prev) = response.prev_cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("prev_cursor={prev}"));
    }
    if let Some(next) = response.next_cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("next_cursor={next}"));
    }
    if !parts.is_empty() {
        Some(format!("Pagination: {} (pass cursor to page)", parts.join(" ")))
    } else if response.has_more {
        Some("Pagination: more blocks exist beyond this page.".to_string())
    } else {
        None
    }
}

fn fallback_note(state: TranscriptState, device: Option<&str>, detail: RunLogDetail) -> String {
    let name = device.map(str::trim).filter(|s| !s.is_empty());
    match state {
        TranscriptState::Offline => match name {
            Some(name) => format!("Note: {name} is offline, so local {} details are unavailable. Showing saved steps.", detail.as_str()),
            None => format!("Note: the agent's device is offline, so local {} details are unavailable. Showing saved steps.", detail.as_str()),
        },
        TranscriptState::Missing => match name {
            Some(name) => format!("Note: the local session file on {name} is missing or was rotated. Showing saved steps."),
            None => "Note: the local session file is missing or was rotated. Showing saved steps.".to_string(),
        },
        TranscriptState::Encrypted => match name {
            Some(name) => format!("Note: Cursor encrypted this chat store on {name}. Showing saved steps."),
            None => "Note: Cursor encrypted this chat store. Showing saved steps.".to_string(),
        },
        TranscriptState::Unsupported => "Note: local transcripts are not supported for this CLI. Showing saved steps.".to_string(),
        TranscriptState::Ok => format!("Note: local {} details could not be shown. Showing saved steps.", detail.as_str()),
    }
}

fn format_local_transcript(
    header: &[String],
    detail: RunLogDetail,
    response: &TranscriptResponse,
    max_bytes: usize,
) -> String {
    let footer = format_pagination_line(response);
    let footer_bytes = footer.as_ref().map(|line| line.len() + 1).unwrap_or(0);
    let where_from = response
        .device
        .as_ref()
        .map(|d| format!(", {}", d.name))
        .unwrap_or_default();
    let section_title = format!("Local transcript ({}{}):", detail.as_str(), where_from);
    let header_budget = (max_bytes / 3).max(256).min(max_bytes.saturating_sub(footer_bytes + section_title.len() + 32));
    let mut out = truncate_utf8_bytes(&header.join("\n"), header_budget);
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&section_title);

    let blocks: Vec<&TranscriptBlock> = response
        .items
        .iter()
        .filter(|block| detail == RunLogDetail::Thinking || !matches!(block, TranscriptBlock::Thinking { .. }))
        .collect();

    if blocks.is_empty() {
        let empty_note = "No matching blocks in this page.";
        if out.len() + 1 + empty_note.len() + footer_bytes <= max_bytes {
            out.push('\n');
            out.push_str(empty_note);
        }
    } else {
        let omit_reserve = "\n... (999999 more blocks omitted to stay within 12 KB)".len();
        let mut included = 0usize;
        let mut first_clipped = false;
        for (idx, block) in blocks.iter().enumerate() {
            let line = format_transcript_block(block);
            let is_last = idx + 1 == blocks.len();
            let reserve = footer_bytes + if is_last { 0 } else { omit_reserve };
            if out.len() + 1 + line.len() + reserve <= max_bytes {
                out.push('\n');
                out.push_str(&line);
                included += 1;
            } else {
                if included == 0 {
                    let clip_reserve = footer_bytes + if is_last { "\n... (trimmed to stay within 12 KB)".len() } else { omit_reserve };
                    let avail = max_bytes.saturating_sub(out.len() + 1 + clip_reserve);
                    if avail > 16 {
                        out.push('\n');
                        out.push_str(&truncate_utf8_bytes(&line, avail));
                        included = 1;
                        first_clipped = true;
                    }
                }
                break;
            }
        }
        let omitted = blocks.len().saturating_sub(included);
        if omitted > 0 {
            let notice = format!(
                "... ({omitted} more block{} omitted to stay within 12 KB)",
                if omitted == 1 { "" } else { "s" }
            );
            if out.len() + 1 + notice.len() + footer_bytes <= max_bytes {
                out.push('\n');
                out.push_str(&notice);
            }
        } else if first_clipped {
            let notice = "... (trimmed to stay within 12 KB)";
            if out.len() + 1 + notice.len() + footer_bytes <= max_bytes {
                out.push('\n');
                out.push_str(notice);
            }
        }
    }

    if let Some(footer) = footer {
        if out.len() + 1 + footer.len() <= max_bytes {
            out.push('\n');
            out.push_str(&footer);
        }
    }
    truncate_utf8_bytes(&out, max_bytes)
}

enum LocalTranscriptOutcome {
    Formatted(String),
    Fallback(String),
}

fn build_transcript_fetch_request(
    run_id: Uuid,
    viewer_user_id: Uuid,
    detail: RunLogDetail,
    cursor: Option<String>,
    steps_arg: Option<i64>,
) -> TranscriptFetchRequest {
    let limit = steps_arg
        .map(|v| v.clamp(1, MAX_TRANSCRIPT_LIMIT as i64) as usize)
        .unwrap_or(DEFAULT_TRANSCRIPT_LIMIT);
    TranscriptFetchRequest {
        run_id,
        viewer_user_id,
        cursor,
        limit,
        include_thinking: detail == RunLogDetail::Thinking,
    }
}

fn resolve_local_transcript(
    header: &[String],
    detail: RunLogDetail,
    fetched: std::result::Result<TranscriptResponse, TranscriptFetchError>,
    max_bytes: usize,
) -> Result<LocalTranscriptOutcome> {
    match fetched {
        Ok(response) if response.state == TranscriptState::Ok => Ok(LocalTranscriptOutcome::Formatted(
            format_local_transcript(header, detail, &response, max_bytes),
        )),
        Ok(response) => Ok(LocalTranscriptOutcome::Fallback(fallback_note(
            response.state,
            response.device.as_ref().map(|d| d.name.as_str()),
            detail,
        ))),
        Err(TranscriptFetchError::Forbidden) => {
            bail!("local transcripts are only available for runs on your person's own device");
        }
        Err(TranscriptFetchError::NotFound) => {
            bail!("that run is gone");
        }
        Err(TranscriptFetchError::Unavailable(reason)) => Ok(LocalTranscriptOutcome::Fallback(format!(
            "Note: could not read local {} transcript right now ({reason}). Showing saved steps.",
            detail.as_str()
        ))),
    }
}

fn starter_preview(plan: &loka_shared::starter_team::Plan) -> String {
    let mut lines = Vec::new();
    let missing: Vec<_> = plan.seats.iter().filter(|s| !s.exists).collect();
    if missing.is_empty() && plan.complete {
        lines.push("The starter team is already in place:".to_string());
    } else {
        lines.push(format!("Would create {} agent{}:", missing.len(), if missing.len() == 1 { "" } else { "s" }));
    }
    for seat in &plan.seats {
        let state = if seat.exists { " (already here)" } else { "" };
        lines.push(format!("- {} {} ({}, {} {}){state}: {}.", seat.emoji, seat.name, seat.job_label, seat.cli, seat.model, seat.duty));
    }
    if let Some(coordinator) = &plan.coordinator {
        lines.push(format!("{coordinator} stays the coordinator. Everyone gets a notes skill and a nightly notes and reset, and a roster rule names each job."));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    fn run(status: &str, error: Option<&str>) -> SessionRun {
        let now = Utc::now();
        SessionRun {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            task_id: None,
            kind: "task".into(),
            status: status.into(),
            fork_from: None,
            prompt: String::new(),
            output: None,
            error: error.map(String::from),
            timeout_secs: 3600,
            cost_usd: 1.234,
            input_tokens: 0,
            cached_input_tokens: 0,
            cache_usage_measured: false,
            cache_write_input_tokens: None,
            output_tokens: 0,
            stable_head_fingerprint: None,
            created_at: now,
            started_at: Some(now - Duration::seconds(125)),
            finished_at: Some(now),
            request: None,
            cli_backend: None,
            cli_session_id: None,
            transcript_span: None,
        }
    }

    #[test]
    fn run_lines_show_cost_duration_and_failure_cause() {
        let ok = run_line(&run("completed", None), false);
        assert!(ok.contains("[completed]") && ok.contains("2m05s") && ok.contains("$1.23"), "{ok}");
        assert!(!ok.contains("::"));
        let failed = run_line(&run("failed", Some("You've hit your usage limit")), false);
        assert!(failed.contains(":: "), "{failed}");
        assert!(!failed.contains(loka_shared::cli_errors::FRIENDLY_MARK.trim()), "{failed}");
    }

    #[test]
    fn picks_shared_folders_by_name_or_id() {
        let id = Uuid::new_v4();
        let caps = json!({ "folders": [{ "id": id.to_string(), "name": "Notes", "path": "~/Notes" }, { "id": Uuid::new_v4().to_string(), "name": "Code" }] });
        assert_eq!(pick_folder(&caps, "notes").map(|f| f.0), Some(id));
        assert_eq!(pick_folder(&caps, &id.to_string()[..8]).map(|f| f.0), Some(id));
        assert_eq!(pick_folder(&caps, "not").map(|f| f.0), Some(id));
        assert!(pick_folder(&caps, "missing").is_none());
        assert!(pick_folder(&json!({}), "notes").is_none());
        assert_eq!(folder_lines(&caps)[0], format!("Notes ({}) at ~/Notes", &id.to_string()[..8]));
    }

    #[test]
    fn parses_channel_message_refs() {
        assert_eq!(channel_message_id("msg:ch42"), Some(42));
        assert_eq!(channel_message_id("ch7"), Some(7));
        assert_eq!(channel_message_id("9"), Some(9));
        assert_eq!(channel_message_id("msg:abc"), None);
        assert_eq!(channel_message_id("0"), None);
    }

    fn milestone(title: &str, position: i32) -> Milestone {
        let now = Utc::now();
        Milestone {
            id: Uuid::new_v4(),
            task_id: Uuid::nil(),
            position,
            title: title.into(),
            kind: "work".into(),
            status: "pending".into(),
            detail: None,
            data: json!({}),
            next_check_at: None,
            done_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn picks_milestones_by_position_or_title() {
        let list = vec![milestone("Write tests", 0), milestone("Ship it", 1), milestone("PR merged", 1000)];
        assert_eq!(pick_milestone(&list, "2").map(|m| m.title.as_str()), Some("Ship it"));
        assert_eq!(pick_milestone(&list, "3").map(|m| m.title.as_str()), Some("PR merged"));
        assert!(pick_milestone(&list, "0").is_none());
        assert!(pick_milestone(&list, "9").is_none());
        assert_eq!(pick_milestone(&list, "write TESTS").map(|m| m.position), Some(0));
        assert_eq!(pick_milestone(&list, "merged").map(|m| m.position), Some(1000));
        assert!(pick_milestone(&list, "i").is_none());
        assert!(pick_milestone(&list, "").is_none());
    }

    #[test]
    fn uninstall_needs_own_install_or_admin() {
        let owner = Uuid::new_v4();
        assert!(uninstall_allowed("agent", Some(owner), owner, false));
        assert!(!uninstall_allowed("agent", Some(Uuid::new_v4()), owner, false));
        assert!(!uninstall_allowed("global", Some(owner), owner, false));
        assert!(uninstall_allowed("global", None, owner, true));
    }

    #[test]
    fn tails_keep_the_end() {
        assert_eq!(tail("abcdef", 3), "…def");
        assert_eq!(tail("abc", 3), "abc");
    }

    fn lazy_server(configure: impl FnOnce(Server) -> Server) -> Server {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://loka@127.0.0.1:1/none")
            .expect("lazy pool");
        let store = WorldStore::new(pool.clone());
        let caller: WorldAgent = serde_json::from_value(json!({
            "id": Uuid::new_v4(), "slug": "main", "name": "Main", "avatar_emoji": "a", "cli": "claude", "model": "sonnet",
            "role": "worker", "look": null, "gear": null, "status": "idle", "visibility": "private", "tags": [],
            "created_at": Utc::now(), "revoked_powers": [], "is_main": true, "jobs": [], "owner_user_id": Uuid::new_v4()
        }))
        .expect("agent");
        configure(Server::new(store, loka_shared::db::Database::from_pool(pool), caller))
    }

    #[tokio::test]
    async fn run_log_schema_exposes_detail_and_cursor() {
        let server = lazy_server(|s| s);
        let tools = server.control_tools(|name, description, properties, required| {
            json!({
                "name": name,
                "description": description,
                "inputSchema": { "type": "object", "properties": properties, "required": required }
            })
        });
        let run_log = tools.iter().find(|t| t["name"] == "run_log").expect("run_log tool");
        assert_eq!(run_log["inputSchema"]["required"], json!(["run"]));
        assert_eq!(
            run_log["inputSchema"]["properties"]["detail"]["enum"],
            json!(["summary", "submessages", "thinking"])
        );
        assert_eq!(run_log["inputSchema"]["properties"]["cursor"]["type"], json!("string"));
        let desc = run_log["description"].as_str().unwrap_or("");
        assert!(desc.contains("detail") && desc.contains("cursor") && desc.contains("12 KB"), "{desc}");
    }

    #[test]
    fn run_log_detail_parsing_defaults_and_rejects_unknown() {
        assert_eq!(RunLogDetail::parse(None).unwrap(), RunLogDetail::Summary);
        assert_eq!(RunLogDetail::parse(Some("")).unwrap(), RunLogDetail::Summary);
        assert_eq!(RunLogDetail::parse(Some("  ")).unwrap(), RunLogDetail::Summary);
        assert_eq!(RunLogDetail::parse(Some("summary")).unwrap(), RunLogDetail::Summary);
        assert_eq!(RunLogDetail::parse(Some(" submessages ")).unwrap(), RunLogDetail::Submessages);
        assert_eq!(RunLogDetail::parse(Some("thinking")).unwrap(), RunLogDetail::Thinking);
        assert!(RunLogDetail::parse(Some("raw")).is_err());
        assert!(RunLogDetail::parse(Some("full")).is_err());
    }

    #[test]
    fn run_log_filters_submessages_vs_thinking_and_preserves_cursors() {
        let resp = TranscriptResponse {
            state: TranscriptState::Ok,
            device: Some(loka_shared::transcripts::TranscriptDevice {
                id: Uuid::new_v4(),
                name: "Ana's Mac".into(),
                platform: "macos".into(),
            }),
            items: vec![
                TranscriptBlock::Thinking {
                    id: "t1".into(),
                    seq: 1,
                    ts: Some("2026-12-09T10:00:01Z".into()),
                    text: "Internal chain of thought about retry loop".into(),
                    duration_ms: Some(14_000),
                    truncated: None,
                },
                TranscriptBlock::Submessage {
                    id: "s1".into(),
                    seq: 2,
                    ts: Some("2026-12-09T10:00:02Z".into()),
                    text: "Checking the failing migration test now.".into(),
                    phase: Some(SubmessagePhase::Commentary),
                },
                TranscriptBlock::Tool {
                    id: "u1".into(),
                    seq: 3,
                    ts: Some("2026-12-09T10:00:03Z".into()),
                    tool: "bash".into(),
                    intent: Some("Run unit tests".into()),
                    input: json!({"command": "cargo test"}),
                    output: Some("test failed: assertion".into()),
                    duration_ms: Some(450),
                    is_error: Some(true),
                    truncated: None,
                },
                TranscriptBlock::Error {
                    id: "e1".into(),
                    seq: 4,
                    ts: Some("2026-12-09T10:00:04Z".into()),
                    text: "Command exited with status 1".into(),
                },
            ],
            next_cursor: Some("next_tok_2".into()),
            prev_cursor: Some("prev_tok_0".into()),
            has_more: true,
        };
        let header = vec!["- 12345678 task [failed] Dec 09 10:00 1m00s $0.10 of Abhi".to_string()];

        let sub_only = format_local_transcript(&header, RunLogDetail::Submessages, &resp, RUN_LOG_MAX_BYTES);
        assert!(!sub_only.contains("Internal chain of thought"), "{sub_only}");
        assert!(sub_only.contains("[submessage commentary 10:00:02] Checking the failing migration test now."), "{sub_only}");
        assert!(sub_only.contains("[tool 10:00:03 bash error (450ms)]"), "{sub_only}");
        assert!(sub_only.contains("[error 10:00:04] Command exited with status 1"), "{sub_only}");
        assert!(sub_only.contains("prev_cursor=prev_tok_0") && sub_only.contains("next_cursor=next_tok_2"), "{sub_only}");

        let with_thinking = format_local_transcript(&header, RunLogDetail::Thinking, &resp, RUN_LOG_MAX_BYTES);
        assert!(with_thinking.contains("[thinking 10:00:01 (14s)] Internal chain of thought"), "{with_thinking}");
        assert!(with_thinking.contains("Checking the failing migration test now."), "{with_thinking}");
        assert!(with_thinking.contains("prev_cursor=prev_tok_0") && with_thinking.contains("next_cursor=next_tok_2"), "{with_thinking}");
    }

    #[test]
    fn run_log_caps_output_at_12kb_utf8_safely_and_keeps_cursors() {
        let mut items = Vec::new();
        for i in 0..40 {
            items.push(TranscriptBlock::Thinking {
                id: format!("t{i}"),
                seq: i as u64 + 1,
                ts: None,
                text: format!("Step {i} {}", "日本語と絵文字🚀テスト".repeat(60)),
                duration_ms: None,
                truncated: None,
            });
        }
        let resp = TranscriptResponse {
            state: TranscriptState::Ok,
            device: None,
            items,
            next_cursor: Some("cur_next_999".into()),
            prev_cursor: Some("cur_prev_111".into()),
            has_more: true,
        };
        let header = vec!["- 12345678 task [running] of Abhi".to_string()];
        let out = format_local_transcript(&header, RunLogDetail::Thinking, &resp, RUN_LOG_MAX_BYTES);
        assert!(out.len() <= RUN_LOG_MAX_BYTES, "len {} > {}", out.len(), RUN_LOG_MAX_BYTES);
        assert!(out.contains("more blocks omitted to stay within 12 KB"), "{out}");
        assert!(out.contains("prev_cursor=cur_prev_111") && out.contains("next_cursor=cur_next_999"), "{out}");

        let huge_single = TranscriptResponse {
            state: TranscriptState::Ok,
            device: None,
            items: vec![TranscriptBlock::Submessage {
                id: "big".into(),
                seq: 1,
                ts: None,
                text: "🚀".repeat(5000),
                phase: None,
            }],
            next_cursor: None,
            prev_cursor: Some("cur_prev_single".into()),
            has_more: true,
        };
        let small = format_local_transcript(&header, RunLogDetail::Submessages, &huge_single, 1024);
        assert!(small.len() <= 1024, "len {} > 1024", small.len());
        assert!(small.contains("prev_cursor=cur_prev_single"), "{small}");
    }

    #[test]
    fn run_log_fallback_notes_are_plain_and_cover_every_unavailable_state() {
        for (state, device, detail, needle) in [
            (TranscriptState::Offline, Some("Studio Mac"), RunLogDetail::Thinking, "Studio Mac is offline"),
            (TranscriptState::Offline, None, RunLogDetail::Submessages, "device is offline"),
            (TranscriptState::Missing, Some("Studio Mac"), RunLogDetail::Thinking, "missing or was rotated"),
            (TranscriptState::Encrypted, Some("Studio Mac"), RunLogDetail::Thinking, "Cursor encrypted"),
            (TranscriptState::Unsupported, Some("Studio Mac"), RunLogDetail::Submessages, "not supported"),
        ] {
            let note = fallback_note(state, device, detail);
            assert!(note.contains(needle), "{note}");
            assert!(note.contains("Showing saved steps."), "{note}");
            assert!(!note.contains('\u{2014}'), "{note}");
        }
    }

    #[tokio::test]
    async fn run_log_local_transcript_enforces_shared_device_and_aside_boundaries() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let shared = lazy_server(|s| s.on_shared_device());
        let err = shared.require_local_transcript_access(owner).await.unwrap_err().to_string();
        assert!(err.contains("own device"), "{err}");

        let anonymous_aside = lazy_server(|s| s.in_aside(true, None));
        assert!(anonymous_aside.require_local_transcript_access(owner).await.is_err());

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://loka@127.0.0.1:1/none")
            .expect("lazy pool");
        let store = WorldStore::new(pool);
        assert!(!aside_allows_local_transcript(&store, Some(&json!({"guest": true, "kind": "user", "user_id": owner})), owner).await.unwrap());
        assert!(!aside_allows_local_transcript(&store, Some(&json!({"lean": true, "kind": "user", "user_id": owner})), owner).await.unwrap());
        assert!(!aside_allows_local_transcript(&store, Some(&json!({"kind": "user", "user_id": other})), owner).await.unwrap());
        assert!(aside_allows_local_transcript(&store, Some(&json!({"kind": "user", "user_id": owner})), owner).await.unwrap());
        assert!(!aside_allows_local_transcript(&store, None, owner).await.unwrap());
    }

    #[tokio::test]
    async fn run_log_request_forwarding_and_resolution_cover_cursors_fallbacks_and_forbidden() {
        let run_id = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let tail_req = build_transcript_fetch_request(
            run_id,
            owner,
            RunLogDetail::Submessages,
            Some("tail".into()),
            None,
        );
        assert_eq!(tail_req.run_id, run_id);
        assert_eq!(tail_req.viewer_user_id, owner);
        assert_eq!(tail_req.cursor.as_deref(), Some("tail"));
        assert_eq!(tail_req.limit, DEFAULT_TRANSCRIPT_LIMIT);
        assert!(!tail_req.include_thinking);

        let paged_req = build_transcript_fetch_request(
            run_id,
            owner,
            RunLogDetail::Thinking,
            Some("opaque_cursor_42".into()),
            Some(999),
        );
        assert_eq!(paged_req.cursor.as_deref(), Some("opaque_cursor_42"));
        assert_eq!(paged_req.limit, MAX_TRANSCRIPT_LIMIT);
        assert!(paged_req.include_thinking);

        let clamped_low = build_transcript_fetch_request(run_id, owner, RunLogDetail::Thinking, None, Some(0));
        assert_eq!(clamped_low.limit, 1);
        assert!(clamped_low.cursor.is_none());

        let header = vec!["- 12345678 task [failed] of Abhi".to_string()];
        let device = Some(loka_shared::transcripts::TranscriptDevice {
            id: Uuid::new_v4(),
            name: "Studio Mac".into(),
            platform: "macos".into(),
        });
        let fetcher = MockTranscriptFetcher::returning(Ok(TranscriptResponse::empty(
            TranscriptState::Offline,
            device.clone(),
        )));
        let offline = resolve_local_transcript(
            &header,
            RunLogDetail::Thinking,
            fetcher.fetch(tail_req.clone()).await,
            RUN_LOG_MAX_BYTES,
        )
        .unwrap();
        assert_eq!(fetcher.calls(), vec![tail_req]);
        match offline {
            LocalTranscriptOutcome::Fallback(note) => {
                assert!(note.contains("Studio Mac is offline") && note.contains("Showing saved steps."), "{note}");
            }
            LocalTranscriptOutcome::Formatted(_) => panic!("expected offline fallback"),
        }

        for (state, needle) in [
            (TranscriptState::Missing, "missing or was rotated"),
            (TranscriptState::Encrypted, "Cursor encrypted"),
            (TranscriptState::Unsupported, "not supported"),
        ] {
            fetcher.set(Ok(TranscriptResponse::empty(state, device.clone())));
            match resolve_local_transcript(&header, RunLogDetail::Submessages, fetcher.fetch(paged_req.clone()).await, RUN_LOG_MAX_BYTES).unwrap() {
                LocalTranscriptOutcome::Fallback(note) => assert!(note.contains(needle), "{note}"),
                LocalTranscriptOutcome::Formatted(_) => panic!("expected fallback for {state:?}"),
            }
        }

        fetcher.set(Err(TranscriptFetchError::Unavailable("device timed out".into())));
        match resolve_local_transcript(&header, RunLogDetail::Thinking, fetcher.fetch(paged_req.clone()).await, RUN_LOG_MAX_BYTES).unwrap() {
            LocalTranscriptOutcome::Fallback(note) => {
                assert!(note.contains("device timed out") && note.contains("Showing saved steps."), "{note}");
            }
            LocalTranscriptOutcome::Formatted(_) => panic!("expected unavailable fallback"),
        }

        fetcher.set(Err(TranscriptFetchError::Forbidden));
        let denied = resolve_local_transcript(&header, RunLogDetail::Thinking, fetcher.fetch(paged_req).await, RUN_LOG_MAX_BYTES);
        assert!(denied.is_err());
    }

    struct MockTranscriptFetcher {
        seen: std::sync::Mutex<Vec<TranscriptFetchRequest>>,
        reply: std::sync::Mutex<std::result::Result<TranscriptResponse, TranscriptFetchError>>,
    }

    impl MockTranscriptFetcher {
        fn returning(reply: std::result::Result<TranscriptResponse, TranscriptFetchError>) -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self {
                seen: std::sync::Mutex::new(Vec::new()),
                reply: std::sync::Mutex::new(reply),
            })
        }

        fn set(&self, reply: std::result::Result<TranscriptResponse, TranscriptFetchError>) {
            *self.reply.lock().unwrap() = reply;
        }

        fn calls(&self) -> Vec<TranscriptFetchRequest> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl TranscriptFetcher for MockTranscriptFetcher {
        fn fetch(
            &self,
            request: TranscriptFetchRequest,
        ) -> Pin<Box<dyn Future<Output = std::result::Result<TranscriptResponse, TranscriptFetchError>> + Send + '_>> {
            self.seen.lock().unwrap().push(request);
            let reply = self.reply.lock().unwrap().clone();
            Box::pin(async move { reply })
        }
    }

    #[tokio::test]
    async fn run_log_db_forwarding_fallbacks_and_owner_boundaries() -> Result<()> {
        let Some(url) = loka_shared::test_db::url().await? else {
            return Ok(());
        };
        let db = loka_shared::db::Database::connect(&url).await?;
        let pool = db.pool().clone();
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'Own', 'write', $2) RETURNING id",
        )
        .bind(format!("rl-own-{tag}@example.test"))
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(&pool)
        .await?;
        let other: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role, active_org_id) VALUES ($1, 'Oth', 'write', $2) RETURNING id",
        )
        .bind(format!("rl-oth-{tag}@example.test"))
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(&pool)
        .await?;
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, visibility)
             VALUES ($1, 'Alpha', 'claude', 'sonnet', $2, $3, 'private') RETURNING id",
        )
        .bind(format!("rl-a-{tag}"))
        .bind(owner)
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(&pool)
        .await?;
        let other_agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, org_id, visibility)
             VALUES ($1, 'Beta', 'claude', 'sonnet', $2, $3, 'private') RETURNING id",
        )
        .bind(format!("rl-b-{tag}"))
        .bind(other)
        .bind(loka_shared::orgs::DEFAULT_ORG)
        .fetch_one(&pool)
        .await?;
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, status, backend, model)
             VALUES ($1, 'task', 'active', 'claude', 'sonnet') RETURNING id",
        )
        .bind(agent_id)
        .fetch_one(&pool)
        .await?;
        let run = store
            .create_run(loka_shared::world::NewRun {
                session_id,
                agent_id,
                task_id: None,
                kind: "task",
                prompt: "diagnose flaky test",
                request: None,
                fork_from: None,
                status: "failed",
                timeout_secs: 600,
            })
            .await?;
        sqlx::query("INSERT INTO session_run_events (run_id, kind, tool, body) VALUES ($1, 'tool', 'bash', 'cargo test failed')")
            .bind(run.id)
            .execute(&pool)
            .await?;

        let caller = store.get_agent(agent_id).await?.expect("caller");
        let other_caller = store.get_agent(other_agent_id).await?.expect("other caller");
        let fetcher = MockTranscriptFetcher::returning(Ok(TranscriptResponse {
            state: TranscriptState::Ok,
            device: Some(loka_shared::transcripts::TranscriptDevice {
                id: Uuid::new_v4(),
                name: "Dev Mac".into(),
                platform: "macos".into(),
            }),
            items: vec![
                TranscriptBlock::Thinking {
                    id: "th1".into(),
                    seq: 1,
                    ts: None,
                    text: "secret thought".into(),
                    duration_ms: Some(2000),
                    truncated: None,
                },
                TranscriptBlock::Submessage {
                    id: "sm1".into(),
                    seq: 2,
                    ts: None,
                    text: "progress note".into(),
                    phase: None,
                },
            ],
            next_cursor: Some("tok_next".into()),
            prev_cursor: Some("tok_prev".into()),
            has_more: true,
        }));
        let server = Server::new(store.clone(), db.clone(), caller.clone())
            .with_transcripts(Some(fetcher.clone()));

        let summary = server.control_call("run_log", &json!({ "run": run.id.to_string() })).await?;
        assert!(summary.contains("cargo test failed") && !summary.contains("Local transcript"), "{summary}");
        assert!(fetcher.calls().is_empty());

        let sub = server
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "submessages", "cursor": "tail" }))
            .await?;
        assert!(sub.contains("progress note") && !sub.contains("secret thought") && sub.contains("prev_cursor=tok_prev"), "{sub}");
        let req0 = fetcher.calls().pop().expect("call recorded");
        assert_eq!(req0.run_id, run.id);
        assert_eq!(req0.viewer_user_id, owner);
        assert_eq!(req0.cursor.as_deref(), Some("tail"));
        assert!(!req0.include_thinking);

        let thinking = server
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking", "cursor": "tok_prev" }))
            .await?;
        assert!(thinking.contains("secret thought") && thinking.contains("progress note"), "{thinking}");
        let req1 = fetcher.calls().pop().expect("call recorded");
        assert_eq!(req1.cursor.as_deref(), Some("tok_prev"));
        assert!(req1.include_thinking);

        for state in [TranscriptState::Offline, TranscriptState::Missing, TranscriptState::Encrypted] {
            fetcher.set(Ok(TranscriptResponse::empty(
                state,
                Some(loka_shared::transcripts::TranscriptDevice {
                    id: Uuid::new_v4(),
                    name: "Dev Mac".into(),
                    platform: "macos".into(),
                }),
            )));
            let fb = server
                .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking" }))
                .await?;
            assert!(fb.contains("Showing saved steps.") && fb.contains("cargo test failed"), "{state:?}: {fb}");
        }

        fetcher.set(Err(TranscriptFetchError::Forbidden));
        assert!(server
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking" }))
            .await
            .is_err());

        let calls_before = fetcher.calls().len();
        let cross_user = Server::new(store.clone(), db.clone(), other_caller)
            .with_transcripts(Some(fetcher.clone()));
        assert!(cross_user
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking" }))
            .await
            .is_err());
        let shared_server = Server::new(store.clone(), db.clone(), caller.clone())
            .with_transcripts(Some(fetcher.clone()))
            .on_shared_device();
        assert!(shared_server
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking" }))
            .await
            .is_err());
        let guest_aside_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, status, backend, model, asked_by)
             VALUES ($1, 'aside', 'active', 'claude', 'sonnet', $2) RETURNING id",
        )
        .bind(agent_id)
        .bind(json!({ "kind": "guest", "guest": true, "user_id": other }))
        .fetch_one(&pool)
        .await?;
        let guest_server = Server::new(store.clone(), db, caller)
            .with_transcripts(Some(fetcher.clone()))
            .in_aside(true, Some(guest_aside_id));
        assert!(guest_server
            .control_call("run_log", &json!({ "run": run.id.to_string(), "detail": "thinking" }))
            .await
            .is_err());
        assert_eq!(fetcher.calls().len(), calls_before);

        sqlx::query("DELETE FROM agent_profiles WHERE id = ANY($1)").bind(vec![agent_id, other_agent_id]).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(vec![owner, other]).execute(&pool).await?;
        Ok(())
    }
}

